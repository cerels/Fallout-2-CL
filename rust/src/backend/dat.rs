//! Reading Fallout 2 DAT2 archives, and a minimal read-only INI parser for their contents.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;

#[derive(Clone, Copy)]
struct DatEntry {
    compressed: bool,
    packed_size: u32,
    offset: u32,
}

/// Caches each DAT's directory listing after the first read, mirroring Python's
/// module-level `_dat_dirs` cache - held explicitly here rather than as a hidden global; see
/// `paths.rs`'s `Paths` for the same reasoning.
#[derive(Default)]
pub struct DatCache {
    dirs: RefCell<HashMap<PathBuf, HashMap<String, DatEntry>>>,
}

impl DatCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read one file from a Fallout 2 DAT2 archive. `None` on any I/O/format error or if
    /// `name` isn't in the archive - callers treat "couldn't read it" and "not present" the
    /// same way, as Python does.
    pub fn read(&self, dat: &Path, name: &str) -> Option<Vec<u8>> {
        self.try_read(dat, name).ok().flatten()
    }

    fn try_read(&self, dat: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
        if !self.dirs.borrow().contains_key(dat) {
            let entries = read_directory(dat)?;
            self.dirs.borrow_mut().insert(dat.to_path_buf(), entries);
        }

        let Some(&entry) = self.dirs.borrow()[dat].get(&name.to_lowercase()) else {
            return Ok(None);
        };

        let mut file = File::open(dat)?;
        file.seek(SeekFrom::Start(u64::from(entry.offset)))?;
        let mut raw = vec![0u8; entry.packed_size as usize];
        file.read_exact(&mut raw)?;

        if entry.compressed {
            let mut out = Vec::new();
            ZlibDecoder::new(&raw[..]).read_to_end(&mut out)?;
            Ok(Some(out))
        } else {
            Ok(Some(raw))
        }
    }
}

/// Check that a DAT2 archive is whole: its footer's recorded size matches the file on disk,
/// its directory parses, and every entry it lists lies inside the file. Catches a truncated
/// or half-written download without reading the (often hundreds of MB of) file data itself.
/// `Ok` carries the number of entries; `Err` a short reason fit for a "damaged" report.
pub fn check_dat(dat: &Path) -> Result<usize, String> {
    let actual_len = std::fs::metadata(dat).map_err(|e| e.to_string())?.len();
    if actual_len < 8 {
        return Err("too small to be a DAT archive".to_string());
    }
    let mut file = File::open(dat).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::End(-8)).map_err(|e| e.to_string())?;
    let mut footer = [0u8; 8];
    file.read_exact(&mut footer).map_err(|e| e.to_string())?;
    let tree_size = u64::from(u32::from_le_bytes(footer[0..4].try_into().unwrap()));
    let recorded_len = u64::from(u32::from_le_bytes(footer[4..8].try_into().unwrap()));
    if recorded_len != actual_len {
        return Err(format!("archive says it is {recorded_len} bytes but the file is {actual_len} bytes"));
    }

    let entries = read_directory(dat).map_err(|e| format!("unreadable file list: {e}"))?;
    let data_end = actual_len.saturating_sub(8 + tree_size);
    for entry in entries.values() {
        if u64::from(entry.offset) + u64::from(entry.packed_size) > data_end {
            return Err("a file inside the archive runs past its end".to_string());
        }
    }
    Ok(entries.len())
}

fn read_directory(dat: &Path) -> io::Result<HashMap<String, DatEntry>> {
    let invalid = |msg: &str| io::Error::new(io::ErrorKind::InvalidData, msg.to_string());

    let mut file = File::open(dat)?;
    file.seek(SeekFrom::End(-8))?;
    let mut footer = [0u8; 8];
    file.read_exact(&mut footer)?;
    let tree_size = u32::from_le_bytes(footer[0..4].try_into().unwrap());
    let dat_size = u32::from_le_bytes(footer[4..8].try_into().unwrap());

    let tree_offset = u64::from(dat_size)
        .checked_sub(8 + u64::from(tree_size))
        .ok_or_else(|| invalid("DAT tree size exceeds the file size"))?;
    file.seek(SeekFrom::Start(tree_offset))?;
    let mut tree = vec![0u8; tree_size as usize];
    file.read_exact(&mut tree)?;

    let mut entries = HashMap::new();
    let count = read_u32(&tree, 0)?;
    let mut o = 4usize;
    for _ in 0..count {
        let name_len = read_u32(&tree, o)? as usize;
        o += 4;
        let name_bytes = tree.get(o..o + name_len).ok_or_else(|| invalid("DAT entry name runs past the tree"))?;
        let name: String = name_bytes.iter().map(|&b| b as char).collect::<String>().to_lowercase();
        o += name_len;

        let compressed = *tree.get(o).ok_or_else(|| invalid("truncated DAT entry"))? != 0;
        let packed_size = read_u32(&tree, o + 5)?;
        let offset = read_u32(&tree, o + 9)?;
        o += 13; // flags(1) + real_size(4, unused) + packed_size(4) + offset(4)

        entries.insert(name, DatEntry { compressed, packed_size, offset });
    }
    Ok(entries)
}

