//! The launcher's state and the window shell: sidebar (campaign switcher, search, page list),
//! launch bar and dialogs. `App` holds everything; after every event `refresh` pushes the
//! current state into the window, so the `.slint` files never hold state of their own. Each
//! page's data and handlers live in `gui::pages::*`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::gamepad::PadInput;
use slint::{ComponentHandle, Image, ModelRc, SharedString, Timer, TimerMode, Weak};

use crate::backend::campaigns::{CAMPAIGNS, Campaign, activate, active_campaign, by_id, save_last_campaign_id};
use crate::backend::ce_install::{install_ce, needs_ce_install};
use crate::backend::launch::launcher_prefs;
use crate::backend::log;
use crate::backend::mod_catalog::{CatalogEntry, load_mod_catalog};
use crate::backend::paths::SharedPaths;
use crate::backend::rpu_install::delete_rpu;
use crate::backend::schema::{Catalog, Page, load_catalog};

use super::jobs::{JobOutcome, Jobs, fresh_paths};
use super::models::{List, handle, list, sync};
use super::pages;
use super::pages::mods::ModsPage;
use super::pages::play::PlayPage;
use super::store::Store;
use super::{
    AppWindow, BundledItem, CampaignCard, FolderLink, InfoLine, ModItem, NavItem, SaveCard, SettingItem, SwitchItem,
    Theme,
};

