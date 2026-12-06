//! Downloading and extracting an install somewhere out of the way first, and only moving it
//! into place once every step has worked, so a failed or cancelled install never leaves a
//! half-written campaign or mod behind.
//!
//! The flow every installer follows:
//! 1. `download` streams the release to a hidden `.part` file in the launcher folder (not the
//!    system temp folder, which on Linux is often a small in-memory tmpfs).
//! 2. The installer extracts it into a hidden staging folder from `new_staging_dir`, next to
//!    where it will end up so the final move is a cheap rename on the same disk.
//! 3. `commit` moves the staged files into place: one folder rename for a fresh install, or
//!    file by file over an existing one (an update), keeping saves and anything else the
//!    release doesn't ship.
//!
//! Both temporary paths are `TempPath`s, which delete themselves when dropped, so every early
//! `?` return cleans up after itself.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::paths::Paths;

/// A temporary file or folder that is deleted when this value is dropped.
pub struct TempPath {
    path: PathBuf,
}

impl TempPath {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Open the file for reading, e.g. to hand a downloaded archive to `zip::ZipArchive`.
    pub fn open(&self) -> Result<std::fs::File, String> {
        std::fs::File::open(&self.path).map_err(|e| format!("Couldn't open {}: {e}", self.path.display()))
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if self.path.is_dir() {
            let _ = std::fs::remove_dir_all(&self.path);
        } else if self.path.exists() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Gives each download in this run its own file name, so two installs running at once (e.g.
/// two campaigns that both fetch the CE engine) never write to the same file.
static NEXT_DOWNLOAD: AtomicU32 = AtomicU32::new(0);

/// Download `url` to a temporary file in the launcher folder. `label` only makes the file
/// name recognizable (e.g. "sonora"). The file is deleted when the returned value is dropped,
/// including when the download itself fails partway.
pub fn download(paths: &Paths, url: &str, label: &str) -> Result<TempPath, String> {
    let n = NEXT_DOWNLOAD.fetch_add(1, Ordering::Relaxed);
    let name = format!(".f2launcher-download-{label}-{}-{n}.part", std::process::id());
    let file = TempPath { path: paths.launcher_dir().join(name) };
    super::http::download_to_file(url, &file.path, super::http::DOWNLOAD_STALL_TIMEOUT)?;
    Ok(file)
}

/// A fresh, empty staging folder in the launcher folder, named after `label` (e.g. "sonora").
/// A leftover one from a run that crashed is cleared first. Deleted when dropped.
pub fn new_staging_dir(paths: &Paths, label: &str) -> Result<TempPath, String> {
    let dir = TempPath { path: paths.launcher_dir().join(format!(".f2launcher-staging-{label}")) };
    if dir.path.exists() {
        std::fs::remove_dir_all(&dir.path)
            .map_err(|e| format!("Couldn't clear the old staging folder {}: {e}", dir.path.display()))?;
    }
    std::fs::create_dir_all(&dir.path)
        .map_err(|e| format!("Couldn't create the staging folder {}: {e}", dir.path.display()))?;
    Ok(dir)
}

/// Move everything in `staged` into `target`. If `target` doesn't exist yet this is a single
/// folder rename. Otherwise each staged file replaces the file at the same relative path in
/// `target`, matched case-insensitively like the rest of the launcher (see `Paths::ci_path`),
/// and files `target` has that the stage doesn't (saves, settings) are left alone.
pub fn commit(paths: &Paths, staged: &Path, target: &Path) -> Result<(), String> {
    if !target.exists() {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if std::fs::rename(staged, target).is_ok() {
            return Ok(());
        }
        // The rename can fail if the two sit on different disks; moving file by file still works.
    }
    merge_dir(paths, staged, target, "")
}

/// Move every file under `dir` (which is `rel` below the staging folder) into `target`.
fn merge_dir(paths: &Paths, dir: &Path, target: &Path, rel: &str) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        let src = entry.path();
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            merge_dir(paths, &src, target, &child_rel)?;
            continue;
        }
        let dest = paths.ci_path(&child_rel, Some(target));
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        move_file(&src, &dest)?;
    }
    Ok(())
}

