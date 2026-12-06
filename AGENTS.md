# Agent instructions

Instructions for AI coding agents (Claude Code, Codex, Cursor, Copilot, ...) working in this repo.
Humans are welcome to read it too. Keep it short: link to docs instead of copying them.

## What this is

A desktop launcher, written in Rust with a Slint GUI, for [fallout2-ce](https://github.com/fallout2-ce/fallout2-ce)
and the total conversions that run on it: Fallout et Tu, Fallout: Sonora and Fallout 2: Nevada.
It also manages the Restoration Project (RPU) and regular mods. It ships as one self-contained
binary that players drop into their Fallout 2 folder. Olympus 2207 is deliberately not supported
([ADR 0002](docs/adr/0002-olympus-not-supported.md)).

Before writing code or UI text, learn the project's terms in [GLOSSARY.md](GLOSSARY.md). Words
like *campaign*, *regular mod*, *RPU optional extra* and *bundled companion* have exact meanings
here and aren't interchangeable. For example, Et Tu is a campaign, not a mod, and RPU is neither.

## Layout

```
rust/src/backend/  all file and network I/O: campaign installers (*_install.rs), INI/DAT parsing,
                   schema engine (schema.rs), saves, launching, Steam shortcuts, self-update, log.
                   No GUI code here. Unit-tested and runs headless.
rust/src/gui/      window behavior: app.rs (state, refresh, confirmations), jobs.rs (background
                   threads), errors.rs, gamepad.rs, pages/ (one module per page). Owns all state,
                   pushes it into the window after every event, calls the backend.
rust/ui/           the f2launcher-ui crate: Slint layout only (app.slint, theme.slint, widgets.slint,
                   one .slint per page). A separate crate because Slint's generated code can't live
                   under the main crate's forbid(unsafe_code) (ADR 0017).
schemas/           TOML schemas the settings pages are generated from, baked in with include_str!.
  *.toml           core CE engine settings (numbered by page order), catalog.toml (mod catalog)
  mods/*.toml      built-in schemas for popular mods
docs/adr/          design decisions, numbered. Read the relevant ones before changing a design.
```

Anything that reads or writes a file belongs in `backend/`. Keep `gui/` to rendering and calling
into it.

## Commands

Run everything from `rust/`. These are exactly the checks CI runs (`.github/workflows/ci.yml`),
and any warning fails the build:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Run `cargo fmt` to apply formatting. On Linux the build needs
`libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libwayland-dev
libfontconfig-dev libudev-dev pkg-config`.

Code under `#[cfg(windows)]` or `#[cfg(target_os = "macos")]` isn't compiled on Linux, so only CI's
Windows and macOS Clippy jobs check it. Be extra careful there and keep it minimal.

To run the binary it has to sit in a real Fallout 2 install. See
[docs/building-from-source.md](docs/building-from-source.md).

## Code style

From [ADR 0005](docs/adr/0005-boring-rust.md) (boring Rust) and [ADR 0013](docs/adr/0013-strict-clippy.md) (strict Clippy):

- Write the simplest code that works. The goal is that someone who barely knows Rust can follow a
  function. Clone instead of threading lifetimes through, use `Rc<RefCell<>>` for shared mutable
  state, prefer flat enums over callbacks, trait objects or heavy generics. No macro tricks.
- No `unsafe` (`forbid`den in `Cargo.toml`).
- Keep modules small and flat. Each one starts with a `//!` comment saying what it owns and why.
- Don't add a dependency when a small amount of plain code will do (see ADRs 0010, 0014 for how
  that's weighed).
- Lints: `clippy::all` + `clippy::pedantic` plus a few restriction lints, configured in
  `rust/Cargo.toml` `[lints]`. No `dbg!`, `todo!`, `unimplemented!`. No `println!`/`eprintln!`:
  log through `backend::log`.
- Never use `#[allow]`. If a lint is truly wrong for a piece of code, put
  `#[expect(clippy::name, reason = "...")]` right on that code. Never silence a lint crate-wide.
- Fix lints so the code gets clearer, not just quieter: split long functions, use `let ... else`,
  `try_from` instead of a bare `as`.
- CI uses the latest stable Rust on purpose. When a new release adds a lint, fix the code; don't
  pin the toolchain.
- `rustfmt.toml`: `max_width = 120`, `use_small_heuristics = "Max"`.

## Decisions to respect

Each of these has an ADR with the reasoning. Don't reverse one without writing a new ADR.

- Total conversions install as subfolders under the one launcher's game folder (`Fallout1in2/`,
  `Sonora/`, `Nevada/`), not as separate launcher installs ([0001](docs/adr/0001-campaign-root-is-a-subfolder.md)).
- All campaigns, Sonora included, run on the shared fallout2-ce binary installed by
  `ce_install::install_ce` ([0011](docs/adr/0011-sonora-onto-fallout2-ce.md)).
- Shared settings (`shared = true` in a schema) are copied into each installed campaign's own
  config when saved. There's no single shared file, and mod settings are never shared
  ([0003](docs/adr/0003-shared-settings-sync-on-save.md)).
- RPU records the companion files it extracted in `mods/.f2launcher-rpu.json`. Don't hardcode
  that list ([0007](docs/adr/0007-rpu-companion-attribution-manifest.md)).
- Downloads show a spinner with stage text, not a byte-level progress bar
  ([0006](docs/adr/0006-indeterminate-download-progress.md)).
- Errors: field validation shows inline; job outcomes and confirmations use modals. Pass raw
  backend errors through `gui::errors::friendly()`. Ask before anything that can throw away
  unsaved edits ([0009](docs/adr/0009-error-ux-revision.md)).
- The launcher's self-update only notifies and links to the releases page. It never downloads or
  replaces itself ([0012](docs/adr/0012-launcher-self-update-notify-only.md)).
- The log lives in memory and is written to disk only on request, with `--log`, or on a crash
  ([0014](docs/adr/0014-on-demand-diagnostics-log.md)).
- The window is Slint; state lives in Rust and `.slint` files hold layout only. Every control
  must work from keyboard and gamepad ([0017](docs/adr/0017-slint-replaces-egui.md)).
- UI look: a terminal skin colored by each campaign's accent, monospace chrome, bracket-text
  icons like `[MOD]`, no simulated CRT effects, native window decorations
  ([0004](docs/adr/0004-rust-rewrite.md), [0008](docs/adr/0008-terminal-skin-escalation.md),
  [0010](docs/adr/0010-campaign-cover-art.md), [docs/terminal-ui-blueprint.md](docs/terminal-ui-blueprint.md)).

## Schemas

Settings pages are data, not code. To add or change a setting, edit the TOML in `schemas/` rather
than writing GUI code. The format (setting types, `enabled_if`, `requires_engine`, `shared`, ...) is
documented in [docs/writing-mod-schemas.md](docs/writing-mod-schemas.md). New core schema files
must also be added to the `include_str!` list in `rust/src/backend/schema.rs`. Run `cargo test`
afterwards: the schema tests catch malformed files.

## Making changes

- Add or update tests in `backend/` for any behavior change there.
- A new design decision, or a reversal of an old one, gets a new ADR in `docs/adr/` using the next
  number (currently 0018). Follow the style of the existing ones: the decision, the options
  considered, the consequences.
- If a change affects what players see, update README.md's feature list, and the glossary if it
  adds a term.
- Don't bump the version or create tags by hand. `.github/workflows/auto-release.yml` bumps the
  date-based version (`YYYY.M.D[-N]`), tags and builds a release on every push to `main` that
  touches `rust/`.
