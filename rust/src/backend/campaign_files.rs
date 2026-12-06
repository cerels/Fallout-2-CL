//! A campaign's own files as a whole: recording which files an install put down, checking
//! them later ("Verify install"), and removing a campaign again ("Uninstall"). The
//! per-campaign `*_install.rs` modules only know how to download and unpack; this module
//! never downloads anything. Repair is simply running that campaign's installer again.
//! See `docs/adr/0015-campaign-uninstall-and-verify.md`.
//!
//! The file list (the "install manifest") lives in `<campaign root>/.f2launcher-files.json`
//! and maps each file's path, relative to the campaign root, to its size in bytes. Sizes,
//! not hashes: a truncated or half-written file is what actually goes wrong, and hashing a
//! few GB on every verify would take minutes.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use super::campaigns::Campaign;
use super::dat::check_dat;
use super::paths::Paths;

const MANIFEST_NAME: &str = ".f2launcher-files.json";
/// Files CE's installer drops into the Fallout 2 folder, on top of the player's own game.
const CE_EXTRA_FILES: &[&str] = &["ce.dat", ".f2launcher-ce.json"];
/// Folders under a total conversion's root that the player (or this launcher) changes after
/// installing, so they're left out of the manifest: saves, mods, and settings backups.
const UNTRACKED_DIRS: &[&str] = &["data/savegame", "mods", "backup"];
/// File types the game or launcher rewrite while playing (settings, logs), so a size change
/// there means nothing.
const UNTRACKED_EXTENSIONS: &[&str] = &["cfg", "ini", "log"];

fn manifest_path(paths: &Paths, campaign: &Campaign) -> PathBuf {
    campaign.root(paths).join(MANIFEST_NAME)
}

