//! The Restoration Project (RPU) page, inside the CE campaign. RPU is a content overlay, not
//! a separate campaign and not a regular mod (see `GLOSSARY.md`), so it gets its own install
//! card. Its optional extras and bundled companions (NPC Armor, Party Orders, the Unofficial
//! Patch) are toggled here too, never on the Mods page; their on/off state still lives in
//! `app.mods.rows`, so it's saved the same way. RPU's own schema settings follow below.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::backend::campaigns::by_id;
use crate::backend::rpu_install::{check_for_rpu_update, install_rpu, is_installed, load_rpu_state, owned_file_names};
use crate::gui::app::{App, ConfirmAction, with_app};
use crate::gui::jobs::{JobOutcome, fresh_paths};
use crate::gui::models::sync;
use crate::gui::{AppWindow, BundledItem, RpuApi};

const RPU_HOMEPAGE: &str = "https://github.com/BGforgeNet/Fallout2_Restoration_Project";

pub fn refresh(app: &mut App, window: &AppWindow) {
    let api = window.global::<RpuApi>();
    let installed = is_installed(&app.paths);
    let version = load_rpu_state(&app.paths).get("version").cloned().unwrap_or_default();
    let description = if installed {
        "Its optional extras and the companion mods it brings along (NPC Armor, Party Orders, the Unofficial \
         Patch) are switched on and off below, not on the Mods page."
    } else {
        "Installing it adds cut content and fixes, plus NPC Armor, Party Orders and the Unofficial Patch."
    };
    let action = if !installed {
        "Install".to_string()
    } else if let Some(v) = &app.rpu_pending_update {
        format!("Update to {v}")
    } else {
        "Check for updates".to_string()
    };
    api.set_installed(installed);
    api.set_version(version.into());
    api.set_description(description.into());
    // RPU isn't a campaign, so it has no cover of its own: it shares CE's.
    api.set_cover(app.cover("ce"));
    api.set_busy(app.rpu_busy);
    api.set_stage(app.job_stages.get("rpu").cloned().unwrap_or_default().into());
    api.set_action_label(action.into());
    api.set_update_pending(app.rpu_pending_update.is_some());

    let owned = if installed { owned_file_names(&app.paths) } else { HashSet::default() };
    let bundled = app
        .mods
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.installed && owned.contains(&r.dat.to_lowercase()) && r.dat.to_lowercase() != "rpu.dat")
        .map(|(i, r)| BundledItem {
            row: i32::try_from(i).unwrap_or(-1),
            label: app
                .store
                .catalog
                .mod_info
                .get(&r.dat.to_lowercase())
                .cloned()
                .unwrap_or_else(|| r.dat.clone())
                .into(),
            enabled: r.enabled,
        })
        .collect();
    sync(&app.models.bundled, bundled);
}

pub fn wire(app: &Rc<RefCell<App>>, window: &AppWindow) {
    let api = window.global::<RpuApi>();
    let a = app.clone();
    api.on_action(move || with_app(&a, on_action));
    let a = app.clone();
    api.on_uninstall(move || {
        with_app(&a, |app| {
            app.confirm(
                "Uninstall the Restoration Project?",
                "Its files are removed from mods/, along with the extras and companion mods it brought. \
                 This can't be undone.",
                "Uninstall",
                true,
                ConfirmAction::UninstallRpu,
            );
        });
    });
    api.on_source(|| crate::gui::open::open(RPU_HOMEPAGE));
    let a = app.clone();
    api.on_toggle(move |row, on| {
        with_app(&a, move |app| {
            if let Some(r) = usize::try_from(row).ok().and_then(|i| app.mods.rows.get_mut(i)) {
                r.enabled = on;
            }
        });
    });
}

/// Install, or check for an update and then install it - never reinstalling on a plain
/// "Check for updates" click.
fn on_action(app: &mut App) {
    let installed = is_installed(&app.paths);
    let ce = *by_id("ce").expect("\"ce\" is a registered campaign");
    app.rpu_busy = true;
    if !installed || app.rpu_pending_update.take().is_some() {
        app.job_stages.insert("rpu".to_string(), "Downloading\u{2026}".to_string());
        app.jobs.spawn("rpu", move |report| JobOutcome::RpuInstall(install_rpu(&fresh_paths(ce), report)));
    } else {
        app.job_stages.insert("rpu".to_string(), "Checking\u{2026}".to_string());
        app.jobs.spawn("rpu", move |_report| JobOutcome::RpuUpdateCheck(check_for_rpu_update(&fresh_paths(ce))));
    }
}
