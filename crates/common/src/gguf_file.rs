//! GGUF file-path helpers for the "Open With" flow (right-click a `.gguf` →
//! Open With → Llama). The extension test is case-insensitive; the importer
//! normalizes the name it lands on.

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// True when `path` has a `.gguf` extension (any casing).
pub fn is_gguf(path: Option<&str>) -> bool {
    let Some(path) = path else {
        return false;
    };
    !path.trim().is_empty() && path.to_ascii_lowercase().ends_with(".gguf")
}

/// True when the file starts with the GGUF magic — i.e. it is real GGUF
/// content, not just a `.gguf`-named file. Follows symlinks (HF cache entries
/// are symlinks). False for anything unreadable.
pub fn has_gguf_magic(path: Option<&str>) -> bool {
    let Some(path) = path else {
        return false;
    };
    if path.trim().is_empty() {
        return false;
    }

    let mut magic = [0u8; 4];
    match File::open(Path::new(path)).and_then(|mut file| file.read_exact(&mut magic)) {
        Ok(()) => &magic == b"GGUF",
        Err(_) => false,
    }
}

/// The first `.gguf` among `paths` (a file activation may carry several), or
/// `None`. Blank entries are skipped.
pub fn first_gguf_path<'a>(paths: impl IntoIterator<Item = Option<&'a str>>) -> Option<&'a str> {
    paths.into_iter().flatten().find(|path| is_gguf(Some(path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn extension_test_is_case_insensitive() {
        assert!(is_gguf(Some("/models/a.gguf")));
        assert!(is_gguf(Some("/models/A.GGUF")));
        assert!(is_gguf(Some("C:\\models\\A.Gguf")));
        assert!(!is_gguf(Some("/models/a.bin")));
        assert!(!is_gguf(Some("/models/gguf")));
        assert!(!is_gguf(None));
        assert!(!is_gguf(Some("   ")));
    }

    #[test]
    fn first_gguf_skips_non_gguf_entries() {
        let paths = [
            None,
            Some("readme.md"),
            Some("/models/a.gguf"),
            Some("/models/b.gguf"),
        ];
        assert_eq!(first_gguf_path(paths), Some("/models/a.gguf"));
    }

    #[test]
    fn first_gguf_is_none_when_absent() {
        assert_eq!(first_gguf_path([None, Some("readme.md")]), None);
    }

    #[test]
    fn magic_detects_real_gguf_content() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("llama-gguf-test-{}.gguf", std::process::id()));
        let mut file = File::create(&path).expect("create");
        file.write_all(b"GGUF\x03\x00\x00\x00").expect("write");
        drop(file);

        assert!(has_gguf_magic(path.to_str()));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn magic_rejects_a_named_but_fake_file() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("llama-gguf-fake-{}.gguf", std::process::id()));
        std::fs::write(&path, b"NOTG").expect("write");

        assert!(!has_gguf_magic(path.to_str()));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn magic_is_false_for_missing_files() {
        assert!(!has_gguf_magic(Some("/nonexistent/model.gguf")));
        assert!(!has_gguf_magic(None));
    }
}
