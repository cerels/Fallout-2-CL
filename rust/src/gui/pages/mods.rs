//! The Mods page: turn installed mods on and off and set their load order, and download,
//! update or delete catalog mods (`backend::mod_catalog`). Installed mods and downloadable
//! ones are separate lists, so the load order only ever shows what's actually installed.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use slint::ComponentHandle;

use crate::backend::mod_catalog::{
    CatalogEntry, check_for_update, delete_flat_entry_files, delete_mod_files, install_catalog_entry,
    load_catalog_state, save_catalog_state,
};
use crate::backend::paths::SharedPaths;
use crate::gui::app::{App, ConfirmAction, with_app};
use crate::gui::jobs::JobOutcome;
use crate::gui::models::sync;
use crate::gui::open::{open, open_path};
use crate::gui::{AppWindow, ModItem, ModsApi};

#[derive(Clone)]
pub(crate) struct ModRow {
    pub(crate) dat: String,
    pub(crate) enabled: bool,
    pub(crate) installed: bool,
    /// False for a flat (`extract_to`) catalog entry, e.g. HQ music: it has no
    /// `mods_order.txt` line to toggle or reorder, so the checkbox and \u{25b2}/\u{25bc}
    /// buttons don't apply - Download/Update/Delete still do.
    pub(crate) orderable: bool,
    entry: Option<CatalogEntry>,
    subtitle: String,
}

pub struct ModsPage {
    // `pub(crate)` rather than private + accessor methods: `pages::rpu::show` renders a
    // subset of these same rows (RPU's own optional extras and bundled companions) - see its
    // module doc comment - so it needs direct read/write access from another page module in
    // this crate, same as `app.rs` already has to `App`'s own fields.
    pub(crate) rows: Vec<ModRow>,
    initial: Vec<(String, bool)>,
    pending_updates: HashMap<String, String>,
    busy: HashSet<String>,
    checked_for_updates: bool,
}

impl ModsPage {
    pub fn new(
        paths: &SharedPaths,
        mod_catalog: &[CatalogEntry],
        mod_info: &HashMap<String, String>,
        campaign_id: &str,
    ) -> Self {
        let mut page = ModsPage {
            rows: Vec::new(),
            initial: Vec::new(),
            pending_updates: HashMap::new(),
            busy: HashSet::new(),
            checked_for_updates: false,
        };
        page.rebuild(paths, mod_catalog, mod_info, campaign_id);
        page
    }

    /// `campaign_id` hides the catalog's "not installed yet, download it" suggestions for any
    /// campaign a given entry's own `campaigns` list (see `schemas/catalog.toml`) doesn't name -
    /// most entries are CE-only, since that file's scope is "regular mods fallout2-ce's own
    /// README lists" and most aren't guaranteed to apply to a total-conversion campaign. A few
    /// (Party Orders, `FO2Tweaks`) are explicitly called out there as working on Et Tu too, so
    /// they opt into "ettu" as well. Anything already installed still shows regardless of
    /// campaign - this only hides unsolicited download offers, never an existing row.
    pub fn rebuild(
        &mut self,
        paths: &SharedPaths,
        mod_catalog: &[CatalogEntry],
        mod_info: &HashMap<String, String>,
        campaign_id: &str,
    ) {
        self.rows.clear();
        let mut seen = HashSet::new();

        let order_path = paths.ci_path("mods/mods_order.txt", None);
        if let Ok(bytes) = std::fs::read(&order_path) {
            for line in decode_latin1(&bytes).lines() {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let enabled = !t.contains(';') && !t.contains('#');
                let name: String = t.chars().filter(|&c| c != ';' && c != '#').collect::<String>().trim().to_string();
                let lower = name.to_lowercase();
                if name.is_empty() || seen.contains(&lower) {
                    continue;
                }
                if paths.mod_installed(&name) {
                    let entry = find_catalog_entry(mod_catalog, &name);
                    let subtitle = entry
                        .as_ref()
                        .map_or_else(|| mod_info.get(&lower).cloned().unwrap_or_default(), |e| e.description.clone());
                    self.rows.push(ModRow { dat: name, enabled, installed: true, orderable: true, entry, subtitle });
                    seen.insert(lower);
                }
            }
        }

        let mods_dir = paths.ci_path("mods", None);
        if mods_dir.is_dir()
            && let Ok(entries) = std::fs::read_dir(&mods_dir)
        {
            let mut extra: Vec<_> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().map(|e| e.to_string_lossy().to_lowercase()) == Some("dat".to_string()))
                .collect();
            extra.sort();
            for p in extra {
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                let lower = name.to_lowercase();
                if seen.contains(&lower) || lower == "f2_res.dat" {
                    continue;
                }
                self.rows.push(ModRow {
                    dat: name,
                    enabled: false,
                    installed: true,
                    orderable: true,
                    entry: None,
                    subtitle: String::new(),
                });
                seen.insert(lower);
            }
        }

