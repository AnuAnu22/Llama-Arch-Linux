//! Desktop integration: the application's `.desktop` entry, its icon in the
//! user's hicolor theme, and the `llama://` URL-scheme association.
//!
//! Installing the entry is what lets `xdg-desktop-portal` identify the app
//! (needed for the `GlobalShortcuts` portal), lets the app appear in launchers,
//! and makes `llama://` deep links open the shell.

use std::path::PathBuf;
use std::process::Command;

use llama_common::paths;

use crate::autostart::APP_ID;

/// `$XDG_DATA_HOME/applications`.
pub fn applications_dir() -> PathBuf {
    paths::data_home().join("applications")
}

/// The `.desktop` entry path.
pub fn entry_path() -> PathBuf {
    applications_dir().join(format!("{APP_ID}.desktop"))
}

/// `$XDG_DATA_HOME/icons/hicolor/<size>/apps/llama.png`.
pub fn icon_path_for(size: u32) -> PathBuf {
    paths::data_home().join(format!("icons/hicolor/{size}x{size}/apps/llama.png"))
}

/// The 256 px icon path (the one launchers request for the largest size).
pub fn icon_path() -> PathBuf {
    icon_path_for(256)
}

/// Every installed icon size and its embedded PNG. Launchers pick the size
/// closest to what they draw, so shipping the ladder avoids a blurry upscale
/// of one 256 px raster in the taskbar.
const ICON_SIZES: &[(u32, &[u8])] = &[
    (256, include_bytes!("../assets/app-icon.png")),
    (128, include_bytes!("../assets/app-icon-128.png")),
    (64, include_bytes!("../assets/app-icon-64.png")),
    (48, include_bytes!("../assets/app-icon-48.png")),
    (32, include_bytes!("../assets/app-icon-32.png")),
];

/// Quotes an executable path for a desktop-entry `Exec=` value when needed.
fn exec_value(exec: &str) -> String {
    if exec.contains(' ') || exec.contains('\t') {
        format!("\"{}\"", exec.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        exec.to_string()
    }
}

/// The desktop-entry text for the given executable.
pub fn render(exec: &str) -> String {
    let exec_value = exec_value(exec);
    // The installed binary may be renamed (`llama-app`); X11 matches the
    // window class to this value, so derive it instead of hardcoding the
    // development binary name.
    let wm_class = std::path::Path::new(exec)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("llama-app");
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.5\n\
         Name=Llama\n\
         GenericName=Local AI Chat\n\
         Comment=Run llama.cpp models locally\n\
         Exec={exec_value} %u\n\
         Icon=llama\n\
         Terminal=false\n\
         StartupNotify=true\n\
         StartupWMClass={wm_class}\n\
         Categories=Development;Utility;\n\
         Keywords=llama;llm;gguf;chat;\n\
         MimeType=x-scheme-handler/llama;application/x-gguf;\n\
         X-GNOME-UsesNotifications=true\n"
    )
}

/// Installs the launcher entry, icon, and `llama://` association.
///
/// Best effort: a failure only costs launcher/scheme integration, never the
/// app itself. Returns the paths that were written.
pub fn install() -> std::io::Result<()> {
    let exec = std::env::current_exe()?;
    let applications = applications_dir();
    std::fs::create_dir_all(&applications)?;
    std::fs::write(entry_path(), render(&exec.to_string_lossy()))?;

    for (size, bytes) in ICON_SIZES {
        let path = icon_path_for(*size);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, bytes)?;
    }

    // Refresh the launcher cache and claim the URI scheme. Both tools are part
    // of desktop-file-utils / xdg-utils, which every Arch desktop has; a
    // failure is harmless because the entry still names the MIME type.
    let _ = Command::new("update-desktop-database")
        .arg(&applications)
        .status();
    let _ = Command::new("xdg-mime")
        .args([
            "default",
            &format!("{APP_ID}.desktop"),
            "x-scheme-handler/llama",
        ])
        .status();
    refresh_icon_caches();
    Ok(())
}

/// Asks the desktop to notice a newly installed icon.
///
/// GTK and KDE both cache icon themes. Without this, a freshly installed
/// launcher can keep showing a generic placeholder until the next login —
/// which is exactly how a perfectly valid icon ends up looking "missing".
fn refresh_icon_caches() {
    let hicolor = paths::data_home().join("icons/hicolor");
    if hicolor.is_dir() {
        let _ = Command::new("gtk-update-icon-cache")
            .args(["-f", "-t"])
            .arg(&hicolor)
            .status();
    }
    // KDE's service/icon cache. Present on Plasma; harmless elsewhere.
    let _ = Command::new("kbuildsycoca6")
        .arg("--noincremental")
        .status();
}

/// Removes the launcher entry and icon.
///
/// Kept here rather than in the uninstall script so the paths stay in sync
/// with [`install`]. Autostart is handled separately by
/// [`crate::autostart::disable`]. Returns an error only when a path exists but
/// cannot be removed; missing files are fine.
pub fn remove() -> std::io::Result<()> {
    let mut paths = vec![entry_path()];
    paths.extend(ICON_SIZES.iter().map(|(size, _)| icon_path_for(*size)));
    for path in paths {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let _ = Command::new("update-desktop-database")
        .arg(applications_dir())
        .status();
    refresh_icon_caches();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_declares_the_scheme_handler_and_app_id() {
        let text = render("/usr/bin/llama-shell");
        assert!(text.contains("Exec=/usr/bin/llama-shell %u"));
        assert!(text.contains("MimeType=x-scheme-handler/llama;application/x-gguf;"));
        assert!(text.contains("StartupWMClass=llama-shell"));
    }

    #[test]
    fn installed_binary_name_drives_the_window_class() {
        let text = render("/home/me/.local/lib/llama-app/llama-app");
        assert!(text.contains("StartupWMClass=llama-app"));
    }

    #[test]
    fn paths_with_spaces_are_quoted() {
        let text = render("/home/me/My Apps/llama-shell");
        assert!(text.contains("Exec=\"/home/me/My Apps/llama-shell\" %u"));
    }

    #[test]
    fn entry_is_named_after_the_app_id() {
        assert_eq!(
            entry_path().file_name().and_then(|name| name.to_str()),
            Some("org.ggml.llama.linux.desktop")
        );
    }

    #[test]
    fn every_icon_size_is_a_real_png() {
        for (size, bytes) in ICON_SIZES {
            assert!(bytes.len() > 200, "icon {size} is suspiciously small");
            assert_eq!(
                &bytes[..8],
                b"\x89PNG\r\n\x1a\n",
                "icon {size} is not a PNG"
            );
            assert_eq!(
                icon_path_for(*size),
                paths::data_home().join(format!("icons/hicolor/{size}x{size}/apps/llama.png"))
            );
        }
    }

    #[test]
    fn entry_and_icon_live_in_the_scanned_xdg_directories() {
        // `$XDG_DATA_HOME/llama/applications` is *not* scanned by launchers;
        // the entry must sit directly under `$XDG_DATA_HOME/applications`.
        assert_eq!(
            entry_path(),
            paths::data_home()
                .join("applications")
                .join("org.ggml.llama.linux.desktop")
        );
        assert_eq!(
            icon_path(),
            paths::data_home().join("icons/hicolor/256x256/apps/llama.png")
        );
    }
}
