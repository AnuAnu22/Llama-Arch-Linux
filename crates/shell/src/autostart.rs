//! XDG autostart integration.
//!
//! Mirrors the Windows `StartupHelper`: the "Launch at startup" preference is
//! a `.desktop` file in `$XDG_CONFIG_HOME/autostart`, whose presence is read
//! back as the true state (the settings JSON field is only a hint).

use std::path::PathBuf;

use llama_common::paths;

/// The app id shared by the desktop entry, the D-Bus name, and the portal.
pub const APP_ID: &str = "org.ggml.llama.linux";

/// `$XDG_CONFIG_HOME/autostart`.
pub fn autostart_dir() -> PathBuf {
    paths::config_home().join("autostart")
}

/// The autostart entry path.
pub fn entry_path() -> PathBuf {
    autostart_dir().join(format!("{APP_ID}.desktop"))
}

/// The desktop-entry text for the given executable.
pub fn render(exec: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Llama\n\
         Comment=Run llama.cpp models locally\n\
         Exec={exec}\n\
         Icon=llama\n\
         Terminal=false\n\
         StartupNotify=false\n\
         Categories=Development;Utility;\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// Writes the autostart entry pointing at the current executable.
pub fn enable() -> std::io::Result<()> {
    let exec = std::env::current_exe()?;
    let dir = autostart_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(entry_path(), render(&exec.to_string_lossy()))
}

/// Removes the autostart entry (a no-op when it is already absent).
pub fn disable() -> std::io::Result<()> {
    match std::fs::remove_file(entry_path()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Whether the autostart entry exists.
pub fn is_enabled() -> bool {
    entry_path().is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_points_at_the_given_executable() {
        let text = render("/usr/bin/llama-shell");
        assert!(text.contains("Type=Application"));
        assert!(text.contains("Exec=/usr/bin/llama-shell"));
        assert!(text.contains("X-GNOME-Autostart-enabled=true"));
    }

    #[test]
    fn entry_path_lives_under_the_xdg_autostart_directory() {
        let path = entry_path();
        assert!(path.ends_with(format!("autostart/{APP_ID}.desktop")));
    }
}
