//! Application entry for the llama Linux shell.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use gtk4::gio::prelude::*;
use gtk4::glib;
use gtk4::Application;
use llama_backend::LlamaServerConfig;
use llama_backend::presets::PresetConfig;
use llama_common::server_auth;

use crate::settings::Settings;
use crate::ui::flyout::{FlyoutCommand, LlamaFlyout};
use crate::ui::state::FlyoutState;

/// Default chat surface URL served by the managed llama server.
pub const DEFAULT_CHAT_URL: &str = "http://127.0.0.1:9931/";

/// How long to wait for the managed server before giving up.
const SERVER_START_TIMEOUT: Duration = Duration::from_secs(30);

/// Startup work reported from the worker threads to the GTK main loop.
enum StartupEvent {
    /// A provisioning log line (install progress, resolution details).
    Log(String),
    /// Binary provisioning is underway; `true` when a binary already existed
    /// (an update rather than a first install).
    Installing(bool),
    /// The binary was resolved and is ready to launch.
    Resolved(llama_backend::llama_install::ResolvedBinary),
    /// Provisioning failed; the text is shown in the flyout.
    Failed(String),
    /// The managed server answered `/health`.
    Healthy,
    /// The server never became healthy.
    Unhealthy(String),
}

/// Run the GTK application: provision llama.cpp if needed, then host the
/// managed server in a WebKitGTK web view. All slow work runs off the GTK
/// thread so the flyout appears immediately.
pub fn run() -> glib::ExitCode {
    dispatch_startup_deep_links();
    let settings = Settings::load(&settings_root());
    let preset_file = write_preset_file(&settings);
    let config = server_config(&settings, preset_file);
    let state = Arc::new(FlyoutState::new(settings.clone(), config));

    let app = Application::builder()
        .application_id("org.ggml.llama.linux")
        .build();

    app.connect_startup(|_| {
        gtk4::Window::set_default_icon_name("llama");
        if let Some(display) = gtk4::gdk::Display::default() {
            crate::ui::theme::apply(&display);
        }
    });

    let started = Rc::new(std::cell::Cell::new(false));
    let state_for_activate = state.clone();
    let settings_for_activate = settings.clone();

    app.connect_activate(move |app| {
        if started.replace(true) {
            return;
        }
        let state = state_for_activate.clone();

        // The flyout is stored in a slot so its own handlers can reach it
        // (through a Weak, so there is no cycle).
        let slot: Rc<RefCell<Option<Rc<LlamaFlyout>>>> = Rc::new(RefCell::new(None));
        let cpp_version: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

        let command = {
            let weak = Rc::downgrade(&slot);
            let app = app.clone();
            let state = state.clone();
            Rc::new(move |command: &FlyoutCommand| {
                let Some(flyout) = upgrade(&weak) else { return };
                match command {
                    FlyoutCommand::OpenSettings => {
                        eprintln!("flyout: open settings");
                    }
                    FlyoutCommand::Quit => {
                        state.server.borrow_mut().stop();
                        app.quit();
                    }
                    FlyoutCommand::Relaunch => {
                        let mut server = state.server.borrow_mut();
                        let config = server.config().clone();
                        server.stop();
                        let _ = llama_backend::LlamaServer::new(config).spawn();
                        drop(server);
                        flyout.update_status("starting", None);
                    }
                    FlyoutCommand::OpenChat => {
                        let url = chat_url(
                            state.settings.borrow().server_port,
                            &state.settings.borrow().listen_address,
                        );
                        let _ = gtk4::gio::AppInfo::launch_default_for_uri(&url, None::<&gtk4::gio::AppLaunchContext>);
                    }
                }
            })
        };

        let quit = {
            let app = app.clone();
            let state = state.clone();
            Rc::new(move || {
                state.server.borrow_mut().stop();
                app.quit();
            })
        };

        let chat = {
            let state = state.clone();
            Rc::new(move |model_id: &str| {
                if !model_id.is_empty() {
                    if let Err(error) = state.load(model_id) {
                        eprintln!("load {model_id} failed: {error}");
                    }
                }
                let url = chat_url(
                    state.settings.borrow().server_port,
                    &state.settings.borrow().listen_address,
                );
                let _ = gtk4::gio::AppInfo::launch_default_for_uri(&url, None::<&gtk4::gio::AppLaunchContext>);
            })
        };

        let unload = {
            let weak = Rc::downgrade(&slot);
            Rc::new(move |model_id: &str| {
                if let Some(flyout) = upgrade(&weak) {
                    flyout.unload_action(model_id);
                }
            })
        };

        let download = {
            let weak = Rc::downgrade(&slot);
            Rc::new(move |model_id: &str| {
                if let Some(flyout) = upgrade(&weak) {
                    flyout.start_download_action(model_id);
                }
            })
        };

        let details = {
            let weak = Rc::downgrade(&slot);
            Rc::new(move |key: &str| {
                if let Some(flyout) = upgrade(&weak) {
                    flyout.show_details(key);
                }
            })
        };

        let escape = {
            let weak = Rc::downgrade(&slot);
            Rc::new(move || {
                if let Some(flyout) = upgrade(&weak) {
                    flyout.hide();
                }
            })
        };

        let flyout = Rc::new(LlamaFlyout::new(
            app,
            state.clone(),
            command,
            quit,
            chat,
            unload,
            download,
            details,
            escape,
        ));
        *slot.borrow_mut() = Some(flyout.clone());
        flyout.present();
        flyout.update_status("starting", None);
        flyout.set_empty_text("Checking llama.cpp…");

        let (sender, receiver) = mpsc::channel();
        spawn_provisioning(sender.clone(), &settings_for_activate);
        spawn_ui_pump(receiver, sender, flyout, state, cpp_version);
    });

    app.run()
}

