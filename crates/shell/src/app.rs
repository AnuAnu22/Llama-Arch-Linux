//! Application entry for the llama Linux shell.

use std::time::Duration;

use gtk4::gio::prelude::*;
use gtk4::{glib, Application};
use llama_backend::presets::PresetConfig;
use llama_backend::{LlamaServer, LlamaServerConfig};
use llama_common::server_auth;

use crate::settings::Settings;
use crate::window::LlamaChatWindow;

/// Default chat surface URL served by the managed llama server.
pub const DEFAULT_CHAT_URL: &str = "http://127.0.0.1:9931/";

/// How long to wait for the managed server before giving up.
const SERVER_START_TIMEOUT: Duration = Duration::from_secs(30);

/// Run the GTK application: start the managed llama server from the saved
/// settings, then host it in a WebKitGTK web view.
pub fn run() -> glib::ExitCode {
    dispatch_startup_deep_links();
    gtk4::Window::set_default_icon_name("llama");
    let settings = Settings::load(&settings_root());
    let preset_file = write_preset_file(&settings);
    let mut server = LlamaServer::new(server_config(&settings, preset_file));
    if let Err(error) = server.spawn() {
        eprintln!("failed to spawn llama server: {error}");
        return glib::ExitCode::FAILURE;
    }
    let ready = server.wait_for_health(SERVER_START_TIMEOUT);
    if !ready {
        eprintln!("llama server did not become healthy in time");
        for line in server.failure_tail(20).into_iter().rev() {
            eprintln!("  llama: {line}");
        }
        server.stop();
        return glib::ExitCode::FAILURE;
    }
    let port = settings.server_port;
    let listen_address = settings.listen_address.clone();
    drop(settings);

    let app = Application::builder()
        .application_id("org.ggml.llama.linux")
        .build();
    app.connect_activate(move |app| {
        let window = LlamaChatWindow::new(app, chat_url(port, &listen_address));
        window.present();
    });
    app.run()
}

/// The chat surface URL for the managed server: loopback when the server binds
/// loopback, the chosen interface otherwise.
pub fn chat_url(port: u16, listen_address: &str) -> String {
    let host = if listen_address.trim().is_empty() { "127.0.0.1" } else { listen_address.trim() };
    format!("http://{host}:{port}/")
}

/// The per-user data root for settings (XDG config dir based).
pub fn settings_root() -> std::path::PathBuf {
    llama_common::paths::config_dir()
}

/// Scans the process argument list for `llama://` deep links (the desktop
/// entry / single-instance launch path) and resolves each into an action.
pub fn dispatch_startup_deep_links() {
    for arg in std::env::args().skip(1) {
        if !arg.starts_with("llama://") {
            continue;
        }
        let request = llama_common::deep_link::parse(Some(&arg));
        let action = crate::deep_link::resolve(&request);
        match action {
            crate::deep_link::DeepLinkAction::OpenChat { prompt } => {
                eprintln!("deep link: open chat overlay (prompt: {:?})", prompt);
            }
            crate::deep_link::DeepLinkAction::LoadModel { model_id } => {
                eprintln!("deep link: load model {model_id}");
            }
            crate::deep_link::DeepLinkAction::Install { repo, quant } => {
                eprintln!("deep link: install repo {repo} quant={quant:?}");
            }
            crate::deep_link::DeepLinkAction::Ignore => {}
        }
    }
}

/// Builds the per-model preset data from the user settings.
pub fn preset_config(settings: &Settings) -> PresetConfig {
    let mut preset = PresetConfig::default();
    for (model, context) in &settings.model_context_lengths {
        preset.context_lengths.insert(model.clone(), *context);
    }
    for (model, kind) in &settings.model_speculative_types {
        preset.speculative_types.insert(model.clone(), kind.clone());
    }
    let cache = settings.cache_directory.clone();
    for model in llama_backend::enrolled::scan(&settings.model_folders, &[cache]) {
        preset.enrolled_models.insert(model.name.clone(), model);
    }
    preset
}

/// Renders and writes the preset INI the server is launched with.
fn write_preset_file(settings: &Settings) -> Option<std::path::PathBuf> {
    llama_backend::presets::write(
        &preset_config(settings),
        &llama_backend::presets::preset_path(),
    )
    .ok()
}

/// Builds the managed server configuration from the user settings.
fn server_config(settings: &Settings, preset_file: Option<std::path::PathBuf>) -> LlamaServerConfig {
    let host = if settings.listen_address.trim().is_empty() {
        "127.0.0.1".to_string()
    } else {
        settings.listen_address.clone()
    };

    let api_key = if server_auth::is_api_key_required(settings.require_server_api_key, Some(&host)) {
        let key = if settings.server_api_key.trim().is_empty() {
            llama_common::server_auth::generate_api_key()
        } else {
            settings.server_api_key.clone()
        };
        Some(key)
    } else {
        None
    };

    LlamaServerConfig {
        binary: llama_backend::LlamaServerConfig::default().binary,
        model: None,
        port: settings.server_port,
        host,
        api_key,
        preset_file,
        custom_args: if settings.custom_serve_arguments.trim().is_empty() {
            Vec::new()
        } else {
            llama_common::tokenize(&settings.custom_serve_arguments).expect("valid custom args")
        },
        draft_kind: None,
        cache_type_k: settings.cache_type_k.clone(),
        cache_type_v: settings.cache_type_v.clone(),
        idle_unload_seconds: settings.idle_unload_seconds,
        max_loaded_models: settings.max_loaded_models,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_chat_url_targets_the_default_server_port() {
        assert_eq!(DEFAULT_CHAT_URL, "http://127.0.0.1:9931/");
    }

    #[test]
    fn chat_url_uses_the_bound_host_and_port() {
        assert_eq!(chat_url(9931, "127.0.0.1"), "http://127.0.0.1:9931/");
        assert_eq!(chat_url(9932, "0.0.0.0"), "http://0.0.0.0:9932/");
        assert_eq!(chat_url(9933, "192.168.1.42"), "http://192.168.1.42:9933/");
        assert_eq!(chat_url(9934, "  "), "http://127.0.0.1:9934/");
    }

    #[test]
    fn server_config_defaults_to_loopback_for_blank_listen_address() {
        let settings = Settings::default();
        let config = server_config(&settings, None);
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 9931);
        assert!(config.preset_file.is_none());
    }

    #[test]
    fn preset_config_carries_context_and_speculative_overrides() {
        let mut settings = Settings::default();
        settings
            .model_context_lengths
            .insert("org/a-GGUF:Q4_K_M".into(), 8192);
        settings
            .model_speculative_types
            .insert("org/a-GGUF:Q4_K_M".into(), "draft-simple".into());
        let preset = preset_config(&settings);
        assert_eq!(preset.context_lengths["org/a-GGUF:Q4_K_M"], 8192);
        assert_eq!(preset.speculative_types["org/a-GGUF:Q4_K_M"], "draft-simple");
        let ini = llama_backend::presets::render(&preset);
        assert!(ini.contains("ctx-size = 8192"));
        assert!(ini.contains("spec-type = draft-simple"));
    }
}
