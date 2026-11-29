# Diagnostics log: kept in memory, written to disk only on demand

Bug reports need more than "it didn't work": which URL a download failed on, the raw error
before `gui::errors::friendly` rewrote it, the exact command line the game was started with. Until
now `backend::log` only printed a handful of warnings to stderr, which on Windows (no console,
`windows_subsystem = "windows"`) nobody could ever see.

The launcher ships as a single bare binary dropped into the game folder, and we don't want it
quietly growing a log file for every player when almost none of them will ever file a report. So
`backend::log` now:

- **Always records, in memory only.** Every line (info, warnings, errors) goes into a capped
  buffer (`MAX_LINES`, oldest dropped first), plus a header of facts (version, OS, folders,
  arguments, active campaign). Nothing touches the disk.
- **Exports on demand.** The Launcher page's "Bug reports" card has "Save log…" (a save dialog)
  and "Copy log" (clipboard). That's the normal way a player gets a log to attach.
- **Streams to `launcher.log` with `--log`.** For the cases the in-memory buffer can't outlive:
  `--no-ui`, the game failing to start, the launcher closing unexpectedly. The file is replaced on
  each `--log` run, so it never grows across sessions.
- **Writes `launcher-crash.log` only on a crash**, from a panic hook (or when the window can't be
  created at all). If that file exists, it's exactly the one we want; normally it never does.

What gets logged: startup facts, campaign switches, every background job's start/stages/result
(with the raw error), every HTTP request and its status, Et Tu's `undat` output, every error
dialog the player saw, and how the game was started (and, on Windows, how it exited).

## Considered Options

- **Always-on log file next to the exe**: rejected - leaves a growing file behind for every
  player in exchange for helping the few who report bugs.
- **A logging crate (`log` + `env_logger`/`tracing`)**: rejected per
  `docs/adr/0005-boring-rust.md` - one small module with a `Mutex<VecDeque>` does everything
  needed here, without a date/time crate either (timestamps are computed in-module, UTC).

## Consequences

Nothing from inside the game is captured: on Unix the launcher `exec`s into it, and on Windows it
only waits for the exit code. A "Save log" made *after* the game started isn't possible either,
since the launcher window is gone by then - that's what `--log` is for.
