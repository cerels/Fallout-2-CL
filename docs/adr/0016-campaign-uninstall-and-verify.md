# Campaign uninstall and verify: a size manifest, saves kept by default

Until now only RPU could be removed from inside the launcher, and nothing could tell a player
whether a campaign's files were still whole after a cut-off download, an antivirus quarantine
or a stray delete. The Campaigns page now has "Verify install" and "Uninstall…" on every
installed campaign. Both live in `backend::campaign_files`, which never downloads anything:
repairing a campaign just runs its existing installer again.

Decision:

- **Record a file list at install time.** After a campaign's installer succeeds, the launcher
  writes `<campaign root>/.f2launcher-files.json`, mapping each installed file (relative path)
  to its size. For a total conversion that's everything in its subfolder except saves
  (`data/SAVEGAME`), `mods/`, `backup/`, settings and logs (`*.cfg`, `*.ini`, `*.log`), which
  change while playing. For CE, whose root is the player's own Fallout 2 folder, it's only the
  files CE's installer adds (the engine binary, `ce.dat` and its state file). The list is
  written by the Campaigns page's install job, not inside each `*_install.rs`, so the installers
  stay untouched.
- **Verify checks sizes and DAT structure, not hashes.** Every listed file must exist with its
  recorded size, the engine binary must exist, and every `*.dat` in the campaign root must be
  a whole DAT2 archive (`dat::check_dat`: footer size matches the file, the directory parses,
  every entry lies inside the file). A truncated download, the real failure, fails all of these.
  Hashing several GB would take minutes per click and catch little more. Installs from before
  this change have no list, so they get only the engine and archive checks until their next
  install or update.
- **Repair = reinstall.** Missing or damaged files that came from an installer are offered for
  repair, which re-runs that installer (the installers overwrite in place and never wipe the
  folder, so saves survive). Under CE, the player's own `master.dat`/`critter.dat` are reported
  as unrepairable, with a pointer to Steam's or GOG's own integrity check.
- **Uninstall keeps saves.** Uninstalling a total conversion deletes its subfolder except
  `data/SAVEGAME`, when it holds any saves, so reinstalling picks them back up; the
  confirmation says how many saves there are and where they stay. With no saves the whole
  subfolder goes. Uninstalling CE removes only the engine files CE's installer added, never
  the vanilla game, its saves, RPU or mods. If the campaign being removed is the active one,
  the launcher switches to another installed campaign first, so no pending settings save can
  recreate files in the folder being deleted.

## Considered Options

- **Hash every file (SHA-256) in the manifest**: rejected for now. Slow on every verify and on
  every install, for a failure mode (same size, different bytes) that downloads don't produce.
- **Use a checksum list from each upstream release**: rejected. It would tie verify to four
  release pages' conventions, and the installers don't rely on any such file today.
- **Delete saves along with the campaign**: rejected as the default. Saves are the one thing a
  player can't download again; leaving a small folder behind is the cheaper mistake. A player
  who wants them gone is told where they are.
- **Write the manifest inside each installer**: rejected to keep the installers focused on
  download-and-unpack, and because other work changes them often.

## Consequences

- Each campaign root gains one more dotfile, `.f2launcher-files.json`.
- Et Tu's Fallout 1 extraction can rewrite installed files, so after a successful extraction
  the recorded sizes of files still present are refreshed (`refresh_manifest_sizes`); files
  extraction adds are not tracked.
- Deleting a regular mod or changing settings never shows up as damage, since `mods/` and
  settings files aren't tracked.
- Repairing Sonora or Nevada can put their `fallout2.cfg` back to the release's defaults, as
  an update already does; the repair confirmation says so.