/// What happens when an "are you sure?" dialog is confirmed. One flat enum rather than a
/// callback per dialog (`docs/adr/0005-boring-rust.md`).
pub(crate) enum ConfirmAction {
    InstallCeThenPlay,
    AddCampaignToSteam(&'static Campaign),
    UninstallRpu,
    UninstallCampaign(&'static Campaign),
    RepairCampaign(&'static Campaign),
    DeleteMod { dat: String, extra: Vec<String>, catalog_id: Option<String>, extract_to: Option<String> },
    SwitchCampaign(&'static Campaign),
    DeleteSave(u32),
}

pub(crate) enum DialogKind {
    Error,
    Info,
    Confirm(ConfirmAction),
}

/// The one dialog on screen, if any (ADR 0009: job outcomes and confirmations are modal).
pub(crate) struct Dialog {
    kind: DialogKind,
    title: String,
    message: String,
    confirm_label: String,
    cancel_label: String,
    danger: bool,
}

/// One sidebar entry. Settings pages are looked up by name rather than by index, so a reload
/// that changes the page set can't leave a stale index pointing at the wrong page.
enum NavEntry {
    Play,
    Campaigns,
    Settings(String),
    Rpu,
    Mods,
    Launcher,
}

impl NavEntry {
    fn key(&self) -> String {
        match self {
            NavEntry::Play => "play".to_string(),
            NavEntry::Campaigns => "campaigns".to_string(),
            NavEntry::Settings(name) => format!("settings:{name}"),
            NavEntry::Rpu => "rpu".to_string(),
            NavEntry::Mods => "mods".to_string(),
            NavEntry::Launcher => "launcher".to_string(),
        }
    }

    fn label(&self) -> String {
        match self {
            NavEntry::Play => "PLAY".to_string(),
            NavEntry::Campaigns => "CAMPAIGNS".to_string(),
            NavEntry::Settings(name) => name.to_uppercase(),
            NavEntry::Rpu => "RESTORATION PROJECT".to_string(),
            NavEntry::Mods => "MODS".to_string(),
            NavEntry::Launcher => "LAUNCHER".to_string(),
        }
    }

    /// The schema pages whose settings this entry shows - searching counts matches in these.
    fn settings_pages(&self) -> Vec<&str> {
        match self {
            NavEntry::Settings(name) => vec![name.as_str()],
            NavEntry::Rpu => vec!["Restoration Project", "Unofficial Patch"],
            NavEntry::Launcher => vec!["Launcher"],
            NavEntry::Play | NavEntry::Campaigns | NavEntry::Mods => Vec::new(),
        }
    }
}

/// Schema pages that don't get a sidebar entry of their own: they're shown inside the RPU and
/// Launcher pages instead.
const NESTED_PAGES: [&str; 3] = ["Launcher", "Restoration Project", "Unofficial Patch"];

/// `campaign` gates the RPU entry: RPU is a CE-only content overlay (see `GLOSSARY.md`).
fn build_nav(catalog: &Catalog, campaign: &Campaign) -> Vec<NavEntry> {
    let mut nav = vec![NavEntry::Play, NavEntry::Campaigns];
    for page in &catalog.pages {
        if !NESTED_PAGES.contains(&page.name.as_str()) {
            nav.push(NavEntry::Settings(page.name.clone()));
        }
    }
    if campaign.id == "ce" {
        nav.push(NavEntry::Rpu);
    }
    nav.push(NavEntry::Mods);
    nav.push(NavEntry::Launcher);
    nav
}

/// What the player chose to launch, handed back to `main` once the window has closed.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchRequest {
    pub mode: String,
    pub slot: Option<u32>,
}

/// Where `App` leaves its `LaunchRequest` for `main` to pick up after the event loop ends.
pub type LaunchSlot = Rc<RefCell<Option<LaunchRequest>>>;

/// The long-lived list models the window shows (see `gui::models`).
pub(crate) struct Models {
    pub nav: List<NavItem>,
    pub campaigns: List<SwitchItem>,
    pub settings: List<SettingItem>,
    pub saves: List<SaveCard>,
    pub cards: List<CampaignCard>,
    pub mods_installed: List<ModItem>,
    pub mods_available: List<ModItem>,
    pub bundled: List<BundledItem>,
    pub links: List<FolderLink>,
    pub about: List<InfoLine>,
}

impl Models {
    fn new() -> Self {
        Models {
            nav: list(),
            campaigns: list(),
            settings: list(),
            saves: list(),
            cards: list(),
            mods_installed: list(),
            mods_available: list(),
            bundled: list(),
            links: list(),
            about: list(),
        }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "top-level UI state: each flag is an independent piece of the app's state"
)]
pub(crate) struct App {
    pub(crate) paths: SharedPaths,
    pub(crate) campaign: &'static Campaign,
    pub(crate) store: Store,
    pub(crate) mod_catalog: Vec<CatalogEntry>,
    nav: Vec<NavEntry>,
    current: usize,
    pub(crate) search: String,
    pub(crate) capturing_key: Option<String>,
    /// Inline validation errors for settings fields, by setting id (ADR 0009).
    pub(crate) setting_errors: HashMap<String, String>,
    pub(crate) jobs: Jobs,
    /// Live status text for in-flight jobs, keyed the same way as `campaigns_busy`/`mods.busy`
    /// (a campaign id, a mod id, "rpu") - see `docs/adr/0006-indeterminate-download-progress.md`.
    pub(crate) job_stages: HashMap<String, String>,
    pub(crate) play: PlayPage,
    pub(crate) mods: ModsPage,
    pub(crate) campaigns_busy: HashMap<&'static str, String>,
    pub(crate) campaigns_pending_update: HashMap<&'static str, String>,
    pub(crate) fallout1_path_error: Option<String>,
    pub(crate) fallout1_autodetect_tried: bool,
    pub(crate) rpu_pending_update: Option<String>,
    pub(crate) rpu_busy: bool,
    /// A newer launcher release, if the startup check found one. Shown in the sidebar, never
    /// as an interrupting dialog (`docs/adr/0012-launcher-self-update-notify-only.md`).
    launcher_update: Option<String>,
    ce_installing: bool,
    pub(crate) needs_reload: bool,
    dialog: Option<Dialog>,
    /// Whether the current error dialog has been written to the diagnostics log yet.
    dialog_logged: bool,
    saved_until: Option<Instant>,
    want_close: bool,
    launch_result: LaunchSlot,
    pub(crate) window: Weak<AppWindow>,
    pub(crate) models: Models,
    covers: HashMap<&'static str, Image>,
    /// Choice labels per setting id, built once so refreshes hand Slint the same model.
    pub(crate) option_cache: HashMap<String, ModelRc<SharedString>>,
}

/// Open the launcher window and run until it closes. Returns once the player has closed the
/// window or pressed Play (in which case `launch_result` holds what to start).
pub fn run(paths: SharedPaths, launch_result: LaunchSlot) -> Result<(), slint::PlatformError> {
    let window = AppWindow::new()?;
    let app = Rc::new(RefCell::new(App::new(paths, launch_result, window.as_weak())));
    app.borrow().attach_models(&window);
    wire(&app, &window);
    pages::settings::wire(&app, &window);
    pages::play::wire(&app, &window);
    pages::campaigns::wire(&app, &window);
    pages::mods::wire(&app, &window);
    pages::rpu::wire(&app, &window);
    pages::launcher_info::wire(&app, &window);
    app.borrow_mut().refresh();

    // Background jobs report through channels; poll them a few times a second.
    let timer = Timer::default();
    let ticking = app.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(120), move || {
        if let Ok(mut app) = ticking.try_borrow_mut() {
            app.tick();
        }
    });

    // The pad is read on the UI thread, so its presses go through the same key handling as
    // the keyboard's.
    let pad_timer = Timer::default();
    let mut pad = super::gamepad::Gamepad::new();
    let padding = app.clone();
    let weak = window.as_weak();
    pad_timer.start(TimerMode::Repeated, Duration::from_millis(30), move || {
        for input in pad.poll() {
            pad_input(&padding, &weak, input);
        }
        if let Some(window) = weak.upgrade() {
            window.set_pad_connected(pad.connected());
        }
    });

    window.run()
}

/// Run `f` on the app, then save and redraw. If the app is already borrowed (Slint can fire a
/// callback, such as a field losing focus, while another handler is running), `f` runs right
/// after the current handler instead.
pub(crate) fn with_app(app: &Rc<RefCell<App>>, f: impl FnOnce(&mut App) + 'static) {
    if let Ok(mut borrowed) = app.try_borrow_mut() {
        f(&mut borrowed);
        borrowed.after_event();
        return;
    }
    let app = app.clone();
    Timer::single_shot(Duration::ZERO, move || with_app(&app, f));
}

/// Act on one gamepad press: directions and A/B become the keys the window already handles,
/// the bumpers flip pages and Start launches.
fn pad_input(app: &Rc<RefCell<App>>, weak: &Weak<AppWindow>, input: PadInput) {
    use slint::platform::Key;
    let key = match input {
        PadInput::Up => Key::UpArrow,
        PadInput::Down => Key::DownArrow,
        PadInput::Left => Key::LeftArrow,
        PadInput::Right => Key::RightArrow,
        PadInput::Accept => Key::Return,
        PadInput::Back => Key::Escape,
        PadInput::Launch => {
            with_app(app, App::on_play_or_install_clicked);
            return;
        }
        PadInput::PreviousPage => {
            with_app(app, |app| app.cycle_page(false));
            return;
        }
        PadInput::NextPage => {
            with_app(app, |app| app.cycle_page(true));
            return;
        }
    };
    if let Some(window) = weak.upgrade() {
        press_key(&window, key);
    }
}

/// Send a key press and release to the window, as if typed.
fn press_key(window: &AppWindow, key: slint::platform::Key) {
    let text = SharedString::from(key);
    window.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
    window.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
}

fn wire(app: &Rc<RefCell<App>>, window: &AppWindow) {
    let a = app.clone();
    window.on_navigate(move |key| with_app(&a, move |app| app.navigate(&key)));
    let a = app.clone();
    window.on_search_edited(move |text| with_app(&a, move |app| app.search_edited(&text)));
    let a = app.clone();
    window.on_switch_campaign(move |id| {
        with_app(&a, move |app| {
            if let Some(campaign) = by_id(&id) {
                app.request_switch_campaign(campaign);
            }
        });
    });
    let a = app.clone();
    window.on_launch(move || with_app(&a, App::on_play_or_install_clicked));
    let a = app.clone();
    window.on_dialog_confirm(move || with_app(&a, |app| app.close_dialog(true)));
    let a = app.clone();
    window.on_dialog_cancel(move || with_app(&a, |app| app.close_dialog(false)));
    window.on_open_releases(|| super::open::open(crate::backend::self_update::RELEASES_URL));

    // Up/Down outside a control move focus like Shift+Tab/Tab, so the arrow keys (and a
    // D-pad mapped to them) walk through the page.
    let weak = window.as_weak();
    window.on_move_focus(move |forward| {
        let Some(window) = weak.upgrade() else { return };
        let key = if forward { slint::platform::Key::Tab } else { slint::platform::Key::Backtab };
        press_key(&window, key);
    });
}

impl App {
    fn new(paths: SharedPaths, launch_result: LaunchSlot, window: Weak<AppWindow>) -> Self {
        let campaign = active_campaign(&paths);
        let catalog = load_catalog(&paths);
        for err in &catalog.errors {
            log::warning(format_args!("schema error: {err}"));
        }
        let mod_catalog = load_mod_catalog();
        let store = Store::new(&paths, catalog);
        let nav = build_nav(&store.catalog, campaign);
        let play = PlayPage::new(&paths);
        let mods = ModsPage::new(&paths, &mod_catalog, &store.catalog.mod_info, campaign.id);

        let mut jobs = Jobs::new();
        jobs.spawn("self-update", |_report| {
            JobOutcome::LauncherUpdateCheck(crate::backend::self_update::check_for_update())
        });

        let covers = CAMPAIGNS.iter().map(|c| (c.id, super::images::from_png(c.cover))).collect();

        App {
            paths,
            campaign,
            store,
            mod_catalog,
            nav,
            current: 0,
            search: String::new(),
            capturing_key: None,
            setting_errors: HashMap::new(),
            jobs,
            job_stages: HashMap::new(),
            play,
            mods,
            campaigns_busy: HashMap::new(),
            campaigns_pending_update: HashMap::new(),
            fallout1_path_error: None,
            fallout1_autodetect_tried: false,
            rpu_pending_update: None,
            rpu_busy: false,
            launcher_update: None,
            ce_installing: false,
            needs_reload: false,
            dialog: None,
            dialog_logged: false,
            saved_until: None,
            want_close: false,
            launch_result,
            window,
            models: Models::new(),
            covers,
            option_cache: HashMap::new(),
        }
    }

    fn attach_models(&self, window: &AppWindow) {
        let m = &self.models;
        window.set_nav(handle(&m.nav));
        window.set_campaigns(handle(&m.campaigns));
        window.set_page_settings(handle(&m.settings));
        window.global::<super::PlayApi>().set_saves(handle(&m.saves));
        window.global::<super::CampaignsApi>().set_cards(handle(&m.cards));
        window.global::<super::ModsApi>().set_installed(handle(&m.mods_installed));
        window.global::<super::ModsApi>().set_available(handle(&m.mods_available));
        window.global::<super::RpuApi>().set_bundled(handle(&m.bundled));
        window.global::<super::LauncherApi>().set_links(handle(&m.links));
        window.global::<super::LauncherApi>().set_about(handle(&m.about));
    }

    /// A campaign's cover art, decoded once at startup.
    pub(crate) fn cover(&self, id: &str) -> Image {
        self.covers.get(id).cloned().unwrap_or_default()
    }

    /// Poll background jobs; redraw only when one reported something.
    fn tick(&mut self) {
        let stages = self.jobs.poll_stages();
        let outcomes = self.jobs.poll();
        let flash_expired = self.saved_until.is_some_and(|until| Instant::now() >= until);
        if flash_expired {
            self.saved_until = None;
        }
        if stages.is_empty() && outcomes.is_empty() && !flash_expired {
            return;
        }
        for (key, stage) in stages {
            self.job_stages.insert(key, stage);
        }
        for outcome in outcomes {
            self.handle_job_outcome(outcome);
        }
        self.after_event();
    }

    /// After every event: reload if something on disk changed, write pending settings, then
    /// redraw (or close the window, if the player pressed Play).
    pub(crate) fn after_event(&mut self) {
        if self.needs_reload {
            self.needs_reload = false;
            self.rebuild_everything();
        }
        self.autosave();
        if self.want_close {
            if let Some(window) = self.window.upgrade() {
                let _ = window.hide();
            }
            let _ = slint::quit_event_loop();
            return;
        }
        self.refresh();
    }

    /// Reloads everything for the active campaign: installing or deleting a mod or RPU can
    /// change which settings pages exist, so the page set is rebuilt from scratch. Pending
    /// edits are saved first so a reload never silently discards them.
    fn rebuild_everything(&mut self) {
        self.save_all_best_effort();
        let current_key = self.nav.get(self.current).map(NavEntry::key);

        let catalog = load_catalog(&self.paths);
        for err in &catalog.errors {
            log::warning(format_args!("schema error: {err}"));
        }
        self.mod_catalog = load_mod_catalog();
        self.store = Store::new(&self.paths, catalog);
        self.play = PlayPage::new(&self.paths);
        self.mods = ModsPage::new(&self.paths, &self.mod_catalog, &self.store.catalog.mod_info, self.campaign.id);
        self.nav = build_nav(&self.store.catalog, self.campaign);
        self.current = current_key.and_then(|k| self.nav.iter().position(|n| n.key() == k)).unwrap_or(0);
        self.option_cache.clear();
        self.setting_errors.clear();
        self.capturing_key = None;
    }

    fn save_all_best_effort(&mut self) {
        if self.store.dirty_count() > 0 {
            let _ = self.store.save(&self.paths);
        }
        if self.mods.dirty_count() > 0 {
            let _ = self.mods.save(&self.paths);
        }
    }

    fn save_all(&mut self) -> Result<(), String> {
        self.store.save(&self.paths)?;
        self.mods.save(&self.paths)?;
        Ok(())
    }

    fn dirty_count(&self) -> usize {
        self.store.dirty_count() + self.mods.dirty_count()
    }

    /// Settings take effect as soon as they're changed: there's no Save button. Skipped
    /// while an error dialog is up, so a save that keeps failing (a locked config file)
    /// doesn't raise a new dialog on every event.
    fn autosave(&mut self) {
        if self.dirty_count() == 0 || matches!(self.dialog, Some(Dialog { kind: DialogKind::Error, .. })) {
            return;
        }
        match self.save_all() {
            Ok(()) => self.saved_until = Some(Instant::now() + Duration::from_millis(1600)),
            Err(e) => self.show_error("Couldn't save settings", &super::errors::friendly(&e)),
        }
    }

    pub(crate) fn show_error(&mut self, title: &str, message: &str) {
        self.dialog_logged = false;
        self.dialog = Some(Dialog {
            kind: DialogKind::Error,
            title: title.to_string(),
            message: message.to_string(),
            confirm_label: "OK".to_string(),
            cancel_label: String::new(),
            danger: false,
        });
    }

    pub(crate) fn show_info(&mut self, title: &str, message: &str) {
        self.dialog = Some(Dialog {
            kind: DialogKind::Info,
            title: title.to_string(),
            message: message.to_string(),
            confirm_label: "OK".to_string(),
            cancel_label: String::new(),
            danger: false,
        });
    }

    /// Ask before doing `action`. `confirm_label` names what the button does ("Delete save"),
    /// `danger` colors it red for anything that throws something away.
    pub(crate) fn confirm(
        &mut self,
        title: &str,
        message: &str,
        confirm_label: &str,
        danger: bool,
        action: ConfirmAction,
    ) {
        self.dialog = Some(Dialog {
            kind: DialogKind::Confirm(action),
            title: title.to_string(),
            message: message.to_string(),
            confirm_label: confirm_label.to_string(),
            cancel_label: if danger { "Keep it".to_string() } else { "Cancel".to_string() },
            danger,
        });
    }

    fn close_dialog(&mut self, confirmed: bool) {
        let Some(dialog) = self.dialog.take() else { return };
        if let (true, DialogKind::Confirm(action)) = (confirmed, dialog.kind) {
            self.apply_confirm(action);
        }
    }

    fn navigate(&mut self, key: &str) {
        if let Some(i) = self.nav.iter().position(|n| n.key() == key) {
            self.current = i;
            self.capturing_key = None;
        }
    }

    /// Move to the next or previous sidebar page, wrapping around at the ends.
    fn cycle_page(&mut self, forward: bool) {
        let count = self.nav.len();
        if count == 0 {
            return;
        }
        self.current = if forward { (self.current + 1) % count } else { (self.current + count - 1) % count };
        self.capturing_key = None;
    }

    pub(crate) fn go_to_campaigns(&mut self) {
        self.navigate("campaigns");
    }

    fn search_hits(&self, entry: &NavEntry, search: &str) -> usize {
        entry
            .settings_pages()
            .iter()
            .filter_map(|name| self.store.catalog.pages.iter().find(|p| p.name == *name))
            .map(|p| pages::settings::count_matches(&p.groups, search))
            .sum()
    }

    /// Typing a search jumps to the first page with a match whenever the page on screen has
    /// none, so a search always shows results instead of silently filtering a page with
    /// nothing to filter.
    fn search_edited(&mut self, text: &str) {
        self.search = text.to_string();
        let search = self.search.trim().to_lowercase();
        // One letter matches nearly everything: wait for a second before jumping pages.
        if search.chars().count() < 2 {
            return;
        }
        if self.search_hits(&self.nav[self.current], &search) > 0 {
            return;
        }
        if let Some(i) = self.nav.iter().position(|entry| self.search_hits(entry, &search) > 0) {
            self.current = i;
        }
    }

    /// Asks first when there's something unsaved, since switching reloads every page.
    pub(crate) fn request_switch_campaign(&mut self, campaign: &'static Campaign) {
        if campaign.id == self.campaign.id {
            return;
        }
        if self.dirty_count() > 0 {
            self.confirm(
                "Switch campaign",
                &format!(
                    "Switch to {}? Your changes are saved first, but if that save fails they'll be lost.",
                    campaign.name
                ),
                "Switch",
                false,
                ConfirmAction::SwitchCampaign(campaign),
            );
        } else {
            self.switch_campaign(campaign);
        }
    }

    pub(crate) fn switch_campaign(&mut self, campaign: &'static Campaign) {
        self.save_all_best_effort();
        activate(&self.paths, campaign);
        log::info(format_args!("switched campaign to {} ({})", campaign.name, campaign.id));
        log::set_fact("campaign", campaign.id);
        log::set_fact("game folder", self.paths.game_dir().display().to_string());
        if let Ok(mut prefs) = launcher_prefs(&self.paths) {
            let _ = save_last_campaign_id(&mut prefs, campaign.id);
        }
        self.campaign = campaign;
        self.rebuild_everything();
    }

    pub(crate) fn on_play_or_install_clicked(&mut self) {
        let install_needed = self.install_needed();
        if install_needed && self.campaign.id != "ce" {
            self.go_to_campaigns();
            return;
        }
        if self.ce_installing {
            return;
        }
        if self.dirty_count() > 0
            && let Err(e) = self.save_all()
        {
            self.show_error("Couldn't save settings", &super::errors::friendly(&e));
            return;
        }
        if self.campaign.id == "ce" && needs_ce_install(&self.paths) {
            self.confirm(
                "Install Fallout 2 CE",
                "This looks like a vanilla Fallout 2 install. The launcher runs the game on the \
                 Community Edition engine, so it needs to download and install it first.",
                "Install CE",
                false,
                ConfirmAction::InstallCeThenPlay,
            );
            return;
        }
        if !self.paths.game_bin().is_file() {
            if self.campaign.is_installed(&self.paths) {
                self.show_error("Game not found", &format!("{} is missing.", self.paths.game_bin().display()));
            } else {
                self.show_info(
                    "Not installed",
                    &format!("{} isn't installed yet. Install it from the Campaigns page.", self.campaign.name),
                );
                self.go_to_campaigns();
            }
            return;
        }
        log::info(format_args!("play pressed: mode {}, slot {:?}", self.play.mode, self.play.slot));
        *self.launch_result.borrow_mut() = Some(LaunchRequest { mode: self.play.mode.clone(), slot: self.play.slot });
        self.want_close = true;
    }

    fn install_needed(&self) -> bool {
        if self.campaign.id == "ce" { needs_ce_install(&self.paths) } else { !self.campaign.is_installed(&self.paths) }
    }

    fn apply_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::SwitchCampaign(campaign) => self.switch_campaign(campaign),
            ConfirmAction::InstallCeThenPlay => {
                self.ce_installing = true;
                self.job_stages.insert("ce".to_string(), "Downloading\u{2026}".to_string());
                let ce = *by_id("ce").expect("\"ce\" is a registered campaign");
                self.jobs.spawn("ce", move |report| {
                    let paths = fresh_paths(ce);
                    let result = install_ce(&paths, report).inspect(|()| {
                        crate::backend::shared_settings::seed_new_campaign(&paths, &ce);
                        pages::campaigns::record_install_manifest(&paths, &ce);
                    });
                    JobOutcome::CeInstall(result)
                });
            }
            ConfirmAction::AddCampaignToSteam(campaign) => pages::campaigns::add_to_steam_now(self, campaign),
            ConfirmAction::UninstallCampaign(campaign) => pages::campaigns::uninstall_now(self, campaign),
            ConfirmAction::RepairCampaign(campaign) => pages::campaigns::start_install(self, campaign),
            ConfirmAction::UninstallRpu => {
                delete_rpu(&self.paths);
                self.needs_reload = true;
            }
            ConfirmAction::DeleteMod { dat, extra, catalog_id, extract_to } => {
                pages::mods::delete_mod_now(self, &dat, &extra, catalog_id, extract_to);
            }
            ConfirmAction::DeleteSave(slot) => pages::play::delete_save_now(self, slot),
        }
    }

