//! User-configured application settings, persisted as JSON under the XDG
//! config directory and protected from casual readback.

use std::collections::HashMap;
use std::path::PathBuf;

/// The user's settings, held in memory (plaintext) and serialized with both
/// secrets protected.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Hugging Face access token (hf_…). Optional — only needed for private or
    /// gated repos. Never serialized: `save` writes the protected blob.
    pub hugging_face_token: String,

    /// Protected form of [`Settings::hugging_face_token`] — the only
    /// representation ever written to disk.
    pub protected_hugging_face_token: String,

    /// Local directory where downloaded GGUF models are cached.
    pub cache_directory: String,

    /// Port the local llama server listens on (default 9931).
    pub server_port: u16,

    /// IPv4 address the llama server binds to.
    pub listen_address: String,

    /// User opt-in to require the server API key even on a loopback bind.
    pub require_server_api_key: bool,

    /// Key the app generates and hands to the llama server. Empty for the
    /// default loopback bind, which needs no key.
    pub server_api_key: String,

    /// Protected form of [`Settings::server_api_key`].
    pub protected_server_api_key: String,

    /// Seconds of idleness after which the llama server unloads the model.
    pub idle_unload_seconds: i64,

    /// Maximum number of models the server loads simultaneously.
    pub max_loaded_models: i64,

    /// KV cache quantization type for the key tensor.
    pub cache_type_k: String,

    /// KV cache quantization type for the value tensor.
    pub cache_type_v: String,

    /// Free-form extra `llama serve` arguments.
    pub custom_serve_arguments: String,

    /// Whether Llama should launch at startup.
    pub launch_at_startup: bool,

    /// Whether the one-time first-run tray hint has been shown.
    pub tray_hint_shown: bool,

    /// Per-model context-length preferences, keyed by server model id.
    pub model_context_lengths: HashMap<String, i64>,

    /// Per-model speculative-decoding draft heads, keyed by server model id.
    pub model_speculative_types: HashMap<String, String>,

    /// Folders enrolled for model discovery.
    pub model_folders: Vec<String>,

    /// Explicit llama binary path override (empty = auto-resolve).
    pub server_binary: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hugging_face_token: String::new(),
            protected_hugging_face_token: String::new(),
            cache_directory: std::env::var("XDG_CACHE_HOME")
                .or_else(|_| std::env::var("HOME").map(|home| format!("{home}/.cache")))
                .map(|base| format!("{base}/huggingface/hub"))
                .unwrap_or_else(|_| ".cache/huggingface/hub".to_string()),
            server_port: 9931,
            listen_address: "127.0.0.1".to_string(),
            require_server_api_key: false,
            server_api_key: String::new(),
            protected_server_api_key: String::new(),
            idle_unload_seconds: 300,
            max_loaded_models: 0,
            cache_type_k: "f16".to_string(),
            cache_type_v: "f16".to_string(),
            custom_serve_arguments: String::new(),
            launch_at_startup: false,
            tray_hint_shown: false,
            model_context_lengths: HashMap::new(),
            model_speculative_types: HashMap::new(),
            model_folders: Vec::new(),
            server_binary: String::new(),
        }
    }
}

impl Settings {
    pub fn path_for(root: &PathBuf) -> PathBuf {
        root.join("settings.json")
    }