/// The recorded file list, or `None` for an install made before manifests existed.
pub fn load_manifest(paths: &Paths, campaign: &Campaign) -> Option<BTreeMap<String, u64>> {
    let text = std::fs::read_to_string(manifest_path(paths, campaign)).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_manifest(paths: &Paths, campaign: &Campaign, files: &BTreeMap<String, u64>) -> io::Result<()> {
    let json = serde_json::to_string_pretty(files).expect("a BTreeMap<String, u64> always serializes");
    std::fs::write(manifest_path(paths, campaign), json)
}

/// Record the files a fresh install put down, so a later verify can tell what's missing or
/// changed. Call right after an installer succeeds.
///
/// CE shares its root with the player's own Fallout 2 folder, so only CE's own engine
/// files are recorded there. A total conversion owns its whole subfolder, so everything in
/// it is recorded except saves, mods, backups and settings files.
pub fn record_manifest(paths: &Paths, campaign: &Campaign) -> io::Result<()> {
    let root = campaign.root(paths);
    let mut files = BTreeMap::new();
    if campaign.subdir.is_empty() {
        for name in campaign.bin_names.iter().chain(CE_EXTRA_FILES) {
            if let Ok(meta) = std::fs::metadata(root.join(name))
                && meta.is_file()
            {
                files.insert((*name).to_string(), meta.len());
            }
        }
    } else {
        collect_files(&root, "", &mut files)?;
    }
    save_manifest(paths, campaign, &files)
}

/// Update the recorded size of files that are still present, without adding new ones. For
/// a step after install that legitimately rewrites installed files, such as extracting
/// Fallout 1's data into Et Tu.
pub fn refresh_manifest_sizes(paths: &Paths, campaign: &Campaign) -> io::Result<()> {
    let Some(mut files) = load_manifest(paths, campaign) else { return Ok(()) };
    let root = campaign.root(paths);
    for (rel, size) in &mut files {
        if let Ok(meta) = std::fs::metadata(root.join(rel)) {
            *size = meta.len();
        }
    }
    save_manifest(paths, campaign, &files)
}

fn is_tracked(rel: &str) -> bool {
    let lower = rel.to_lowercase();
    let in_untracked_dir = UNTRACKED_DIRS.iter().any(|dir| lower == *dir || lower.starts_with(&format!("{dir}/")));
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    let extension = file_name.rsplit_once('.').map_or("", |(_, ext)| ext);
    !in_untracked_dir && !file_name.starts_with(".f2launcher") && !UNTRACKED_EXTENSIONS.contains(&extension)
}

fn collect_files(dir: &Path, rel_dir: &str, out: &mut BTreeMap<String, u64>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if rel_dir.is_empty() { name } else { format!("{rel_dir}/{name}") };
        if !is_tracked(&rel) {
            continue;
        }
        let meta = entry.metadata()?;
        if meta.is_dir() {
            collect_files(&entry.path(), &rel, out)?;
        } else if meta.is_file() {
            out.insert(rel, meta.len());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemKind {
    Missing,
    WrongSize { expected: u64, actual: u64 },
    DamagedArchive(String),
}

/// One thing "Verify install" found wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Relative to the campaign root.
    pub file: String,
    pub kind: ProblemKind,
    /// Whether re-running the campaign's installer would put this file back. False only for
    /// the player's own Fallout 2 game data under CE, which this launcher never downloads.
    pub repairable: bool,
}

impl Problem {
    pub fn describe(&self) -> String {
        match &self.kind {
            ProblemKind::Missing => format!("{} is missing", self.file),
            ProblemKind::WrongSize { expected, actual } => {
                format!("{} has the wrong size ({actual} bytes, expected {expected})", self.file)
            }
            ProblemKind::DamagedArchive(reason) => format!("{} is damaged: {reason}", self.file),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub problems: Vec<Problem>,
    /// How many files were looked at, for the "all good" message.
    pub files_checked: usize,
    /// False for an install made before manifests existed: only the engine and the game's
    /// archives could be checked.
    pub had_manifest: bool,
}

impl VerifyReport {
    pub fn any_repairable(&self) -> bool {
        self.problems.iter().any(|p| p.repairable)
    }
}

/// Look for missing or damaged files in an installed campaign. Read-only and offline.
pub fn verify(paths: &Paths, campaign: &Campaign) -> VerifyReport {
    let root = campaign.root(paths);
    let is_ce = campaign.subdir.is_empty();
    let mut problems = Vec::new();
    let mut files_checked = 0;

    if !campaign.bin_names.iter().any(|name| root.join(name).is_file()) {
        let file = campaign.bin_names.first().copied().unwrap_or("fallout2-ce").to_string();
        problems.push(Problem { file, kind: ProblemKind::Missing, repairable: true });
    }
    if is_ce {
        for name in ["master.dat", "critter.dat"] {
            files_checked += 1;
            if !paths.ci_path(name, Some(&root)).is_file() {
                problems.push(Problem { file: name.to_string(), kind: ProblemKind::Missing, repairable: false });
            }
        }
    }

    let manifest = load_manifest(paths, campaign);
    for (rel, expected) in manifest.iter().flatten() {
        files_checked += 1;
        let kind = match std::fs::metadata(root.join(rel)) {
            Ok(meta) if meta.len() == *expected => continue,
            Ok(meta) => ProblemKind::WrongSize { expected: *expected, actual: meta.len() },
            Err(_) => ProblemKind::Missing,
        };
        problems.push(Problem { file: rel.clone(), kind, repairable: true });
    }

    for (name, path) in root_dat_files(&root) {
        if problems.iter().any(|p| p.file.eq_ignore_ascii_case(&name)) {
            continue;
        }
        files_checked += 1;
        if let Err(reason) = check_dat(&path) {
            // Under CE only ce.dat is ours; master.dat and friends are the player's own game.
            let repairable = !is_ce || name.eq_ignore_ascii_case("ce.dat");
            problems.push(Problem { file: name, kind: ProblemKind::DamagedArchive(reason), repairable });
        }
    }

    VerifyReport { problems, files_checked, had_manifest: manifest.is_some() }
}

/// `*.dat` files directly in the campaign root (master.dat, critter.dat, patch000.dat,
/// ce.dat, ...), sorted by name. Mods' DATs live under `mods/` and aren't included.
fn root_dat_files(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dats: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(name, _)| name.to_lowercase().ends_with(".dat"))
        .collect();
    dats.sort();
    dats
}

/// The campaign's save folder (`data/SAVEGAME`, any case), if it exists.
pub fn saves_dir(paths: &Paths, campaign: &Campaign) -> Option<PathBuf> {
    let dir = paths.ci_path("data/SAVEGAME", Some(&campaign.root(paths)));
    dir.is_dir().then_some(dir)
}

/// How many save slots the campaign has, for the uninstall warning.
pub fn save_slot_count(paths: &Paths, campaign: &Campaign) -> usize {
    let Some(dir) = saves_dir(paths, campaign) else { return 0 };
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .filter(|e| e.path().is_dir() && e.file_name().to_string_lossy().to_lowercase().starts_with("slot"))
        .count()
}

/// What `uninstall` left behind on purpose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallResult {
    /// The save folder that was kept, if the campaign had saves.
    pub kept_saves: Option<PathBuf>,
}

/// Remove an installed campaign.
///
/// CE: removes only the engine files CE's installer added (the binary, `ce.dat` and its
/// state file). The player's own Fallout 2 game, saves, RPU and mods are untouched.
///
/// A total conversion: deletes its whole subfolder, except `data/SAVEGAME` when it holds
/// any saves, so reinstalling later picks them back up.
pub fn uninstall(paths: &Paths, campaign: &Campaign) -> Result<UninstallResult, String> {
    if campaign.subdir.is_empty() {
        uninstall_ce(paths, campaign)?;
        return Ok(UninstallResult { kept_saves: None });
    }
    let root = campaign.root(paths);
    if root == paths.launcher_dir() || !root.starts_with(paths.launcher_dir()) {
        return Err(format!("Refusing to delete {}: it isn't a campaign subfolder.", root.display()));
    }
    if !root.is_dir() {
        return Ok(UninstallResult { kept_saves: None });
    }

    let kept_saves = saves_dir(paths, campaign).filter(|_| save_slot_count(paths, campaign) > 0);
    let Some(saves) = kept_saves.clone() else {
        std::fs::remove_dir_all(&root).map_err(|e| format!("Couldn't delete {}: {e}", root.display()))?;
        return Ok(UninstallResult { kept_saves: None });
    };
    // Saves are at root/<data>/<SAVEGAME>: clear everything around that one path.
    let Some(data_dir) = saves.parent() else { return Err(format!("Unexpected save folder {}", saves.display())) };
    remove_children_except(&root, data_dir)?;
    remove_children_except(data_dir, &saves)?;
    Ok(UninstallResult { kept_saves })
}

fn uninstall_ce(paths: &Paths, campaign: &Campaign) -> Result<(), String> {
    let root = campaign.root(paths);
    let own_exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    for name in campaign.bin_names.iter().chain(CE_EXTRA_FILES).chain(&[MANIFEST_NAME]) {
        let path = root.join(name);
        if !path.is_file() {
            continue;
        }
        // Never delete the running launcher, should someone have renamed it to fallout2-ce.
        if own_exe.is_some() && path.canonicalize().ok() == own_exe {
            continue;
        }
        std::fs::remove_file(&path).map_err(|e| format!("Couldn't delete {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Delete every entry inside `dir` except `keep` (one of its direct children).
fn remove_children_except(dir: &Path, keep: &Path) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("Couldn't read {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        let result = if is_dir { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        result.map_err(|e| format!("Couldn't delete {}: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::campaigns::by_id;
    use crate::backend::dat::test_fixtures::build_dat;

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// A fake installed Sonora: engine, a game archive, a script, settings, a mod and a save.
    fn fake_sonora(tmp: &Path) -> (crate::backend::paths::SharedPaths, &'static Campaign) {
        let paths = Paths::new(tmp.to_path_buf());
        let root = tmp.join("Sonora");
        write(&root.join("fallout2-ce"), b"engine");
        write(&root.join("master.dat"), &build_dat(&[("a.txt", b"hello", false)]));
        write(&root.join("data/scripts/obj.int"), b"script");
        write(&root.join("fallout2.cfg"), b"[sound]\n");
        write(&root.join("mods/extra.dat"), b"mod");
        write(&root.join("data/SAVEGAME/SLOT01/SAVE.DAT"), b"save");
        (paths, by_id("sonora").unwrap())
    }

    fn fake_ce(tmp: &Path) -> (crate::backend::paths::SharedPaths, &'static Campaign) {
        let paths = Paths::new(tmp.to_path_buf());
        write(&tmp.join("fallout2-ce"), b"engine");
        write(&tmp.join("ce.dat"), &build_dat(&[("x.frm", b"art", false)]));
        write(&tmp.join(".f2launcher-ce.json"), b"{}");
        write(&tmp.join("master.dat"), &build_dat(&[("a.txt", b"hello", false)]));
        write(&tmp.join("critter.dat"), &build_dat(&[("b.txt", b"crit", false)]));
        write(&tmp.join("data/SAVEGAME/SLOT01/SAVE.DAT"), b"save");
        write(&tmp.join("mods/rpu.dat"), b"rpu");
        (paths, by_id("ce").unwrap())
    }

    #[test]
    fn manifest_for_a_total_conversion_skips_saves_mods_and_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        record_manifest(&paths, sonora).unwrap();
        let files: Vec<String> = load_manifest(&paths, sonora).unwrap().into_keys().collect();
        assert_eq!(files, vec!["data/scripts/obj.int", "fallout2-ce", "master.dat"]);
    }

    #[test]
    fn manifest_for_ce_only_lists_ces_own_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, ce) = fake_ce(tmp.path());
        record_manifest(&paths, ce).unwrap();
        let files: Vec<String> = load_manifest(&paths, ce).unwrap().into_keys().collect();
        assert_eq!(files, vec![".f2launcher-ce.json", "ce.dat", "fallout2-ce"]);
    }

    #[test]
    fn verify_finds_nothing_wrong_with_a_fresh_install() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        record_manifest(&paths, sonora).unwrap();
        let report = verify(&paths, sonora);
        assert_eq!(report.problems, Vec::new());
        assert!(report.had_manifest);
        assert_eq!(report.files_checked, 4); // 3 manifest entries + master.dat's archive check
    }

    #[test]
    fn verify_ignores_changed_settings_and_new_saves() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        record_manifest(&paths, sonora).unwrap();
        write(&tmp.path().join("Sonora/fallout2.cfg"), b"[sound]\nmusic_volume=10\n");
        write(&tmp.path().join("Sonora/data/SAVEGAME/SLOT02/SAVE.DAT"), b"another save");
        assert_eq!(verify(&paths, sonora).problems, Vec::new());
    }

    #[test]
    fn verify_reports_missing_and_resized_files_as_repairable() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        record_manifest(&paths, sonora).unwrap();
        std::fs::remove_file(tmp.path().join("Sonora/data/scripts/obj.int")).unwrap();
        write(&tmp.path().join("Sonora/fallout2-ce"), b"eng");

        let report = verify(&paths, sonora);
        assert_eq!(
            report.problems,
            vec![
                Problem { file: "data/scripts/obj.int".to_string(), kind: ProblemKind::Missing, repairable: true },
                Problem {
                    file: "fallout2-ce".to_string(),
                    kind: ProblemKind::WrongSize { expected: 6, actual: 3 },
                    repairable: true,
                },
            ]
        );
        assert!(report.any_repairable());
    }

    #[test]
    fn verify_catches_a_damaged_archive_even_without_a_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        let master = tmp.path().join("Sonora/master.dat");
        let bytes = std::fs::read(&master).unwrap();
        std::fs::write(&master, &bytes[..bytes.len() - 1]).unwrap();

        let report = verify(&paths, sonora);
        assert!(!report.had_manifest);
        assert_eq!(report.problems.len(), 1);
        assert_eq!(report.problems[0].file, "master.dat");
        assert!(matches!(report.problems[0].kind, ProblemKind::DamagedArchive(_)));
        assert!(report.problems[0].repairable);
    }

    #[test]
    fn verify_reports_a_missing_engine() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        std::fs::remove_file(tmp.path().join("Sonora/fallout2-ce")).unwrap();
        let report = verify(&paths, sonora);
        assert_eq!(report.problems[0].file, "fallout2-ce");
        assert_eq!(report.problems[0].kind, ProblemKind::Missing);
    }

    #[test]
    fn verify_marks_the_players_own_fallout2_data_as_not_repairable() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, ce) = fake_ce(tmp.path());
        record_manifest(&paths, ce).unwrap();
        std::fs::remove_file(tmp.path().join("critter.dat")).unwrap();
        std::fs::write(tmp.path().join("master.dat"), b"junk junk junk").unwrap();

        let report = verify(&paths, ce);
        let summary: Vec<(&str, bool)> = report.problems.iter().map(|p| (p.file.as_str(), p.repairable)).collect();
        assert_eq!(summary, vec![("critter.dat", false), ("master.dat", false)]);
        assert!(!report.any_repairable());
    }

    #[test]
    fn verify_marks_a_damaged_ce_dat_as_repairable() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, ce) = fake_ce(tmp.path());
        std::fs::write(tmp.path().join("ce.dat"), b"not a dat at all").unwrap();
        let report = verify(&paths, ce);
        assert_eq!(report.problems.len(), 1);
        assert_eq!(report.problems[0].file, "ce.dat");
        assert!(report.problems[0].repairable);
    }

    #[test]
    fn refresh_manifest_sizes_updates_existing_entries_only() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        record_manifest(&paths, sonora).unwrap();
        write(&tmp.path().join("Sonora/data/scripts/obj.int"), b"a longer script");
        write(&tmp.path().join("Sonora/data/new.txt"), b"new");
        refresh_manifest_sizes(&paths, sonora).unwrap();

        let manifest = load_manifest(&paths, sonora).unwrap();
        assert_eq!(manifest["data/scripts/obj.int"], 15);
        assert!(!manifest.contains_key("data/new.txt"));
    }

    #[test]
    fn uninstalling_a_total_conversion_keeps_only_its_saves() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        assert_eq!(save_slot_count(&paths, sonora), 1);

        let result = uninstall(&paths, sonora).unwrap();
        let saves = tmp.path().join("Sonora/data/SAVEGAME");
        assert_eq!(result.kept_saves, Some(saves.clone()));
        assert!(saves.join("SLOT01/SAVE.DAT").is_file());
        assert!(!sonora.is_installed(&paths));
        let mut left: Vec<String> = std::fs::read_dir(tmp.path().join("Sonora"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, vec!["data"]);
        assert_eq!(std::fs::read_dir(tmp.path().join("Sonora/data")).unwrap().count(), 1);
    }

    #[test]
    fn uninstalling_a_total_conversion_without_saves_removes_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, sonora) = fake_sonora(tmp.path());
        std::fs::remove_dir_all(tmp.path().join("Sonora/data/SAVEGAME/SLOT01")).unwrap();

        let result = uninstall(&paths, sonora).unwrap();
        assert_eq!(result.kept_saves, None);
        assert!(!tmp.path().join("Sonora").exists());
    }

    #[test]
    fn uninstalling_a_campaign_that_is_not_there_is_fine() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        assert_eq!(uninstall(&paths, by_id("nevada").unwrap()), Ok(UninstallResult { kept_saves: None }));
    }

    #[test]
    fn uninstalling_ce_removes_only_the_engine_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, ce) = fake_ce(tmp.path());
        record_manifest(&paths, ce).unwrap();

        uninstall(&paths, ce).unwrap();
        assert!(!ce.is_installed(&paths));
        for gone in ["fallout2-ce", "ce.dat", ".f2launcher-ce.json", MANIFEST_NAME] {
            assert!(!tmp.path().join(gone).exists(), "{gone}");
        }
        for kept in ["master.dat", "critter.dat", "data/SAVEGAME/SLOT01/SAVE.DAT", "mods/rpu.dat"] {
            assert!(tmp.path().join(kept).is_file(), "{kept}");
        }
    }

    #[test]
    fn is_tracked_skips_untracked_folders_and_settings_in_any_case() {
        assert!(is_tracked("data/scripts/obj.int"));
        assert!(is_tracked("data/savegame.txt"));
        assert!(!is_tracked("DATA/SAVEGAME/SLOT01/SAVE.DAT"));
        assert!(!is_tracked("Mods/foo.dat"));
        assert!(!is_tracked("ddraw.INI"));
        assert!(!is_tracked(".f2launcher-sonora.json"));
    }

    #[test]
    fn problems_describe_themselves() {
        let missing = Problem { file: "a.dat".to_string(), kind: ProblemKind::Missing, repairable: true };
        assert_eq!(missing.describe(), "a.dat is missing");
        let resized = Problem {
            file: "b".to_string(),
            kind: ProblemKind::WrongSize { expected: 10, actual: 4 },
            repairable: true,
        };
        assert_eq!(resized.describe(), "b has the wrong size (4 bytes, expected 10)");
    }
}
