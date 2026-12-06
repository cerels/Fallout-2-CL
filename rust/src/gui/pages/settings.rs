//! Schema-driven settings: turns a page's groups into the flat row list `ui/settings.slint`
//! draws, and applies what the player does to a row back to the `Store`. This is the
//! dynamic form ADR 0004 worried about: it's one loop over the schema here and one `for`
//! in the `.slint` file, with no per-setting code anywhere (ADR 0017).

use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::backend::keys::dik_label;
use crate::backend::schema::Setting;
use crate::gui::app::{App, with_app};
use crate::gui::keys::{is_delete, modifier_dik, to_dik};
use crate::gui::{AppWindow, SettingItem, SettingsApi};

const RESOLUTION_PRESETS: &[&str] =
    &["1280x720", "1366x768", "1600x900", "1920x1080", "1920x1200", "2560x1080", "2560x1440", "3440x1440", "3840x2160"];

/// The engine stores volumes as 0..=32767; the slider shows them as a percentage.
const VOLUME_MAX: i64 = 32767;

/// Whether a setting matches a lowercased search, against its label, help, note, key and
/// option labels (so "fullscreen" finds the display mode setting).
pub fn setting_matches(s: &Setting, search: &str) -> bool {
    if search.is_empty() {
        return true;
    }
    let options: Vec<&str> = s.options.iter().map(|(_, label)| label.as_str()).collect();
    format!("{} {} {} {} {}", s.label, s.help, s.note, s.key, options.join(" ")).to_lowercase().contains(search)
}

/// How many of `groups`' settings match `search` - the sidebar's hit count.
pub fn count_matches(groups: &[(String, Vec<Setting>)], search: &str) -> usize {
    groups.iter().flat_map(|(_, settings)| settings.iter()).filter(|s| setting_matches(s, search)).count()
}

/// The rows for the schema pages called `page_names`, filtered by `search` (lowercased).
pub fn items(app: &mut App, page_names: &[&str], search: &str) -> Vec<SettingItem> {
    let mut rows = Vec::new();
    for page in app.schema_pages(page_names) {
        if search.is_empty() && !page.intro.is_empty() {
            rows.push(SettingItem { kind: "intro".into(), help: page.intro.clone().into(), ..Default::default() });
        }
        for (group, settings) in &page.groups {
            let matched: Vec<&Setting> = settings.iter().filter(|s| setting_matches(s, search)).collect();
            if matched.is_empty() {
                continue;
            }
            rows.push(SettingItem { kind: "group".into(), label: group.to_uppercase().into(), ..Default::default() });
            for (i, s) in matched.into_iter().enumerate() {
                rows.push(row(app, s, i == 0));
            }
            rows.push(SettingItem { kind: "end".into(), ..Default::default() });
        }
    }
    rows
}

fn row(app: &mut App, s: &Setting, first: bool) -> SettingItem {
    let id = s.id();
    let value = app.store.value(&id).to_string();
    let file_ok = app.store.file_ok(s);
    let enabled_by_dep = match &s.enabled_if {
        Some(cond) => {
            let dep_value = cond.setting.as_deref().map_or_default(|dep| app.store.value(dep).to_string());
            s.enabled_by(&dep_value)
        }
        None => true,
    };
    let default = app.store.default_of(s);
    let mut item = SettingItem {
        kind: known_kind(&s.kind).into(),
        id: id.clone().into(),
        label: s.label.clone().into(),
        help: s.help.clone().into(),
        note: s.note.clone().into(),
        shared: s.shared,
        enabled: file_ok && enabled_by_dep,
        can_reset: file_ok && default.as_deref().is_some_and(|d| d != value),
        first,
        value: value.clone().into(),
        error: app.setting_errors.get(&id).cloned().unwrap_or_default().into(),
        ..Default::default()
    };

    match s.kind.as_str() {
        "choice" => {
            item.options = options_model(app, &id, || s.options.iter().map(|(_, label)| label.clone()).collect());
            item.option_index = index_of(s.options.iter().map(|(v, _)| v.as_str()), &value);
        }
        "resolution" => {
            item.options = options_model(app, "resolution-presets", || {
                RESOLUTION_PRESETS.iter().map(|p| p.replace('x', " \u{d7} ")).collect()
            });
            item.option_index = index_of(RESOLUTION_PRESETS.iter().copied(), &value.to_lowercase());
            let lower = value.to_lowercase();
            let (w, h) = lower.split_once('x').unwrap_or(("640", "480"));
            item.res_w = w.trim().into();
            item.res_h = h.trim().into();
        }
        "key" => {
            item.display = dik_label(&value).into();
            item.capturing = app.capturing_key.as_deref() == Some(id.as_str());
        }
        "volume" => {
            let pct = volume_percent(&value);
            item.number = f32::from(u8::try_from(pct).unwrap_or(0));
            item.minimum = 0.0;
            item.maximum = 100.0;
            item.step = 1.0;
            item.display = format!("{pct}%").into();
        }
        "int" | "float" => number_fields(&mut item, s, &value),
        _ => {}
    }
    item
}

