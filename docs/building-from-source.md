# Building from source

Most players just want [the prebuilt binary](../README.md#install). This is for contributors,
packagers, or anyone who'd rather build it themselves.

## Requirements

- [Rust](https://www.rust-lang.org/tools/install) (stable toolchain, edition 2024).
- Linux also needs the X11/Wayland, fontconfig and udev dev headers the GUI builds against:
  `libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libwayland-dev
  libfontconfig-dev libudev-dev pkg-config`
  (Debian/Ubuntu package names; see [.github/workflows/build.yml](../.github/workflows/build.yml)
  for the exact list CI installs).

## Build and run

Check this repo out as `launcher/` inside an actual Fallout 2 install (it needs `fallout2.cfg`,
`mods/`, etc. as siblings to run against):

```
Fallout 2/
├── fallout2-ce
├── fallout2.cfg
├── mods/
└── launcher/        ← this repo
    └── rust/
```

```sh
cargo build --manifest-path launcher/rust/Cargo.toml
```

The binary itself needs to run from the game folder, so copy or symlink the result into place to
try it:

```sh
cp launcher/rust/target/debug/f2launcher ./f2launcher && ./f2launcher
```

Everything the binary needs — schemas, fonts, the window icon — is baked in at compile time with
`include_str!`/`include_bytes!`, so the result is a single self-contained file, same as the
release binaries.

## Tests

```sh
cargo test --manifest-path rust/Cargo.toml
```

The backend (campaign/installer logic, the TOML schema engine, save-thumbnail parsing, Steam
shortcut writing) is covered module-by-module and has no GUI dependency, so it's fast and runs
headless. [.github/workflows/ci.yml](../.github/workflows/ci.yml) runs this on every push/PR.

## Lints and formatting

CI also fails on any Clippy warning or formatting difference. Run these before pushing:

```sh
cargo fmt --manifest-path rust/Cargo.toml
```

```sh
cargo clippy --manifest-path rust/Cargo.toml --all-targets -- -D warnings
```

The lint set (Clippy's `all` + `pedantic` groups and a few stricter ones) is configured in
`rust/Cargo.toml`'s `[lints]` table. When a lint really doesn't fit some code, silence it right
there with `#[expect(clippy::..., reason = "...")]`, never crate-wide. See
[ADR 0013](adr/0013-strict-clippy.md).

## Project layout

```
rust/src/
├── backend/   campaign + installer logic, schema engine, saves, Steam shortcuts — no GUI code here
├── gui/       window state and behavior: one module per page (campaigns, mods, play, settings, ...)
└── main.rs
rust/ui/       the window layout in Slint (.slint files), built into its own small crate
```

The backend/GUI split is deliberate: anything that reads or writes a file lives in `backend/`
and is unit-testable without a display; `gui/` only renders state and calls into it. See
[docs/adr/](adr/) for the design decisions behind specific choices (why campaigns live in
subfolders, why RPU isn't a regular mod, why settings sync across campaigns, etc.) and
[GLOSSARY.md](../GLOSSARY.md) for the terms those ADRs use.

## Releasing

Releases are automatic. Every push to `main` that touches `rust/` runs
[auto-release.yml](../.github/workflows/auto-release.yml), which sets the version in
`rust/Cargo.toml` and `Cargo.lock` to today's UTC date (`YYYY.M.D`, with `-2`, `-3`, ... added for
later releases the same day), commits it as `chore: release vX`, tags it, and then runs
[build.yml](../.github/workflows/build.yml). That builds native binaries for Linux, Windows and
macOS and attaches them to a GitHub Release. Don't bump the version or push tags by hand.
