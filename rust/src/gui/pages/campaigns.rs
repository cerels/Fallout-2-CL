//! The Campaigns page: install, switch between, and manage every campaign this launcher
//! knows about (see `GLOSSARY.md`). The sidebar's campaign switcher covers picking an
//! already-installed one; this page is where you install a new one or fix up something
//! like Et Tu's Fallout 1 data, check an install for missing or damaged files, or remove a
//! campaign again (see `backend::campaign_files`). Ported from `gui/campaigns_page.py`.

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::backend::campaign_files::{self, Problem, UninstallResult, VerifyReport};
use crate::backend::campaigns::{CAMPAIGNS, Campaign, by_id, installed_campaigns};
use crate::backend::launch_option::steam_launch_option;
use crate::backend::log;
use crate::backend::paths::Paths;
use crate::backend::steam_shortcuts::add_campaign_to_steam;
use crate::backend::{ce_install, ettu_install, nevada_install, sonora_install};
use crate::gui::app::{App, ConfirmAction, PendingConfirm};
use crate::gui::jobs::JobOutcome;
use crate::gui::theme;
use crate::gui::widgets::card;

fn description(id: &str) -> &'static str {
    match id {
        "ce" => {
            "Vanilla Fallout 2, on the Community Edition engine. RPU (Restoration Project) lives \
             on its own tab inside this campaign's menu, not here."
        }
        "ettu" => {
            "Fallout 1, ported into the Fallout 2 engine. Installing fetches Fallout 2's own engine \
             files automatically; it still needs a one-time extraction from a Fallout 1 copy you \
             already own before it can start a game."
        }
        "sonora" => "A standalone total conversion set in a post-war Mexico/Sonora - no other game required.",
        "nevada" => "A standalone total conversion (English translation) - no other game required.",
        _ => "",
    }
}

/// A campaign's installer: downloads and unpacks it, reporting each stage via the callback.
type Installer = fn(&Paths, &dyn Fn(&str)) -> Result<(), String>;

fn install_fn(id: &'static str) -> Installer {
    match id {
        "ce" => ce_install::install_ce,
        "ettu" => ettu_install::install_ettu,
        "sonora" => sonora_install::install_sonora,
        "nevada" => nevada_install::install_nevada,
        _ => unreachable!("every registered campaign id has an installer"),
    }
}

fn check_for_update_fn(id: &'static str) -> fn(&Paths) -> Option<String> {
    match id {
        "ce" => ce_install::check_for_update,
        "ettu" => ettu_install::check_for_update,
        "sonora" => sonora_install::check_for_update,
        "nevada" => nevada_install::check_for_update,
        _ => unreachable!("every registered campaign id has an installer"),
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    ui.label(theme::bold("Campaigns").size(17.0).color(theme::STRONG_TEXT));
    ui.label(
        egui::RichText::new(
            "Pick what you're playing. Switching reloads this launcher's settings, mods and saves \
             for that campaign - each keeps its own.",
        )
        .color(theme::MUTED),
    );
    ui.add_space(10.0);

    for campaign in CAMPAIGNS {
        campaign_card(app, ui, campaign);
        ui.add_space(12.0);
    }
}

fn campaign_card(app: &mut App, ui: &mut egui::Ui, campaign: &'static Campaign) {
    let is_installed = campaign.is_installed(&app.paths);
    card(ui, &format!("{}  {}", campaign.badge, campaign.name), |ui| {
        ui.horizontal(|ui| {
            cover_thumbnail(ui, campaign);
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(status_text(app, campaign, is_installed)).color(theme::MUTED));
                ui.add_space(6.0);
                ui.horizontal(|ui| action_buttons(app, ui, campaign, is_installed));

                if campaign.id == "ettu" && is_installed {
                    fallout1_data_section(app, ui);
                }
                if matches!(campaign.id, "sonora" | "nevada") && is_installed {
                    ui.add_space(8.0);
                    add_to_steam_button(app, ui, campaign);
                }
            });
        });
    });
}

/// The card's one-line summary: what the campaign is, and where this install stands with it.
fn status_text(app: &App, campaign: &Campaign, is_installed: bool) -> String {
    let state = if campaign.id == app.campaign.id {
        "Currently active."
    } else if is_installed {
        "Installed."
    } else {
        "Not installed yet."
    };
    let mut status = format!("{} {state}", description(campaign.id));
    if campaign.id == "ettu" && is_installed && !ettu_install::has_fallout1_data(&app.paths) {
        status.push_str(" Needs Fallout 1's data extracted before it can start a game.");
    }
    status
}

