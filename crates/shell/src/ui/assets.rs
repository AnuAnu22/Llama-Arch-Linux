//! Brand-mark raster assets: bundled PNG bytes rasterized from the repo's
//! SVG sources, written to a scratch directory and loaded into a `gdk::Pixbuf`
//! for the GTK row/flyout decorations.

use std::path::PathBuf;
use std::sync::OnceLock;

use gtk4::gdk_pixbuf::Pixbuf;

const BRAND: &[(&str, &[u8])] = &[
    (
        "llama-white",
        include_bytes!("../../assets/llama-white.png"),
    ),
    ("llama", include_bytes!("../../assets/llama.png")),
    (
        "huggingface",
        include_bytes!("../../assets/huggingface.png"),
    ),
    ("qwen", include_bytes!("../../assets/qwen.png")),
    ("qwen.light", include_bytes!("../../assets/qwen.light.png")),
    ("gemma", include_bytes!("../../assets/gemma.png")),
    (
        "gemma.light",
        include_bytes!("../../assets/gemma.light.png"),
    ),
    ("gpt", include_bytes!("../../assets/gpt.png")),
    ("gpt.light", include_bytes!("../../assets/gpt.light.png")),
    ("mistral", include_bytes!("../../assets/mistral.png")),
    (
        "mistral.light",
        include_bytes!("../../assets/mistral.light.png"),
    ),
    ("z", include_bytes!("../../assets/z.png")),
    ("z.light", include_bytes!("../../assets/z.light.png")),
    ("nvidia", include_bytes!("../../assets/nvidia.png")),
    (
        "nvidia.light",
        include_bytes!("../../assets/nvidia.light.png"),
    ),
    ("gguf", include_bytes!("../../assets/gguf.png")),
];

/// Whether the dark-background brand marks should be used.
///
/// The flyout is a fixed dark surface (see `ui::theme`), so the
/// light-on-transparent marks are always the correct variant. Keying this off
/// the GTK theme name inverted the choice on dark desktops: a "Breeze Dark"
/// session would ask for the dark-ink variants and draw them on the dark card.
pub fn dark_theme() -> bool {
    true
}

/// The brand-mark key for the llama mark in the current theme.
pub fn brand_logo_key(dark: bool) -> &'static str {
    if dark {
        "llama-white"
    } else {
        "llama"
    }
}

/// The brand-mark bytes for a key, theme-independent.
fn asset_bytes(key: &str) -> Option<&'static [u8]> {
    BRAND
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, bytes)| *bytes)
}

/// The asset key for a brand slug in the requested theme.
fn brand_key(slug: &str, dark: bool) -> Option<&'static str> {
    let known = matches!(
        slug,
        "qwen" | "gemma" | "gpt" | "mistral" | "z" | "nvidia" | "gguf"
    );
    if !known {
        return None;
    }
    if slug == "gguf" {
        return Some("gguf");
    }
    if dark {
        // The default marks are already light-on-transparent.
        Some(match slug {
            "qwen" => "qwen",
            "gemma" => "gemma",
            "gpt" => "gpt",
            "mistral" => "mistral",
            "z" => "z",
            "nvidia" => "nvidia",
            _ => unreachable!(),
        })
    } else {
        Some(match slug {
            "qwen" => "qwen.light",
            "gemma" => "gemma.light",
            "gpt" => "gpt.light",
            "mistral" => "mistral.light",
            "z" => "z.light",
            "nvidia" => "nvidia.light",
            _ => unreachable!(),
        })
    }
}

/// The brand-mark bytes for a slug at the requested theme.
pub fn brand_logo_bytes(slug: &str, dark: bool) -> Option<&'static [u8]> {
    brand_key(slug, dark).and_then(asset_bytes)
}

/// The brand-mark raster for a slug, falling back to the generic model tile.
pub fn brand_logo_pixbuf(slug: &str, dark: bool) -> Option<Pixbuf> {
    let key = brand_key(slug, dark).unwrap_or("gguf");
    pixbuf(key)
}

/// The scratch directory holding rasterized assets.
fn asset_root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::path::PathBuf::from("/tmp/opencode/llama-shell-assets");
        let _ = std::fs::create_dir_all(&root);
        root
    })
}

/// The path an asset is loaded from: `<key>.png`.
fn asset_path(key: &str) -> PathBuf {
    asset_root().join(format!("{key}.png"))
}

/// Writes an asset's bytes to the scratch directory if not already there, and
/// returns the path it is loaded from.
fn ensure_written(key: &str) -> PathBuf {
    let path = asset_path(key);
    if !path.exists() {
        let bytes = asset_bytes(key).unwrap_or_default();
        std::fs::write(&path, bytes).ok();
    }
    path
}

/// Loads a rasterized asset as a `gdk::Pixbuf`.
pub fn pixbuf(key: &str) -> Option<Pixbuf> {
    let path = ensure_written(key);
    Pixbuf::from_file(&path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_brand_key_has_rasters() {
        for key in [
            "llama",
            "llama-white",
            "huggingface",
            "qwen",
            "qwen.light",
            "gemma",
            "gemma.light",
            "gpt",
            "gpt.light",
            "mistral",
            "mistral.light",
            "z",
            "z.light",
            "nvidia",
            "nvidia.light",
            "gguf",
        ] {
            assert!(asset_bytes(key).is_some(), "missing asset {key}");
        }
    }

    #[test]
    fn brand_slug_maps_to_the_theme_suffixed_key() {
        assert!(brand_logo_bytes("qwen", true).is_some());
        assert!(brand_logo_bytes("qwen", false).is_some());
        assert!(brand_logo_bytes("unknown", true).is_none());
    }

    #[test]
    fn llama_brand_key_tracks_the_theme() {
        assert_eq!(brand_logo_key(true), "llama-white");
        assert_eq!(brand_logo_key(false), "llama");
    }
}