        for entry in mod_catalog {
            if !entry.offered_for(campaign_id) {
                continue;
            }
            let installed = entry.is_installed(paths);
            // A `mods/`-backed entry that's installed is already in `self.rows` from the
            // `mods_order.txt` scan above - only a flat (`extract_to`) entry needs adding
            // here even when installed, since it has no `mods_order.txt` line of its own.
            if installed && entry.extract_to.is_none() {
                continue;
            }
            self.rows.push(ModRow {
                dat: entry.dat[0].clone(),
                enabled: false,
                installed,
                orderable: entry.extract_to.is_none(),
                subtitle: entry.description.clone(),
                entry: Some(entry.clone()),
            });
        }

        self.initial = self.serialize();
    }

    /// Only `mods_order.txt`-backed rows - a flat (`extract_to`) entry has no line there to
    /// serialize, and must never gain one (see `ModRow::orderable`).
    fn serialize(&self) -> Vec<(String, bool)> {
        self.rows.iter().filter(|r| r.installed && r.orderable).map(|r| (r.dat.clone(), r.enabled)).collect()
    }

    pub fn dirty_count(&self) -> usize {
        usize::from(self.serialize() != self.initial)
    }

    pub fn save(&mut self, paths: &SharedPaths) -> Result<(), String> {
        if self.dirty_count() == 0 {
            return Ok(());
        }
        let path = paths.ci_path("mods/mods_order.txt", None);
        if path.is_file() {
            let stamp = crate::gui::store::timestamp_now();
            let dest = paths.backup_dir().join(stamp).join("mods").join("mods_order.txt");
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::copy(&path, &dest).map_err(|e| e.to_string())?;
        }
        let lines: Vec<String> = self
            .serialize()
            .into_iter()
            .map(|(name, enabled)| if enabled { name } else { format!(";{name}") })
            .collect();
        std::fs::write(&path, encode_latin1(&format!("{}\n", lines.join("\n")))).map_err(|e| e.to_string())?;
        self.initial = self.serialize();
        Ok(())
    }
}

fn find_catalog_entry(mod_catalog: &[CatalogEntry], filename: &str) -> Option<CatalogEntry> {
    mod_catalog.iter().find(|e| e.dat.iter().any(|d| d.eq_ignore_ascii_case(filename))).cloned()
}

fn decode_latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fn encode_latin1(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u8).collect()
}

/// Rows RPU owns (its core, extras and bundled companions): they're managed on the
/// Restoration Project page, never here (`GLOSSARY.md`).
fn rpu_owned(app: &App) -> HashSet<String> {
    if app.campaign.id == "ce" { crate::backend::rpu_install::owned_file_names(&app.paths) } else { HashSet::new() }
}

/// Whether row `i` can be reordered on this page.
fn reorderable(app: &App, owned: &HashSet<String>, i: usize) -> bool {
    app.mods.rows.get(i).is_some_and(|r| r.installed && r.orderable && !owned.contains(&r.dat.to_lowercase()))
}

/// The nearest reorderable row before (`direction` < 0) or after row `i`.
fn neighbor(app: &App, owned: &HashSet<String>, i: usize, direction: i32) -> Option<usize> {
    if direction < 0 {
        (0..i).rev().find(|&j| reorderable(app, owned, j))
    } else {
        (i + 1..app.mods.rows.len()).find(|&j| reorderable(app, owned, j))
    }
}