fn upgrade(
    weak: &std::rc::Weak<RefCell<Option<Rc<LlamaFlyout>>>>,
) -> Option<Rc<LlamaFlyout>> {
    weak.upgrade().and_then(|slot| slot.borrow().clone())
}

/// Installs or locates llama.cpp on a worker thread, reporting every step.
fn spawn_provisioning(sender: Sender<StartupEvent>, settings: &Settings) {
    let configured = settings.server_binary.trim().to_string();
    let environment = std::env::var("LLAMA_BIN").ok();
    let _ = sender.send(StartupEvent::Log("Checking for llama.cpp…".into()));
    std::thread::spawn(move || {
        let configured = (!configured.is_empty()).then_some(configured.as_str());
        let environment = environment.as_deref();
        let log_sender = sender.clone();
        let mut log = move |line: &str| {
            let _ = log_sender.send(StartupEvent::Log(line.to_string()));
        };
        let resolved = llama_backend::llama_install::resolve(configured, environment);
        let existed = resolved.is_some();
        if llama_backend::llama_install::needs_install(resolved.as_ref()) {
            let _ = sender.send(StartupEvent::Installing(existed));
        }
        match llama_backend::llama_install::ensure(configured, environment, &mut log) {
            Ok(binary) => {
                let _ = sender.send(StartupEvent::Resolved(binary));
            }
            Err(error) => {
                let _ = sender.send(StartupEvent::Failed(error));
            }
        }
    });
}

/// Drains startup and download events on the GTK main loop.
fn spawn_ui_pump(
    receiver: Receiver<StartupEvent>,
    sender: Sender<StartupEvent>,
    flyout: Rc<LlamaFlyout>,
    state: Arc<FlyoutState>,
    cpp_version: Rc<RefCell<Option<String>>>,
) {
    glib::timeout_add_local(Duration::from_millis(100), move || {
        while let Ok(event) = receiver.try_recv() {
            match event {
                StartupEvent::Log(line) => {
                    eprintln!("provision: {line}");
                    flyout.set_browse_status(true, &line);
                }
                StartupEvent::Installing(existed) => {
                    let text = if existed {
                        "Updating the llama server…"
                    } else {
                        "Installing the llama server — the first run can take a few minutes…"
                    };
                    flyout.update_status("installing", cpp_version.borrow().as_deref());
                    flyout.set_empty_text(text);
                    flyout.set_browse_status(true, text);
                }
                StartupEvent::Resolved(binary) => {
                    let version = binary
                        .build
                        .map(|build| format!("b{build}"))
                        .or_else(|| binary.version.clone());
                    *cpp_version.borrow_mut() = version.clone();
                    flyout.update_status("starting", version.as_deref());
                    flyout.set_empty_text("Starting the llama server…");
                    flyout.set_browse_status(true, "Starting the llama server…");

                    state.server.borrow_mut().set_binary(binary.path.clone());
                    if let Err(error) = state.server.borrow_mut().spawn() {
                        flyout.update_status("error", version.as_deref());
                        flyout.set_browse_status(true, &format!("failed to start llama: {error}"));
                        continue;
                    }
                    spawn_health_probe(sender.clone(), state.server.borrow().config().clone());
                }
                StartupEvent::Failed(error) => {
                    flyout.update_status("error", None);
                    flyout.set_empty_text(
                        "Couldn't install the llama server — relaunch it with the button below",
                    );
                    flyout.set_browse_status(true, &error);
                }
                StartupEvent::Healthy => {
                    flyout.set_browse_status(false, "");
                    flyout.update_status("running", cpp_version.borrow().as_deref());
                    match state.sync_installed() {
                        Ok(()) => {
                            if state.installed.borrow().is_empty() {
                                flyout.set_empty_text(
                                    "No models installed yet — choose a model below to get started",
                                );
                            }
                            flyout.refresh_installed();
                        }
                        Err(error) => {
                            flyout.set_browse_status(true, &format!("model list failed: {error}"))
                        }
                    }
                }
                StartupEvent::Unhealthy(detail) => {
                    flyout.update_status("error", None);
                    flyout.set_empty_text(
                        "The llama server isn't running — relaunch it with the button below",
                    );
                    flyout.set_browse_status(true, &detail);
                }
            }
        }

        let retired = state.poll_downloads();
        if !retired.is_empty() {
            let _ = state.sync_installed();
            flyout.refresh_installed();
        }
        glib::ControlFlow::Continue
    });
}

fn spawn_health_probe(sender: Sender<StartupEvent>, config: llama_backend::LlamaServerConfig) {
    std::thread::spawn(move || {
        let deadline = Instant::now() + SERVER_START_TIMEOUT;
        while Instant::now() < deadline {
            if llama_backend::probe_health(&config) {
                let _ = sender.send(StartupEvent::Healthy);
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let _ = sender.send(StartupEvent::Unhealthy(
            "llama server did not become healthy in time".to_string(),
        ));
    });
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
pub fn write_preset_file(settings: &Settings) -> Option<std::path::PathBuf> {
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
