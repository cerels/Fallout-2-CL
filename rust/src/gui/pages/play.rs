//! The Play page: how to start (latest save, main menu, or a picked save) and the save
//! picker with thumbnails. The selected save's Back up / Export / Delete actions run through
//! `backend::save_files`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Image};

use crate::backend::dat::DatCache;
use crate::backend::log;
use crate::backend::paths::SharedPaths;
use crate::backend::save_files::{backup_save, delete_save, export_save, suggested_export_name};
use crate::backend::saves::{SaveGame, load_palette, read_saves};
use crate::gui::app::{App, ConfirmAction, with_app};
use crate::gui::errors::friendly;
use crate::gui::images::from_thumbnail;
use crate::gui::models::sync;
use crate::gui::store::timestamp_now;
use crate::gui::{AppWindow, PlayApi, SaveCard};

pub struct PlayPage {
    pub saves: Vec<SaveGame>,
    /// "continue" (latest save), "menu" or "slot" (the picked `slot`).
    pub mode: String,
    pub slot: Option<u32>,
    palette: Option<Vec<(u8, u8, u8)>>,
    thumbnails: HashMap<PathBuf, Option<Image>>,
}

impl PlayPage {
    pub fn new(paths: &SharedPaths) -> Self {
        let saves = read_saves(paths);
        let palette = load_palette(paths, &DatCache::new());
        let (mode, slot) = match saves.first() {
            Some(s) => ("continue".to_string(), Some(s.slot)),
            None => ("menu".to_string(), None),
        };
        PlayPage { saves, mode, slot, palette, thumbnails: HashMap::new() }
    }

    pub fn save_in_slot(&self, slot: u32) -> Option<&SaveGame> {
        self.saves.iter().find(|s| s.slot == slot)
    }

    /// The save the launch button will load, if any.
    pub fn selected(&self) -> Option<&SaveGame> {
        if self.mode == "menu" {
            return None;
        }
        self.slot.and_then(|slot| self.save_in_slot(slot))
    }

    fn choose(&mut self, mode: &str, slot: Option<u32>) {
        self.mode = mode.to_string();
        self.slot = if mode == "continue" { self.saves.first().map(|s| s.slot) } else { slot };
    }

    /// A save's thumbnail, decoded on first use. `None` when the save has none or the game's
    /// palette couldn't be read.
    pub fn thumbnail(&mut self, save: &SaveGame) -> Option<Image> {
        if let Some(cached) = self.thumbnails.get(&save.path) {
            return cached.clone();
        }
        let image = match (&save.thumbnail, &self.palette) {
            (Some(pixels), Some(palette)) => from_thumbnail(pixels, palette),
            _ => None,
        };
        self.thumbnails.insert(save.path.clone(), image.clone());
        image
    }

    fn card(&mut self, save: &SaveGame, selected: bool) -> SaveCard {
        let thumb = self.thumbnail(save);
        SaveCard {
            slot: i32::try_from(save.slot).unwrap_or(0),
            name: save.name.clone().into(),
            location: save.location.clone().into(),
            description: save.description.clone().into(),
            date: save.game_date.clone().into(),
            ago: time_ago(save.mtime.elapsed().unwrap_or_default()).into(),
            has_thumb: thumb.is_some(),
            thumb: thumb.unwrap_or_default(),
            selected,
        }
    }
}

pub fn refresh(app: &mut App, window: &AppWindow) {
    let api = window.global::<PlayApi>();
    let play = &mut app.play;
    let selected_slot = play.selected().map(|s| s.slot);
    let saves = play.saves.clone();
    let cards: Vec<SaveCard> = saves.iter().map(|s| play.card(s, Some(s.slot) == selected_slot)).collect();
    sync(&app.models.saves, cards);
    match saves.iter().find(|s| Some(s.slot) == selected_slot) {
        Some(save) => {
            let card = play.card(save, true);
            api.set_selected(card);
            api.set_has_selected(true);
        }
        None => api.set_has_selected(false),
    }
    api.set_mode(play.mode.clone().into());
}

