# Slint replaces egui for the launcher window

Status: accepted. Supersedes the GUI-toolkit choice in [ADR 0004](0004-rust-rewrite.md).

ADR 0004 picked egui because its immediate-mode model made schema-driven settings forms
trivial, and rejected Slint because its compile-time `.slint` DSL seemed to fight forms that are
only known at runtime. Two things changed. First, a UI/UX review of the egui window found that
most of its rough edges (cramped controls, no real focus order, no keyboard or controller
navigation, dialogs and popups that didn't feel native, flat type) came from egui's utilitarian
widget set rather than from our theme, and fixing them meant fighting the toolkit. Second, the
schema concern turned out to be solvable: the settings pages are a flat list of rows, and
Slint renders that with a `for` over a model of one `SettingItem` struct whose `kind` field picks
the control (toggle, choice, slider, key capture, number, text, resolution). New settings are
still TOML only, with no Slint or Rust changes.

Decision:

- **Slint 1.19** draws the window, with the winit backend and the femtovg (OpenGL) renderer,
  falling back to Slint's software renderer when OpenGL isn't available. It still ships as one
  self-contained binary; fonts, the icon and cover art are embedded at build time.
- **The `.slint` files live in their own crate**, `rust/ui/` (`f2launcher-ui`). Slint's generated
  Rust carries `#[allow(unsafe_code)]`, which the main crate's `unsafe_code = "forbid"` refuses.
  Keeping the generated code in a separate crate leaves the forbid in place for everything we
  write by hand. That crate holds only layout and widgets: no logic.
- **All state stays in Rust.** `gui::app::App` owns the state behind one `Rc<RefCell<>>`, as
  boring Rust (ADR 0005) prefers. Each page has a Slint global (`PlayApi`, `CampaignsApi`, ...)
  with plain properties and callbacks. After every callback, `App::refresh` pushes view data
  into the window; list models are long-lived `VecModel`s updated row by row (`gui::models::sync`)
  so focus and scroll position survive a refresh. The backend is unchanged.
- **Keyboard and controller navigation are first-class.** Every control is focusable with a
  visible focus ring. Up/Down move between controls, Left/Right adjust the focused one, Enter
  activates, Esc closes dialogs, F5 launches. A gamepad (via `gilrs`, for the Steam Deck and any
  other pad) maps onto the same keys: D-pad or left stick to move, A to activate, B to back out,
  LB/RB to switch pages, Start to launch.
- **The terminal skin stays** (ADR 0008): per-campaign accent, monospace chrome in Plex Mono,
  Inter for body text, bracket-text tags, no CRT effects, native window decorations. Corners
  get a small 3px radius (2px on small controls) instead of egui's square-ish defaults, which
  reads as more finished without drifting from the terminal look.

## Considered options

- **Stay on egui and theme it harder**: the cheapest path, and it keeps one toolkit. Rejected
  because the review's biggest items (focus order, controller support, native-feeling popups
  and dialogs, text layout) are toolkit limits rather than missing theming.
- **iced**: modern-looking, but still pre-1.0 with long gaps between breaking releases. Same
  reason as in ADR 0004.
- **Tauri**: needs the system webview and moves the UI out of Rust, breaking the single
  self-contained binary.
- **Dioxus (native renderer)**: still alpha.
- **Slint** (picked): stable 1.x with a regular release cadence, real focus handling and
  accessibility, a declarative layout language that's easy to read without knowing Rust, and
  a live preview for designers.

## Consequences

- Slint is used under its royalty-free license, which is free for desktop apps like this one as
  long as we credit it. The Launcher page shows Slint's "About Slint" badge, and the README
  says the launcher is built with Slint.
- The Linux build needs `libudev-dev` and `libfontconfig-dev` (plus `pkg-config`) on top of the
  previous packages. At run time the binary links `libudev.so.1`, which every desktop Linux and
  SteamOS has. If no gamepad backend is available the launcher just logs it and carries on.
- UI work now happens in two places: layout in `rust/ui/*.slint`, behavior in `rust/src/gui/`.
  Anything that reads or writes a file still belongs in `backend/`.
- `docs/terminal-ui-blueprint.md`'s tokens and layout still apply; its egui-specific code
  sketches are history.
