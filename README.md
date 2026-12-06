# Fallout 2 Launcher

A single launcher for [fallout2-ce](https://github.com/fallout2-ce/fallout2-ce) and the total
conversions built on the same engine: [Fallout et Tu](https://github.com/rotators/Fo1in2),
[Fallout: Sonora](https://github.com/cambragol/Fallout-Sonora-English), and
[Fallout 2: Nevada](https://github.com/HogLord69/fallout-english-localization), plus the
[Restoration Project](https://github.com/BGforgeNet/Fallout2_Restoration_Project) and the regular
mods people actually run alongside them.

![Campaigns page](docs/screenshots/campaigns.png)

<details>
<summary>More screenshots (Play, Settings, Mods)</summary>

![Play page](docs/screenshots/play.png)
![A settings page](docs/screenshots/settings.png)
![Mods page](docs/screenshots/mods.png)

</details>

## Why this exists

Playing one of the classic Fallout games properly today means hand-editing `fallout2.cfg`,
hunting down a `game#patch.cfg` key by trial and error, or digging through a mod's `.ini` for the
one setting you actually wanted to change, and that's before you've figured out which total
conversion needs which installer, or untangled your save folder from your settings folder.

This launcher is meant to be the one place that handles all of it: pick a game, configure it with
real labeled controls instead of raw config text, manage your mods and saves, and press Play.

## What it does

- One launcher, every campaign. CE, Et Tu, Sonora and Nevada each get their own settings, mods and
  saves, kept fully independent. Switch between them with one click on the sidebar badge, and the
  launcher remembers the last one you played. (Olympus 2207 isn't supported yet; see
  [docs/adr/0002-olympus-not-supported.md](docs/adr/0002-olympus-not-supported.md).) Once
  installed, each campaign (and CE itself) gets a "Check for updates" button on the Campaigns page,
  plus "Verify install", which finds missing or damaged files and offers to repair them, and
  "Uninstall", which keeps your saves so a later reinstall picks them back up (see
  [docs/adr/0016-campaign-uninstall-and-verify.md](docs/adr/0016-campaign-uninstall-and-verify.md)).
  Installs and updates are all or nothing: a failed or interrupted download never leaves a
  half-installed campaign behind, and updating keeps your saves and settings.
- Tells you when it's out of date, too. The sidebar swaps its version number for an
  "Update" button the moment a newer launcher release exists - it opens the releases page, never
  downloads or replaces itself automatically (see
  [docs/adr/0012-launcher-self-update-notify-only.md](docs/adr/0012-launcher-self-update-notify-only.md)).
- Every setting, as an actual control. Switches, dropdowns, sliders, key capture, resolution
  pickers: anything that used to mean editing a config file by hand. Changed-from-default values
  are marked, search finds a setting by name, and one click resets it. The Restoration Project
  lives on its own tab inside the CE campaign, since it's an overlay for CE rather than a separate
  game.
- A real save picker. Thumbnails, character name, location, in-game date. Continue your most
  recent save, jump to a specific one, or start at the main menu. No more guessing which `SLOT03`
  is the right one. Back up, export as a .zip, or delete any save from the same page; deleting asks
  first and keeps a copy in `backup/launcher/saves/`.
- Mods, managed. Enable, disable and reorder your load order. Mods the launcher knows about (the
  ones `fallout2-ce` itself explicitly supports) show up with one-click Download, and later Update
  or Delete, even before you have them installed. Disabling a mod keeps it on disk (it's commented
  out, not deleted), so turning it back on doesn't mean reinstalling.
- Installs the engine for you, not run on it. The launcher doesn't do anything with a vanilla
  Fallout 2 install except offer to fix it: point it at one and pressing Play offers to download
  and install `fallout2-ce` first, no separate step. Once that's done, you're on CE like everyone
  else.
- Steam, done right. The Launcher page shows the exact Launch Options line for your OS with a
  Copy button, a second line for routing *Fallout 1's* own Steam entry straight into Et Tu, and an
  "Add to Steam" button for Sonora and Nevada, which don't have Steam entries of their own.
- Works from the couch. Every control can be reached with the keyboard (arrow keys move, Enter
  picks, Esc backs out, F5 plays) or a gamepad, so it's comfortable on a Steam Deck: the D-pad
  moves, A selects, B backs out, the bumpers switch pages and Start launches the game.
- Won't wreck your configs. Only the lines that actually change get rewritten, so your comments
  and formatting survive, and the first save of every session backs up the originals to
  `backup/launcher/`.

## Install

Grab `f2launcher` (Linux), `f2launcher-macos` (macOS) or `f2launcher.exe` (Windows) from
[the Releases page](../../releases/latest) and drop it straight into your game folder:

```
Fallout 2/
├── fallout2-ce
├── fallout2.cfg
├── mods/
└── f2launcher          ← just this one file (chmod +x on Linux/macOS)
```

That's it. No install step, nothing to unzip. If `fallout2-ce` isn't there yet, press **Play** and
the launcher downloads and installs it for you. On macOS that means mounting fallout2-ce's `.dmg`
and copying `Fallout II Community Edition.app` into the game folder, so there's nothing to drag
across by hand.

**Steam:** open the game's Properties → General → Launch Options and set it to

```
"/path/to/Fallout 2/f2launcher" # %command%
```

The `#` stops Steam from also starting the original game, and pressing **Play** replaces the
launcher process with the real game so Steam keeps tracking play time normally. The Launcher page
inside the app shows this exact line with your real path already filled in, plus a Copy button, so
you shouldn't need to type it by hand.

> On Windows this is **unverified**: `cmd.exe` has no equivalent to the `#` trick above, so Steam
> may end up running both the launcher and the game in sequence instead of replacing one with the
> other. If you can confirm how this behaves (or how to fix it) on a real Windows+Steam setup,
> please open an issue.

## A quick tour

- Campaigns: the page to install Et Tu, Sonora, Nevada, or RPU for the first time, each shown
  with its own cover art. The sidebar badge above it is the quick-switcher between whichever
  campaigns you already have installed.
- Settings pages: one tab per settings area (Display, Interface, Gameplay, Combat Balance, Audio,
  and one per installed mod that ships its own settings). Use the search box in the sidebar if you
  know roughly what you're looking for but not which tab it's on; it shows how many matches each
  page has.
- Mods: your numbered load order with up/down buttons to reorder it, plus the catalog of mods the launcher can fetch and
  install directly.
- Play: your save picker (with back up, export and delete). The launch bar along the bottom of
  every page shows exactly what pressing Play will start.

## Command-line options

Mostly useful for setting up more than one Steam entry pointed at the same install (e.g. forcing
a specific campaign from a different game's Steam entry):

| Option | Effect |
|---|---|
| `--ui` | Always show the launcher window |
| `--no-ui` | Skip the window and start the game directly |
| `--campaign=<id>` | Force a specific campaign for this launch (`ce`, `ettu`, `sonora`, `nevada`) |
| `--log` | Also write this session's diagnostics log to `launcher.log` next to the launcher |

Whether the window appears by default, and what happens when it's skipped, can also be set from
the launcher's own Launcher page. The flags above just override that for one launch.

## Reporting a bug

Open the launcher's **Launcher** page and use **Save log…** (or **Copy log**) in the
"Bug reports" card, then attach that to your report. It lists what the launcher did this session:
downloads, installs, errors, and how the game was started. Nothing is written to disk unless you
ask for it.

If the launcher closes before you can save the log, or the game won't start, run it once with
`--log`: it then writes `launcher.log` next to the launcher as it goes. If the launcher ever
crashes, a `launcher-crash.log` appears there too.

## Supported campaigns and mods

| Campaign | Source | Notes |
|---|---|---|
| CE | installed from your existing game copy | runs [fallout2-ce](https://github.com/fallout2-ce/fallout2-ce); a vanilla copy gets offered the CE install automatically |
| Fallout et Tu | [rotators/Fo1in2](https://github.com/rotators/Fo1in2) | installs into `Fallout1in2/` alongside your Fallout 2 copy |
| Fallout: Sonora | [cambragol/Fallout-Sonora-English](https://github.com/cambragol/Fallout-Sonora-English) | installs into `Sonora/` |
| Fallout 2: Nevada | [HogLord69/fallout-english-localization](https://github.com/HogLord69/fallout-english-localization) | installs into `Nevada/` |
| Restoration Project | [BGforgeNet/Fallout2_Restoration_Project](https://github.com/BGforgeNet/Fallout2_Restoration_Project) | a content overlay for CE, not a separate campaign, with its own tab inside CE's menu |

Cover art on each campaign's card is that campaign's own official promotional artwork, not
something this project drew.

Regular mods with one-click install from the Mods page today: Unofficial Patch, NPC Armor, Party
Orders, FO2Tweaks, the High Resolution Patch and, for Et Tu, High Quality Music. sfall's mod
settings also get a full settings page the moment you install them yourself. Any other mod still
gets a usable settings tab generated from its `.ini` file automatically.

## For mod authors and contributors

- [docs/writing-mod-schemas.md](docs/writing-mod-schemas.md): give your mod a proper settings
  page instead of (or in addition to) the auto-generated one.
- [docs/building-from-source.md](docs/building-from-source.md): build it yourself, run the tests,
  project layout, how releases are cut.
- [docs/adr/](docs/adr/) and [GLOSSARY.md](GLOSSARY.md): the design decisions behind specific
  choices (why campaigns live in subfolders, why RPU isn't a regular mod, why some settings sync
  across campaigns, ...) and the terms those decisions use.

## License

[MIT](LICENSE). The window is built with [Slint](https://slint.dev), used under its royalty-free
license.