/// The kinds `ui/settings.slint` draws; anything else (a typo or a future kind in a mod's
/// schema) falls back to a plain text box.
fn known_kind(kind: &str) -> &str {
    match kind {
        "bool" | "choice" | "resolution" | "key" | "volume" | "int" | "float" => kind,
        _ => "text",
    }
}

#[expect(clippy::cast_possible_truncation, reason = "settings values are small; f32 is what Slint takes")]
fn number_fields(item: &mut SettingItem, s: &Setting, value: &str) {
    let number: f64 = value.trim().parse().unwrap_or(s.minimum);
    item.number = number as f32;
    item.minimum = s.minimum as f32;
    item.maximum = s.maximum as f32;
    item.slider = s.slider;
    item.suffix = s.suffix.clone().into();
    if s.kind == "int" {
        item.step = s.step.max(1.0) as f32;
        item.display = format!("{}{}", number.round(), s.suffix).into();
    } else {
        item.step = s.step as f32;
        item.display = format!("{number:.prec$}{}", s.suffix, prec = s.decimals).into();
    }
}

fn index_of<'a>(mut values: impl Iterator<Item = &'a str>, value: &str) -> i32 {
    values.position(|v| v == value).and_then(|i| i32::try_from(i).ok()).unwrap_or(-1)
}

/// The option labels for a setting, built once per id so every refresh hands Slint the same
/// model (an unchanged row then isn't redrawn).
fn options_model(app: &mut App, key: &str, labels: impl FnOnce() -> Vec<String>) -> ModelRc<SharedString> {
    app.option_cache
        .entry(key.to_string())
        .or_insert_with(|| {
            let labels: Vec<SharedString> = labels().into_iter().map(SharedString::from).collect();
            ModelRc::new(VecModel::from(labels))
        })
        .clone()
}

/// The raw engine volume as a rounded percentage.
fn volume_percent(raw: &str) -> i64 {
    let raw: i64 = raw.trim().parse().unwrap_or(0);
    (raw.clamp(0, VOLUME_MAX) * 100 + VOLUME_MAX / 2) / VOLUME_MAX
}

fn volume_raw(percent: i64) -> i64 {
    (percent.clamp(0, 100) * VOLUME_MAX + 50) / 100
}

/// Every schema setting, found by id.
fn find_setting(app: &App, id: &str) -> Option<Setting> {
    app.store
        .catalog
        .pages
        .iter()
        .flat_map(|p| p.groups.iter())
        .flat_map(|(_, settings)| settings.iter())
        .find(|s| s.id() == id)
        .cloned()
}

pub fn wire(app: &Rc<RefCell<App>>, window: &AppWindow) {
    let api = window.global::<SettingsApi>();
    let a = app.clone();
    api.on_set_value(move |id, value| with_app(&a, move |app| set_value(app, &id, &value)));
    let a = app.clone();
    api.on_pick(move |id, index| with_app(&a, move |app| pick(app, &id, index)));
    let a = app.clone();
    api.on_step(move |id, dir| with_app(&a, move |app| step(app, &id, dir)));
    let a = app.clone();
    api.on_reset(move |id| {
        with_app(&a, move |app| {
            if let Some(s) = find_setting(app, &id)
                && let Some(default) = app.store.default_of(&s)
            {
                app.store.set(&id, &default);
                app.setting_errors.remove(id.as_str());
            }
        });
    });
    let a = app.clone();
    api.on_start_capture(move |id| with_app(&a, move |app| app.capturing_key = Some(id.to_string())));
    let a = app.clone();
    api.on_cancel_capture(move || with_app(&a, |app| app.capturing_key = None));
    let a = app.clone();
    api.on_captured(move |id, text, ctrl, alt, shift| {
        with_app(&a, move |app| captured(app, &id, &text, ctrl, alt, shift));
    });
    let a = app.clone();
    api.on_set_resolution(move |id, w, h| with_app(&a, move |app| set_resolution(app, &id, &w, &h)));
}

