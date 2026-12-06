//! Installing Fallout 2 CE itself: detecting a vanilla game directory with no CE engine yet,
//! downloading the fallout2-ce/fallout2-ce fork's current build, and placing the engine
//! binary + ce.dat. Linux and Windows builds are archives we extract in memory. The macOS
//! build is a .dmg disk image holding an app bundle (with ce.dat inside it), so there we mount
//! it with `hdiutil`, copy the whole `.app` into the campaign root as `paths::CE_MAC_APP`, and
//! detach again. `paths::find_bin` then finds the executable inside that bundle.
//!
//! The fork ships a single continuously-overwritten prerelease (tag "continious", sic)
//! rather than versioned releases, so there's nothing to pin a version against - we just
//! record when the build we fetched was published, for display elsewhere in the launcher.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::log;
use super::paths::{self, Paths};

const CE_REPO: &str = "fallout2-ce/fallout2-ce";
const CE_RELEASE_TAG: &str = "continious";

#[derive(Debug, Clone, Copy, PartialEq)]
enum ArchiveKind {
    Tar,
    Zip,
    /// A macOS disk image with the app bundle in it; see `install_from_dmg`.
    Dmg,
}

struct CeAsset {
    file_name: &'static str,
    kind: ArchiveKind,
    /// The engine binary inside a Tar/Zip archive. Unused for Dmg, whose executable is
    /// whatever the app bundle's own `Info.plist` names.
    bin_name: &'static str,
}

/// True for an OS this module has a build for at all (Linux, Windows, macOS) - regardless of
/// whether this specific CPU architecture turns out to have one too. Mirrors Python's
/// two-layer check: `needs_ce_install` only looks at the OS, and a missing-architecture
/// build only surfaces later, as an error from `install_ce` itself.
fn os_has_any_build() -> bool {
    matches!(std::env::consts::OS, "linux" | "windows" | "macos")
}

/// (asset filename, archive kind, engine binary name inside it) for this OS/CPU, picked at
/// compile time from `std::env::consts` rather than Python's runtime `sys.platform`/
/// `platform.machine()` - CI already builds one binary per OS/arch natively (see
/// `.github/workflows/build.yml`), so there's no cross-platform detection left to do, only a
/// lookup.
fn asset_for_platform() -> Result<CeAsset, String> {
    use std::env::consts::{ARCH, OS};
    let asset = match (OS, ARCH) {
        ("linux", "x86_64") => {
            CeAsset { file_name: "fallout2-ce-linux-x64.tar.gz", kind: ArchiveKind::Tar, bin_name: "fallout2-ce" }
        }
        ("linux", "aarch64") => {
            CeAsset { file_name: "fallout2-ce-linux-arm64.tar.gz", kind: ArchiveKind::Tar, bin_name: "fallout2-ce" }
        }
        ("linux", "arm") => {
            CeAsset { file_name: "fallout2-ce-linux-armhf.tar.gz", kind: ArchiveKind::Tar, bin_name: "fallout2-ce" }
        }
        ("windows", "x86_64") => {
            CeAsset { file_name: "fallout2-ce-windows-x64.zip", kind: ArchiveKind::Zip, bin_name: "fallout2-ce.exe" }
        }
        ("windows", "x86") => {
            CeAsset { file_name: "fallout2-ce-windows-x86.zip", kind: ArchiveKind::Zip, bin_name: "fallout2-ce.exe" }
        }
        // One universal (Intel + Apple Silicon) build, so any Mac CPU gets the same image.
        ("macos", _) => CeAsset { file_name: "fallout2-ce-macos.dmg", kind: ArchiveKind::Dmg, bin_name: "fallout2-ce" },
        (os, arch) => return Err(format!("No Fallout 2 CE build available for this platform/CPU ({os}/{arch}).")),
    };
    Ok(asset)
}

fn ce_state_path(paths: &Paths) -> PathBuf {
    paths.game_dir().join(".f2launcher-ce.json")
}