/// Rename `src` to `dest`, replacing `dest` if it exists. Falls back to copy-then-delete when
/// a rename isn't possible (different disks).
pub fn move_file(src: &Path, dest: &Path) -> Result<(), String> {
    if std::fs::rename(src, dest).is_ok() {
        return Ok(());
    }
    std::fs::copy(src, dest).map_err(|e| format!("Couldn't write {}: {e}", dest.display()))?;
    let _ = std::fs::remove_file(src);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_path_deletes_a_file_or_folder_when_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("x.part");
        std::fs::write(&file, b"x").unwrap();
        drop(TempPath { path: file.clone() });
        assert!(!file.exists());

        let dir = tmp.path().join("stage");
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a").join("b.dat"), b"x").unwrap();
        drop(TempPath { path: dir.clone() });
        assert!(!dir.exists());
    }

    #[test]
    fn new_staging_dir_clears_a_leftover_from_a_crashed_run() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        let leftover = tmp.path().join(".f2launcher-staging-sonora");
        std::fs::create_dir_all(&leftover).unwrap();
        std::fs::write(leftover.join("stale.dat"), b"old").unwrap();

        let stage = new_staging_dir(&paths, "sonora").unwrap();
        assert_eq!(stage.path(), leftover);
        assert!(stage.path().is_dir());
        assert!(!leftover.join("stale.dat").exists());
        drop(stage);
        assert!(!leftover.exists());
    }

    #[test]
    fn download_leaves_no_partial_file_behind_when_the_connection_drops_midway() {
        use std::io::{Read, Write};
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        // Promises 100 bytes, sends 5, then hangs up.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhello");
            }
        });

        assert!(download(&paths, &format!("http://127.0.0.1:{port}/"), "ce").is_err());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn commit_renames_the_stage_into_place_for_a_fresh_install() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        let stage = new_staging_dir(&paths, "nevada").unwrap();
        std::fs::create_dir_all(stage.path().join("data")).unwrap();
        std::fs::write(stage.path().join("data").join("master.dat"), b"master").unwrap();
        let target = tmp.path().join("Nevada");

        commit(&paths, stage.path(), &target).unwrap();

        assert_eq!(std::fs::read(target.join("data").join("master.dat")).unwrap(), b"master");
        drop(stage);
        assert!(target.join("data").join("master.dat").is_file());
    }

    #[test]
    fn commit_over_an_existing_install_replaces_files_and_keeps_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        let target = tmp.path().join("Sonora");
        std::fs::create_dir_all(target.join("Data")).unwrap();
        std::fs::create_dir_all(target.join("data_saves")).unwrap();
        std::fs::write(target.join("Data").join("master.dat"), b"old").unwrap();
        std::fs::write(target.join("data_saves").join("slot01.sav"), b"my save").unwrap();

        let stage = new_staging_dir(&paths, "sonora").unwrap();
        std::fs::create_dir_all(stage.path().join("data")).unwrap();
        std::fs::write(stage.path().join("data").join("master.dat"), b"new").unwrap();
        std::fs::write(stage.path().join("sfall.dat"), b"sfall").unwrap();

        commit(&paths, stage.path(), &target).unwrap();

        // The existing `Data` folder is reused rather than a second `data` one being created
        // next to it on a case-sensitive disk.
        let master = paths.ci_path("data/master.dat", Some(&target));
        assert_eq!(std::fs::read(master).unwrap(), b"new");
        assert_eq!(std::fs::read(target.join("sfall.dat")).unwrap(), b"sfall");
        assert_eq!(std::fs::read(target.join("data_saves").join("slot01.sav")).unwrap(), b"my save");
        let data_folders = std::fs::read_dir(&target)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().eq_ignore_ascii_case("data"))
            .count();
        assert_eq!(data_folders, 1);
    }
}
