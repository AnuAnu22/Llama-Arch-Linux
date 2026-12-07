//! Application entry for the llama Linux shell.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk4::gio::prelude::*;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::Application;
use llama_backend::presets::PresetConfig;
use llama_backend::LlamaServerConfig;
use llama_catalog::ModelFamily;
use llama_common::server_auth;
use llama_huggingface::HubSearchResult;

use crate::handoff;
use crate::hotkey::{GlobalHotkey, HotkeyEvent};
use crate::settings::Settings;
use crate::tray::TrayAction;
use crate::ui::flyout::{FlyoutCommand, LlamaFlyout};
use crate::ui::settings_window::SettingsWindow;
use crate::ui::state::FlyoutState;
use crate::window::ChatOverlay;
use llama_common::instance_handoff::{HandoffKind, HandoffRequest};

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
    /// The remote model catalog was fetched (or failed to fetch).
    Catalog(Result<Vec<ModelFamily>, String>),
    /// The compute devices the managed llama build reports.
    Devices(Vec<llama_backend::memory::LlamaDevice>),
    /// A Hub search page; `generation` discards stale responses.
    Hub {
        generation: u64,
        query: String,
        skip: usize,
        result: Result<Vec<HubSearchResult>, llama_huggingface::HubError>,
    },
    /// One Hub repo's quantizations; `generation` discards stale responses.
    /// The worker groups the repo's GGUF files into builds and sizes each
    /// build's engram table, so the pump only has to show the page.
    HubRepo {
        generation: u64,
        repo: String,
        result: Result<Vec<llama_huggingface::Repository>, llama_huggingface::HubError>,
    },
    /// A newer app release exists on GitHub; the tag and release page are
    /// surfaced in the flyout banner and a desktop notification.
    Update { tag: String, url: String },
    /// A deep-link install resolved to a concrete build; start that download.
    InstallPicked { model_id: String },
    /// A deep-link install failed; the text is surfaced to the user.
    InstallFailed(String),
    /// The running server's model snapshot changed (the always-on poller).
    ModelsPolled(Vec<llama_backend::models::ServerModel>),
    /// A settled enrolled-folder change; the pump rewrites the preset and
    /// asks the server to re-scan.
    EnrolledChanged,
    /// An enrolled folder changed and the preset was rewritten. `Some(list)`
    /// carries the reloaded models when the server was running; `None` means
    /// nothing needed reloading.
    EnrolledReloaded(Option<Result<Vec<llama_backend::models::ServerModel>, String>>),
}

