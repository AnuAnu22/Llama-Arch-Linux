//! Filesystem conventions for the Linux port.
//!
//! Linux equivalents of the Windows app's `%LOCALAPPDATA%\Llama` layout, using
//! the XDG base-directory specification.

use std::path::PathBuf;

/// The user's home directory, when it can be determined.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Per-user state directory (`$XDG_STATE_HOME/llama`).
pub fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("llama")
}

/// Log directory (`$XDG_STATE_HOME/llama/logs`).
pub fn log_dir() -> PathBuf {
    state_dir().join("logs")
}

/// Model cache directory (`$XDG_CACHE_HOME/llama/models`, falling back to
/// `$XDG_STATE_HOME/llama/models` when no cache directory is configured).
pub fn models_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("llama/models")
}

/// The XDG configuration base (`$XDG_CONFIG_HOME`, default `~/.config`).
pub fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The XDG data base (`$XDG_DATA_HOME`, default `~/.local/share`).
pub fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|home| home.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Configuration directory (`$XDG_CONFIG_HOME/llama`).
pub fn config_dir() -> PathBuf {
    config_home().join("llama")
}

/// Application data directory (`$XDG_DATA_HOME/llama`).
pub fn data_dir() -> PathBuf {
    data_home().join("llama")
}

/// Settings file path.
pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_dir_ends_with_llama() {
        assert_eq!(
            state_dir().file_name().and_then(|n| n.to_str()),
            Some("llama")
        );
    }

    #[test]
    fn log_dir_is_below_state_dir() {
        assert_eq!(log_dir(), state_dir().join("logs"));
    }

    #[test]
    fn settings_path_is_below_config_dir() {
        assert_eq!(settings_path(), config_dir().join("settings.json"));
    }
}
