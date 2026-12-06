//! The Play page: continue/menu choice and the save-game picker with thumbnails. Ported
//! from the Python `gui/play_page.py`; the manual grid-column math it needed for Qt's
//! retained layout is gone - `egui::Ui::horizontal_wrapped` reflows on its own every frame.
//! The selected save also gets Back up / Export / Delete buttons; the page only reports which
//! one was pressed (`PlayAction`) and `App` does the work through `backend::save_files`.

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui;

use crate::backend::dat::DatCache;
use crate::backend::log;
use crate::backend::paths::{PREVIEW_H, PREVIEW_PIXELS, PREVIEW_W, SharedPaths};
use crate::backend::save_files::{backup_save, delete_save, export_save, suggested_export_name};
use crate::backend::saves::{SaveGame, load_palette, read_saves};
use crate::gui::app::{App, ConfirmAction, PendingConfirm};
use crate::gui::errors::friendly;
use crate::gui::store::timestamp_now;
use crate::gui::theme;
use crate::gui::widgets::card;

/// A save thumbnail's size in points, at 1:1.
const PREVIEW_SIZE: egui::Vec2 = egui::vec2(PREVIEW_W as f32, PREVIEW_H as f32);

/// What the player asked for on the Play page this frame, handed back to `App`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayAction {
    None,
    /// A save was double-clicked: same as pressing Play.
    PlayNow,
    BackUp(u32),
    Export(u32),
    Delete(u32),
}

pub struct PlayPage {
    pub saves: Vec<SaveGame>,
    pub mode: String,
    pub slot: Option<u32>,
    palette: Option<Vec<(u8, u8, u8)>>,
    textures: HashMap<PathBuf, egui::TextureHandle>,
}

impl PlayPage {
    pub fn new(paths: &SharedPaths) -> Self {
        let saves = read_saves(paths);
        let dat_cache = DatCache::new();
        let palette = load_palette(paths, &dat_cache);
        let (mode, slot) = match saves.first() {
            Some(s) => ("continue".to_string(), Some(s.slot)),
            None => ("menu".to_string(), None),
        };
        PlayPage { saves, mode, slot, palette, textures: HashMap::new() }
    }

    pub fn play_label(&self) -> String {
        match self.mode.as_str() {
            "menu" => "PLAY  \u{25b6}".to_string(),
            "continue" => "CONTINUE  \u{25b6}".to_string(),
            _ => format!("LOAD SLOT {}  \u{25b6}", self.slot.unwrap_or(0)),
        }
    }

    /// The save in `slot`, if there is one.
    pub fn save_in_slot(&self, slot: u32) -> Option<&SaveGame> {
        self.saves.iter().find(|s| s.slot == slot)
    }

    fn selected(&self) -> Option<&SaveGame> {
        self.slot.and_then(|slot| self.saves.iter().find(|s| s.slot == slot))
    }

    fn choose(&mut self, mode: &str, slot: Option<u32>) {
        self.mode = mode.to_string();
        self.slot = if mode == "continue" { self.saves.first().map(|s| s.slot) } else { slot };
    }

    fn texture_for(&mut self, ctx: &egui::Context, save: &SaveGame) -> Option<egui::TextureHandle> {
        if let Some(t) = self.textures.get(&save.path) {
            return Some(t.clone());
        }
        let thumb = save.thumbnail.as_ref()?;
        let palette = self.palette.as_ref()?;
        let pixels: Vec<egui::Color32> = thumb
            .get(..PREVIEW_PIXELS)?
            .iter()
            .map(|&index| {
                let (red, green, blue) = palette.get(usize::from(index)).copied().unwrap_or((0, 0, 0));
                egui::Color32::from_rgb(red, green, blue)
            })
            .collect();
        let image = egui::ColorImage::new([usize::from(PREVIEW_W), usize::from(PREVIEW_H)], pixels);
        let handle = ctx.load_texture(format!("save-{}", save.slot), image, egui::TextureOptions::NEAREST);
        self.textures.insert(save.path.clone(), handle.clone());
        Some(handle)
    }