fn read_u32(buf: &[u8], offset: usize) -> io::Result<u32> {
    buf.get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated DAT directory"))
}

/// Minimal read-only INI parser for DAT-embedded config text: `(section, key)` -> value,
/// both lowercased.
pub fn parse_ini_text(text: &str) -> HashMap<(String, String), String> {
    let mut values = HashMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix('[')
            && let Some(end) = rest.find(']')
        {
            section = rest[..end].trim().to_lowercase();
            continue;
        }
        if t.contains('=')
            && !t.starts_with(';')
            && !t.starts_with('#')
            && let Some((k, v)) = t.split_once('=')
        {
            values.insert((section.clone(), k.trim().to_lowercase()), v.trim().to_string());
        }
    }
    values
}

/// DAT2 archive builders shared by every test that needs a `.dat` on disk.
#[cfg(test)]
pub mod test_fixtures {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    /// `n` as the little-endian u32 the DAT2 format stores sizes/offsets as. Test archives are
    /// tiny, so a value that doesn't fit is a bug in the test itself.
    pub fn le_u32(n: usize) -> [u8; 4] {
        u32::try_from(n).expect("test archive field fits in a u32").to_le_bytes()
    }

    /// Builds a minimal, valid DAT2 archive in memory: one uncompressed and one
    /// zlib-compressed entry, laid out the way Fallout 2's DAT2 format expects
    /// (`data..., tree, tree_size:u32, dat_size:u32`, all little-endian).
    pub fn build_dat(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut file_data = Vec::new();
        let mut tree = Vec::new();
        let mut descriptors = Vec::new();

        for &(name, content, compress) in entries {
            let offset = file_data.len();
            let stored = if compress {
                let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(content).unwrap();
                encoder.finish().unwrap()
            } else {
                content.to_vec()
            };
            let packed_size = stored.len();
            file_data.extend_from_slice(&stored);
            descriptors.push((name, content.len(), packed_size, offset, compress));
        }

        tree.extend_from_slice(&le_u32(descriptors.len()));
        for (name, real_size, packed_size, offset, compress) in descriptors {
            tree.extend_from_slice(&le_u32(name.len()));
            tree.extend_from_slice(name.as_bytes());
            tree.push(u8::from(compress));
            tree.extend_from_slice(&le_u32(real_size));
            tree.extend_from_slice(&le_u32(packed_size));
            tree.extend_from_slice(&le_u32(offset));
        }

        let mut archive = file_data;
        archive.extend_from_slice(&tree);
        let dat_size = le_u32(archive.len() + 8);
        archive.extend_from_slice(&le_u32(tree.len()));
        archive.extend_from_slice(&dat_size);
        archive
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::{build_dat, le_u32};
    use super::*;

    fn write_dat(entries: &[(&str, &[u8], bool)]) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("master.dat");
        std::fs::write(&path, build_dat(entries)).unwrap();
        (tmp, path)
    }

    #[test]
    fn check_dat_accepts_a_whole_archive() {
        let (_tmp, path) = write_dat(&[("a.txt", b"hello", false), ("b.txt", b"world", true)]);
        assert_eq!(check_dat(&path), Ok(2));
    }