    fn handle_job_outcome(&mut self, outcome: JobOutcome) {
        match outcome {
            JobOutcome::CeInstall(result) => {
                self.ce_installing = false;
                self.job_stages.remove("ce");
                match result {
                    Ok(()) => self.show_info("Fallout 2 CE installed", "Press Play when you're ready."),
                    Err(e) => self.show_error("Install failed", &super::errors::friendly(&e)),
                }
            }
            JobOutcome::CampaignInstall(id, result) => {
                self.campaigns_busy.remove(id);
                self.job_stages.remove(id);
                if let Err(e) = result {
                    let name = by_id(id).map_or(id, |c| c.name);
                    self.show_error("Install failed", &format!("{name}: {}", super::errors::friendly(&e)));
                }
            }
            JobOutcome::Fallout1Extract(result) => {
                self.campaigns_busy.remove("ettu-f1");
                self.job_stages.remove("ettu-f1");
                match result {
                    Ok(()) => self.show_info("Fallout 1 data extracted", "Et Tu is ready to play."),
                    Err(e) => self.show_error("Extraction failed", &super::errors::friendly(&e)),
                }
            }
            JobOutcome::RpuInstall(result) => {
                self.rpu_busy = false;
                self.job_stages.remove("rpu");
                match result {
                    Ok(()) => self.needs_reload = true,
                    Err(e) => self
                        .show_error("Install failed", &format!("Restoration Project: {}", super::errors::friendly(&e))),
                }
            }
            JobOutcome::RpuUpdateCheck(version) => {
                self.rpu_busy = false;
                self.job_stages.remove("rpu");
                match version {
                    Some(v) => self.rpu_pending_update = Some(v),
                    None => self.show_info("Restoration Project", "You have the latest version."),
                }
            }
            JobOutcome::CampaignUpdateCheck(id, version) => {
                self.campaigns_busy.remove(id);
                self.job_stages.remove(id);
                if let Some(v) = version {
                    self.campaigns_pending_update.insert(id, v);
                } else {
                    let name = by_id(id).map_or(id, |c| c.name);
                    self.show_info(name, "You have the latest version.");
                }
            }
            JobOutcome::CampaignVerify(id, report) => pages::campaigns::on_verify_done(self, id, &report),
            JobOutcome::CampaignUninstall(id, result) => pages::campaigns::on_uninstall_done(self, id, result),
            JobOutcome::ModInstall(id, result) => pages::mods::on_install_done(self, &id, result),
            JobOutcome::ModUpdateCheck(id, version) => pages::mods::on_update_check_done(self, id, version),
            JobOutcome::LauncherUpdateCheck(version) => self.launcher_update = version,
        }
    }

