//! Backing up, exporting and deleting save slots (`data/SAVEGAME/SLOTnn/`). Lives apart from
//! `saves.rs`, which only reads save headers, so the code that changes files on disk is in
//! one place.
//!
//! A slot is a whole folder: `SAVE.DAT` plus one `.SAV` file per visited map and the automap.
//! Every operation here works on the folder, never on `SAVE.DAT` alone.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use super::paths::Paths;
use super::saves::SaveGame;

/// Where save backups go, under the launcher's usual backup folder:
/// `backup/launcher/saves/<stamp>/SLOTnn/`.
pub fn save_backup_root(paths: &Paths) -> PathBuf {
    paths.backup_dir().join("saves")
}

/// The slot folder a save was read from, after checking it really is a `SLOTnn` folder inside
/// the active campaign's `data/SAVEGAME`. Guards delete against ever being pointed elsewhere.
fn slot_dir(paths: &Paths, save: &SaveGame) -> Result<PathBuf, String> {
    let dir = save.path.parent().ok_or_else(|| format!("{} has no slot folder", save.path.display()))?;
    let savegame = paths.ci_path("data/SAVEGAME", None);
    let name = dir.file_name().map_or_default(|n| n.to_string_lossy().to_lowercase());
    if dir.parent() != Some(savegame.as_path()) || !name.starts_with("slot") || !dir.is_dir() {
        return Err(format!("{} isn't a save slot folder", dir.display()));
    }
    Ok(dir.to_path_buf())
}

/// The folder name a slot gets in backups and exports, e.g. `SLOT03`.
fn slot_folder_name(save: &SaveGame) -> String {
    format!("SLOT{:02}", save.slot)
}

/// Copies the save's whole slot folder to `backup/launcher/saves/<stamp>/SLOTnn/`. Returns
/// the folder it was copied to.
pub fn backup_save(paths: &Paths, save: &SaveGame, stamp: &str) -> Result<PathBuf, String> {
    let source = slot_dir(paths, save)?;
    let dest = save_backup_root(paths).join(stamp).join(slot_folder_name(save));
    if dest.exists() {
        return Err(format!("{} already exists", dest.display()));
    }
    copy_dir(&source, &dest).map_err(|e| format!("Couldn't copy {} to {}: {e}", source.display(), dest.display()))?;
    Ok(dest)
}

/// Writes the save's whole slot folder into a zip at `dest`, under a `SLOTnn/` folder, so it
/// can be unzipped straight into another install's `data/SAVEGAME/`.
pub fn export_save(paths: &Paths, save: &SaveGame, dest: &Path) -> Result<(), String> {
    let source = slot_dir(paths, save)?;
    let file = File::create(dest).map_err(|e| format!("Couldn't create {}: {e}", dest.display()))?;
    let mut writer = zip::ZipWriter::new(file);
    let prefix = slot_folder_name(save);
    add_dir_to_zip(&mut writer, &source, &prefix).map_err(|e| format!("Couldn't write {}: {e}", dest.display()))?;
    writer.finish().map_err(|e| format!("Couldn't write {}: {e}", dest.display()))?;
    Ok(())
}

/// Backs the save up (see `backup_save`), then removes its slot folder. The backup comes
/// first so a mistaken delete can always be undone by copying the folder back. Returns the
/// backup folder.
pub fn delete_save(paths: &Paths, save: &SaveGame, stamp: &str) -> Result<PathBuf, String> {
    let source = slot_dir(paths, save)?;
    let backup = backup_save(paths, save, stamp)?;
    std::fs::remove_dir_all(&source).map_err(|e| format!("Couldn't delete {}: {e}", source.display()))?;
    Ok(backup)
}

/// The file name the export dialog suggests, e.g. `Hero-slot03.zip`. Keeps only characters
/// that are safe in a file name on every OS.
pub fn suggested_export_name(save: &SaveGame) -> String {
    let cleaned: String =
        save.name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let cleaned = cleaned.trim_matches('_');
    let base = if cleaned.is_empty() { "save" } else { cleaned };
    format!("{base}-slot{:02}.zip", save.slot)
}