/// What the launcher last installed: the release's publish time and asset name, for
/// display. Not needed for detection, which just checks `game_bin()` directly.
pub fn load_ce_state(paths: &Paths) -> BTreeMap<String, String> {
    std::fs::read_to_string(ce_state_path(paths)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save_ce_state(paths: &Paths, state: &BTreeMap<String, String>) -> io::Result<()> {
    let json = serde_json::to_string_pretty(state).expect("BTreeMap<String, String> always serializes");
    std::fs::write(ce_state_path(paths), json)
}

/// True if this is a real Fallout 2 game directory (has the original data files),
/// regardless of whether CE is installed yet.
pub fn looks_like_vanilla_install(paths: &Paths) -> bool {
    paths.ci_path("master.dat", None).is_file() && paths.ci_path("critter.dat", None).is_file()
}

/// True when this is a real game directory that's just missing the CE engine - the case
/// this module can offer to fix. Other platforms never need it here (no installer for them
/// yet), and an unrelated/empty folder is left to the normal "not found" error.
pub fn needs_ce_install(paths: &Paths) -> bool {
    os_has_any_build() && looks_like_vanilla_install(paths) && !paths.game_bin().is_file()
}

/// Pick the named asset and the release's `published_at` out of a GitHub "release by tag"
/// API response. Split out from `resolve_ce_download` so it's testable against a canned
/// JSON response, with no network access needed.
fn pick_ce_asset(body: &serde_json::Value, asset_name: &str) -> Result<(String, String, String), String> {
    let assets = body.get("assets").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    for a in &assets {
        if a.get("name").and_then(|v| v.as_str()) == Some(asset_name) {
            let url = a.get("browser_download_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let published_at = body.get("published_at").and_then(|v| v.as_str()).unwrap_or("").to_string();
            return Ok((url, asset_name.to_string(), published_at));
        }
    }
    Err(format!("No {asset_name} asset found in the latest fallout2-ce release."))
}

/// Return (url, `asset_filename`, `published_at`) for the current release build.
fn resolve_ce_download() -> Result<(String, String, String), String> {
    let asset = asset_for_platform()?;
    let api_url = format!("https://api.github.com/repos/{CE_REPO}/releases/tags/{CE_RELEASE_TAG}");
    let body = super::http::get_json(&api_url, Duration::from_secs(20))?;
    pick_ce_asset(&body, asset.file_name)
}

/// Latest build's `published_at` if it differs from the one we last installed, else `None`.
/// The fork ships one continuously-overwritten prerelease rather than discrete versions (see
/// this module's doc comment), so "newer" here means "a different publish timestamp", not a
/// different release tag - same baseline-on-first-check shape as every other campaign's
/// `check_for_update`, just keyed off `published_at` instead of a version string.
pub fn check_for_update(paths: &Paths) -> Option<String> {
    let (_, _, published_at) = resolve_ce_download().ok()?;
    let mut state = load_ce_state(paths);
    match state.get("published_at") {
        None => {
            state.insert("published_at".to_string(), published_at);
            let _ = save_ce_state(paths, &state);
            None
        }
        Some(baseline) if *baseline != published_at => Some(published_at),
        _ => None,
    }
}

/// Pull `wanted` top-level files (e.g. `{"ce.dat", "fallout2-ce.exe"}`) out of a release
/// archive that wraps everything in one directory, regardless of tar vs. zip. Split out from
/// `install_ce` so it's testable against synthetic in-memory archives.
fn extract_members(
    archive_bytes: &[u8],
    kind: ArchiveKind,
    wanted: &HashSet<&str>,
) -> Result<std::collections::HashMap<String, Vec<u8>>, String> {
    let mut found = std::collections::HashMap::new();
    match kind {
        ArchiveKind::Tar => {
            let gz = flate2::read::GzDecoder::new(archive_bytes);
            let mut archive = tar::Archive::new(gz);
            for entry in archive.entries().map_err(|e| e.to_string())? {
                let mut entry = entry.map_err(|e| e.to_string())?;
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                let path = entry.path().map_err(|e| e.to_string())?.into_owned();
                let parts: Vec<String> =
                    path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                if parts.len() == 2 && wanted.contains(parts[1].as_str()) {
                    let mut buf = Vec::new();
                    entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
                    found.insert(parts[1].clone(), buf);
                }
            }
        }
        ArchiveKind::Dmg => return Err("A disk image can't be extracted like an archive.".to_string()),
        ArchiveKind::Zip => {
            let mut zip = zip::ZipArchive::new(io::Cursor::new(archive_bytes)).map_err(|e| e.to_string())?;
            for i in 0..zip.len() {
                let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
                if file.is_dir() {
                    continue;
                }
                let parts: Vec<String> =
                    file.name().replace('\\', "/").split('/').filter(|p| !p.is_empty()).map(str::to_string).collect();
                if parts.len() == 2 && wanted.contains(parts[1].as_str()) {
                    let mut buf = Vec::new();
                    file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
                    found.insert(parts[1].clone(), buf);
                }
            }
        }
    }
    Ok(found)
}

/// Download and place the fallout2-ce binary + ce.dat (on macOS, the app bundle) in the
/// active campaign's root. Never touches any existing vanilla files - only adds CE's own.
pub fn install_ce(paths: &Paths, on_stage: &dyn Fn(&str)) -> Result<(), String> {
    let asset = asset_for_platform()?;
    let (url, filename, published_at) = resolve_ce_download()?;
    let bytes = super::http::get_bytes(&url, super::http::DOWNLOAD_STALL_TIMEOUT)?;
    on_stage("Installing\u{2026}");

    if asset.kind == ArchiveKind::Dmg {
        install_from_dmg(paths, &bytes)?;
    } else {
        install_from_archive(paths, &asset, &bytes)?;
    }

    let mut state = BTreeMap::new();
    state.insert("published_at".to_string(), published_at);
    state.insert("asset".to_string(), filename);
    save_ce_state(paths, &state).map_err(|e| e.to_string())
}

/// Linux/Windows: pull the binary and ce.dat out of the release archive into the root.
fn install_from_archive(paths: &Paths, asset: &CeAsset, bytes: &[u8]) -> Result<(), String> {
    let wanted: HashSet<&str> = [asset.bin_name, "ce.dat"].into_iter().collect();
    let members = extract_members(bytes, asset.kind, &wanted)?;
    let mut missing: Vec<&&str> = wanted.iter().filter(|w| !members.contains_key(**w)).collect();
    if !missing.is_empty() {
        missing.sort();
        let names: Vec<&str> = missing.into_iter().copied().collect();
        return Err(format!("Release archive is missing: {}", names.join(", ")));
    }
    for (name, data) in &members {
        std::fs::write(paths.game_dir().join(name), data).map_err(|e| e.to_string())?;
    }
    make_executable(&paths.game_dir().join(asset.bin_name)).map_err(|e| e.to_string())
}

/// macOS: save the disk image to a temp folder, mount it read-only there with `hdiutil`,
/// copy its app bundle into the root (`copy_app_from`), then always detach and clean up,
/// even when the copy failed.
fn install_from_dmg(paths: &Paths, dmg_bytes: &[u8]) -> Result<(), String> {
    let work = std::env::temp_dir().join(format!("f2launcher-ce-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let mount = work.join("mnt");
    std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    let dmg = work.join("fallout2-ce.dmg");
    std::fs::write(&dmg, dmg_bytes).map_err(|e| e.to_string())?;

    let attach_args = [
        OsStr::new("attach"),
        OsStr::new("-nobrowse"),
        OsStr::new("-noautoopen"),
        OsStr::new("-readonly"),
        OsStr::new("-mountpoint"),
        mount.as_os_str(),
        dmg.as_os_str(),
    ];
    if let Err(e) = run_tool("hdiutil", &attach_args) {
        let _ = std::fs::remove_dir_all(&work);
        return Err(format!("Couldn't open the fallout2-ce disk image: {e}"));
    }

    let copied = copy_app_from(&mount, &paths.game_dir());

    let detach = |extra: &[&OsStr]| {
        let mut args = vec![OsStr::new("detach")];
        args.extend_from_slice(extra);
        args.push(mount.as_os_str());
        run_tool("hdiutil", &args)
    };
    let detached = detach(&[]).or_else(|_| detach(&[OsStr::new("-force")]));
    match &detached {
        // Only once it's unmounted: before that, `mnt` is the disk image itself.
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&work);
        }
        Err(e) => {
            log::warning(format_args!("couldn't detach the fallout2-ce disk image at {}: {e}", mount.display()));
            let _ = std::fs::remove_file(&dmg);
        }
    }
    copied
}

/// Copy the `.app` found at the top of a mounted disk image into `dest_dir` as
/// `paths::CE_MAC_APP`, replacing any older copy, and put its `ce.dat` beside it too (the
/// game looks next to itself first, the same as on Linux/Windows). The new bundle is copied
/// under a temporary name and only swapped in once it's complete, so a failed copy leaves the
/// previous install working.
fn copy_app_from(mount: &Path, dest_dir: &Path) -> Result<(), String> {
    let mut apps: Vec<PathBuf> = std::fs::read_dir(mount)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.extension().is_some_and(|ext| ext == "app"))
        .collect();
    apps.sort();
    let Some(source) = apps.first() else {
        return Err("The fallout2-ce disk image has no app in it.".to_string());
    };

    let dest = dest_dir.join(paths::CE_MAC_APP);
    let staging = dest_dir.join(format!("{}.partial", paths::CE_MAC_APP));
    let _ = std::fs::remove_dir_all(&staging);
    copy_bundle(source, &staging)?;
    if paths::app_bundle_executable(&staging).is_none() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("{} has no game executable in it.", source.display()));
    }
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&staging, &dest).map_err(|e| e.to_string())?;

    let bundled_ce_dat = dest.join("Contents").join("Resources").join("ce.dat");
    if bundled_ce_dat.is_file() {
        std::fs::copy(&bundled_ce_dat, dest_dir.join("ce.dat")).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Copy a whole app bundle, keeping its symlinks, permissions and code signature intact.
/// `ditto` is Apple's own tool for exactly that; `cp -R` stands in where there's no `ditto`,
/// which only the tests on Linux ever reach.
fn copy_bundle(source: &Path, dest: &Path) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        run_tool("ditto", &[source.as_os_str(), dest.as_os_str()])
    } else {
        run_tool("cp", &[OsStr::new("-R"), source.as_os_str(), dest.as_os_str()])
    }
}