    /// The schema pages called `names`, in that order, skipping any that don't exist.
    pub(crate) fn schema_pages(&self, names: &[&str]) -> Vec<Page> {
        names.iter().filter_map(|name| self.store.catalog.pages.iter().find(|p| p.name == *name).cloned()).collect()
    }

    /// Push the whole state into the window.
    pub(crate) fn refresh(&mut self) {
        let Some(window) = self.window.upgrade() else { return };
        self.refresh_shell(&window);
        self.refresh_launch_bar(&window);
        self.refresh_dialog(&window);

        let key = self.nav.get(self.current).map_or_default(NavEntry::key);
        window.set_current(key.clone().into());
        let search = self.search.trim().to_lowercase();
        match key.as_str() {
            "play" => pages::play::refresh(self, &window),
            "campaigns" => pages::campaigns::refresh(self, &window),
            "mods" => pages::mods::refresh(self, &window),
            "rpu" => {
                pages::rpu::refresh(self, &window);
                let rows = pages::settings::items(self, &["Restoration Project", "Unofficial Patch"], &search);
                sync(&self.models.settings, rows);
            }
            "launcher" => {
                pages::launcher_info::refresh(self, &window);
                let rows = pages::settings::items(self, &["Launcher"], &search);
                sync(&self.models.settings, rows);
            }
            _ => {
                let Some(NavEntry::Settings(name)) = self.nav.get(self.current) else { return };
                let name = name.clone();
                let rows = pages::settings::items(self, &[name.as_str()], &search);
                let anywhere = self.nav.iter().any(|entry| self.search_hits(entry, &search) > 0);
                let note = if search.is_empty() {
                    String::new()
                } else if !anywhere {
                    format!("No setting matches \u{201c}{}\u{201d}.", self.search.trim())
                } else if rows.is_empty() {
                    format!(
                        "Nothing on this page matches \u{201c}{}\u{201d}. Pages with matches are lit in the sidebar.",
                        self.search.trim()
                    )
                } else {
                    let hits = rows.iter().filter(|r| !matches!(r.kind.as_str(), "group" | "end" | "intro")).count();
                    format!("{hits} matching \u{201c}{}\u{201d}", self.search.trim())
                };
                window.set_page_title(name.into());
                window.set_page_note(note.into());
                sync(&self.models.settings, rows);
            }
        }
    }