    pub fn load(root: &PathBuf) -> Self {
        let path = Self::path_for(root);
        if let Ok(json) = std::fs::read_to_string(&path) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&json) {
                let mut settings = Self::default();
                let protected_token = value["ProtectedHuggingFaceToken"].as_str().unwrap_or("");
                let token = crate::secret::unprotect(Some(protected_token));
                if !token.is_empty() {
                    settings.hugging_face_token = token;
                }
                let protected_key = value["ProtectedServerApiKey"].as_str().unwrap_or("");
                let key = crate::secret::unprotect(Some(protected_key));
                if !key.is_empty() {
                    settings.server_api_key = key;
                }
                settings.cache_directory = value["CacheDirectory"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_default();
                settings.server_port = value["ServerPort"]
                    .as_u64()
                    .map(|port| port.clamp(1, 65535) as u16)
                    .unwrap_or(9931);
                settings.listen_address = value["ListenAddress"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| "127.0.0.1".to_string());
                settings.require_server_api_key =
                    value["RequireServerApiKey"].as_bool().unwrap_or(false);
                settings.idle_unload_seconds = value["IdleUnloadSeconds"].as_i64().unwrap_or(300);
                settings.max_loaded_models = value["MaxLoadedModels"].as_i64().unwrap_or(0);
                settings.cache_type_k = value["CacheTypeK"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| "f16".to_string());
                settings.cache_type_v = value["CacheTypeV"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| "f16".to_string());
                settings.custom_serve_arguments = value["CustomServeArguments"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_default();
                settings.launch_at_startup = value["LaunchAtStartup"].as_bool().unwrap_or(false);
                settings.tray_hint_shown = value["TrayHintShown"].as_bool().unwrap_or(false);
                settings.model_context_lengths = value["ModelContextLengths"]
                    .as_object()
                    .map(|object| {
                        object
                            .iter()
                            .filter_map(|(key, value)| {
                                value.as_i64().map(|context| (key.clone(), context))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                settings.model_speculative_types = value["ModelSpeculativeTypes"]
                    .as_object()
                    .map(|object| {
                        object
                            .iter()
                            .filter_map(|(key, value)| {
                                value.as_str().map(|kind| (key.clone(), kind.to_string()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                settings.model_folders = value["ModelFolders"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                settings.server_binary = value["ServerBinary"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_default();
                return settings;
            }
        }
        Self::default()
    }

    /// Persists the settings, protecting both secrets. Returns false on failure.
    pub fn save(&self, root: &PathBuf) -> bool {
        let protected_hugging_face_token = crate::secret::protect(&self.hugging_face_token);
        let protected_server_api_key = crate::secret::protect(&self.server_api_key);
        let json = serde_json::json!({
            "ProtectedHuggingFaceToken": protected_hugging_face_token,
            "CacheDirectory": self.cache_directory,
            "ServerPort": self.server_port,
            "ListenAddress": self.listen_address,
            "RequireServerApiKey": self.require_server_api_key,
            "ProtectedServerApiKey": protected_server_api_key,
            "IdleUnloadSeconds": self.idle_unload_seconds,
            "MaxLoadedModels": self.max_loaded_models,
            "CacheTypeK": self.cache_type_k,
            "CacheTypeV": self.cache_type_v,
            "CustomServeArguments": self.custom_serve_arguments,
            "LaunchAtStartup": self.launch_at_startup,
            "TrayHintShown": self.tray_hint_shown,
            "ModelContextLengths": self.model_context_lengths,
            "ModelSpeculativeTypes": self.model_speculative_types,
            "ModelFolders": self.model_folders,
            "ServerBinary": self.server_binary,
        });
        std::fs::create_dir_all(root)
            .and_then(|_| {
                std::fs::write(
                    Self::path_for(root),
                    serde_json::to_string_pretty(&json).unwrap_or_default(),
                )
            })
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_sane() {
        let settings = Settings::default();
        assert_eq!(settings.server_port, 9931);
        assert_eq!(settings.listen_address, "127.0.0.1");
        assert!(settings.idle_unload_seconds > 0);
        assert!(settings.max_loaded_models >= 0);
    }

    #[test]
    fn saved_json_carries_the_expected_keys() {
        let settings = Settings {
            server_port: 9932,
            custom_serve_arguments: "--threads 4".to_string(),
            ..Settings::default()
        };
        let root = std::path::PathBuf::from("/tmp/opencode/llama-settings-test");
        let _ = std::fs::remove_dir_all(&root);
        assert!(settings.save(&root));
        let loaded = Settings::load(&root);
        assert_eq!(loaded.server_port, 9932);
        assert_eq!(loaded.custom_serve_arguments, "--threads 4");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn load_of_a_missing_directory_returns_defaults() {
        let root = std::path::PathBuf::from("/nonexistent/llama-settings-test");
        let settings = Settings::load(&root);
        assert_eq!(settings.server_port, 9931);
    }
}