/// Run a command-line tool to completion, turning a failure into its own error output.
fn run_tool(program: &str, args: &[&OsStr]) -> Result<(), String> {
    let output = Command::new(program).args(args).output().map_err(|e| format!("couldn't run {program}: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(format!("{program} failed ({}): {stderr}", output.status))
}

/// Shared with the other installers that drop in a downloaded binary (`sonora_install`,
/// `nevada_install`, `rpu_install`).
#[cfg(unix)]
pub(crate) fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(perms.mode() | 0o111);
    std::fs::set_permissions(path, perms)
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "same signature as the Unix version, which can fail")]
pub(crate) fn make_executable(_path: &Path) -> io::Result<()> {
    Ok(()) // Windows has no executable bit to set.
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn needs_ce_install_is_false_for_an_unrelated_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        assert!(!needs_ce_install(&paths));
    }

    #[test]
    fn needs_ce_install_is_true_for_vanilla_without_ce_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        std::fs::write(tmp.path().join("master.dat"), b"x").unwrap();
        std::fs::write(tmp.path().join("critter.dat"), b"x").unwrap();
        assert_eq!(needs_ce_install(&paths), os_has_any_build());
    }

    #[test]
    fn needs_ce_install_is_false_once_the_binary_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        std::fs::write(tmp.path().join("master.dat"), b"x").unwrap();
        std::fs::write(tmp.path().join("critter.dat"), b"x").unwrap();
        std::fs::write(tmp.path().join("fallout2-ce"), b"x").unwrap();
        assert!(!needs_ce_install(&paths));
    }

    #[test]
    fn pick_ce_asset_finds_the_named_asset() {
        let body = serde_json::json!({
            "published_at": "2024-01-01T00:00:00Z",
            "assets": [
                {"name": "fallout2-ce-windows-x64.zip", "browser_download_url": "https://x/win.zip"},
                {"name": "fallout2-ce-linux-x64.tar.gz", "browser_download_url": "https://x/linux.tar.gz"},
            ]
        });
        let (url, name, published) = pick_ce_asset(&body, "fallout2-ce-linux-x64.tar.gz").unwrap();
        assert_eq!(url, "https://x/linux.tar.gz");
        assert_eq!(name, "fallout2-ce-linux-x64.tar.gz");
        assert_eq!(published, "2024-01-01T00:00:00Z");
    }

    #[test]
    fn pick_ce_asset_errors_when_the_asset_is_missing() {
        let body = serde_json::json!({ "assets": [] });
        assert!(pick_ce_asset(&body, "fallout2-ce-linux-x64.tar.gz").is_err());
    }

    fn build_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            for &(name, content) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_path(name).unwrap();
                header.set_size(content.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append(&header, content).unwrap();
            }
            builder.finish().unwrap();
        }
        let mut gz_bytes = Vec::new();
        {
            let mut encoder = flate2::write::GzEncoder::new(&mut gz_bytes, flate2::Compression::default());
            encoder.write_all(&tar_bytes).unwrap();
            encoder.finish().unwrap();
        }
        gz_bytes
    }

    #[test]
    fn extract_members_pulls_wanted_files_out_of_a_tar_gz() {
        let archive = build_tar_gz(&[
            ("fallout2-ce-linux-x64/fallout2-ce", b"binary bytes"),
            ("fallout2-ce-linux-x64/ce.dat", b"dat bytes"),
            ("fallout2-ce-linux-x64/README.md", b"ignored"),
        ]);
        let wanted: HashSet<&str> = ["fallout2-ce", "ce.dat"].into_iter().collect();
        let members = extract_members(&archive, ArchiveKind::Tar, &wanted).unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members["fallout2-ce"], b"binary bytes");
        assert_eq!(members["ce.dat"], b"dat bytes");
    }

    #[test]
    fn extract_members_pulls_wanted_files_out_of_a_zip() {
        let mut buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            writer.start_file("fallout2-ce-windows-x64/fallout2-ce.exe", opts).unwrap();
            writer.write_all(b"exe bytes").unwrap();
            writer.start_file("fallout2-ce-windows-x64/ce.dat", opts).unwrap();
            writer.write_all(b"dat bytes").unwrap();
            writer.finish().unwrap();
        }
        let wanted: HashSet<&str> = ["fallout2-ce.exe", "ce.dat"].into_iter().collect();
        let members = extract_members(&buf, ArchiveKind::Zip, &wanted).unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members["fallout2-ce.exe"], b"exe bytes");
    }

    #[test]
    fn extract_members_ignores_a_matching_name_at_the_wrong_depth() {
        // Only "<top-level-dir>/<name>" (exactly 2 path components) counts - a file
        // sitting deeper (or with no wrapping directory at all) must not match, even if
        // its basename is one of the wanted names.
        let archive = build_tar_gz(&[
            ("fallout2-ce", b"should not match: no wrapping directory"),
            ("fallout2-ce-linux-x64/nested/fallout2-ce", b"should not match: too deep"),
            ("fallout2-ce-linux-x64/ce.dat", b"this one matches"),
        ]);
        let wanted: HashSet<&str> = ["fallout2-ce", "ce.dat"].into_iter().collect();
        let members = extract_members(&archive, ArchiveKind::Tar, &wanted).unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members["ce.dat"], b"this one matches");
    }

    #[test]
    fn extract_members_returns_only_what_it_actually_found() {
        // install_ce()'s own "Release archive is missing: ..." error is computed from
        // comparing `wanted` against this map's keys, so it's important that a partial
        // match doesn't silently fabricate an entry for the missing file.
        let archive = build_tar_gz(&[("fallout2-ce-linux-x64/fallout2-ce", b"binary bytes")]);
        let wanted: HashSet<&str> = ["fallout2-ce", "ce.dat"].into_iter().collect();
        let members = extract_members(&archive, ArchiveKind::Tar, &wanted).unwrap();
        assert_eq!(members.len(), 1);
        assert!(!members.contains_key("ce.dat"));
    }

    #[test]
    fn extract_members_skips_a_directory_entry_even_if_it_matches_a_wanted_zip_name() {
        let mut buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            // A directory entry named exactly like a wanted file - must not be read as if
            // it were file content.
            writer.add_directory("fallout2-ce-windows-x64/ce.dat/", opts).unwrap();
            writer.finish().unwrap();
        }
        let wanted: HashSet<&str> = ["ce.dat"].into_iter().collect();
        let members = extract_members(&buf, ArchiveKind::Zip, &wanted).unwrap();
        assert!(members.is_empty());
    }

    #[test]
    fn asset_for_platform_errors_clearly_when_this_platform_has_no_build() {
        // CeAsset isn't Debug (no production code changes to add it just for a test), so
        // match explicitly rather than unwrap_err().
        match asset_for_platform() {
            Err(e) => assert!(e.contains("No Fallout 2 CE build available")),
            Ok(_) => assert!(os_has_any_build(), "got an asset on an OS with no build table entry"),
        }
    }

    /// A fake fallout2-ce app bundle in `dir`, laid out like the real release: the executable
    /// named by `Info.plist`, and ce.dat under `Resources`.
    fn fake_ce_app(dir: &Path, name: &str, exe_body: &[u8]) {
        let contents = dir.join(name).join("Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::create_dir_all(contents.join("Resources")).unwrap();
        std::fs::write(contents.join("MacOS").join("fallout2-ce"), exe_body).unwrap();
        std::fs::write(contents.join("Resources").join("ce.dat"), b"ce-dat").unwrap();
        let plist = "<dict><key>CFBundleExecutable</key><string>fallout2-ce</string></dict>";
        std::fs::write(contents.join("Info.plist"), plist).unwrap();
    }

    #[test]
    fn copy_app_from_installs_the_bundle_and_its_ce_dat() {
        let mount = tempfile::tempdir().unwrap();
        let game = tempfile::tempdir().unwrap();
        fake_ce_app(mount.path(), "Fallout II Community Edition.app", b"new");
        std::fs::create_dir_all(mount.path().join(".background")).unwrap();

        copy_app_from(mount.path(), game.path()).unwrap();

        let paths = Paths::new(game.path().to_path_buf());
        let exe = game.path().join(paths::CE_MAC_APP).join("Contents").join("MacOS").join("fallout2-ce");
        assert_eq!(paths.game_bin(), exe);
        assert_eq!(std::fs::read(game.path().join("ce.dat")).unwrap(), b"ce-dat");
        assert!(!game.path().join(format!("{}.partial", paths::CE_MAC_APP)).exists());
    }

    #[test]
    fn copy_app_from_replaces_an_older_bundle_under_any_source_name() {
        let mount = tempfile::tempdir().unwrap();
        let game = tempfile::tempdir().unwrap();
        fake_ce_app(game.path(), paths::CE_MAC_APP, b"old");
        std::fs::write(game.path().join(paths::CE_MAC_APP).join("stale-file"), b"").unwrap();
        fake_ce_app(mount.path(), "Renamed Upstream.app", b"new");

        copy_app_from(mount.path(), game.path()).unwrap();

        let app = game.path().join(paths::CE_MAC_APP);
        assert_eq!(std::fs::read(app.join("Contents").join("MacOS").join("fallout2-ce")).unwrap(), b"new");
        assert!(!app.join("stale-file").exists(), "old bundle is replaced, not merged into");
    }

    #[test]
    fn copy_app_from_errors_and_leaves_the_old_install_when_the_image_has_no_app() {
        let mount = tempfile::tempdir().unwrap();
        let game = tempfile::tempdir().unwrap();
        fake_ce_app(game.path(), paths::CE_MAC_APP, b"old");

        let err = copy_app_from(mount.path(), game.path()).unwrap_err();

        assert!(err.contains("no app"), "{err}");
        assert!(Paths::new(game.path().to_path_buf()).game_bin().is_file());
    }

    #[test]
    fn copy_app_from_rejects_a_bundle_without_an_executable() {
        let mount = tempfile::tempdir().unwrap();
        let game = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(mount.path().join("Empty.app").join("Contents")).unwrap();

        let err = copy_app_from(mount.path(), game.path()).unwrap_err();

        assert!(err.contains("no game executable"), "{err}");
        assert!(!game.path().join(paths::CE_MAC_APP).exists());
        assert!(!game.path().join(format!("{}.partial", paths::CE_MAC_APP)).exists());
    }

    /// The real thing, end to end: build a disk image with `hdiutil`, then mount, copy and
    /// detach it the way an install does. Only macOS has `hdiutil`; CI runs this there.
    #[cfg(target_os = "macos")]
    #[test]
    fn install_from_dmg_mounts_copies_and_detaches_a_real_disk_image() {
        let src = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let game = tempfile::tempdir().unwrap();
        fake_ce_app(src.path(), "Fallout II Community Edition.app", b"engine");
        let dmg = out.path().join("test.dmg");
        let create = [
            OsStr::new("create"),
            OsStr::new("-volname"),
            OsStr::new("F2 Launcher Test"),
            OsStr::new("-srcfolder"),
            src.path().as_os_str(),
            OsStr::new("-format"),
            OsStr::new("UDZO"),
            dmg.as_os_str(),
        ];
        run_tool("hdiutil", &create).unwrap();
        let paths = Paths::new(game.path().to_path_buf());

        install_from_dmg(&paths, &std::fs::read(&dmg).unwrap()).unwrap();

        assert_eq!(std::fs::read(paths.game_bin()).unwrap(), b"engine");
        assert_eq!(std::fs::read(game.path().join("ce.dat")).unwrap(), b"ce-dat");
        let work = std::env::temp_dir().join(format!("f2launcher-ce-{}", std::process::id()));
        assert!(!work.exists(), "the image is detached and its temp folder removed");
    }

    #[cfg(unix)]
    #[test]
    fn make_executable_sets_the_executable_bits() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("fallout2-ce");
        std::fs::write(&path, b"binary").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        make_executable(&path).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111);
    }

    #[test]
    fn ce_state_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::new(tmp.path().to_path_buf());
        assert!(load_ce_state(&paths).is_empty());

        let mut state = BTreeMap::new();
        state.insert("published_at".to_string(), "2024-01-01T00:00:00Z".to_string());
        state.insert("asset".to_string(), "fallout2-ce-linux-x64.tar.gz".to_string());
        save_ce_state(&paths, &state).unwrap();
        assert_eq!(load_ce_state(&paths), state);
    }
}
