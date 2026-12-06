//! Turning a zip entry's name into a path that is safe to write under an install folder.
//!
//! Every installer that copies zip entries by hand (instead of `ZipArchive::extract`, which
//! has its own check) runs entry names through `safe_entry_parts` first. A downloaded archive
//! is untrusted input: an entry named `../../.bashrc` or `C:/Windows/x.dll` must never be
//! joined onto a folder, or it would write outside it ("zip slip").

/// Split a zip entry name into its path components, accepting `/` and `\` as separators and
/// dropping empty and `.` components. Fails on any `..` component, and on any component with
/// a `:` in it (a Windows drive letter like `C:`, or an NTFS alternate data stream), because
/// joining either onto a folder can land outside it. A failure rejects the whole archive:
/// one hostile entry means none of it should be trusted.
pub fn safe_entry_parts(name: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    for part in name.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return Err(format!(
                "The download contains a file path that points outside the install folder ({name:?}), \
                 so nothing from it was installed."
            ));
        }
        parts.push(part.to_string());
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_entry_parts_splits_ordinary_names() {
        assert_eq!(safe_entry_parts("mods/rpu.dat").unwrap(), ["mods", "rpu.dat"]);
        assert_eq!(
            safe_entry_parts("Fallout Nevada\\data\\master.dat").unwrap(),
            ["Fallout Nevada", "data", "master.dat"]
        );
    }

    #[test]
    fn safe_entry_parts_drops_empty_and_dot_components() {
        assert_eq!(safe_entry_parts("./mods//x.dat").unwrap(), ["mods", "x.dat"]);
        assert_eq!(safe_entry_parts("data/").unwrap(), ["data"]);
        assert_eq!(safe_entry_parts("").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn safe_entry_parts_treats_a_leading_slash_as_relative() {
        // Can't escape: the empty leading component is dropped and the rest joins under the
        // install folder like any other entry.
        assert_eq!(safe_entry_parts("/etc/passwd").unwrap(), ["etc", "passwd"]);
    }

    #[test]
    fn safe_entry_parts_rejects_parent_directory_components() {
        assert!(safe_entry_parts("../evil.dat").is_err());
        assert!(safe_entry_parts("mods/../../evil.dat").is_err());
        assert!(safe_entry_parts("mods\\..\\..\\evil.dat").is_err());
        assert!(safe_entry_parts("..").is_err());
    }

    #[test]
    fn safe_entry_parts_rejects_drive_letters_and_alternate_streams() {
        assert!(safe_entry_parts("C:/Windows/evil.dll").is_err());
        assert!(safe_entry_parts("C:evil.dll").is_err());
        assert!(safe_entry_parts("mods/rpu.dat:hidden").is_err());
    }

    #[test]
    fn safe_entry_parts_keeps_names_that_merely_contain_dots() {
        assert_eq!(safe_entry_parts("..hidden/file..dat").unwrap(), ["..hidden", "file..dat"]);
    }
}