    /// Draws the page and returns what the player asked for. The caller (the bottom bar's
    /// Play button lives in `App`, not here) treats `PlayNow` the same as pressing Play.
    pub fn show(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> PlayAction {
        let mut action = PlayAction::None;

        card(ui, "Continue", |ui| {
            ui.horizontal(|ui| {
                let selected = self.selected().cloned();
                if let Some(save) = &selected
                    && let Some(tex) = self.texture_for(ctx, save)
                {
                    let size = egui::vec2(PREVIEW_SIZE.x * 1.4, PREVIEW_SIZE.y * 1.4);
                    ui.add(egui::Image::new(&tex).fit_to_exact_size(size));
                }
                ui.vertical(|ui| {
                    if let Some(save) = &selected {
                        ui.label(theme::bold(&save.name).size(16.0).color(theme::STRONG_TEXT));
                        ui.label(egui::RichText::new(&save.location).color(theme::accent(ui)));
                        if !save.description.is_empty() {
                            ui.label(
                                egui::RichText::new(format!("\u{201c}{}\u{201d}", save.description))
                                    .color(theme::MUTED),
                            );
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "{} \u{b7} Slot {} \u{b7} saved {}",
                                save.game_date,
                                save.slot,
                                time_ago(save.mtime)
                            ))
                            .color(theme::MUTED),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button("Back up").on_hover_text("Copy this slot to backup/launcher/saves/").clicked()
                            {
                                action = PlayAction::BackUp(save.slot);
                            }
                            if ui.button("Export\u{2026}").on_hover_text("Save this slot as a .zip file").clicked() {
                                action = PlayAction::Export(save.slot);
                            }
                            if ui.button(egui::RichText::new("Delete").color(theme::DANGER)).clicked() {
                                action = PlayAction::Delete(save.slot);
                            }
                        });
                    } else {
                        ui.label(theme::bold("Main menu").size(16.0).color(theme::STRONG_TEXT));
                        ui.label(
                            egui::RichText::new("Start a new game, load a save, or change options in-game.")
                                .color(theme::MUTED),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let can_continue = !self.saves.is_empty();
                        ui.add_enabled_ui(can_continue, |ui| {
                            if ui.selectable_label(self.mode == "continue", "Continue latest save").clicked() {
                                self.choose("continue", None);
                            }
                        });
                        if ui.selectable_label(self.mode == "menu", "Start at main menu").clicked() {
                            self.choose("menu", None);
                        }
                    });
                });
            });
        });

        ui.add_space(12.0);
        card(ui, &format!("Saved games ({})", self.saves.len()), |ui| {
            if self.saves.is_empty() {
                ui.label(
                    egui::RichText::new("No saves yet. Start at the main menu and create a new character.")
                        .color(theme::MUTED),
                );
                return;
            }
            ui.label(
                egui::RichText::new("Click a save to pick it (then back it up, export or delete it above), or double-click to start right away.")
                    .color(theme::MUTED),
            );
            ui.add_space(6.0);
            let slots: Vec<u32> = self.saves.iter().map(|s| s.slot).collect();
            ui.horizontal_wrapped(|ui| {
                for slot in slots {
                    let save = self.saves.iter().find(|s| s.slot == slot).unwrap().clone();
                    let selected = self.slot == Some(save.slot);
                    let tex = self.texture_for(ctx, &save);
                    let response = save_card(ui, &save, tex.as_ref(), selected);
                    if response.clicked() {
                        self.choose("slot", Some(save.slot));
                    }
                    if response.double_clicked() {
                        self.choose("slot", Some(save.slot));
                        action = PlayAction::PlayNow;
                    }
                }
            });
        });

        action
    }
}

/// Carries out a Back up / Export / Delete press from the Play page. Delete only asks first;
/// `delete_save_now` runs once the player confirms.
pub(crate) fn handle_save_action(app: &mut App, action: PlayAction) {
    let slot = match action {
        PlayAction::BackUp(slot) | PlayAction::Export(slot) | PlayAction::Delete(slot) => slot,
        PlayAction::None | PlayAction::PlayNow => return,
    };
    let Some(save) = app.play.save_in_slot(slot).cloned() else { return };
    match action {
        PlayAction::BackUp(_) => match backup_save(&app.paths, &save, &timestamp_now()) {
            Ok(dest) => {
                log::info(format_args!("save slot {slot} backed up to {}", dest.display()));
                app.info_dialog = Some(("Save backed up".to_string(), format!("Copied to {}", dest.display())));
            }
            Err(e) => app.error_dialog = Some(("Couldn't back up the save".to_string(), friendly(&e))),
        },
        PlayAction::Export(_) => export_with_dialog(app, &save),
        PlayAction::Delete(_) => {
            app.pending_confirm = Some(PendingConfirm {
                title: "Delete save".to_string(),
                message: format!(
                    "Delete \u{201c}{}\u{201d} in slot {slot}? A copy is kept in backup/launcher/saves/ \
                     in case you change your mind.",
                    save.name
                ),
                action: ConfirmAction::DeleteSave(slot),
            });
        }
        PlayAction::None | PlayAction::PlayNow => {}
    }
}