/// Apply a value typed, toggled or slid by the player, validating numbers inline.
fn set_value(app: &mut App, id: &str, value: &str) {
    let Some(s) = find_setting(app, id) else { return };
    let value = value.trim();
    let result = match s.kind.as_str() {
        "volume" => {
            value.parse::<f64>().map(|pct| volume_raw(round_to_i64(pct)).to_string()).map_err(|_| number_error())
        }
        "int" => parse_in_range(&s, value).map(|v| round_to_i64(v).to_string()),
        "float" => parse_in_range(&s, value).map(|v| format!("{v:.6}")),
        "bool" | "choice" | "resolution" | "key" => Ok(value.to_string()),
        _ if s.has_explicit_bounds() && !value.is_empty() => parse_in_range(&s, value).map(|_| value.to_string()),
        _ => Ok(value.to_string()),
    };
    match result {
        Ok(v) => {
            app.setting_errors.remove(id);
            app.store.set(id, &v);
        }
        Err(e) => {
            app.setting_errors.insert(id.to_string(), e);
        }
    }
}

fn number_error() -> String {
    "Must be a number".to_string()
}

fn parse_in_range(s: &Setting, value: &str) -> Result<f64, String> {
    let v: f64 = value.parse().map_err(|_| number_error())?;
    if v < s.minimum || v > s.maximum {
        return Err(format!("Must be between {} and {}", s.minimum, s.maximum));
    }
    Ok(v)
}

#[expect(clippy::cast_possible_truncation, reason = "settings values are far inside i64's range")]
fn round_to_i64(v: f64) -> i64 {
    v.round() as i64
}

fn pick(app: &mut App, id: &str, index: i32) {
    let Some(s) = find_setting(app, id) else { return };
    let Ok(index) = usize::try_from(index) else { return };
    let value = if s.kind == "resolution" {
        RESOLUTION_PRESETS.get(index).map(|p| (*p).to_string())
    } else {
        s.options.get(index).map(|(v, _)| v.clone())
    };
    if let Some(value) = value {
        app.store.set(id, &value);
    }
}

/// The − / + buttons beside a number.
fn step(app: &mut App, id: &str, direction: i32) {
    let Some(s) = find_setting(app, id) else { return };
    let current: f64 = app.store.value(id).trim().parse().unwrap_or(s.minimum);
    let next = if s.kind == "int" {
        let range = s.int_range();
        (current + f64::from(direction) * s.step.max(1.0)).clamp(f64::from(*range.start()), f64::from(*range.end()))
    } else {
        (current + f64::from(direction) * s.step).clamp(s.minimum, s.maximum)
    };
    let value = if s.kind == "int" { round_to_i64(next).to_string() } else { format!("{next:.6}") };
    app.setting_errors.remove(id);
    app.store.set(id, &value);
}

fn set_resolution(app: &mut App, id: &str, w: &str, h: &str) {
    let (Ok(w), Ok(h)) = (w.trim().parse::<i32>(), h.trim().parse::<i32>()) else {
        app.setting_errors.insert(id.to_string(), "Width and height must be whole numbers".to_string());
        return;
    };
    app.setting_errors.remove(id);
    app.store.set(id, &format!("{}x{}", w.clamp(640, 7680), h.clamp(480, 4320)));
}

/// A key pressed while a binding was capturing. Delete clears the binding.
fn captured(app: &mut App, id: &str, text: &str, ctrl: bool, alt: bool, shift: bool) {
    if app.capturing_key.as_deref() != Some(id) {
        return;
    }
    if is_delete(text) {
        app.store.set(id, "0");
        app.capturing_key = None;
        return;
    }
    let Some(dik) = to_dik(text) else { return };
    let combo = find_setting(app, id).is_some_and(|s| s.combo_keys);
    let value = match (combo, modifier_dik(ctrl, alt, shift)) {
        (true, Some(m)) => format!("{dik}+{m}"),
        _ => dik.to_string(),
    };
    app.store.set(id, &value);
    app.capturing_key = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_round_trips_through_percent() {
        assert_eq!(volume_percent("32767"), 100);
        assert_eq!(volume_percent("0"), 0);
        assert_eq!(volume_raw(100), 32767);
        assert_eq!(volume_percent(&volume_raw(37).to_string()), 37);
    }

    #[test]
    fn unknown_kinds_fall_back_to_text() {
        assert_eq!(known_kind("bool"), "bool");
        assert_eq!(known_kind("colour"), "text");
    }

    #[test]
    fn index_of_finds_or_reports_minus_one() {
        assert_eq!(index_of(["a", "b"].into_iter(), "b"), 1);
        assert_eq!(index_of(["a", "b"].into_iter(), "c"), -1);
    }
}