pub fn refresh(app: &mut App, window: &AppWindow) {
    if !app.mods.checked_for_updates {
        app.mods.checked_for_updates = true;
        spawn_update_checks(app);
    }
    let owned = rpu_owned(app);
    let mut installed = Vec::new();
    let mut available = Vec::new();
    let mut number = 0;
    for (i, row) in app.mods.rows.iter().enumerate() {
        if owned.contains(&row.dat.to_lowercase()) {
            continue;
        }
        let in_order = row.installed && row.orderable;
        if in_order {
            number += 1;
        }
        let busy = app.mods.busy.contains(&row.dat.to_lowercase());
        let stage = row.entry.as_ref().and_then(|e| app.job_stages.get(&e.id)).cloned();
        let item = ModItem {
            row: i32::try_from(i).unwrap_or(-1),
            number: if in_order { number } else { 0 },
            name: row.entry.as_ref().map_or_else(|| row.dat.clone(), |e| e.name.clone()).into(),
            subtitle: row.subtitle.clone().into(),
            enabled: row.enabled || !row.orderable,
            orderable: row.orderable,
            can_up: in_order && neighbor(app, &owned, i, -1).is_some(),
            can_down: in_order && neighbor(app, &owned, i, 1).is_some(),
            busy,
            stage: stage.unwrap_or_else(|| "Working\u{2026}".to_string()).into(),
            update: row
                .entry
                .as_ref()
                .filter(|_| row.installed)
                .and_then(|e| app.mods.pending_updates.get(&e.id))
                .cloned()
                .unwrap_or_default()
                .into(),
            has_source: row.entry.is_some(),
        };
        if row.installed { installed.push(item) } else { available.push(item) }
    }
    sync(&app.models.mods_installed, installed);
    sync(&app.models.mods_available, available);
    let hint = if app.mod_catalog.iter().any(|e| e.offered_for(app.campaign.id)) {
        "No mods installed yet. Download one below, or put .dat files in the mods folder."
    } else {
        "No mods installed for this campaign yet. Put .dat files in the mods folder to add them."
    };
    window.global::<ModsApi>().set_empty_hint(hint.into());
}

pub fn wire(app: &Rc<RefCell<App>>, window: &AppWindow) {
    let api = window.global::<ModsApi>();
    let a = app.clone();
    api.on_toggle(move |row, on| {
        with_app(&a, move |app| {
            if let Some(r) = usize::try_from(row).ok().and_then(|i| app.mods.rows.get_mut(i)) {
                r.enabled = on;
            }
        });
    });
    let a = app.clone();
    api.on_move(move |row, direction| {
        with_app(&a, move |app| {
            let Ok(i) = usize::try_from(row) else { return };
            let owned = rpu_owned(app);
            if let Some(j) = neighbor(app, &owned, i, direction) {
                app.mods.rows.swap(i, j);
            }
        });
    });
    let a = app.clone();
    api.on_download(move |row| {
        with_app(&a, move |app| {
            if let Some(entry) = row_at(app, row).and_then(|r| r.entry) {
                start_download(app, &entry);
            }
        });
    });
    let a = app.clone();
    api.on_delete(move |row| {
        with_app(&a, move |app| {
            if let Some(r) = row_at(app, row) {
                app.confirm_delete_mod(r);
            }
        });
    });
    let a = app.clone();
    api.on_source(move |row| {
        with_app(&a, move |app| {
            if let Some(entry) = row_at(app, row).and_then(|r| r.entry) {
                open(&entry.homepage);
            }
        });
    });
    let a = app.clone();
    api.on_open_folder(move || with_app(&a, |app| open_path(&app.paths.ci_path("mods", None))));
}

fn row_at(app: &App, row: i32) -> Option<ModRow> {
    usize::try_from(row).ok().and_then(|i| app.mods.rows.get(i)).cloned()
}

