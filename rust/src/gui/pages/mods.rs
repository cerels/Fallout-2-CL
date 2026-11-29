//! The Mods page: enable/disable/reorder installed mods, and download/update/delete catalog
//! mods, all in one list. See `backend::mod_catalog` for the install/update/delete logic;
//! this just drives it. Ported from `gui/mods_page.py`, minus drag-and-drop reordering -
//! "Move up"/"Move down" buttons do the same job without egui-specific drag plumbing.

use std::collections::{HashMap, HashSet};

use eframe::egui;

use crate::backend::mod_catalog::{
    check_for_update, delete_flat_entry_files, delete_mod_files, install_catalog_entry, load_catalog_state,
    save_catalog_state, CatalogEntry,
};
use crate::backend::paths::SharedPaths;
use crate::gui::app::{App, ConfirmAction, PendingConfirm};
use crate::gui::jobs::JobOutcome;
use crate::gui::open::open_path;
use crate::gui::theme;
use crate::gui::widgets::card;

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
    hide_missing: bool,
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
            // Off by default: with nothing installed yet, hiding the catalog too left the whole
            // page blank with no indication a "Show not installed" checkbox exists at all.
            hide_missing: false,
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
                        .as_ref().map_or_else(|| mod_info.get(&lower).cloned().unwrap_or_default(), |e| e.description.clone());
                    self.rows.push(ModRow { dat: name, enabled, installed: true, orderable: true, entry, subtitle });
                    seen.insert(lower);
                }
            }
        }

        let mods_dir = paths.ci_path("mods", None);
        if mods_dir.is_dir()
            && let Ok(entries) = std::fs::read_dir(&mods_dir) {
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
        let lines: Vec<String> =
            self.serialize().into_iter().map(|(name, enabled)| if enabled { name } else { format!(";{name}") }).collect();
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

/// Which way a reorder button moves a mod in the load order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Move {
    Up,
    Down,
}

impl Move {
    /// The index `index` swaps with in a list of `len` rows, if that's still inside the list.
    fn target(self, index: usize, len: usize) -> Option<usize> {
        match self {
            Move::Up => index.checked_sub(1),
            Move::Down => Some(index + 1).filter(|&j| j < len),
        }
    }
}

/// Draws the Mods page and handles its buttons. Takes the whole `App` (rather than just the
/// `ModsPage`) because downloading/deleting a mod spawns a background job and can trigger a
/// full page reload - both live on `App`.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    ui.label(theme::bold("Mods").size(17.0).color(theme::STRONG_TEXT));
    ui.label(
        egui::RichText::new(
            "Tick to enable, use Move up/down to reorder. Mods lower in the list override the ones \
             above. Mods fallout2-ce explicitly supports that you don't have yet are listed too, with \
             a Download button.",
        )
        .color(theme::MUTED),
    );
    ui.add_space(10.0);

    if !app.mods.checked_for_updates {
        app.mods.checked_for_updates = true;
        spawn_update_checks(app);
    }
    ui.horizontal(|ui| toolbar(app, ui));
    ui.add_space(8.0);
    card(ui, "Load order", |ui| load_order(app, ui));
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

fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    let can_move = app.mods.rows.iter().any(|r| r.installed && r.orderable);
    ui.add_enabled_ui(can_move, |ui| {
        if ui.button("Move up").clicked() {
            move_first_orderable_row(app, Move::Up);
        }
        if ui.button("Move down").clicked() {
            move_first_orderable_row(app, Move::Down);
        }
    });
    let mut show_missing = !app.mods.hide_missing;
    if ui.checkbox(&mut show_missing, "Show not installed").changed() {
        app.mods.hide_missing = !show_missing;
    }
    if ui.button("Open mods folder").clicked() {
        open_path(&app.paths.ci_path("mods", None));
    }
}

fn load_order(app: &mut App, ui: &mut egui::Ui) {
    // RPU's own core, optional extras and bundled companions never show here - they're
    // managed entirely from RPU's own page (see `GLOSSARY.md`'s RPU entry and
    // `pages::rpu::show`), even though their toggle state lives in these same `rows`.
    let rpu_owned = if app.campaign.id == "ce" {
        crate::backend::rpu_install::owned_file_names(&app.paths)
    } else {
        HashSet::new()
    };

    let rows = app.mods.rows.clone();
    let mut move_requested = None;
    let mut shown = 0usize;
    for (i, row) in rows.iter().enumerate() {
        if rpu_owned.contains(&row.dat.to_lowercase()) || (!row.installed && app.mods.hide_missing) {
            continue;
        }
        if shown > 0 {
            ui.separator();
        }
        shown += 1;
        if let Some(direction) = ui.horizontal(|ui| mod_row(app, ui, i, row, rows.len())).inner {
            move_requested = Some((i, direction));
        }
    }
    if let Some((i, direction)) = move_requested
        && let Some(j) = direction.target(i, app.mods.rows.len())
    {
        app.mods.rows.swap(i, j);
    }
    if shown == 0 {
        ui.label(egui::RichText::new(empty_list_hint(app)).color(theme::MUTED));
    }
}