    fn refresh_shell(&self, window: &AppWindow) {
        let accent = super::images::color_from_hex(self.campaign.accent);
        window.global::<Theme>().set_accent(accent);
        window.set_campaign_badge(self.campaign.badge.into());
        window.set_campaign_name(self.campaign.name.to_uppercase().into());
        window.set_campaign_cover(self.cover(self.campaign.id));
        let install_needed = self.install_needed();
        let needs_fallout1 = self.campaign.id == "ettu"
            && !install_needed
            && !crate::backend::ettu_install::has_fallout1_data(&self.paths);
        let subtitle = if install_needed {
            "Not installed".to_string()
        } else if needs_fallout1 {
            "Needs Fallout 1's data: see Campaigns".to_string()
        } else if self.store.catalog.headlines.is_empty() {
            if self.campaign.id == "ce" { "Community Edition".to_string() } else { "Ready to play".to_string() }
        } else {
            self.store.catalog.headlines.join(" \u{b7} ")
        };
        window.set_campaign_subtitle(subtitle.into());
        window.set_campaign_warn(install_needed || needs_fallout1);
        window.set_version(env!("CARGO_PKG_VERSION").into());
        window.set_update(self.launcher_update.clone().unwrap_or_default().into());
        window.set_saved_flash(self.saved_until.is_some());

        let switch_items = CAMPAIGNS
            .iter()
            .map(|c| SwitchItem {
                id: c.id.into(),
                badge: c.badge.into(),
                name: c.name.into(),
                accent: super::images::color_from_hex(c.accent),
                installed: c.is_installed(&self.paths),
                current: c.id == self.campaign.id,
            })
            .collect();
        sync(&self.models.campaigns, switch_items);

        let search = self.search.trim().to_lowercase();
        let mut last_header = "";
        let mut nav_items = Vec::new();
        for entry in &self.nav {
            let header = match entry {
                NavEntry::Play | NavEntry::Campaigns => "",
                NavEntry::Settings(_) => "SETTINGS",
                NavEntry::Rpu | NavEntry::Mods | NavEntry::Launcher => "CONTENT & TOOLS",
            };
            let shown_header = if header == last_header { "" } else { header };
            last_header = header;
            let hits = if search.is_empty() { 0 } else { self.search_hits(entry, &search) };
            let searchable = !entry.settings_pages().is_empty();
            nav_items.push(NavItem {
                key: entry.key().into(),
                label: entry.label().into(),
                header: shown_header.into(),
                attention: self.nav_needs_attention(entry),
                enabled: search.is_empty() || !searchable || hits > 0,
                hits: i32::try_from(hits).unwrap_or(i32::MAX),
            });
        }
        sync(&self.models.nav, nav_items);
    }

