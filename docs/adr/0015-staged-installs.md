# Installs download to disk, extract into a staging folder, then move into place

Every installer (CE, Et Tu, Sonora, Nevada, RPU, catalog mods) used to download its whole release
into memory (`http::get_bytes` returned a `Vec<u8>`) and extract it straight into the live game
or campaign folder. That had three problems:

- Campaign releases are hundreds of MB, all held in RAM at once.
- A failure partway through (a dropped connection while fetching the engine, a full disk, a
  release whose layout changed) left a half-written campaign folder that looked installed.
- The hand-written zip extractors joined entry names onto the destination as-is, so an entry
  named `../../something` would have been written outside it ("zip slip").

We now follow one flow, implemented in `backend/staging.rs` and `backend/archive.rs`:

1. `staging::download` streams the release to a hidden `.part` file in the launcher folder.
2. The installer extracts it into a hidden `.f2launcher-staging-<id>` folder next to the
   destination. Every entry name goes through `archive::safe_entry_parts` first, which rejects
   `..` and drive-letter components; one bad entry rejects the whole archive before anything is
   written. Campaigns also fetch their CE engine into that same staging folder.
3. `staging::commit` moves the staged files into place: a single folder rename for a fresh
   install, or file by file (matched case-insensitively, like `Paths::ci_path`) over an existing
   install, leaving saves and other files the release doesn't ship alone.

Both temporary paths delete themselves when dropped, so any early error return cleans up.

## Considered Options

- **System temp folder** (`std::env::temp_dir`): rejected. On many Linux systems `/tmp` is an
  in-memory tmpfs, which brings back the RAM problem, and it's often a different disk, which
  turns the final rename into a full copy.
- **Swap the whole campaign folder on update** (rename old aside, rename new in, delete old):
  rejected. Campaign folders hold the player's saves and edited configs, which the release
  doesn't ship, so they'd have to be copied across, and getting that wrong loses saves.
- **Add the `tempfile` crate as a runtime dependency**: not needed. The launcher folder is the
  right place for the files anyway, and a small `Drop` guard covers cleanup (ADR 0005).

## Consequences

An install needs free disk space for the downloaded archive plus the extracted files while it
runs, roughly what the RAM used to hold. An update's final step is still file-by-file renames
over the existing install rather than one atomic swap, but those are fast and local, and
everything that can realistically fail (network, archive layout, engine fetch) happens before
it. If the launcher is killed mid-install, a hidden `.part` file or staging folder can be left
behind; the staging folder is cleared on the next install of the same thing.