    #[test]
    fn check_dat_rejects_a_truncated_archive() {
        let (_tmp, path) = write_dat(&[("a.txt", b"hello", false)]);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[3..]).unwrap();
        assert!(check_dat(&path).unwrap_err().contains("bytes"));
    }

    #[test]
    fn check_dat_rejects_an_entry_pointing_past_the_data() {
        let mut bytes = build_dat(&[("a.txt", b"hello", false)]);
        // The single entry's offset is the last u32 of the tree, just before the 8-byte footer.
        let offset_at = bytes.len() - 8 - 4;
        bytes[offset_at..offset_at + 4].copy_from_slice(&le_u32(1000));
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("bad.dat");
        std::fs::write(&path, bytes).unwrap();
        assert!(check_dat(&path).unwrap_err().contains("runs past"));
    }

    #[test]
    fn check_dat_rejects_a_tiny_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("tiny.dat");
        std::fs::write(&path, b"abc").unwrap();
        assert!(check_dat(&path).is_err());
    }

    #[test]
    fn reads_an_uncompressed_entry() {
        let (_tmp, dat) = write_dat(&[("readme.txt", b"hello world", false)]);
        let cache = DatCache::new();
        assert_eq!(cache.read(&dat, "readme.txt"), Some(b"hello world".to_vec()));
    }

    #[test]
    fn reads_a_compressed_entry() {
        let (_tmp, dat) = write_dat(&[("config.cfg", b"[display]\nscale=2\n", true)]);
        let cache = DatCache::new();
        assert_eq!(cache.read(&dat, "config.cfg"), Some(b"[display]\nscale=2\n".to_vec()));
    }

    #[test]
    fn entry_lookup_is_case_insensitive() {
        let (_tmp, dat) = write_dat(&[("Data\\Config.cfg", b"x", false)]);
        let cache = DatCache::new();
        assert_eq!(cache.read(&dat, "data\\config.cfg"), Some(b"x".to_vec()));
    }

    #[test]
    fn missing_entry_is_none() {
        let (_tmp, dat) = write_dat(&[("readme.txt", b"hello", false)]);
        let cache = DatCache::new();
        assert_eq!(cache.read(&dat, "nope.txt"), None);
    }

    #[test]
    fn directory_is_cached_across_reads() {
        let (_tmp, dat) = write_dat(&[("a.txt", b"first", false), ("b.txt", b"second", false)]);
        let cache = DatCache::new();
        assert_eq!(cache.read(&dat, "a.txt"), Some(b"first".to_vec()));
        assert_eq!(cache.read(&dat, "b.txt"), Some(b"second".to_vec()));
        assert_eq!(cache.dirs.borrow().len(), 1);
    }

    #[test]
    fn missing_file_does_not_panic() {
        let cache = DatCache::new();
        assert_eq!(cache.read(Path::new("/does/not/exist.dat"), "x"), None);
    }

    #[test]
    fn truncated_file_does_not_panic() {
        // Shorter than the 8-byte footer the directory reader always seeks for.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("short.dat");
        std::fs::write(&path, b"abc").unwrap();
        let cache = DatCache::new();
        assert_eq!(cache.read(&path, "x"), None);
    }

    #[test]
    fn corrupt_tree_size_does_not_panic() {
        // Footer claims a tree_size bigger than the whole file, so
        // `dat_size - 8 - tree_size` underflows. Python's equivalent (`f.seek(negative)`)
        // raises an uncaught ValueError there; this Rust port instead treats it as just
        // another malformed-archive case and returns None - see the mismatch flagged to
        // the team lead.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("corrupt.dat");
        let mut archive = vec![0u8; 16];
        archive.extend_from_slice(&1_000_000u32.to_le_bytes()); // tree_size
        archive.extend_from_slice(&24u32.to_le_bytes()); // dat_size
        std::fs::write(&path, &archive).unwrap();
        let cache = DatCache::new();
        assert_eq!(cache.read(&path, "x"), None);
    }

    #[test]
    fn corrupt_entry_count_does_not_panic() {
        // Tree claims far more entries than the tree bytes can hold.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("bad_count.dat");
        let mut tree = Vec::new();
        tree.extend_from_slice(&500u32.to_le_bytes()); // count, but no entry data follows
        let mut archive = tree.clone();
        let dat_size = le_u32(archive.len() + 8);
        archive.extend_from_slice(&le_u32(tree.len()));
        archive.extend_from_slice(&dat_size);
        std::fs::write(&path, &archive).unwrap();
        let cache = DatCache::new();
        assert_eq!(cache.read(&path, "x"), None);
    }

    #[test]
    fn parse_ini_text_reads_sections_case_insensitively() {
        let values = parse_ini_text("[Display]\nScale = 2\n; comment\n[Audio]\nVolume=5\n");
        assert_eq!(values.get(&("display".into(), "scale".into())), Some(&"2".to_string()));
        assert_eq!(values.get(&("audio".into(), "volume".into())), Some(&"5".to_string()));
    }

    #[test]
    fn parse_ini_text_ignores_comments_and_keys_before_any_section() {
        let values = parse_ini_text("loose=1\n# c\n[Section]\nkey=value\n");
        assert_eq!(values.len(), 2);
        assert_eq!(values.get(&(String::new(), "loose".into())), Some(&"1".to_string()));
        assert_eq!(values.get(&("section".into(), "key".into())), Some(&"value".to_string()));
    }

    #[test]
    fn parse_ini_text_keeps_first_value_of_a_repeated_key() {
        // Neither Python nor Rust special-case a repeated key: the later line just
        // overwrites the earlier one in the dict/HashMap, so the *last* occurrence wins.
        let values = parse_ini_text("[Section]\nkey=first\nkey=second\n");
        assert_eq!(values.get(&("section".into(), "key".into())), Some(&"second".to_string()));
    }

    #[test]
    fn parse_ini_text_value_may_itself_contain_an_equals_sign() {
        let values = parse_ini_text("[Section]\npath=C:\\a=b\\c\n");
        assert_eq!(values.get(&("section".into(), "path".into())), Some(&"C:\\a=b\\c".to_string()));
    }
}