/// Ask each installed mod's GitHub releases whether a newer version is out, in the background.
fn spawn_update_checks(app: &mut App) {
    let campaign = *app.campaign;
    for entry in app.mod_catalog.iter().filter(|e| e.is_installed(&app.paths) && e.github.is_some()) {
        let entry = entry.clone();
        let id = entry.id.clone();
        app.jobs.spawn(id.clone(), move |_report| {
            let paths = crate::gui::jobs::fresh_paths(campaign);
            JobOutcome::ModUpdateCheck(id, check_for_update(&paths, &entry))
        });
    }
}

fn start_download(app: &mut App, entry: &CatalogEntry) {
    app.mods.busy.insert(entry.dat[0].to_lowercase());
    app.job_stages.insert(entry.id.clone(), "Downloading\u{2026}".to_string());
    let campaign = *app.campaign;
    let entry_for_job = entry.clone();
    app.jobs.spawn(entry.id.clone(), move |report| {
        let paths = crate::gui::jobs::fresh_paths(campaign);
        let result = install_catalog_entry(&paths, &entry_for_job, report);
        JobOutcome::ModInstall(entry_for_job.id.clone(), result)
    });
}

pub(crate) fn on_update_check_done(app: &mut App, entry_id: String, version: Option<String>) {
    if let Some(v) = version {
        app.mods.pending_updates.insert(entry_id, v);
    }
}

pub(crate) fn on_install_done(app: &mut App, entry_id: &str, result: Result<(), String>) {
    if let Some(entry) = app.mod_catalog.iter().find(|e| e.id == entry_id) {
        app.mods.busy.remove(&entry.dat[0].to_lowercase());
    }
    app.job_stages.remove(entry_id);
    match result {
        Ok(()) => {
            app.mods.pending_updates.remove(entry_id);
            app.needs_reload = true;
        }
        Err(e) => app.show_error("Download failed", &crate::gui::errors::friendly(&e)),
    }
}

impl App {
    fn confirm_delete_mod(&mut self, row: ModRow) {
        let extract_to = row.entry.as_ref().and_then(|e| e.extract_to.clone());
        let title = row.entry.as_ref().map_or_else(|| row.dat.clone(), |e| e.name.clone());
        let message = if let Some(dir) = &extract_to {
            // A flat entry's `dat` can be dozens of filenames (HQ music's 31 tracks), too
            // many to list, so name the entry and its folder instead.
            format!("{title} will be removed from {dir}/. Files it replaced are restored if a backup of them was kept.")
        } else {
            let extra: Vec<String> = row.entry.as_ref().and_then(|e| e.ini.clone()).into_iter().collect();
            let listed = std::iter::once(row.dat.clone()).chain(extra.iter().cloned()).collect::<Vec<_>>().join(", ");
            format!("{listed} will be removed from mods/. This can't be undone.")
        };
        let extra: Vec<String> = match (&extract_to, &row.entry) {
            (Some(_), Some(entry)) => entry.dat.iter().skip(1).cloned().collect(),
            (None, Some(entry)) => entry.ini.clone().into_iter().collect(),
            _ => Vec::new(),
        };
        self.confirm(
            &format!("Delete {title}?"),
            &message,
            "Delete mod",
            true,
            ConfirmAction::DeleteMod { dat: row.dat, extra, catalog_id: row.entry.map(|e| e.id), extract_to },
        );
    }
}

/// Carries out a mod deletion the player already confirmed via the `ConfirmAction::DeleteMod`
/// dialog.
pub(crate) fn delete_mod_now(
    app: &mut App,
    dat: &str,
    extra: &[String],
    catalog_id: Option<String>,
    extract_to: Option<String>,
) {
    match extract_to {
        Some(target) => {
            let entry_id = catalog_id.clone().unwrap_or_default();
            let mut names = vec![dat.to_string()];
            names.extend(extra.iter().cloned());
            delete_flat_entry_files(&app.paths, &entry_id, &target, &names);
        }
        None => {
            delete_mod_files(&app.paths, dat, extra);
        }
    }
    if let Some(id) = catalog_id {
        let mut state = load_catalog_state(&app.paths);
        if state.remove(&id).is_some() {
            let _ = save_catalog_state(&app.paths, &state);
        }
        app.mods.pending_updates.remove(&id);
    }
    app.needs_reload = true;
}
