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
    paths::data_dir().join("applications")
}

/// The `.desktop` entry path.
pub fn entry_path() -> PathBuf {
    applications_dir().join(format!("{APP_ID}.desktop"))
}

/// `$XDG_DATA_HOME/icons/hicolor/256x256/apps/llama.png`.
pub fn icon_path() -> PathBuf {
    paths::data_dir()
        .join("icons/hicolor/256x256/apps/llama.png")
}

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
    let exec = exec_value(exec);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.5\n\
         Name=Llama\n\
         GenericName=Local AI Chat\n\
         Comment=Run llama.cpp models locally\n\
         Exec={exec} %u\n\
         Icon=llama\n\
         Terminal=false\n\
         StartupNotify=true\n\
         StartupWMClass=llama-shell\n\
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

    if let Some(parent) = icon_path().parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(icon_path(), include_bytes!("../assets/app-icon.png"))?;

    // Refresh the launcher cache and claim the URI scheme. Both tools are part
    // of desktop-file-utils / xdg-utils, which every Arch desktop has; a
    // failure is harmless because the entry still names the MIME type.
    let _ = Command::new("update-desktop-database")
        .arg(&applications)
        .status();
    let _ = Command::new("xdg-mime")
        .args(["default", &format!("{APP_ID}.desktop"), "x-scheme-handler/llama"])
        .status();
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
}