    /// Whether a nav entry needs the player's attention: its label turns amber with `[!]`.
    fn nav_needs_attention(&self, entry: &NavEntry) -> bool {
        match entry {
            NavEntry::Play => self.install_needed(),
            NavEntry::Rpu => self.rpu_pending_update.is_some(),
            _ => false,
        }
    }

    /// The launch bar says exactly what the button starts: which save, or the main menu, or
    /// what has to happen first.
    fn refresh_launch_bar(&mut self, window: &AppWindow) {
        let install_needed = self.install_needed();
        let mut thumb = None;
        let (label, title, detail) = if self.ce_installing {
            ("INSTALLING\u{2026}".to_string(), "Installing Fallout 2 CE".to_string(), String::new())
        } else if install_needed && self.campaign.id == "ce" {
            (
                "INSTALL CE".to_string(),
                "Fallout 2 CE isn't installed yet".to_string(),
                "The launcher downloads the Community Edition engine, then you can play.".to_string(),
            )
        } else if install_needed {
            (
                "GO TO CAMPAIGNS".to_string(),
                format!("{} isn't installed yet", self.campaign.name),
                "Install it from the Campaigns page.".to_string(),
            )
        } else {
            let selected = self.play.selected().cloned();
            let mode = self.play.mode.clone();
            match (mode.as_str(), selected) {
                ("menu", _) | (_, None) => (
                    "PLAY  \u{25b6}".to_string(),
                    format!("{} \u{b7} main menu", self.campaign.name),
                    "Start a new game, or load a save in-game.".to_string(),
                ),
                (mode, Some(save)) => {
                    thumb = self.play.thumbnail(&save);
                    let (label, which) = if mode == "continue" {
                        ("CONTINUE  \u{25b6}".to_string(), "Latest save".to_string())
                    } else {
                        (format!("LOAD SLOT {}  \u{25b6}", save.slot), format!("Slot {}", save.slot))
                    };
                    let detail = format!(
                        "{which} \u{b7} {} \u{b7} saved {}",
                        save.game_date,
                        pages::play::time_ago(save.mtime.elapsed().unwrap_or_default())
                    );
                    (label, format!("{} \u{b7} {}", save.name, save.location), detail)
                }
            }
        };
        window.set_launch_label(label.into());
        window.set_launch_title(title.into());
        window.set_launch_detail(detail.into());
        window.set_launch_warn(install_needed && !self.ce_installing);
        window.set_launch_busy(self.ce_installing);
        window.set_launch_stage(self.job_stages.get("ce").cloned().unwrap_or_default().into());
        window.set_launch_has_thumb(thumb.is_some());
        window.set_launch_thumb(thumb.unwrap_or_default());
    }