/// One load-order row: its toggle, name, and action buttons. Returns a reorder request if one
/// of its arrow buttons was clicked (applied by the caller, after the loop over `rows`).
fn mod_row(app: &mut App, ui: &mut egui::Ui, i: usize, row: &ModRow, row_count: usize) -> Option<Move> {
    let orderable = row.installed && row.orderable;
    if orderable {
        let mut enabled = row.enabled;
        if ui.checkbox(&mut enabled, "").changed() {
            app.mods.rows[i].enabled = enabled;
        }
    } else {
        ui.add_space(22.0);
    }
    ui.vertical(|ui| {
        let title = row.entry.as_ref().map_or_else(|| row.dat.clone(), |e| e.name.clone());
        let name_label = ui.label(theme::bold(&title).color(theme::STRONG_TEXT));
        if !row.subtitle.is_empty() {
            name_label.on_hover_text(&row.subtitle);
            ui.label(egui::RichText::new(&row.subtitle).color(theme::MUTED).small());
        }
    });
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if app.mods.busy.contains(&row.dat.to_lowercase()) {
            let stage = row.entry.as_ref().and_then(|e| app.job_stages.get(&e.id)).map(String::as_str);
            crate::gui::widgets::busy_status(ui, stage);
            return None;
        }
        if row.installed && ui.button("Delete").clicked() {
            app.confirm_delete_mod(row.clone());
        }
        if let Some(entry) = &row.entry {
            if row.installed {
                if let Some(version) = app.mods.pending_updates.get(&entry.id).cloned()
                    && ui.button(format!("Update ({version})")).clicked()
                {
                    start_download(app, entry);
                }
            } else if ui.button("Download").clicked() {
                start_download(app, entry);
            }
            if ui.button("Open source").clicked() {
                crate::gui::open::open(&entry.homepage);
            }
        }
        let mut requested = None;
        if orderable && i > 0 && ui.small_button("\u{25b2}").clicked() {
            requested = Some(Move::Up);
        }
        if orderable && i + 1 < row_count && ui.small_button("\u{25bc}").clicked() {
            requested = Some(Move::Down);
        }
        requested
    })
    .inner
}

fn empty_list_hint(app: &App) -> &'static str {
    if app.mods.hide_missing {
        "Nothing installed, and \u{201c}Show not installed\u{201d} is off above - turn it on to browse what's available."
    } else if app.mod_catalog.iter().any(|e| e.offered_for(app.campaign.id)) {
        "No mods installed or available to download yet."
    } else {
        "No mods installed for this campaign yet. Drop files in mods/ or use \u{201c}Open mods folder\u{201d} above."
    }
}

/// The "Move up/down" toolbar buttons act on the first installed row for simplicity; the
/// per-row arrow buttons (drawn in `mod_row`) are the precise way to reorder a specific mod.
fn move_first_orderable_row(app: &mut App, direction: Move) {
    if let Some(i) = app.mods.rows.iter().position(|r| r.installed && r.orderable)
        && let Some(j) = direction.target(i, app.mods.rows.len())
    {
        app.mods.rows.swap(i, j);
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

impl App {
    pub(crate) fn handle_mod_update_check(&mut self, entry_id: String, version: Option<String>) {
        if let Some(v) = version {
            self.mods.pending_updates.insert(entry_id, v);
        }
    }

    pub(crate) fn handle_mod_install(&mut self, entry_id: &str, result: Result<(), String>) {
        if let Some(entry) = self.mod_catalog.iter().find(|e| e.id == entry_id) {
            self.mods.busy.remove(&entry.dat[0].to_lowercase());
        }
        self.job_stages.remove(entry_id);
        match result {
            Ok(()) => {
                self.mods.pending_updates.remove(entry_id);
                self.needs_reload = true;
            }
            Err(e) => self.error_dialog = Some(("Download failed".to_string(), crate::gui::errors::friendly(&e))),
        }
    }

    fn confirm_delete_mod(&mut self, row: ModRow) {
        let extract_to = row.entry.as_ref().and_then(|e| e.extract_to.clone());
        let message = if let Some(dir) = &extract_to {
            // A flat entry's `dat` can be dozens of filenames (HQ music's 31 tracks) - too
            // many to list - so name the entry and target folder instead of every file.
            let title = row.entry.as_ref().map_or_else(|| row.dat.clone(), |e| e.name.clone());
            format!(
                "Remove {title} from {dir}/? Files it replaced will be restored if a backup of them was kept."
            )
        } else {
            let extra: Vec<String> = row.entry.as_ref().and_then(|e| e.ini.clone()).into_iter().collect();
            let listed = std::iter::once(row.dat.clone()).chain(extra.iter().cloned()).collect::<Vec<_>>().join(", ");
            format!("Remove {listed} from mods/? This can't be undone.")
        };
        let extra: Vec<String> = match (&extract_to, &row.entry) {
            (Some(_), Some(entry)) => entry.dat.iter().skip(1).cloned().collect(),
            (None, Some(entry)) => entry.ini.clone().into_iter().collect(),
            _ => Vec::new(),
        };
        self.pending_confirm = Some(PendingConfirm {
            title: "Delete mod".to_string(),
            message,
            action: ConfirmAction::DeleteMod { dat: row.dat, extra, catalog_id: row.entry.map(|e| e.id), extract_to },
        });
    }
}

/// Carries out a mod deletion the player already confirmed via the `ConfirmAction::DeleteMod`
/// modal (see `app.rs`'s confirm-dialog handling).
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