fn export_with_dialog(app: &mut App, save: &SaveGame) {
    let Some(dest) = rfd::FileDialog::new()
        .set_title("Export save")
        .set_file_name(suggested_export_name(save))
        .add_filter("Zip archive", &["zip"])
        .save_file()
    else {
        return;
    };
    match export_save(&app.paths, save, &dest) {
        Ok(()) => {
            log::info(format_args!("save slot {} exported to {}", save.slot, dest.display()));
            app.info_dialog = Some(("Save exported".to_string(), format!("Saved to {}", dest.display())));
        }
        Err(e) => app.error_dialog = Some(("Couldn't export the save".to_string(), friendly(&e))),
    }
}

/// Deletes a save the player already confirmed via `ConfirmAction::DeleteSave`, then reloads
/// the save list.
pub(crate) fn delete_save_now(app: &mut App, slot: u32) {
    let Some(save) = app.play.save_in_slot(slot).cloned() else { return };
    match delete_save(&app.paths, &save, &timestamp_now()) {
        Ok(backup) => {
            log::info(format_args!("save slot {slot} deleted, copy kept at {}", backup.display()));
            app.play = PlayPage::new(&app.paths);
        }
        Err(e) => app.error_dialog = Some(("Couldn't delete the save".to_string(), friendly(&e))),
    }
}

fn save_card(
    ui: &mut egui::Ui,
    save: &SaveGame,
    texture: Option<&egui::TextureHandle>,
    selected: bool,
) -> egui::Response {
    let width = PREVIEW_SIZE.x + 24.0;
    let fill =
        if selected { egui::Color32::from_rgb(0x17, 0x26, 0x1a) } else { egui::Color32::from_rgb(0x0f, 0x17, 0x11) };
    let stroke_color = if selected { theme::accent(ui) } else { egui::Color32::from_rgb(0x1f, 0x33, 0x24) };

    let frame = egui::Frame::default()
        .fill(fill)
        .stroke(egui::Stroke::new(if selected { 2.0 } else { 1.0 }, stroke_color))
        .corner_radius(14.0)
        .inner_margin(egui::Margin::same(12));

    let response = frame
        .show(ui, |ui| {
            ui.set_width(width - 24.0);
            if let Some(tex) = texture {
                ui.add(egui::Image::new(tex).fit_to_exact_size(PREVIEW_SIZE));
            } else {
                let (rect, _) = ui.allocate_exact_size(PREVIEW_SIZE, egui::Sense::hover());
                ui.painter().rect_filled(rect, 4.0, egui::Color32::from_rgb(0x0a, 0x0f, 0x0b));
            }
            ui.label(theme::bold(format!("{}  \u{b7} slot {}", save.name, save.slot)).color(theme::STRONG_TEXT));
            let loc = if save.description.is_empty() {
                save.location.clone()
            } else {
                format!("{} \u{2014} {}", save.location, save.description)
            };
            ui.label(egui::RichText::new(loc).color(theme::accent(ui)).small());
            ui.label(
                egui::RichText::new(format!("{} \u{b7} saved {}", save.game_date, time_ago(save.mtime)))
                    .color(theme::MUTED)
                    .small(),
            );
        })
        .response;

    response.interact(egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn time_ago(mtime: std::time::SystemTime) -> String {
    let elapsed = mtime.elapsed().unwrap_or_default();
    let mins = elapsed.as_secs() / 60;
    if mins < 1 {
        "just now".to_string()
    } else if mins < 60 {
        format!("{mins} min ago")
    } else if mins < 60 * 24 {
        format!("{} h ago", mins / 60)
    } else {
        format!("{} days ago", mins / (60 * 24))
    }
}