/// Switch / Install / Check-for-updates / Verify / Uninstall, or the running job's status in
/// place of all but Switch.
fn action_buttons(app: &mut App, ui: &mut egui::Ui, campaign: &'static Campaign, is_installed: bool) {
    let is_active = campaign.id == app.campaign.id;
    if is_installed && !is_active && ui.button("Switch to this campaign").clicked() {
        let ctx = ui.ctx().clone();
        app.request_switch_campaign(&ctx, campaign);
    }
    if app.campaigns_busy.contains_key(campaign.id) {
        crate::gui::widgets::busy_status(ui, app.job_stages.get(campaign.id).map(String::as_str));
    } else if is_installed {
        let action_text = match app.campaigns_pending_update.get(campaign.id) {
            Some(v) => format!("Update ({v})"),
            None => "Check for updates".to_string(),
        };
        if ui.button(action_text).clicked() {
            start_check_or_update(app, campaign);
        }
        // Et Tu's Fallout 1 extraction writes into its folder: don't verify or delete under it.
        let extracting = campaign.id == "ettu" && app.campaigns_busy.contains_key("ettu-f1");
        ui.add_enabled_ui(!extracting, |ui| {
            if ui.button("Verify install").on_hover_text("Look for missing or damaged files").clicked() {
                start_verify(app, campaign);
            }
            if ui.button("Uninstall\u{2026}").clicked() {
                request_uninstall(app, campaign);
            }
        });
    } else if ui.button("Install").clicked() {
        start_install(app, campaign);
    }
}

/// Et Tu only: where to find Fallout 1's MASTER.DAT and the button that extracts it, plus the
/// Steam launch option that makes Fallout 1's own Steam entry open Et Tu.
fn fallout1_data_section(app: &mut App, ui: &mut egui::Ui) {
    maybe_autodetect_fallout1(app);
    ui.add_space(8.0);
    ui.label(
        egui::RichText::new(
            "Path to a Fallout 1 copy you already own's MASTER.DAT (needed once, to pull its \
             data into Et Tu):",
        )
        .color(theme::MUTED)
        .small(),
    );
    ui.horizontal(|ui| {
        let path_field = egui::TextEdit::singleline(&mut app.fallout1_path)
            .desired_width(300.0)
            .hint_text("/path/to/Fallout 1/MASTER.DAT");
        if ui.add(path_field).changed() {
            app.fallout1_path_error = None;
        }
        if ui.button("Browse\u{2026}").clicked() {
            browse_for_fallout1_master_dat(app);
            app.fallout1_path_error = None;
        }
        if app.campaigns_busy.contains_key("ettu-f1") {
            crate::gui::widgets::busy_status(ui, app.job_stages.get("ettu-f1").map(String::as_str));
        } else if ui.button("Extract").clicked() {
            start_fallout1_extract(app);
        }
    });
    if let Some(err) = &app.fallout1_path_error {
        ui.label(egui::RichText::new(err).color(theme::DANGER).small());
    }
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(
            "Paste into Fallout 1's own Steam entry (Properties \u{2192} General \u{2192} Launch \
             Options) so pressing Play there opens straight into Et Tu instead:",
        )
        .color(theme::MUTED)
        .small(),
    );
    ui.horizontal(|ui| {
        let (option_text, _verified) = steam_launch_option(Some("ettu"));
        let mut buf = option_text.clone();
        ui.add(egui::TextEdit::singleline(&mut buf).desired_width(420.0).interactive(false));
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(option_text);
        }
    });
}

/// Sonora / Nevada have no Steam app of their own, so offer to add the launcher as a
/// non-Steam game forced into this campaign (after a confirmation dialog).
fn add_to_steam_button(app: &mut App, ui: &mut egui::Ui, campaign: &'static Campaign) {
    let hover = format!(
        "Adds this launcher as a non-Steam game, forced into this campaign - {} has no \
         Steam app of its own to paste launch options into.",
        campaign.name
    );
    if ui.button("Add to Steam\u{2026}").on_hover_text(hover).clicked() {
        app.pending_confirm = Some(PendingConfirm {
            title: "Add to Steam".to_string(),
            message: format!(
                "Add this launcher to your Steam library as a non-Steam game, forced into {}? \
                 This edits Steam's own shortcuts.vdf (backed up first).",
                campaign.name
            ),
            action: ConfirmAction::AddCampaignToSteam(campaign),
        });
    }
}