/// Run the GTK application: provision llama.cpp if needed, then host the
/// managed server in a WebKitGTK overlay. All slow work runs off the GTK
/// thread so the flyout appears immediately.
pub fn run() -> glib::ExitCode {
    // A live handoff listener means an instance is already running: this is
    // the second instance. Write the activation's request into the pending
    // slot so the primary picks it up, then leave.
    if handoff::listener_alive() {
        let request = handoff::request_from_args();
        let _ = llama_common::instance_handoff::submit(&request);
        return glib::ExitCode::SUCCESS;
    }

    // First instance: own the handoff listener and consume activations. The
    // launch arguments are stashed before the listener starts so an "Open
    // With" or `llama://` activation that started this very process is
    // consumed exactly like a second-instance one.
    let launch_request = handoff::request_from_args();
    if launch_request.kind != HandoffKind::None {
        let _ = llama_common::instance_handoff::submit(&launch_request);
    }
    let (handoff_sender, handoff_receiver) = mpsc::channel::<HandoffRequest>();
    handoff::start_listener(handoff_sender);
    let handoff_receiver_slot = Rc::new(RefCell::new(Some(handoff_receiver)));
    // Launcher entry + llama:// association + hicolor icon. Best effort, and
    // needed before the GlobalShortcuts portal can identify the app.
    let _ = crate::desktop_entry::install();

    // A generated API key must become durable before the server is launched
    // against it, or every restart mints a new one and the previous secret
    // cannot be shared/copied by the user.
    let mut settings = Settings::load(&settings_root());
    let minted_api_key = ensure_server_api_key(&mut settings);
    if minted_api_key {
        let _ = settings.save(&settings_root());
    }
    let preset_file = write_preset_file(&settings);
    let config = server_config(&settings, preset_file);
    let state = Arc::new(FlyoutState::new(settings.clone(), config));

    let app = Application::builder()
        .application_id(crate::autostart::APP_ID)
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
        let pending_model_path: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let pending_image_path: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

        let (sender, receiver) = mpsc::channel();
        let handoff_receiver = handoff_receiver_slot
            .borrow_mut()
            .take()
            .expect("the handoff listener is started once");
        let handoff_slot: Rc<Receiver<HandoffRequest>> = Rc::new(handoff_receiver);

        // The chat overlay is created (and prewarmed) before anything can
        // summon it, mirroring the Windows `_overlay = new OverlayWindow()`.
        let overlay = Rc::new(ChatOverlay::new(
            app,
            chat_url(
                settings_for_activate.server_port,
                &settings_for_activate.listen_address,
            ),
        ));

        // Settings window: built once, hidden until asked for. Saving applies
        // the endpoint/model settings and restarts a running managed server.
        let settings_window = {
            let state = state.clone();
            let overlay = overlay.clone();
            let sender = sender.clone();
            let flylet_weak = Rc::downgrade(&slot);
            let save: crate::ui::settings_window::SaveHandler = Rc::new(move |settings| {
                let restarted = apply_settings(&state, &overlay, settings)?;
                if restarted {
                    let config = state.server.borrow().config().clone();
                    spawn_health_probe(sender.clone(), config);
                }
                // The footer's API-key lock tracks the (possibly freshly
                // minted) key the server now runs with, and the download
                // destination hint follows the saved cache directory.
                if let Some(flylet) = flylet_weak.upgrade().and_then(|weak| weak.borrow().clone()) {
                    flylet.update_api_key(&state.settings.borrow().clone());
                    flylet.set_cache_hint(&state.settings.borrow().cache_directory);
                }
                Ok(())
            });
            Rc::new(SettingsWindow::new(
                app,
                settings_root(),
                Settings::load(&settings_root()),
                save,
            ))
        };

        let command = {
            let weak = Rc::downgrade(&slot);
            let app = app.clone();
            let state = state.clone();
            let overlay = overlay.clone();
            let settings_window = settings_window.clone();
            Rc::new(move |command: &FlyoutCommand| {
                let Some(flyout) = upgrade(&weak) else { return };
                match command {
                    FlyoutCommand::OpenSettings => {
                        // Hide first so the settings dialog isn't drawn behind
                        // the layer-shell flyout, whatever path opened it.
                        flyout.hide();
                        settings_window.present();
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
                        overlay.summon(state.loaded_model_id().as_deref());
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
            let overlay = overlay.clone();
            Rc::new(move |model_id: &str| {
                if !model_id.is_empty() {
                    if let Err(error) = state.load(model_id) {
                        eprintln!("load {model_id} failed: {error}");
                    }
                }
                let id = if model_id.is_empty() {
                    state.loaded_model_id()
                } else {
                    Some(model_id.to_string())
                };
                overlay.summon(id.as_deref());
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

        let load = {
            let weak = Rc::downgrade(&slot);
            Rc::new(move |model_id: &str| {
                if let Some(flyout) = upgrade(&weak) {
                    flyout.load_action(model_id);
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

        let pause = {
            let weak = Rc::downgrade(&slot);
            Rc::new(move |model_id: &str| {
                if let Some(flyout) = upgrade(&weak) {
                    flyout.pause_download_action(model_id);
                }
            })
        };

        let cancel = {
            let weak = Rc::downgrade(&slot);
            Rc::new(move |model_id: &str| {
                if let Some(flyout) = upgrade(&weak) {
                    flyout.cancel_download_action(model_id);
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

        let retry_catalog = {
            let sender = sender.clone();
            let token = settings_for_activate.hugging_face_token.clone();
            Rc::new(move || {
                let token = (!token.trim().is_empty()).then_some(token.clone());
                spawn_catalog(sender.clone(), token);
            })
        };

        let delete = {
            let weak = Rc::downgrade(&slot);
            let state = state.clone();
            Rc::new(move |model_id: &str| match state.delete(model_id) {
                Ok(()) => {
                    if let Some(flyout) = upgrade(&weak) {
                        flyout.hide_details();
                        flyout.refresh_installed();
                    }
                }
                Err(error) => eprintln!("delete {model_id} failed: {error}"),
            })
        };

        let options = {
            let state = state.clone();
            Rc::new(
                move |model_id: &str, context: Option<i64>, speculative: Option<String>| {
                    if let Err(error) = state.set_model_options(model_id, context, speculative) {
                        eprintln!("saving options for {model_id} failed: {error}");
                    }
                },
            )
        };

        let hub_generation = Rc::new(std::cell::Cell::new(0u64));
        let hub_query = {
            let weak = Rc::downgrade(&slot);
            let sender = sender.clone();
            let token = settings_for_activate.hugging_face_token.clone();
            let generation = hub_generation.clone();
            Rc::new(move |query: &str, skip: usize| {
                let current = generation.get() + 1;
                generation.set(current);
                if let Some(flyout) = upgrade(&weak) {
                    flyout
                        .set_hub_searching(true, &format!("Searching Hugging Face for “{query}”…"));
                }
                let query = query.to_string();
                let token = (!token.trim().is_empty()).then_some(token.clone());
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let client = llama_huggingface::HubClient::new(llama_catalog::HUB_URL, token);
                    let result = client.search_models_page(&query, 30, skip);
                    let _ = sender.send(StartupEvent::Hub {
                        generation: current,
                        query,
                        skip,
                        result,
                    });
                });
            })
        };

        // Opening a Hub search result: fetch the repo's GGUF files on a worker;
        // the pump groups them into quantizations for the flyout's repo page.
        let hub_repo = {
            let weak = Rc::downgrade(&slot);
            let sender = sender.clone();
            let token = settings_for_activate.hugging_face_token.clone();
            let generation = hub_generation.clone();
            Rc::new(move |repo: &str| {
                let current = generation.get() + 1;
                generation.set(current);
                if let Some(flyout) = upgrade(&weak) {
                    flyout.set_hub_searching(true, &format!("Loading quantizations for “{repo}”…"));
                }
                let repo = repo.to_string();
                let token = (!token.trim().is_empty()).then_some(token.clone());
                let sender = sender.clone();
                std::thread::spawn(move || {
                    let client = llama_huggingface::HubClient::new(llama_catalog::HUB_URL, token);
                    let result = client.list_repo_file_sizes(&repo).map(|files| {
                        let mut builds = llama_huggingface::quant::builds_for(&repo, &files);
                        // The engram table lives on disk, not in RAM/VRAM, so
                        // the fit math needs its exact size before the page is
                        // shown. A failed probe simply leaves zero.
                        client.probe_engram_tables(&mut builds, &files);
                        builds
                    });
                    let _ = sender.send(StartupEvent::HubRepo {
                        generation: current,
                        repo,
                        result,
                    });
                });
            })
        };

        let flyout = Rc::new(LlamaFlyout::new(
            app,
            state.clone(),
            command,
            quit,
            chat,
            unload,
            load,
            download,
            pause,
            cancel,
            details,
            retry_catalog,
            delete,
            options,
            hub_query,
            hub_repo,
            escape,
        ));
        *slot.borrow_mut() = Some(flyout.clone());
        flyout.connect_hub_search();
        flyout.set_cache_hint(&state.settings.borrow().cache_directory);
        flyout.present();
        flyout.update_status("starting", None);
        flyout.set_empty_text("Checking llama.cpp…");

        // Tray: the entry point once the flyout is dismissed. State shared with
        // the pump keeps the Start/Stop menu live without touching GTK from
        // the tray thread.
        let running = Arc::new(AtomicBool::new(false));
        spawn_models_supervisor(sender.clone(), state.poll_config.clone(), running.clone());
        let (tray_sender, tray_receiver) = mpsc::channel();
        let tray = crate::tray::spawn(
            tray_sender,
            running.clone(),
            format!("llama.cpp · {}", env!("CARGO_PKG_VERSION")),
        );

        // Global hotkey through the desktop portal; the sender feeds the same
        // pump as tray actions.
        let (hotkey_sender, hotkey_receiver) = mpsc::channel();
        let hotkey: Option<GlobalHotkey> = crate::hotkey::start(hotkey_sender);

        // Best-effort app-update check: surfaces a newer GitHub release.
        let update_sender = sender.clone();
        std::thread::spawn(move || {
            let current = llama_common::update_checker::Version::parse(&env!("CARGO_PKG_VERSION"))
                .unwrap_or(llama_common::update_checker::Version {
                    major: 0,
                    minor: 0,
                    build: 0,
                    revision: 0,
                });
            if let Some(update) = llama_common::update_checker::get_latest_update(current) {
                let _ = update_sender.send(StartupEvent::Update {
                    tag: update.tag.clone(),
                    url: update.release_page_url.to_string(),
                });
            }
        });

        spawn_catalog(
            sender.clone(),
            (!settings_for_activate.hugging_face_token.trim().is_empty())
                .then_some(settings_for_activate.hugging_face_token.clone()),
        );
        spawn_provisioning(sender.clone(), &settings_for_activate);
        spawn_enrolled_watch(sender.clone(), state.enrolled_roots.clone());
        spawn_ui_pump(UiPump {
            receiver,
            sender,
            flyout_slot: slot,
            flyout,
            state,
            cpp_version,
            app: app.clone(),
            settings: settings_for_activate.clone(),
            tray: tray_receiver,
            running,
            _tray: tray,
            overlay,
            settings_window,
            hotkey: hotkey_receiver,
            _hotkey: hotkey,
            hub_generation,
            handoff: handoff_slot,
            pending_model_path,
            pending_image_path,
        });
    });

    app.run()
}

/// Imports a handed-over model file into the managed models dir, refreshes
/// the model list, loads it, and opens the chat overlay on it.
fn run_model_handoff(
    state: &Arc<FlyoutState>,
    overlay: &ChatOverlay,
    app: &gtk4::Application,
    path: &str,
) -> bool {
    let models_dir = llama_common::paths::models_dir();
    let source = std::path::PathBuf::from(path);
    let result = llama_backend::local_import::import(&source, &models_dir);
    let Ok(imported) = result else {
        notify(app, "Couldn't open the model file", &result.unwrap_err());
        return false;
    };
    if imported.replaced_existing {
        notify(
            app,
            "Model imported",
            &format!(
                "The model file was already present at {}",
                imported.model_id
            ),
        );
    }
    if let Err(error) = state.reload_installed() {
        notify(app, "Couldn't refresh the model list", &error);
        return false;
    }
    if let Err(error) = state.load(&imported.model_id) {
        notify(app, "Couldn't load the model", &error);
        return false;
    }
    overlay.summon(Some(&imported.model_id));
    true
}

fn upgrade(weak: &std::rc::Weak<RefCell<Option<Rc<LlamaFlyout>>>>) -> Option<Rc<LlamaFlyout>> {
    weak.upgrade().and_then(|slot| slot.borrow().clone())
}

/// Mints (and persists) a server API key when the user enabled one and none
/// is stored yet; returns whether the key was minted. Without persistence
/// every restart would mint a fresh key, leaving the previous secret
/// uncopyable and the server unable to serve a key the user can see.
fn ensure_server_api_key(settings: &mut Settings) -> bool {
    if settings.require_server_api_key && settings.server_api_key.trim().is_empty() {
        settings.server_api_key = llama_common::server_auth::generate_api_key();
        true
    } else {
        false
    }
}

/// Persists settings, rebuilds the server configuration, and restarts the
/// managed server when it was healthy. Returns whether a restart happened.
fn apply_settings(
    state: &Arc<FlyoutState>,
    overlay: &ChatOverlay,
    settings: &Settings,
) -> Result<bool, String> {
    let root = settings_root();
    // A freshly enabled API-key requirement mints a key so the running server
    // can be handed it and the user can copy it from the footer. Everything is
    // persisted after minting, so a cache-directory change survives a restart.
    let mut effective = settings.clone();
    ensure_server_api_key(&mut effective);
    if !effective.save(&root) {
        return Err(format!(
            "could not save settings to {}",
            Settings::path_for(&root).display()
        ));
    }

    let was_running = state.server.borrow().is_healthy();
    let preset = write_preset_file(&effective);
    let config = server_config(&effective, preset);

    *state.settings.borrow_mut() = effective.clone();
    // Keep the folder watcher pointed at the current enrolment.
    if let Ok(mut roots) = state.enrolled_roots.lock() {
        *roots = effective.model_folders.clone();
    }
    // Keep the `/models` supervisor pointed at the new endpoint/config.
    if let Ok(mut poll_config) = state.poll_config.lock() {
        *poll_config = config.clone();
    }
    {
        let mut runtime = state.server.borrow_mut();
        runtime.set_config(config);
        // Re-resolve with the (possibly new) override so the restart uses the
        // binary the runtime card reports.
        let configured = settings.server_binary.trim();
        let environment = std::env::var("LLAMA_BIN").ok();
        if let Some(binary) = llama_backend::llama_install::resolve(
            (!configured.is_empty()).then_some(configured),
            environment.as_deref(),
        ) {
            runtime.set_binary(binary.path);
        }
        if was_running {
            runtime.stop();
            runtime
                .spawn()
                .map_err(|error| format!("could not restart the server: {error}"))?;
        }
    }

    overlay.set_base_url(chat_url(settings.server_port, &settings.listen_address));
    Ok(was_running)
}

/// Polls the running server's `/models` and reports changes only, mirroring
/// the Windows supervisor's change-gated publish. Fast (500 ms) while the list
/// is changing, settling to 2 s once it is static; idles while stopped.
fn spawn_models_supervisor(
    sender: Sender<StartupEvent>,
    config: Arc<std::sync::Mutex<LlamaServerConfig>>,
    running: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let mut previous: Option<Vec<llama_backend::models::ServerModel>> = None;
        loop {
            // Reset after a stop so the next start publishes a fresh list.
            if !running.load(Ordering::Relaxed) {
                previous = None;
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            let config = match config.lock() {
                Ok(config) => config.clone(),
                Err(_) => {
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };
            match llama_backend::models::list_models(&config, false) {
                Ok(models) => {
                    if !llama_backend::snapshot::snapshots_equal(previous.as_deref(), &models) {
                        let changed = previous.is_some();
                        previous = Some(models.clone());
                        let _ = sender.send(StartupEvent::ModelsPolled(models));
                        std::thread::sleep(if changed {
                            Duration::from_millis(500)
                        } else {
                            Duration::from_secs(2)
                        });
                        continue;
                    }
                }
                // A failed fetch is transient; the health probe owns the
                // stopped/running transition. Avoid a busy retry loop.
                Err(_) => {}
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// Polls the enrolled folders for GGUF changes and reports a settled change —
/// the Linux equivalent of the Windows `EnrolledFolderWatcher`. Polling (over
/// an inotify watch) keeps this dependency-free and still covers network
/// shares whose change notifications never fire.
fn spawn_enrolled_watch(sender: Sender<StartupEvent>, roots: Arc<std::sync::Mutex<Vec<String>>>) {
    const POLL: Duration = Duration::from_secs(2);
    std::thread::spawn(move || {
        let snapshot = || roots.lock().map(|roots| roots.clone()).unwrap_or_default();
        let mut committed = llama_backend::enrolled::fingerprint(&snapshot());
        let mut pending: Option<u64> = None;
        loop {
            std::thread::sleep(POLL);
            let current = llama_backend::enrolled::fingerprint(&snapshot());
            if current == committed {
                pending = None;
                continue;
            }
            // One quiet poll before firing: a bulk copy/delete becomes one
            // reload instead of an event storm (the Windows quiet period).
            if pending == Some(current) {
                committed = current;
                pending = None;
                let _ = sender.send(StartupEvent::EnrolledChanged);
            } else {
                pending = Some(current);
            }
        }
    });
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

/// Everything the periodic UI loop owns. Grouped so the closure can be
/// destructured without a long parameter list.
struct UiPump {
    receiver: Receiver<StartupEvent>,
    sender: Sender<StartupEvent>,
    /// Keeps the flyout's handler slot alive: every flyout callback reaches
    /// the flyout through a Weak into this slot, so dropping it would silence
    /// downloads, settings, chat, and friends. No cycle: the flyout's own
    /// closures hold only Weak refs back into it.
    flyout_slot: Rc<RefCell<Option<Rc<LlamaFlyout>>>>,
    flyout: Rc<LlamaFlyout>,
    state: Arc<FlyoutState>,
    cpp_version: Rc<RefCell<Option<String>>>,
    app: Application,
    settings: Settings,
    tray: Receiver<TrayAction>,
    running: Arc<AtomicBool>,
    /// Dropping the handle stops the tray service; keep it for the app's life.
    _tray: Option<ksni::blocking::Handle<crate::tray::LlamaTray>>,
    overlay: Rc<ChatOverlay>,
    settings_window: Rc<SettingsWindow>,
    hotkey: Receiver<HotkeyEvent>,
    /// Dropping the handle closes the portal session and unbinds the hotkey.
    _hotkey: Option<GlobalHotkey>,
    /// The latest Hub search generation; older responses are dropped.
    hub_generation: Rc<std::cell::Cell<u64>>,
    /// Incoming second-instance handoffs (deep links, Open With, installs).
    handoff: Rc<Receiver<HandoffRequest>>,
    /// A model file handed over while the server was still starting.
    pending_model_path: Rc<RefCell<Option<String>>>,
    /// A shared image waiting for an image-capable model to be loaded.
    pending_image_path: Rc<RefCell<Option<String>>>,
}

/// Drains startup, download, tray, and hotkey events on the GTK main loop.
fn spawn_ui_pump(pump: UiPump) {
    let UiPump {
        receiver,
        sender,
        flyout_slot,
        flyout,
        state,
        cpp_version,
        app,
        settings,
        tray,
        running,
        _tray,
        overlay,
        settings_window,
        hotkey,
        _hotkey,
        hub_generation,
        handoff,
        pending_model_path,
        pending_image_path,
    } = pump;

    glib::timeout_add_local(Duration::from_millis(100), move || {
        // A `move` closure only captures the locals it references. The tray
        // handle, the portal hotkey, and the flyout's handler slot all stop
        // being useful when dropped (the slot silences every flyout callback),
        // so they must be moved into the pump explicitly and kept alive as
        // long as it runs.
        let _keepalive = (&_tray, &_hotkey, &flyout_slot);
        while let Ok(event) = hotkey.try_recv() {
            match event {
                HotkeyEvent::ToggleOverlay => {
                    overlay.toggle(state.loaded_model_id().as_deref());
                }
            }
        }

        while let Ok(action) = tray.try_recv() {
            match action {
                TrayAction::Toggle => {
                    settings_window.hide();
                    flyout.toggle();
                }
                TrayAction::Chat => {
                    flyout.hide();
                    overlay.summon(state.loaded_model_id().as_deref());
                }
                TrayAction::Settings => {
                    flyout.hide();
                    settings_window.present();
                }
                TrayAction::ToggleServer => {
                    if running.load(Ordering::Relaxed) {
                        state.server.borrow_mut().stop();
                        running.store(false, Ordering::Relaxed);
                        flyout.update_status("stopped", cpp_version.borrow().as_deref());
                        flyout.set_empty_text("The llama server is stopped");
                        flyout.set_browse_status(true, "The llama server is stopped");
                    } else {
                        flyout.update_status("starting", cpp_version.borrow().as_deref());
                        flyout.set_empty_text("Starting the llama server…");
                        flyout.set_browse_status(true, "Starting the llama server…");
                        spawn_provisioning(sender.clone(), &settings);
                    }
                }
                TrayAction::Quit => {
                    state.server.borrow_mut().stop();
                    app.quit();
                }
            }
        }

        if let Some(path) = pending_image_path.borrow().clone() {
            let model_id = state.loaded_model_id();
            if model_supports_image(&state, model_id.as_deref()) {
                pending_image_path.borrow_mut().take();
                overlay.summon_with_image(model_id.as_deref(), &path);
            }
        }

        while let Ok(request) = handoff.try_recv() {
            match request.kind {
                HandoffKind::Text => {
                    let text = request.text.clone().unwrap_or_default();
                    let model_id = state.loaded_model_id().unwrap_or_default();
                    let overlay_ref = overlay.clone();
                    let text_ref = text.clone();
                    let id_ref = model_id.clone();
                    overlay_ref.summon_with_prompt(Some(id_ref.as_str()), &text_ref);
                }
                HandoffKind::ModelPath => {
                    let path = request.model_path.clone().unwrap_or_default();
                    let path_ref = path.clone();
                    if state.server.borrow().is_healthy() {
                        run_model_handoff(&state, &overlay, &app, &path_ref);
                    } else {
                        pending_model_path.borrow_mut().replace(path);
                    }
                }
                HandoffKind::ModelId => {
                    let model_id = request.model_id.clone().unwrap_or_default();
                    let known = state.installed.borrow().iter().any(|m| m.id == model_id);
                    if known {
                        if let Err(error) = state.load(&model_id) {
                            eprintln!("handoff: load {model_id} failed: {error}");
                        }
                        overlay.summon(Some(&model_id));
                    } else {
                        notify(
                            &app,
                            "Model not found",
                            &format!(
                                "The model '{model_id}' isn't available on this server yet - open the flyout and pick one."
                            ),
                        );
                    }
                }
                HandoffKind::Install => {
                    let repo = request.repo.clone().unwrap_or_default();
                    let quant = request.quant.clone();
                    let token = (!state.settings.borrow().hugging_face_token.trim().is_empty())
                        .then(|| state.settings.borrow().hugging_face_token.clone());
                    let vram = {
                        let devices = state.devices.borrow();
                        llama_backend::memory::sum_total_vram(&devices)
                    };
                    let ram = state
                        .system_memory
                        .borrow()
                        .map(|(total, _)| total)
                        .unwrap_or(0);
                    let sender_ref = sender.clone();
                    let repo_ref = repo.clone();
                    let quant_ref = quant.clone();
                    let token_ref = token.clone();
                    let vram_ref = vram;
                    let ram_ref = ram;
                    std::thread::spawn(move || {
                        let client =
                            llama_huggingface::HubClient::new(llama_catalog::HUB_URL, token_ref);
                        let files = client.list_repo_files(&repo_ref, None);
                        let Ok(files) = files else {
                            let _ = sender_ref.send(StartupEvent::InstallFailed(format!(
                                "Couldn't list {repo_ref}: the Hugging Face request failed"
                            )));
                            return;
                        };
                        let mut builds = llama_huggingface::quant::builds_for(&repo_ref, &files);
                        // The engram/PLE table is mapped from disk, never loaded
                        // into RAM/VRAM, so size it before the fit check — the
                        // same deduction the flyout's badges make. An explicit
                        // quant request skips the ranking, so it skips probing.
                        if quant_ref.is_none() {
                            client.probe_engram_tables(&mut builds, &files);
                        }
                        let Some(build) = llama_huggingface::quant::select_quant(
                            &builds,
                            vram_ref + ram_ref,
                            quant_ref.as_deref(),
                        ) else {
                            let _ = sender_ref.send(StartupEvent::InstallFailed(format!(
                                "{repo_ref} has no downloadable GGUF quants"
                            )));
                            return;
                        };
                        let model_id = format!("{}:{}", repo_ref, build.quant);
                        let _ = sender_ref.send(StartupEvent::InstallPicked { model_id });
                    });
                }
                HandoffKind::None => {}
                HandoffKind::Image => {
                    let path = request.model_path.clone().unwrap_or_default();
                    if !llama_common::shared_image::is_image_path(Some(&path)) {
                        eprintln!("handoff: ignoring unsupported image {path}");
                        continue;
                    }
                    let model_id = state.loaded_model_id();
                    if model_supports_image(&state, model_id.as_deref()) {
                        overlay.summon_with_image(model_id.as_deref(), &path);
                    } else {
                        pending_image_path.borrow_mut().replace(path);
                        notify(
                            &app,
                            "Waiting for an image-capable model",
                            "The shared image will attach once a model that supports images is loaded - pick one in the chat.",
                        );
                    }
                }
            }
        }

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
                        running.store(false, Ordering::Relaxed);
                        flyout.update_status("error", version.as_deref());
                        flyout.set_browse_status(true, &format!("failed to start llama: {error}"));
                        continue;
                    }
                    spawn_health_probe(sender.clone(), state.server.borrow().config().clone());
                }
                StartupEvent::Failed(error) => {
                    running.store(false, Ordering::Relaxed);
                    flyout.update_status("error", None);
                    flyout.set_empty_text(
                        "Couldn't install the llama server — relaunch it with the button below",
                    );
                    flyout.set_browse_status(true, &error);
                }
                StartupEvent::Healthy => {
                    running.store(true, Ordering::Relaxed);
                    flyout.set_browse_status(false, "");
                    flyout.update_status("running", cpp_version.borrow().as_deref());
                    flyout.update_api_key(&state.settings.borrow().clone());
                    let binary = state.server.borrow().config().binary.clone();
                    spawn_device_probe(sender.clone(), binary);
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
                    if let Some(path) = pending_model_path.borrow().clone() {
                        pending_model_path.borrow_mut().take();
                        run_model_handoff(&state, &overlay, &app, &path);
                    }
                }
                StartupEvent::Unhealthy(detail) => {
                    running.store(false, Ordering::Relaxed);
                    flyout.update_status("error", None);
                    flyout.set_empty_text(
                        "The llama server isn't running — relaunch it with the button below",
                    );
                    flyout.set_browse_status(true, &detail);
                }
                StartupEvent::Catalog(result) => match result {
                    Ok(families) => {
                        *state.families.borrow_mut() = families;
                        flyout.set_browse_status(false, "");
                        // The list is continuous: installed models followed by
                        // the catalog tail, so a catalog arrival only needs a
                        // refresh (the details page, when open, stays put).
                        if !flyout.details_host.get_visible() {
                            flyout.refresh_installed();
                        }
                    }
                    Err(error) => {
                        flyout.set_catalog_error(&format!(
                            "Couldn't load the model catalog: {error}"
                        ));
                    }
                },
                StartupEvent::Devices(devices) => {
                    flyout.update_devices(&devices);
                    *state.devices.borrow_mut() = devices;
                }
                StartupEvent::Update { tag, url } => {
                    flyout.show_update(&tag, &url);
                    notify(
                        &app,
                        "Llama update available",
                        &format!("Version {tag} is out - see the release notes."),
                    );
                }
                StartupEvent::ModelsPolled(models) => {
                    *state.installed.borrow_mut() = models
                        .into_iter()
                        .map(crate::ui::state::InstalledModel::from)
                        .collect();
                    flyout.refresh_installed();
                }
                StartupEvent::EnrolledChanged => {
                    let settings = state.settings.borrow().clone();
                    let config = state.server.borrow().config().clone();
                    let server_running = running.load(Ordering::Relaxed);
                    let sender = sender.clone();
                    std::thread::spawn(move || {
                        // Re-render the preset first: the server reads this
                        // file when the reload request lands.
                        let _ = write_preset_file(&settings);
                        if !server_running {
                            let _ = sender.send(StartupEvent::EnrolledReloaded(None));
                            return;
                        }
                        let result = llama_backend::models::list_models(&config, true);
                        let _ = sender.send(StartupEvent::EnrolledReloaded(Some(result)));
                    });
                }
                StartupEvent::EnrolledReloaded(result) => {
                    let Some(result) = result else {
                        continue;
                    };
                    match result {
                        Ok(models) => {
                            *state.installed.borrow_mut() = models
                                .into_iter()
                                .map(crate::ui::state::InstalledModel::from)
                                .collect();
                            flyout.refresh_installed();
                        }
                        Err(error) => {
                            eprintln!("enrolled-folder refresh failed: {error}");
                        }
                    }
                }
                StartupEvent::InstallPicked { model_id } => {
                    state.start_download(model_id, None);
                }
                StartupEvent::InstallFailed(detail) => {
                    notify(&app, "Couldn't install model", &detail);
                }
                StartupEvent::Hub {
                    generation,
                    query,
                    skip,
                    result,
                } => {
                    if generation != hub_generation.get() {
                        continue;
                    }
                    match result {
                        Ok(page) => {
                            let page_len = page.len();
                            let mut hub = state.hub.borrow_mut();
                            if skip == 0 {
                                hub.results = page;
                                hub.shown = 0;
                            } else {
                                hub.results.extend(page);
                            }
                            hub.query = query.clone();
                            hub.shown = hub.results.len();
                            hub.skip = hub.shown;
                            hub.searching = false;
                            hub.no_results = hub.results.is_empty();
                            let all = hub.results.clone();
                            let denominator = all.len();
                            let status = if denominator == 0 {
                                format!("No GGUF repos for “{query}”")
                            } else {
                                format!("{denominator} GGUF repos for “{query}”")
                            };
                            drop(hub);
                            flyout.set_hub_results_page(&all, &query, page_len == 30);
                            flyout.set_hub_searching(false, &status);
                        }
                        Err(error) => {
                            let token_configured =
                                !state.settings.borrow().hugging_face_token.trim().is_empty();
                            let exception = if error.is_network() {
                                Some("HttpRequestException")
                            } else {
                                None
                            };
                            let failure = llama_common::hub_search_failure::classify(
                                error.http_status(),
                                exception,
                                token_configured,
                            );
                            let mut hub = state.hub.borrow_mut();
                            hub.searching = false;
                            hub.no_results = false;
                            drop(hub);
                            flyout.set_hub_error(&failure.text());
                        }
                    }
                }
                StartupEvent::HubRepo {
                    generation,
                    repo,
                    result,
                } => {
                    if generation != hub_generation.get() {
                        continue;
                    }
                    match result {
                        Ok(builds) => {
                            let status = if builds.is_empty() {
                                format!("No downloadable GGUF builds in {repo}")
                            } else {
                                format!(
                                    "{} quantizations for {}",
                                    builds.len(),
                                    llama_huggingface::family::display_name(&repo)
                                )
                            };
                            flyout.set_hub_repo_page(&repo, &builds, &status);
                        }
                        Err(error) => {
                            flyout.set_hub_error(&format!("{error}"));
                        }
                    }
                }
            }
        }

        let retired = state.poll_downloads();
        if !retired.is_empty() {
            let _ = state.sync_installed();
            flyout.refresh_installed();
            for model_id in &retired {
                notify(&app, "Download complete", model_id);
            }
        }
        glib::ControlFlow::Continue
    });
}

/// Fetches the remote catalog on a worker thread.
fn spawn_catalog(sender: Sender<StartupEvent>, token: Option<String>) {
    std::thread::spawn(move || {
        let result =
            llama_catalog::fetch_families(token.as_deref()).map_err(|error| error.to_string());
        let _ = sender.send(StartupEvent::Catalog(result));
    });
}

/// Probes the managed llama build for its compute devices.
fn spawn_device_probe(sender: Sender<StartupEvent>, binary: std::path::PathBuf) {
    std::thread::spawn(move || {
        let probe = llama_backend::memory::probe_devices(&binary);
        if probe.succeeded {
            let _ = sender.send(StartupEvent::Devices(probe.devices));
        }
    });
}

/// Whether the currently loaded model accepts image inputs.
fn model_supports_image(state: &FlyoutState, model_id: Option<&str>) -> bool {
    let Some(model_id) = model_id else {
        return false;
    };
    state
        .installed
        .borrow()
        .iter()
        .find(|model| model.id == model_id)
        .is_some_and(|model| {
            model
                .input_modalities
                .iter()
                .any(|modality| modality.eq_ignore_ascii_case("image"))
        })
}

/// Sends a desktop notification through the application's notification id.
fn notify(app: &Application, title: &str, body: &str) {
    let notification = gtk4::gio::Notification::new(title);
    notification.set_body(Some(body));
    notification.set_icon(&gtk4::gio::ThemedIcon::new("llama"));
    app.send_notification(Some("llama-download"), &notification);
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
    let host = if listen_address.trim().is_empty() {
        "127.0.0.1"
    } else {
        listen_address.trim()
    };
    format!("http://{host}:{port}/")
}

/// The per-user data root for settings (XDG config dir based).
pub fn settings_root() -> std::path::PathBuf {
    llama_common::paths::config_dir()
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
pub(crate) fn server_config(
    settings: &Settings,
    preset_file: Option<std::path::PathBuf>,
) -> LlamaServerConfig {
    let host = if settings.listen_address.trim().is_empty() {
        "127.0.0.1".to_string()
    } else {
        settings.listen_address.clone()
    };

    let api_key = if server_auth::is_api_key_required(settings.require_server_api_key, Some(&host))
    {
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
        models_dir: Some(llama_common::paths::models_dir()),
        cache_directory: if settings.cache_directory.trim().is_empty() {
            None
        } else {
            Some(std::path::PathBuf::from(&settings.cache_directory))
        },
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
        assert_eq!(
            preset.speculative_types["org/a-GGUF:Q4_K_M"],
            "draft-simple"
        );
        let ini = llama_backend::presets::render(&preset);
        assert!(ini.contains("ctx-size = 8192"));
        assert!(ini.contains("spec-type = draft-simple"));
    }
}
