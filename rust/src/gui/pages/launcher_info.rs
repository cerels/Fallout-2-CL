//! The Launcher page: its own settings (the "Launcher" schema page, drawn by
//! `pages::settings`), shortcuts to files and folders, details about this install, the
//! diagnostics log for bug reports (ADR 0014), and the Steam launch-options line.

use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::backend::ce_install::{load_ce_state, needs_ce_install};
use crate::backend::ini_file::IniFile;
use crate::backend::launch_option::steam_launch_option;
use crate::backend::log;
use crate::gui::app::{App, with_app};
use crate::gui::models::sync;
use crate::gui::open::open_path;
use crate::gui::{AppWindow, FolderLink, InfoLine, LauncherApi};

/// (button label, path relative to the game folder; "" is the folder itself).
const LINKS: [(&str, &str); 6] = [
    ("Game folder", ""),
    ("Saves", "data/SAVEGAME"),
    ("Mods", "mods"),
    ("Settings backups", "backup/launcher"),
    ("fallout2.cfg", "fallout2.cfg"),
    ("game#patch.cfg", "data/config/game#patch.cfg"),
];

fn link_path(app: &App, rel: &str) -> std::path::PathBuf {
    if rel.is_empty() { app.paths.game_dir() } else { app.paths.ci_path(rel, None) }
}

pub fn refresh(app: &mut App, window: &AppWindow) {
    let api = window.global::<LauncherApi>();
    let links =
        LINKS.iter().map(|(label, rel)| FolderLink { label: (*label).into(), enabled: link_path(app, rel).exists() });
    sync(&app.models.links, links.collect());
    sync(&app.models.about, about_lines(app));

    api.set_has_crash_log(app.paths.launcher_dir().join(log::CRASH_FILE).is_file());
    api.set_log_hint(
        format!(
            "If the launcher closes before you can save the log, or the game won't start, run the launcher once \
             with --log: it then writes {} next to itself as it goes. If it ever crashes, {} appears there too.",
            log::LOG_FILE,
            log::CRASH_FILE
        )
        .into(),
    );
    let (option, verified) = steam_launch_option(None);
    api.set_steam_option(option.into());
    api.set_steam_verified(verified);
}

fn about_lines(app: &App) -> Vec<InfoLine> {
    let bin_path = app.paths.game_bin();
    let bin_name = bin_path.file_name().map_or_default(|n| n.to_string_lossy().to_string());
    let engine = if bin_path.is_file() {
        let build = load_ce_state(&app.paths)
            .get("published_at")
            .map_or_default(|published| format!(", build from {}", &published[..published.len().min(10)]));
        format!("Fallout 2 Community Edition ({bin_name}){build}")
    } else if needs_ce_install(&app.paths) {
        "Not installed yet. Press Install CE to download it.".to_string()
    } else {
        format!("Not found ({bin_name} is missing)")
    };
    let mods = if app.store.catalog.headlines.is_empty() {
        "None".to_string()
    } else {
        app.store.catalog.headlines.join(", ")
    };
    let version = app
        .store
        .catalog
        .files
        .get("content")
        .and_then(|rel| IniFile::open(app.paths.ci_path(rel, None)).ok()?.get("main_menu", "version_string"))
        .unwrap_or_else(|| "Unknown".to_string());
    let line = |label: &str, value: String| InfoLine { label: label.into(), value: value.into() };
    vec![
        line("Engine", engine),
        line("Main mods", mods),
        line("Game version", version),
        line("Folder", app.paths.game_dir().display().to_string()),
        line("Launcher", env!("CARGO_PKG_VERSION").to_string()),
    ]
}

pub fn wire(app: &Rc<RefCell<App>>, window: &AppWindow) {
    let api = window.global::<LauncherApi>();
    let a = app.clone();
    api.on_open_link(move |i| {
        with_app(&a, move |app| {
            if let Some((_, rel)) = usize::try_from(i).ok().and_then(|i| LINKS.get(i)) {
                open_path(&link_path(app, rel));
            }
        });
    });
    let a = app.clone();
    api.on_save_log(move || with_app(&a, save_log));
    let a = app.clone();
    api.on_copy_log(move || with_app(&a, |app| app.copy_text(&log::report())));
    let a = app.clone();
    api.on_open_crash_log(move || {
        with_app(&a, |app| open_path(&app.paths.launcher_dir().join(log::CRASH_FILE)));
    });
    let a = app.clone();
    api.on_copy(move |text| with_app(&a, move |app| app.copy_text(&text)));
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
            app.show_info("Log saved", &format!("Saved to {}", path.display()));
        }
        Err(e) => app.show_error("Couldn't save the log", &format!("{}: {e}", path.display())),
    }
}
