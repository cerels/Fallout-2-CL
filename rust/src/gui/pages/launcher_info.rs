//! The Launcher page: its own settings (the "Launcher" schema page - show this launcher at
//! startup, what to do when it's skipped) plus file shortcuts, install info, and the Steam
//! launch-options line, and the diagnostics log export for bug reports. Ported from
//! `gui/launcher_page.py`.

use eframe::egui;

use crate::backend::ce_install::{load_ce_state, needs_ce_install};
use crate::backend::ini_file::IniFile;
use crate::backend::launch_option::steam_launch_option;
use crate::backend::log;
use crate::gui::app::App;
use crate::gui::open::open_path;
use crate::gui::theme;
use crate::gui::widgets::card;

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    ui.label(theme::bold("Launcher").size(17.0).color(theme::STRONG_TEXT));
    ui.add_space(8.0);

    let launcher_page = app.store.catalog.pages.iter().find(|p| p.name == "Launcher").cloned();
    if let Some(page) = launcher_page {
        let search = app.search.trim().to_lowercase();
        super::settings::show(ui, &mut app.store, &page.groups, &page.intro, &mut app.capturing_key, &search);
    }

    card(ui, "Files & folders", |ui| {
        let links: [(&str, &str); 6] = [
            ("Game folder", ""),
            ("Save games", "data/SAVEGAME"),
            ("Mods folder", "mods"),
            ("Settings backups", "backup/launcher"),
            ("fallout2.cfg", "fallout2.cfg"),
            ("game#patch.cfg", "data/config/game#patch.cfg"),
        ];
        ui.horizontal_wrapped(|ui| {
            for (label, rel) in links {
                let path = if rel.is_empty() { app.paths.game_dir() } else { app.paths.ci_path(rel, None) };
                let exists = path.exists();
                if ui.add_enabled(exists, egui::Button::new(label)).clicked() {
                    open_path(&path);
                }
            }
        });
    });
    ui.add_space(12.0);

    card(ui, "About this install", |ui| {
        let bin_path = app.paths.game_bin();
        let bin_name = bin_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let engine = if bin_path.is_file() {
            let build = load_ce_state(&app.paths)
                .get("published_at")
                .map(|published| format!(" \u{b7} installed build from {}", &published[..published.len().min(10)]))
                .unwrap_or_default();
            format!("Fallout 2 Community Edition ({bin_name}){build}")
        } else if needs_ce_install(&app.paths) {
            "Not installed yet \u{2014} press Play to download and install it".to_string()
        } else {
            format!("Not found ({bin_name} is missing)")
        };

        let mods = if app.store.catalog.headlines.is_empty() {
            "none with a schema".to_string()
        } else {
            app.store.catalog.headlines.join(", ")
        };
        let version = app
            .store
            .catalog
            .files
            .get("content")
            .and_then(|rel| IniFile::open(app.paths.ci_path(rel, None)).ok()?.get("main_menu", "version_string"))
            .unwrap_or_else(|| "unknown".to_string());

        ui.label(egui::RichText::new(format!("Engine: {engine}")).color(theme::MUTED));
        ui.label(egui::RichText::new(format!("Headline mods: {mods}")).color(theme::MUTED));
        ui.label(egui::RichText::new(format!("Version string: {version}")).color(theme::MUTED));
        ui.label(egui::RichText::new(format!("Folder: {}", app.paths.game_dir().display())).color(theme::MUTED));
        ui.label(
            egui::RichText::new(
                "Every time the launcher saves, the previous config files are copied to \
                                  backup/launcher/ first.",
            )
            .color(theme::MUTED)
            .small(),
        );
    });
    ui.add_space(12.0);

    diagnostics_card(app, ui);
    ui.add_space(12.0);

    card(ui, "Steam launch options", |ui| {
        ui.label(
            egui::RichText::new(
                "Paste this into the game's Properties \u{2192} General \u{2192} Launch Options in Steam, so \
                 pressing Play opens this launcher instead of the game directly.",
            )
            .color(theme::MUTED),
        );
        let (option_text, verified) = steam_launch_option(None);
        ui.horizontal(|ui| {
            let mut buf = option_text.clone();
            ui.add(egui::TextEdit::singleline(&mut buf).desired_width(420.0).interactive(false));
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(option_text.clone());
            }
        });
        if !verified {
            ui.label(
                egui::RichText::new(
                    "Unverified on Windows: Steam may run this and still start the game afterward too, \
                     rather than replacing it. Please confirm and adjust if needed.",
                )
                .color(theme::AMBER),
            );
        }
    });
}

/// Export of the in-memory diagnostics log (`backend::log`), so a bug report can include
/// what the launcher did - nothing is written to disk unless the player asks here, starts
/// the launcher with `--log`, or it crashes. See `docs/adr/0014-on-demand-diagnostics-log.md`.
fn diagnostics_card(app: &mut App, ui: &mut egui::Ui) {
    card(ui, "Bug reports", |ui| {
        ui.label(
            egui::RichText::new(
                "Reporting a problem? Save the launcher's log and attach it to your report. It lists \
                 what the launcher did this session (downloads, installs, errors, how the game was \
                 started) and includes your folder paths, but nothing else about your PC.",
            )
            .color(theme::MUTED),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Save log\u{2026}").clicked() {
                save_log(app);
            }
            if ui.button("Copy log").on_hover_text("Copy the log to the clipboard, to paste it into a report").clicked()
            {
                ui.ctx().copy_text(log::report());
            }
            let crash = app.paths.launcher_dir().join(log::CRASH_FILE);
            if crash.is_file() && ui.button("Open crash log").on_hover_text(crash.display().to_string()).clicked() {
                open_path(&crash);
            }
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(format!(
                "If the launcher closes before you can save the log, or the game won't start, run it \
                 once with --log: it then writes {} next to the launcher as it goes. If it ever \
                 crashes, {} appears there too.",
                log::LOG_FILE,
                log::CRASH_FILE
            ))
            .color(theme::MUTED)
            .small(),
        );
    });
}

fn save_log(app: &mut App) {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Save diagnostics log")
        .set_file_name(log::suggested_file_name())
        .add_filter("Text", &["txt"])
        .save_file()
    else {
        return;
    };
    match std::fs::write(&path, log::report()) {
        Ok(()) => {
            log::info(format_args!("diagnostics log saved to {}", path.display()));
            app.info_dialog = Some(("Log saved".to_string(), format!("Saved to {}", path.display())));
        }
        Err(e) => {
            app.error_dialog = Some(("Couldn't save the log".to_string(), format!("{}: {e}", path.display())));
        }
    }
}
