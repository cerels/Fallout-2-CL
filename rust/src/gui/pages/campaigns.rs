//! The Campaigns page: install, switch between, and manage every campaign this launcher
//! knows about (see `GLOSSARY.md`). The sidebar's switcher covers picking an installed one;
//! this page is where a campaign is installed, updated, checked for missing or damaged files
//! (`backend::campaign_files`), removed again, and where Et Tu gets its Fallout 1 data.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::backend::campaign_files::{self, Problem, UninstallResult, VerifyReport};
use crate::backend::campaigns::{CAMPAIGNS, Campaign, by_id, installed_campaigns};
use crate::backend::launch_option::steam_launch_option;
use crate::backend::log;
use crate::backend::paths::Paths;
use crate::backend::steam_shortcuts::add_campaign_to_steam;
use crate::backend::{ce_install, ettu_install, nevada_install, sonora_install};
use crate::gui::app::{App, ConfirmAction, with_app};
use crate::gui::images::color_from_hex;
use crate::gui::jobs::JobOutcome;
use crate::gui::models::sync;
use crate::gui::{AppWindow, CampaignCard, CampaignsApi};

/// What each campaign is, in a player's words.
fn description(id: &str) -> &'static str {
    match id {
        "ce" => "The original Fallout 2, running on the Community Edition engine.",
        "ettu" => {
            "Fallout 1, rebuilt inside the Fallout 2 engine. It needs a copy of Fallout 1 you own: after \
             installing, the launcher extracts its data once."
        }
        "sonora" => "A standalone total conversion set in post-war Sonora, Mexico. No other game needed.",
        "nevada" => "A standalone total conversion set in Nevada (English translation). No other game needed.",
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

pub fn refresh(app: &mut App, window: &AppWindow) {
    let api = window.global::<CampaignsApi>();
    if CAMPAIGNS.iter().any(|c| c.id == "ettu" && c.is_installed(&app.paths)) {
        maybe_autodetect_fallout1(app);
    }
    let cards = CAMPAIGNS
        .iter()
        .map(|campaign| {
            let installed = campaign.is_installed(&app.paths);
            let status = if campaign.id == app.campaign.id && installed {
                "active"
            } else if installed {
                "installed"
            } else {
                "missing"
            };
            CampaignCard {
                id: campaign.id.into(),
                badge: campaign.badge.into(),
                name: campaign.name.into(),
                description: description(campaign.id).into(),
                cover: app.cover(campaign.id),
                accent: color_from_hex(campaign.accent),
                status: status.into(),
                busy: app.campaigns_busy.contains_key(campaign.id),
                stage: app.job_stages.get(campaign.id).cloned().unwrap_or_else(|| "Working\u{2026}".to_string()).into(),
                update: app.campaigns_pending_update.get(campaign.id).cloned().unwrap_or_default().into(),
                show_f1: campaign.id == "ettu" && installed,
                f1_done: campaign.id == "ettu" && ettu_install::has_fallout1_data(&app.paths),
                can_add_to_steam: installed && matches!(campaign.id, "sonora" | "nevada"),
            }
        })
        .collect();
    sync(&app.models.cards, cards);
    api.set_f1_error(app.fallout1_path_error.clone().unwrap_or_default().into());
    api.set_f1_busy(app.campaigns_busy.contains_key("ettu-f1"));
    api.set_f1_stage(app.job_stages.get("ettu-f1").cloned().unwrap_or_default().into());
    api.set_ettu_steam_option(steam_launch_option(Some("ettu")).0.into());
}

pub fn wire(app: &Rc<RefCell<App>>, window: &AppWindow) {
    let api = window.global::<CampaignsApi>();
    let a = app.clone();
    api.on_install(move |id| with_campaign(&a, &id, start_install));
    let a = app.clone();
    api.on_switch(move |id| with_campaign(&a, &id, App::request_switch_campaign));
    let a = app.clone();
    api.on_check_update(move |id| with_campaign(&a, &id, start_check_or_update));
    let a = app.clone();
    api.on_verify(move |id| with_campaign(&a, &id, start_verify));
    let a = app.clone();
    api.on_uninstall(move |id| with_campaign(&a, &id, request_uninstall));
    let a = app.clone();
    api.on_add_to_steam(move |id| with_campaign(&a, &id, request_add_to_steam));
    let a = app.clone();
    api.on_f1_browse(move || with_app(&a, browse_for_fallout1_master_dat));
    let a = app.clone();
    api.on_f1_extract(move || with_app(&a, start_fallout1_extract));
    let a = app.clone();
    api.on_copy(move |text| with_app(&a, move |app| app.copy_text(&text)));
}

/// Run `action` on the campaign called `id`, if there is one.
fn with_campaign(app: &Rc<RefCell<App>>, id: &str, action: fn(&mut App, &'static Campaign)) {
    let Some(campaign) = by_id(id) else { return };
    with_app(app, move |app| action(app, campaign));
}

fn f1_path(app: &App) -> String {
    app.window.upgrade().map_or_default(|w| w.global::<CampaignsApi>().get_f1_path().to_string())
}

fn set_f1_path(app: &App, path: &str) {
    if let Some(window) = app.window.upgrade() {
        window.global::<CampaignsApi>().set_f1_path(path.into());
    }
}

/// Sonora and Nevada have no Steam app of their own, so offer to add the launcher as a
/// non-Steam game that opens straight into the campaign.
fn request_add_to_steam(app: &mut App, campaign: &'static Campaign) {
    app.confirm(
        "Add to Steam",
        &format!(
            "Add this launcher to your Steam library as a non-Steam game that opens {}? This edits \
             Steam's shortcuts.vdf, after backing it up.",
            campaign.name
        ),
        "Add to Steam",
        false,
        ConfirmAction::AddCampaignToSteam(campaign),
    );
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
    if f1_path(app).trim().is_empty()
        && let Some(master_dat) = detect_fallout1_master_dat(&app.paths)
    {
        set_f1_path(app, &master_dat.to_string_lossy());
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
    let typed = f1_path(app);
    let start_dir = Path::new(typed.trim())
        .parent()
        .filter(|dir| dir.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| app.paths.launcher_dir().parent().map(Path::to_path_buf));
    if let Some(dir) = start_dir {
        dialog = dialog.set_directory(dir);
    }
    if let Some(path) = dialog.pick_file() {
        set_f1_path(app, &path.to_string_lossy());
        app.fallout1_path_error = None;
    }
}

fn start_fallout1_extract(app: &mut App) {
    let typed = f1_path(app);
    if typed.trim().is_empty() {
        app.fallout1_path_error = Some("Enter the path to Fallout 1's MASTER.DAT first, or use Browse.".to_string());
        return;
    }
    app.fallout1_path_error = None;
    let master_dat = PathBuf::from(typed.trim());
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
            app.show_info("Added to Steam", "Restart Steam to see it in your library, under non-Steam games.");
        }
        Err(e) => app.show_error("Couldn't add to Steam", &crate::gui::errors::friendly(&e)),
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
        app.show_info(&format!("{}: install looks good", campaign.name), &message);
        return;
    }

    let fixable: Vec<&Problem> = report.problems.iter().filter(|p| p.repairable).collect();
    let unfixable: Vec<&Problem> = report.problems.iter().filter(|p| !p.repairable).collect();
    let own_game_note = "These are your own Fallout 2 game files, which this launcher can't download. \
                         Use Steam's or GOG's \"Verify integrity of game files\" to restore them.";

    if !report.any_repairable() {
        app.show_error(
            &format!("{}: problems found", campaign.name),
            &format!("{}\n\n{own_game_note}", problem_list(&unfixable)),
        );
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
    app.confirm(
        &format!("Repair {}?", campaign.name),
        &message,
        "Repair",
        false,
        ConfirmAction::RepairCampaign(campaign),
    );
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
    app.confirm(
        &format!("Uninstall {}?", campaign.name),
        &message,
        "Uninstall",
        true,
        ConfirmAction::UninstallCampaign(campaign),
    );
}

/// Runs once the player confirms: moves off the campaign first if it's the active one (so
/// no autosave writes its settings back into a folder being deleted), then deletes in the
/// background.
pub(crate) fn uninstall_now(app: &mut App, campaign: &'static Campaign) {
    if app.campaign.id == campaign.id {
        let fallback = installed_campaigns(&app.paths)
            .into_iter()
            .find(|c| c.id != campaign.id)
            .or_else(|| by_id(crate::backend::campaigns::DEFAULT_ID).filter(|c| c.id != campaign.id));
        if let Some(other) = fallback {
            app.switch_campaign(other);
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
            app.show_info(&format!("{name} uninstalled"), &format!("Your saves are still in {}.", saves.display()));
        }
        Ok(UninstallResult { kept_saves: None }) => {
            app.show_info(&format!("{name} uninstalled"), &format!("{name} has been removed."));
        }
        Err(e) => {
            app.show_error("Uninstall failed", &format!("{name}: {}", crate::gui::errors::friendly(&e)));
        }
    }
}