/// The campaign's cover art (see `GLOSSARY.md`'s "Cover art" entry), scaled down to a small
/// store-tile thumbnail. Distinct from `campaign.badge` (the bracket-text code), which stays
/// put everywhere else per ADR 0008 - this is additive, shown only here (and on RPU's own
/// tab, which reuses CE's cover rather than getting its own - see `pages::rpu`).
pub(crate) fn cover_thumbnail(ui: &mut egui::Ui, campaign: &Campaign) {
    let width = 84.0;
    ui.add(
        egui::Image::from_bytes(campaign.cover_uri, campaign.cover)
            .fit_to_exact_size(egui::vec2(width, width * 1.5))
            .corner_radius(6.0),
    );
    ui.add_space(12.0);
}

pub(crate) fn start_install(app: &mut App, campaign: &'static Campaign) {
    app.campaigns_busy.insert(campaign.id, "Installing\u{2026}".to_string());
    app.job_stages.insert(campaign.id.to_string(), "Downloading\u{2026}".to_string());
    let target = *campaign;
    let installer = install_fn(campaign.id);
    app.jobs.spawn(campaign.id, move |report| {
        let paths = crate::gui::jobs::fresh_paths(target);
        let result = installer(&paths, report).inspect(|()| {
            crate::backend::shared_settings::seed_new_campaign(&paths, &target);
            record_install_manifest(&paths, &target);
        });
        JobOutcome::CampaignInstall(target.id, result)
    });
}

/// Either re-runs the installer (if a check already found a newer release pending) or kicks
/// off that check - same two-step shape as `pages::rpu::on_action`, which this mirrors so a
/// "Check for updates" click never silently reinstalls something the user didn't ask for.
fn start_check_or_update(app: &mut App, campaign: &'static Campaign) {
    if app.campaigns_pending_update.remove(campaign.id).is_some() {
        start_install(app, campaign);
        return;
    }
    app.campaigns_busy.insert(campaign.id, "Checking\u{2026}".to_string());
    let target = *campaign;
    let check = check_for_update_fn(campaign.id);
    app.jobs.spawn(campaign.id, move |_report| {
        let paths = crate::gui::jobs::fresh_paths(target);
        JobOutcome::CampaignUpdateCheck(target.id, check(&paths))
    });
}

/// Fallout 1 and Fallout 2 are usually sibling folders under the same Steam `common/`
/// directory (e.g. `.../common/Fallout 1` next to `.../common/Fallout 2`). Tried once per
/// session, the first time this card is shown with an empty path field - doesn't re-run on
/// every frame, and never overwrites something the player already typed or picked.
fn maybe_autodetect_fallout1(app: &mut App) {
    if app.fallout1_autodetect_tried {
        return;
    }
    app.fallout1_autodetect_tried = true;
    if app.fallout1_path.trim().is_empty()
        && let Some(master_dat) = detect_fallout1_master_dat(&app.paths)
    {
        app.fallout1_path = master_dat.to_string_lossy().into_owned();
    }
}

/// Best-effort guess at a sibling Fallout 1 install's MASTER.DAT - `None` when nothing in
/// the game's parent directory matches. The "Browse..." file dialog is always available
/// regardless, so a missed or wrong guess here is never a dead end.
fn detect_fallout1_master_dat(paths: &Paths) -> Option<PathBuf> {
    let game_dir = paths.launcher_dir();
    let parent = game_dir.parent()?;
    let mut siblings: Vec<PathBuf> = std::fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && path != game_dir)
        .collect();
    siblings.sort();
    siblings.into_iter().find_map(|dir| {
        let candidate = paths.ci_path("MASTER.DAT", Some(&dir));
        candidate.is_file().then_some(candidate)
    })
}

/// Open a native "pick a file" dialog for Fallout 1's MASTER.DAT, starting from the
/// autodetected folder (or the directory of whatever's already typed) when there is one.
fn browse_for_fallout1_master_dat(app: &mut App) {
    let mut dialog =
        rfd::FileDialog::new().set_title("Locate Fallout 1's MASTER.DAT").add_filter("MASTER.DAT", &["dat", "DAT"]);
    let start_dir = Path::new(app.fallout1_path.trim())
        .parent()
        .filter(|dir| dir.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| app.paths.launcher_dir().parent().map(Path::to_path_buf));
    if let Some(dir) = start_dir {
        dialog = dialog.set_directory(dir);
    }
    if let Some(path) = dialog.pick_file() {
        app.fallout1_path = path.to_string_lossy().into_owned();
    }
}