pub fn wire(app: &Rc<RefCell<App>>, window: &AppWindow) {
    let api = window.global::<PlayApi>();
    let a = app.clone();
    api.on_choose_mode(move |mode| with_app(&a, move |app| app.play.choose(&mode, None)));
    let a = app.clone();
    api.on_select(move |slot| {
        with_app(&a, move |app| app.play.choose("slot", u32::try_from(slot).ok()));
    });
    let a = app.clone();
    api.on_play_now(move |slot| {
        with_app(&a, move |app| {
            app.play.choose("slot", u32::try_from(slot).ok());
            app.on_play_or_install_clicked();
        });
    });
    let a = app.clone();
    api.on_back_up(move |slot| with_app(&a, move |app| back_up(app, slot)));
    let a = app.clone();
    api.on_export(move |slot| with_app(&a, move |app| export(app, slot)));
    let a = app.clone();
    api.on_delete(move |slot| with_app(&a, move |app| ask_delete(app, slot)));
}

fn save_for(app: &App, slot: i32) -> Option<SaveGame> {
    app.play.save_in_slot(u32::try_from(slot).ok()?).cloned()
}

fn back_up(app: &mut App, slot: i32) {
    let Some(save) = save_for(app, slot) else { return };
    match backup_save(&app.paths, &save, &timestamp_now()) {
        Ok(dest) => {
            log::info(format_args!("save slot {slot} backed up to {}", dest.display()));
            app.show_info("Save backed up", &format!("Copied to {}", dest.display()));
        }
        Err(e) => app.show_error("Couldn't back up the save", &friendly(&e)),
    }
}

fn export(app: &mut App, slot: i32) {
    let Some(save) = save_for(app, slot) else { return };
    let Some(dest) = rfd::FileDialog::new()
        .set_title("Export save")
        .set_file_name(suggested_export_name(&save))
        .add_filter("Zip archive", &["zip"])
        .save_file()
    else {
        return;
    };
    match export_save(&app.paths, &save, &dest) {
        Ok(()) => {
            log::info(format_args!("save slot {} exported to {}", save.slot, dest.display()));
            app.show_info("Save exported", &format!("Saved to {}", dest.display()));
        }
        Err(e) => app.show_error("Couldn't export the save", &friendly(&e)),
    }
}

fn ask_delete(app: &mut App, slot: i32) {
    let Some(save) = save_for(app, slot) else { return };
    app.confirm(
        "Delete this save?",
        &format!(
            "\u{201c}{}\u{201d} in slot {} will be deleted. A copy is kept in backup/launcher/saves/ in case \
             you change your mind.",
            save.name, save.slot
        ),
        "Delete save",
        true,
        ConfirmAction::DeleteSave(save.slot),
    );
}

/// Deletes a save the player already confirmed, then reloads the save list.
pub(crate) fn delete_save_now(app: &mut App, slot: u32) {
    let Some(save) = app.play.save_in_slot(slot).cloned() else { return };
    match delete_save(&app.paths, &save, &timestamp_now()) {
        Ok(backup) => {
            log::info(format_args!("save slot {slot} deleted, copy kept at {}", backup.display()));
            app.play = PlayPage::new(&app.paths);
        }
        Err(e) => app.show_error("Couldn't delete the save", &friendly(&e)),
    }
}

/// "just now", "5 min ago", "1 hour ago", "yesterday", "3 days ago".
pub fn time_ago(elapsed: Duration) -> String {
    let mins = elapsed.as_secs() / 60;
    let hours = mins / 60;
    let days = hours / 24;
    match (mins, hours, days) {
        (0, _, _) => "just now".to_string(),
        (m, 0, _) => format!("{m} min ago"),
        (_, 1, 0) => "1 hour ago".to_string(),
        (_, h, 0) => format!("{h} hours ago"),
        (_, _, 1) => "yesterday".to_string(),
        (_, _, d) => format!("{d} days ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_ago_reads_naturally() {
        let mins = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(time_ago(Duration::from_secs(20)), "just now");
        assert_eq!(time_ago(mins(5)), "5 min ago");
        assert_eq!(time_ago(mins(60)), "1 hour ago");
        assert_eq!(time_ago(mins(180)), "3 hours ago");
        assert_eq!(time_ago(mins(60 * 30)), "yesterday");
        assert_eq!(time_ago(mins(60 * 24 * 4)), "4 days ago");
    }
}
