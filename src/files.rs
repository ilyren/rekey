//! Reads and writes script files.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

/// The line breaks that edit controls need.
pub fn with_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

pub fn read_script(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        let name = path.display();
        match e.kind() {
            ErrorKind::InvalidData => {
                format!("Can't open {name}: it isn't UTF-8 text. Save it as UTF-8 and try again.")
            }
            _ => format!("Can't open {name}: {e}"),
        }
    })?;
    // Edit controls end the text there, so saving would lose the rest.
    if text.contains('\0') {
        return Err(format!("Can't open {}: it isn't a text file.", path.display()));
    }
    Ok(with_crlf(text.trim_start_matches('\u{feff}')))
}

/// Replaces the file in one step, so a full disk or a crash can't leave half a script.
pub fn write_script(path: &Path, text: &str) -> Result<(), String> {
    let write = || {
        // Follow links instead of replacing them.
        let path = if path.exists() { path.canonicalize()? } else { path.to_path_buf() };
        if path.exists() {
            // Renaming over a file might not care that it is write-protected.
            OpenOptions::new().write(true).open(&path)?;
        }
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{}.tmp", std::process::id()));
        let new = path.with_file_name(name);
        let result = File::create_new(&new).and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&new, &path)
        });
        // If it was never created, it belongs to someone else.
        if result.as_ref().is_err_and(|e| e.kind() != ErrorKind::AlreadyExists) {
            _ = std::fs::remove_file(&new);
        }
        result
    };
    write().map_err(|e| format!("Can't save {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A new folder that is deleted at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rekey-{name}-{}", std::process::id()));
            std::fs::create_dir(&path).unwrap();
            Folder(path)
        }

        fn files(&self) -> Vec<String> {
            let names = std::fs::read_dir(&self.0).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap());
            names.collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn saving_replaces_the_file_and_leaves_nothing_else() {
        let folder = Folder::new("save");
        let path = folder.0.join("a.rekey");
        for text in ["wait 1\r\nwait 2", "wait 3"] {
            write_script(&path, text).unwrap();
            assert_eq!(read_script(&path).unwrap(), text);
        }
        assert_eq!(folder.files(), ["a.rekey"]);
    }

    #[test]
    fn a_failed_save_keeps_the_old_file() {
        let folder = Folder::new("fail");
        let path = folder.0.join("a.rekey");
        write_script(&path, "old").unwrap();
        // Something else has the name of the temporary file.
        let blocker = folder.0.join(format!("a.rekey.{}.tmp", std::process::id()));
        std::fs::write(&blocker, "not ours").unwrap();
        assert!(write_script(&path, "new").unwrap_err().starts_with("Can't save"));
        assert_eq!(read_script(&path).unwrap(), "old");
        assert_eq!(read_script(&blocker).unwrap(), "not ours");
        std::fs::remove_file(&blocker).unwrap();

        // A folder can't be replaced by a file, and the new file must not stay behind.
        let taken = folder.0.join("taken");
        std::fs::create_dir(&taken).unwrap();
        assert!(write_script(&taken, "new").is_err());
        let mut files = folder.files();
        files.sort();
        assert_eq!(files, ["a.rekey", "taken"]);
    }

    #[test]
    fn a_write_protected_file_stays_as_it_is() {
        let folder = Folder::new("protected");
        let path = folder.0.join("a.rekey");
        std::fs::write(&path, "old").unwrap();
        let normal = std::fs::metadata(&path).unwrap().permissions();
        let mut protected = normal.clone();
        protected.set_readonly(true);
        std::fs::set_permissions(&path, protected).unwrap();
        let result = write_script(&path, "new");
        // Windows can't delete the file otherwise.
        std::fs::set_permissions(&path, normal).unwrap();
        assert!(result.is_err());
        assert_eq!(read_script(&path).unwrap(), "old");
    }

    #[test]
    fn opens_only_text() {
        let folder = Folder::new("open");
        let path = folder.0.join("a.rekey");
        for (bytes, expected) in [
            (&b"\xEF\xBB\xBFwait 1\nwait 2\r\n"[..], Ok("wait 1\r\nwait 2\r\n")),
            (b"wait 1\0wait 2", Err("it isn't a text file.")),
            (b"\xFF\xFEw\0", Err("it isn't UTF-8 text. Save it as UTF-8 and try again.")),
        ] {
            std::fs::write(&path, bytes).unwrap();
            let expected = expected.map(String::from).map_err(|e| format!("Can't open {}: {e}", path.display()));
            assert_eq!(read_script(&path), expected);
        }
    }
}