fn start_fallout1_extract(app: &mut App) {
    if app.fallout1_path.trim().is_empty() {
        app.fallout1_path_error = Some("Type the path to Fallout 1's MASTER.DAT above first.".to_string());
        return;
    }
    app.fallout1_path_error = None;
    let master_dat = PathBuf::from(app.fallout1_path.trim());
    let target = *by_id("ettu").expect("\"ettu\" is a registered campaign");
    app.campaigns_busy.insert("ettu-f1", "Extracting\u{2026}".to_string());
    app.job_stages.insert("ettu-f1".to_string(), "Extracting\u{2026}".to_string());
    app.jobs.spawn("ettu-f1", move |_report| {
        let paths = crate::gui::jobs::fresh_paths(target);
        let result = ettu_install::extract_fallout1_data(&paths, &master_dat);
        if result.is_ok()
            && let Err(e) = campaign_files::refresh_manifest_sizes(&paths, &target)
        {
            log::warning(format_args!("couldn't update Et Tu's file list after extracting: {e}"));
        }
        JobOutcome::Fallout1Extract(result)
    });
}

pub(crate) fn add_to_steam_now(app: &mut App, campaign: &'static Campaign) {
    match add_campaign_to_steam(campaign) {
        Ok(_) => {
            app.info_dialog = Some((
                "Added to Steam".to_string(),
                "Restart Steam to see it in your library (under the non-Steam games section).".to_string(),
            ));
        }
        Err(e) => app.error_dialog = Some(("Couldn't add to Steam".to_string(), crate::gui::errors::friendly(&e))),
    }
}

/// Record which files an install just put down, for "Verify install" later. A failure here
/// only costs verify its manifest checks, so it's logged rather than failing the install.
pub(crate) fn record_install_manifest(paths: &Paths, campaign: &Campaign) {
    if let Err(e) = campaign_files::record_manifest(paths, campaign) {
        log::warning(format_args!("couldn't record {}'s file list: {e}", campaign.name));
    }
}

fn start_verify(app: &mut App, campaign: &'static Campaign) {
    app.campaigns_busy.insert(campaign.id, "Verifying\u{2026}".to_string());
    app.job_stages.insert(campaign.id.to_string(), "Verifying\u{2026}".to_string());
    let target = *campaign;
    app.jobs.spawn(campaign.id, move |_report| {
        let paths = crate::gui::jobs::fresh_paths(target);
        JobOutcome::CampaignVerify(target.id, campaign_files::verify(&paths, &target))
    });
}

/// At most this many problems are listed in a dialog; the rest are summed up as "and N more".
const MAX_LISTED_PROBLEMS: usize = 8;

fn problem_list(problems: &[&Problem]) -> String {
    let mut lines: Vec<String> =
        problems.iter().take(MAX_LISTED_PROBLEMS).map(|p| format!("\u{2022} {}", p.describe())).collect();
    if problems.len() > MAX_LISTED_PROBLEMS {
        lines.push(format!("\u{2022} \u{2026}and {} more", problems.len() - MAX_LISTED_PROBLEMS));
    }
    lines.join("\n")
}

