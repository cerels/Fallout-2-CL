//! The desktop frontend, built with Slint on top of the backend (`src/backend/`). The
//! layout lives in `ui/*.slint` (the `f2launcher-ui` crate); this module owns all state and
//! behavior and pushes view data into the window after every event
//! (`docs/adr/0017-slint-replaces-egui.md`). The look is the terminal skin from ADR 0008.
//! Boring Rust throughout (`docs/adr/0005`): plain structs, `Rc<RefCell<>>` for the one
//! shared `App`, flat enums for actions.

pub(crate) use f2launcher_ui::*;

pub(crate) mod app;
pub(crate) mod errors;
mod gamepad;
mod images;
pub(crate) mod jobs;
mod keys;
mod models;
pub(crate) mod open;
mod pages;
pub(crate) mod store;

pub use app::{LaunchRequest, run};