fn copy_dir(source: &Path, dest: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn add_dir_to_zip(writer: &mut zip::ZipWriter<File>, dir: &Path, prefix: &str) -> io::Result<()> {
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            writer.add_directory(name.clone(), options).map_err(io::Error::other)?;
            add_dir_to_zip(writer, &entry.path(), &name)?;
        } else {
            writer.start_file(name, options).map_err(io::Error::other)?;
            let mut file = File::open(entry.path())?;
            io::copy(&mut file, writer)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::saves::read_saves;
    use std::io::Read;

    /// A minimal slot folder `read_saves` accepts: a header-only `SAVE.DAT` plus a map file.
    fn write_slot(game_dir: &Path, folder: &str, name: &str) -> PathBuf {
        let dir = game_dir.join("data").join("SAVEGAME").join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let mut head = vec![0u8; 131];
        head[..17].copy_from_slice(b"FALLOUT SAVE FILE");
        head[29..29 + name.len()].copy_from_slice(name.as_bytes());
        head[115..118].copy_from_slice(b"DEN");
        std::fs::write(dir.join("SAVE.DAT"), &head).unwrap();
        std::fs::write(dir.join("DENBUS1.SAV"), b"map state").unwrap();
        dir
    }

    fn only_save(paths: &Paths) -> SaveGame {
        let saves = read_saves(paths);
        assert_eq!(saves.len(), 1);
        saves[0].clone()
    }

    #[test]
    fn backup_copies_the_whole_slot_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        let slot = write_slot(tmp.path(), "slot03", "Hero");
        let save = only_save(&paths);

        let dest = backup_save(&paths, &save, "20261206-120000").unwrap();

        assert_eq!(dest, save_backup_root(&paths).join("20261206-120000").join("SLOT03"));
        assert_eq!(std::fs::read(dest.join("DENBUS1.SAV")).unwrap(), b"map state");
        assert!(dest.join("SAVE.DAT").is_file());
        assert!(slot.join("SAVE.DAT").is_file(), "backing up must leave the original in place");
    }

    #[test]
    fn backup_refuses_to_overwrite_an_existing_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        write_slot(tmp.path(), "slot01", "Hero");
        let save = only_save(&paths);

        backup_save(&paths, &save, "same").unwrap();
        assert!(backup_save(&paths, &save, "same").is_err());
    }

    #[test]
    fn delete_backs_up_then_removes_the_slot() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        let slot = write_slot(tmp.path(), "SLOT02", "Hero");
        let save = only_save(&paths);

        let backup = delete_save(&paths, &save, "stamp").unwrap();

        assert!(!slot.exists());
        assert!(backup.join("SAVE.DAT").is_file());
        assert_eq!(read_saves(&paths), vec![]);
    }

    #[test]
    fn delete_refuses_a_save_outside_the_savegame_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        write_slot(tmp.path(), "slot01", "Hero");
        let mut save = only_save(&paths);
        let elsewhere = tmp.path().join("elsewhere").join("slot01");
        std::fs::create_dir_all(&elsewhere).unwrap();
        save.path = elsewhere.join("SAVE.DAT");

        assert!(delete_save(&paths, &save, "stamp").is_err());
        assert!(elsewhere.exists());
    }

    #[test]
    fn export_writes_a_zip_with_a_slot_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        write_slot(tmp.path(), "slot7", "Hero");
        let save = only_save(&paths);
        let zip_path = tmp.path().join("out.zip");

        export_save(&paths, &save, &zip_path).unwrap();

        let mut archive = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<String> = archive.file_names().map(str::to_string).collect();
        names.sort();
        assert_eq!(names, vec!["SLOT07/DENBUS1.SAV", "SLOT07/SAVE.DAT"]);
        let mut contents = String::new();
        archive.by_name("SLOT07/DENBUS1.SAV").unwrap().read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "map state");
    }

    #[test]
    fn suggested_export_name_keeps_only_safe_characters() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        write_slot(tmp.path(), "slot3", "Big Al/2");
        let mut save = only_save(&paths);
        assert_eq!(suggested_export_name(&save), "Big_Al_2-slot03.zip");

        save.name = "???".to_string();
        assert_eq!(suggested_export_name(&save), "save-slot03.zip");
    }
}
