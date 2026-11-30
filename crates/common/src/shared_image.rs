//! Recognition helpers for image files arriving through a share/deep link
//! (`.jpg`/`.jpeg`/`.png`). The llama WebUI's chat accepts these as
//! attachments for image-capable models.

use std::path::Path;

/// Image file extensions the app accepts from a share (any casing).
pub const EXTENSIONS: &[&str] = &[".jpg", ".jpeg", ".png"];

/// True when `path` carries a shareable image extension.
pub fn is_image_path(path: Option<&str>) -> bool {
    let Some(path) = path else {
        return false;
    };
    if path.trim().is_empty() {
        return false;
    }
    let Some(extension) = Path::new(path).extension().and_then(|value| value.to_str()) else {
        return false;
    };
    let dotted = format!(".{}", extension.to_ascii_lowercase());
    EXTENSIONS.contains(&dotted.as_str())
}

/// The MIME type for `path`'s extension — what the WebUI attachment pipeline
/// expects. Defaults to `image/png` for unrecognized image extensions.
pub fn mime_type_for(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        _ => "image/png",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_supported_extensions_case_insensitively() {
        for path in ["/tmp/a.jpg", "/tmp/a.JPEG", "/tmp/a.Png", "C:\\x\\a.PNG"] {
            assert!(is_image_path(Some(path)), "{path}");
        }
    }

    #[test]
    fn rejects_non_image_paths() {
        for path in ["/tmp/a.gif", "/tmp/a.webp", "/tmp/a", "   "] {
            assert!(!is_image_path(Some(path)), "{path}");
        }
        assert!(!is_image_path(None));
    }

    #[test]
    fn mime_types_match_the_extension() {
        assert_eq!(mime_type_for("/tmp/a.jpg"), "image/jpeg");
        assert_eq!(mime_type_for("/tmp/a.JPEG"), "image/jpeg");
        assert_eq!(mime_type_for("/tmp/a.png"), "image/png");
        assert_eq!(mime_type_for("/tmp/a.unknown"), "image/png");
        assert_eq!(mime_type_for("/tmp/a"), "image/png");
    }
}