pub(crate) fn on_verify_done(app: &mut App, id: &'static str, report: &VerifyReport) {
    app.campaigns_busy.remove(id);
    app.job_stages.remove(id);
    let Some(campaign) = by_id(id) else { return };
    log::info(format_args!("verify {id}: {} problem(s) in {} file(s)", report.problems.len(), report.files_checked));

    if report.problems.is_empty() {
        let mut message = format!("No missing or damaged files found ({} checked).", report.files_checked);
        if !report.had_manifest {
            message.push_str(
                " This install predates the launcher's file list, so only the engine and game archives \
                 were checked. Reinstalling or updating it once enables the full check.",
            );
        }
        app.info_dialog = Some((format!("{}: install looks good", campaign.name), message));
        return;
    }

    let fixable: Vec<&Problem> = report.problems.iter().filter(|p| p.repairable).collect();
    let unfixable: Vec<&Problem> = report.problems.iter().filter(|p| !p.repairable).collect();
    let own_game_note = "These are your own Fallout 2 game files, which this launcher can't download. \
                         Use Steam's or GOG's \"Verify integrity of game files\" to restore them.";

    if !report.any_repairable() {
        app.error_dialog = Some((
            format!("{}: problems found", campaign.name),
            format!("{}\n\n{own_game_note}", problem_list(&unfixable)),
        ));
        return;
    }

    let settings_note = if campaign.subdir.is_empty() {
        "Your game files, saves and settings aren't touched."
    } else {
        "Your saves are kept, but this campaign's settings may go back to their defaults."
    };
    let cant_fix = if unfixable.is_empty() {
        String::new()
    } else {
        format!("\n\nRepair can't fix these:\n{}\n{own_game_note}", problem_list(&unfixable))
    };
    let message = format!(
        "{}\n\nRepair downloads {} again and rewrites its files. {settings_note}{cant_fix}",
        problem_list(&fixable),
        campaign.name
    );
    app.pending_confirm = Some(PendingConfirm {
        title: format!("Repair {}?", campaign.name),
        message,
        action: ConfirmAction::RepairCampaign(campaign),
    });
}

fn request_uninstall(app: &mut App, campaign: &'static Campaign) {
    let message = if campaign.subdir.is_empty() {
        "Remove the Community Edition engine (fallout2-ce and ce.dat) from your Fallout 2 folder? \
         Your Fallout 2 game files, saves, Restoration Project and mods stay where they are. You'll \
         need to install CE again before you can play Fallout 2 from this launcher."
            .to_string()
    } else {
        let folder = campaign.root(&app.paths).display().to_string();
        match campaign_files::save_slot_count(&app.paths, campaign) {
            0 => format!(
                "Delete {} and everything in {folder}, including its settings and mods? It has no \
                 saves. This can't be undone.",
                campaign.name
            ),
            saves => format!(
                "Delete {} from {folder}, including its settings and mods? Your {saves} save(s) in \
                 data/SAVEGAME are kept, so reinstalling later picks them back up. To get rid of \
                 them too, delete that folder yourself afterwards. This can't be undone.",
                campaign.name
            ),
        }
    };
    app.pending_confirm = Some(PendingConfirm {
        title: format!("Uninstall {}", campaign.name),
        message,
        action: ConfirmAction::UninstallCampaign(campaign),
    });
}

/// Runs once the player confirms: moves off the campaign first if it's the active one (so
/// no autosave writes its settings back into a folder being deleted), then deletes in the
/// background.
pub(crate) fn uninstall_now(app: &mut App, ctx: &egui::Context, campaign: &'static Campaign) {
    if app.campaign.id == campaign.id {
        let fallback = installed_campaigns(&app.paths)
            .into_iter()
            .find(|c| c.id != campaign.id)
            .or_else(|| by_id(crate::backend::campaigns::DEFAULT_ID).filter(|c| c.id != campaign.id));
        if let Some(other) = fallback {
            app.switch_campaign(ctx, other);
        }
    }
    app.campaigns_pending_update.remove(campaign.id);
    app.campaigns_busy.insert(campaign.id, "Uninstalling\u{2026}".to_string());
    app.job_stages.insert(campaign.id.to_string(), "Uninstalling\u{2026}".to_string());
    let target = *campaign;
    app.jobs.spawn(campaign.id, move |_report| {
        let paths = crate::gui::jobs::fresh_paths(target);
        JobOutcome::CampaignUninstall(target.id, campaign_files::uninstall(&paths, &target))
    });
}

pub(crate) fn on_uninstall_done(app: &mut App, id: &'static str, result: Result<UninstallResult, String>) {
    app.campaigns_busy.remove(id);
    app.job_stages.remove(id);
    app.needs_reload = true;
    let name = by_id(id).map_or(id, |c| c.name);
    match result {
        Ok(UninstallResult { kept_saves: Some(saves) }) => {
            app.info_dialog =
                Some((format!("{name} uninstalled"), format!("Your saves are still in {}.", saves.display())));
        }
        Ok(UninstallResult { kept_saves: None }) => {
            app.info_dialog = Some((format!("{name} uninstalled"), format!("{name} has been removed.")));
        }
        Err(e) => {
            app.error_dialog =
                Some(("Uninstall failed".to_string(), format!("{name}: {}", crate::gui::errors::friendly(&e))));
        }
    }
}