    fn refresh_dialog(&mut self, window: &AppWindow) {
        let Some(dialog) = &self.dialog else {
            window.set_dialog_open(false);
            return;
        };
        if matches!(dialog.kind, DialogKind::Error) && !self.dialog_logged {
            log::error(format_args!("error shown to the player: {}: {}", dialog.title, dialog.message));
            self.dialog_logged = true;
        }
        let kind = match dialog.kind {
            DialogKind::Error => "error",
            DialogKind::Info => "info",
            DialogKind::Confirm(_) => "confirm",
        };
        window.set_dialog_kind(kind.into());
        window.set_dialog_title(dialog.title.clone().into());
        window.set_dialog_message(dialog.message.clone().into());
        window.set_dialog_confirm_label(dialog.confirm_label.clone().into());
        window.set_dialog_cancel_label(dialog.cancel_label.clone().into());
        window.set_dialog_danger(dialog.danger);
        window.set_dialog_open(true);
    }

    /// Copy `text` to the clipboard (through a hidden text field in the window: Slint has no
    /// clipboard call of its own).
    pub(crate) fn copy_text(&self, text: &str) {
        if let Some(window) = self.window.upgrade() {
            window.invoke_copy_to_clipboard(text.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpu_entry_only_shows_for_ce() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = crate::backend::paths::Paths::new(tmp.path().to_path_buf());
        let catalog = load_catalog(&paths);
        let ce = by_id("ce").unwrap();
        let nevada = by_id("nevada").unwrap();
        assert!(build_nav(&catalog, ce).iter().any(|e| matches!(e, NavEntry::Rpu)));
        assert!(!build_nav(&catalog, nevada).iter().any(|e| matches!(e, NavEntry::Rpu)));
    }

    #[test]
    fn nested_schema_pages_get_no_entry_of_their_own() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = crate::backend::paths::Paths::new(tmp.path().to_path_buf());
        let catalog = load_catalog(&paths);
        let nav = build_nav(&catalog, by_id("ce").unwrap());
        for entry in &nav {
            if let NavEntry::Settings(name) = entry {
                assert!(!NESTED_PAGES.contains(&name.as_str()), "{name} should be nested");
            }
        }
    }
}
