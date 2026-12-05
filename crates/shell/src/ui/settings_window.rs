//! Native settings window mirroring the Windows `SettingsWindow`: a left
//! navigation rail (General / Identity / Llama), cards per setting, and a
//! Save / Cancel footer. Saving validates, applies startup integration, and
//! hands the settings to the app, which restarts the managed server when a
//! launch-affecting value changed.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    glib, AlertDialog, ApplicationWindow, Box as GtkBox, Button, DropDown, Entry, Label, ListBox,
    ListBoxRow, Orientation, PasswordEntry, ScrolledWindow, Separator, SpinButton, Stack, Switch,
};

use crate::settings::Settings;
use crate::ui::assets;

/// Called after validation: persists and applies the settings. Returning an
/// error keeps the window open and shows the message.
pub type SaveHandler = Rc<dyn Fn(&Settings) -> Result<(), String>>;

/// The cache-quantization types `llama serve` accepts for `--cache-type-k/v`.
const CACHE_TYPES: &[&str] = &[
    "f32", "f16", "bf16", "q8_0", "q4_0", "q4_1", "iq4_nl", "q5_0", "q5_1",
];

/// Idle-unload choices, in seconds; `-1` disables idle unloading.
const IDLE_CHOICES: &[(&str, i64)] = &[
    ("Never", -1),
    ("1 minute", 60),
    ("5 minutes", 300),
    ("15 minutes", 900),
    ("30 minutes", 1800),
    ("1 hour", 3600),
];

/// The widget handles and data the save/install callbacks need.
#[derive(Clone)]
struct Form {
    window: ApplicationWindow,
    root: PathBuf,
    loaded: Rc<RefCell<Settings>>,
    on_save: SaveHandler,
    status: Label,
    launch: Switch,
    cache: Entry,
    folders: Rc<RefCell<Vec<String>>>,
    folders_box: GtkBox,
    token: PasswordEntry,
    port: SpinButton,
    listen: DropDown,
    listen_values: Rc<Vec<String>>,
    api_key: Switch,
    api_key_note: Label,
    idle: DropDown,
    idle_values: Rc<Vec<i64>>,
    max_models: SpinButton,
    kv_k: DropDown,
    kv_v: DropDown,
    custom: Entry,
    custom_error: Label,
    binary: Entry,
    install_status: Label,
    install_button: Button,
    runtime: Label,
}

/// The settings window. Built once and reloaded from disk each time it opens.
pub struct SettingsWindow {
    window: ApplicationWindow,
    form: Form,
}

impl SettingsWindow {
    pub fn new(
        app: &gtk4::Application,
        root: PathBuf,
        settings: Settings,
        on_save: SaveHandler,
    ) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Llama Settings")
            .decorated(false)
            .default_width(960)
            .default_height(560)
            .build();
        window.add_css_class("llama-settings");

        let logo_key = assets::brand_logo_key(assets::dark_theme());
        let logo = gtk4::Image::from_pixbuf(assets::pixbuf(logo_key).as_ref());
        logo.set_pixel_size(16);
        let title = Label::new(Some("Settings"));
        title.add_css_class("llama-settings-title");
        let close = Button::from_icon_name("window-close-symbolic");
        close.add_css_class("llama-icon-button");
        close.set_tooltip_text(Some("Close"));
        {
            let window = window.clone();
            close.connect_clicked(move |_| window.close());
        }
        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let titlebar = GtkBox::new(Orientation::Horizontal, 8);
        titlebar.add_css_class("llama-settings-titlebar");
        titlebar.append(&logo);
        titlebar.append(&title);
        titlebar.append(&spacer);
        titlebar.append(&close);

        // ---- Navigation rail.
        let nav = ListBox::new();
        nav.add_css_class("llama-settings-nav");
        nav.set_width_request(190);
        for label in ["General", "Identity", "Llama"] {
            let row = ListBoxRow::new();
            let text = Label::new(Some(label));
            text.set_halign(gtk4::Align::Start);
            text.set_margin_top(10);
            text.set_margin_bottom(10);
            text.set_margin_start(8);
            text.set_margin_end(8);
            row.set_child(Some(&text));
            nav.append(&row);
        }

        let stack = Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
        stack.set_transition_duration(120);
        {
            let stack = stack.clone();
            nav.connect_row_selected(move |_, row| {
                let Some(row) = row else { return };
                let name = match row.index() {
                    0 => "general",
                    1 => "identity",
                    _ => "llama",
                };
                stack.set_visible_child_name(name);
            });
        }

        // ---- General page.
        let general = page("General", "Startup, storage, and model discovery");
        let launch = Switch::new();
        let launch_card = card(
            "Launch at startup",
            "Start Llama automatically when you sign in.",
        );
        launch_card.append(&switch_row("Launch at startup", "", &launch));
        general.append(&launch_card);

        let hotkey_card = card(
            "Chat overlay",
            "Press Alt+Space anywhere to open the chat overlay for the loaded model. Press Esc to dismiss it.",
        );
        general.append(&hotkey_card);

        let cache = Entry::new();
        cache.set_hexpand(true);
        let cache_card = card(
            "Local models cache",
            "Where downloaded model files are stored on disk.",
        );
        cache_card.append(&path_row(&cache, "Browse", {
            let window = window.clone();
            let cache = cache.clone();
            move || pick_folder(&window, &cache)
        }));
        general.append(&cache_card);

        let folders: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let folders_box = GtkBox::new(Orientation::Vertical, 4);
        let folders_card = card(
            "Model folders",
            "Folders scanned for GGUF models you already have on disk.",
        );
        folders_card.append(&folders_box);
        let add_folder = Button::with_label("Add folder");
        {
            let window = window.clone();
            let folders = folders.clone();
            let folders_box = folders_box.clone();
            add_folder.connect_clicked(move |_| {
                let folders = folders.clone();
                let folders_box = folders_box.clone();
                let window = window.clone();
                pick_folder_with(&window, move |path| {
                    let mut list = folders.borrow_mut();
                    if !list.iter().any(|existing| existing == &path) {
                        list.push(path);
                        drop(list);
                        render_folders(&folders, &folders_box);
                    }
                });
            });
        }
        let folder_actions = GtkBox::new(Orientation::Horizontal, 6);
        folder_actions.append(&add_folder);
        folders_card.append(&folder_actions);
        general.append(&folders_card);

        let logs_card = card(
            "Logs",
            "The managed server's output is written to the log folder.",
        );
        let open_logs = Button::with_label("Open log folder");
        open_logs.connect_clicked(move |_| {
            let path = llama_common::paths::log_dir();
            let _ = std::fs::create_dir_all(&path);
            let _ = gtk4::gio::AppInfo::launch_default_for_uri(
                &format!("file://{}", path.to_string_lossy()),
                None::<&gtk4::gio::AppLaunchContext>,
            );
        });
        logs_card.append(&open_logs);
        general.append(&logs_card);

        // ---- Identity page.
        let identity = page("Identity", "Hugging Face account");
        let token = PasswordEntry::new();
        token.set_show_peek_icon(true);
        token.set_hexpand(true);
        token.set_placeholder_text(Some("hf_…"));
        let identity_card = card(
            "Hugging Face token",
            "Needed only for private or gated repositories. Stored protected in your settings file.",
        );
        identity_card.append(&token);
        identity.append(&identity_card);

        // ---- Llama page.
        let llama = page("Llama", "The local llama.cpp server");
        let addresses = llama_common::listen_addresses::ListenAddresses::list();
        let mut listen_values = Vec::new();
        let mut listen_labels = Vec::new();
        for address in &addresses {
            listen_values.push(address.address.clone());
            listen_labels.push(format!("{} · {}", address.address, address.name));
        }
        if listen_values.is_empty() {
            listen_values.push("127.0.0.1".to_string());
            listen_labels.push("127.0.0.1 · Loopback".to_string());
        }
        let listen_refs: Vec<&str> = listen_labels.iter().map(String::as_str).collect();
        let listen = DropDown::from_strings(&listen_refs);

        let port = SpinButton::with_range(1.0, 65535.0, 1.0);
        port.set_numeric(true);
        port.set_valign(gtk4::Align::Center);

        let endpoint_card = card("Endpoint", "Where the llama server listens.");
        let endpoint_row = GtkBox::new(Orientation::Horizontal, 8);
        let port_label = Label::new(Some("Port"));
        port_label.add_css_class("llama-body");
        endpoint_row.append(&port_label);
        endpoint_row.append(&port);
        let listen_label = Label::new(Some("Address"));
        listen_label.add_css_class("llama-body");
        listen_label.set_margin_start(12);
        endpoint_row.append(&listen_label);
        endpoint_row.append(&listen);
        endpoint_card.append(&endpoint_row);

        let api_key = Switch::new();
        let api_key_note = Label::new(None);
        api_key_note.add_css_class("llama-caption");
        api_key_note.set_halign(gtk4::Align::Start);
        api_key_note.set_wrap(true);
        endpoint_card.append(&switch_row("Require an API key", "", &api_key));
        endpoint_card.append(&api_key_note);
        llama.append(&endpoint_card);

        let idle_values: Rc<Vec<i64>> =
            Rc::new(IDLE_CHOICES.iter().map(|(_, seconds)| *seconds).collect());
        let idle_labels: Vec<&str> = IDLE_CHOICES.iter().map(|(label, _)| *label).collect();
        let idle = DropDown::from_strings(&idle_labels);
        let idle_card = card(
            "Idle unload",
            "Unload the model after this much idle time to free memory.",
        );
        idle_card.append(&idle);
        llama.append(&idle_card);

        let max_models = SpinButton::with_range(0.0, 64.0, 1.0);
        max_models.set_numeric(true);
        let models_card = card(
            "Maximum loaded models",
            "How many models the server may keep resident at once. 0 means unlimited.",
        );
        models_card.append(&max_models);
        llama.append(&models_card);

        let kv_k = DropDown::from_strings(CACHE_TYPES);
        let kv_v = DropDown::from_strings(CACHE_TYPES);
        let kv_card = card(
            "KV cache type",
            "Quantize the key and value caches to save memory at a small quality cost.",
        );
        let kv_row = GtkBox::new(Orientation::Horizontal, 8);
        let k_label = Label::new(Some("Keys"));
        k_label.add_css_class("llama-body");
        kv_row.append(&k_label);
        kv_row.append(&kv_k);
        let v_label = Label::new(Some("Values"));
        v_label.add_css_class("llama-body");
        v_label.set_margin_start(12);
        kv_row.append(&v_label);
        kv_row.append(&kv_v);
        kv_card.append(&kv_row);
        llama.append(&kv_card);

        let custom = Entry::new();
        custom.set_hexpand(true);
        custom.set_placeholder_text(Some("--threads 8 --flash-attn"));
        let custom_error = Label::new(None);
        custom_error.add_css_class("llama-caption");
        custom_error.add_css_class("llama-error");
        custom_error.set_halign(gtk4::Align::Start);
        custom_error.set_wrap(true);
        custom_error.set_visible(false);
        let custom_card = card(
            "Custom serve arguments",
            "Extra flags appended to the managed server's command line. App-managed flags are reserved.",
        );
        custom_card.append(&custom);
        custom_card.append(&custom_error);
        llama.append(&custom_card);

        let binary = Entry::new();
        binary.set_hexpand(true);
        binary.set_placeholder_text(Some("Auto-detect (llama on PATH, else ~/.llama-app)"));
        let install_status = Label::new(None);
        install_status.add_css_class("llama-caption");
        install_status.set_halign(gtk4::Align::Start);
        install_status.set_wrap(true);
        let install_button = Button::with_label("Install or update");
        let binary_card = card(
            "Server binary",
            "A specific llama.cpp executable to run. Leave empty to use the app-managed build.",
        );
        let binary_row = GtkBox::new(Orientation::Horizontal, 6);
        binary_row.append(&binary);
        let binary_browse = Button::with_label("Browse");
        {
            let window = window.clone();
            let binary = binary.clone();
            binary_browse.connect_clicked(move |_| {
                pick_file(&window, &binary);
            });
        }
        binary_row.append(&binary_browse);
        binary_card.append(&binary_row);
        let install_row = GtkBox::new(Orientation::Horizontal, 6);
        install_row.append(&install_button);
        install_row.append(&install_status);
        binary_card.append(&install_row);
        llama.append(&binary_card);

        let runtime_card = card("Runtime", "The server currently in use.");
        let runtime_label = Label::new(None);
        runtime_label.add_css_class("llama-body");
        runtime_label.set_halign(gtk4::Align::Start);
        runtime_label.set_wrap(true);
        runtime_card.append(&runtime_label);
        llama.append(&runtime_card);

        for (name, page) in [
            ("general", &general),
            ("identity", &identity),
            ("llama", &llama),
        ] {
            let scrolled = ScrolledWindow::new();
            scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
            scrolled.set_child(Some(page));
            stack.add_named(&scrolled, Some(name));
        }
        stack.set_visible_child_name("general");
        nav.select_row(nav.row_at_index(0).as_ref());

        let body = GtkBox::new(Orientation::Horizontal, 0);
        body.append(&nav);
        let separator = Separator::new(Orientation::Vertical);
        separator.add_css_class("llama-divider");
        body.append(&separator);
        body.append(&stack);
        body.set_vexpand(true);

        let status = Label::new(None);
        status.add_css_class("llama-caption");
        status.set_halign(gtk4::Align::Start);
        status.set_hexpand(true);
        let cancel = Button::with_label("Cancel");
        {
            let window = window.clone();
            cancel.connect_clicked(move |_| window.close());
        }
        let save = Button::with_label("Save");
        save.add_css_class("suggested-action");

        let footer = GtkBox::new(Orientation::Horizontal, 8);
        footer.add_css_class("llama-settings-footer");
        footer.append(&status);
        footer.append(&cancel);
        footer.append(&save);

        let root_box = GtkBox::new(Orientation::Vertical, 0);
        root_box.append(&titlebar);
        root_box.append(&body);
        root_box.append(&footer);
        window.set_child(Some(&root_box));

        let loaded = Rc::new(RefCell::new(settings));
        let listen_values = Rc::new(listen_values);
        let form = Form {
            window: window.clone(),
            root,
            loaded: loaded.clone(),
            on_save,
            status,
            launch,
            cache,
            folders,
            folders_box,
            token,
            port,
            listen,
            listen_values,
            api_key,
            api_key_note,
            idle,
            idle_values,
            max_models,
            kv_k,
            kv_v,
            custom,
            custom_error,
            binary,
            install_status,
            install_button,
            runtime: runtime_label,
        };

        {
            let form = form.clone();
            save.connect_clicked(move |_| {
                form.status.set_text("");
                match form.gather() {
                    Ok(settings) => form.commit(settings, false),
                    Err(message) => {
                        form.custom_error.set_text(&message);
                        form.custom_error.set_visible(true);
                    }
                }
            });
        }

        {
            let form = form.clone();
            let listen = form.listen.clone();
            let note = form.api_key_note.clone();
            let api_key = form.api_key.clone();
            let values = form.listen_values.clone();
            listen.connect_selected_notify(move |listen| {
                let address = values
                    .get(listen.selected() as usize)
                    .cloned()
                    .unwrap_or_else(|| "127.0.0.1".to_string());
                update_api_key_note(&note, &api_key, &address);
            });
        }

        {
            let form = form.clone();
            form.install_button.clone().connect_clicked(move |_| {
                form.start_install();
            });
        }

        let esc = gtk4::EventControllerKey::new();
        {
            let window = window.clone();
            esc.connect_key_pressed(move |_, key, _, _| {
                if key == gtk4::gdk::Key::Escape {
                    window.close();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        window.add_controller(esc);

        let settings_window = Self { window, form };
        settings_window.reload();
        settings_window
    }

    /// Reloads every field from the persisted settings.
    pub fn reload(&self) {
        let settings = Settings::load(&self.form.root);
        *self.form.loaded.borrow_mut() = settings.clone();
        self.form.launch.set_active(crate::autostart::is_enabled());
        self.form.cache.set_text(&settings.cache_directory);
        *self.form.folders.borrow_mut() = settings.model_folders.clone();
        render_folders(&self.form.folders, &self.form.folders_box);
        self.form.token.set_text(&settings.hugging_face_token);
        self.form.port.set_value(settings.server_port as f64);
        let listen_index = self
            .form
            .listen_values
            .iter()
            .position(|address| address == &settings.listen_address)
            .unwrap_or(0);
        self.form.listen.set_selected(listen_index as u32);
        self.form
            .api_key
            .set_active(settings.require_server_api_key);
        let idle_index = self
            .form
            .idle_values
            .iter()
            .position(|seconds| *seconds == settings.idle_unload_seconds)
            .unwrap_or(2);
        self.form.idle.set_selected(idle_index as u32);
        self.form
            .max_models
            .set_value(settings.max_loaded_models as f64);
        self.form
            .kv_k
            .set_selected(cache_index(&settings.cache_type_k));
        self.form
            .kv_v
            .set_selected(cache_index(&settings.cache_type_v));
        self.form.custom.set_text(&settings.custom_serve_arguments);
        self.form.custom_error.set_visible(false);
        self.form.binary.set_text(&settings.server_binary);
        self.form.status.set_text("");
        update_api_key_note(
            &self.form.api_key_note,
            &self.form.api_key,
            &settings.listen_address,
        );
        self.form.refresh_runtime();
    }

    pub fn present(&self) {
        self.reload();
        self.window.present();
    }

    pub fn hide(&self) {
        self.window.set_visible(false);
    }

    pub fn is_visible(&self) -> bool {
        self.window.is_visible()
    }
}

impl Form {
    /// Reads the form into a settings value, validating the custom arguments.
    fn gather(&self) -> Result<Settings, String> {
        let mut settings = self.loaded.borrow().clone();
        settings.hugging_face_token = self.token.text().to_string();
        settings.cache_directory = self.cache.text().trim().to_string();
        settings.server_port = self.port.value() as u16;
        settings.listen_address = self
            .listen_values
            .get(self.listen.selected() as usize)
            .cloned()
            .unwrap_or_else(|| "127.0.0.1".to_string());
        settings.require_server_api_key = self.api_key.is_active();
        settings.idle_unload_seconds = self
            .idle_values
            .get(self.idle.selected() as usize)
            .copied()
            .unwrap_or(300);
        settings.max_loaded_models = self.max_models.value() as i64;
        settings.cache_type_k = CACHE_TYPES[self.kv_k.selected() as usize].to_string();
        settings.cache_type_v = CACHE_TYPES[self.kv_v.selected() as usize].to_string();
        settings.server_binary = self.binary.text().trim().to_string();
        settings.model_folders = self.folders.borrow().clone();

        let custom = self.custom.text().to_string();
        let tokens = llama_common::tokenize(&custom).map_err(|error| error.to_string())?;
        if let Some(error) = llama_common::validate_serve_arguments(&tokens) {
            return Err(error);
        }
        settings.custom_serve_arguments = custom.trim().to_string();
        Ok(settings)
    }

    /// Persists the settings; asks for confirmation before exposing the server.
    fn commit(&self, settings: Settings, confirmed_exposure: bool) {
        let exposes = llama_common::server_auth::requires_api_key(Some(&settings.listen_address))
            && settings.listen_address != self.loaded.borrow().listen_address;
        if exposes && !confirmed_exposure {
            let dialog = AlertDialog::builder()
                .message("Expose the llama server?")
                .detail(
                    "Devices on your network will be able to reach the llama server. \
                     Llama protects it with an API key, but anyone who learns the key can \
                     load, run, and delete your models.",
                )
                .buttons(["Cancel", "Continue"])
                .cancel_button(0)
                .default_button(1)
                .build();
            let form = self.clone();
            dialog.choose(
                Some(&self.window),
                None::<&gtk4::gio::Cancellable>,
                move |answer| {
                    if let Ok(1) = answer {
                        form.commit(settings.clone(), true);
                    }
                },
            );
            return;
        }

        // Startup integration is applied immediately (the checkbox reads the
        // real OS state on the next open, so a failure here is visible).
        let startup_ok = if self.launch.is_active() {
            crate::autostart::enable()
        } else {
            crate::autostart::disable()
        };
        if let Err(error) = startup_ok {
            self.status
                .set_text(&format!("startup entry failed: {error}"));
            return;
        }

        if let Err(error) = (self.on_save)(&settings) {
            self.status.set_text(&error);
            return;
        }
        *self.loaded.borrow_mut() = settings.clone();
        self.status.set_text("Saved");
        self.refresh_runtime();
        self.window.close();
    }

    /// Runs the installer on a worker thread, polling its log into the card.
    fn start_install(&self) {
        if !self.install_button.is_sensitive() {
            return;
        }
        let configured = self.binary.text().to_string();
        let environment = std::env::var("LLAMA_BIN").ok();
        let (sender, receiver) = mpsc::channel::<String>();
        self.install_button.set_sensitive(false);
        self.install_status.set_text("Installing the llama server…");

        std::thread::spawn(move || {
            let configured = (!configured.trim().is_empty()).then_some(configured.trim());
            let environment = environment.as_deref();
            let mut log = |line: &str| {
                let _ = sender.send(line.to_string());
            };
            match llama_backend::llama_install::ensure(configured, environment, &mut log) {
                Ok(binary) => {
                    let build = binary
                        .build
                        .map(|build| format!("b{build}"))
                        .or_else(|| binary.version.clone())
                        .unwrap_or_else(|| "unknown build".to_string());
                    let _ = sender.send(format!("Installed {build} at {}", binary.path.display()));
                    let _ = sender.send("READY".to_string());
                }
                Err(error) => {
                    let _ = sender.send(format!("Install failed: {error}"));
                    let _ = sender.send("READY".to_string());
                }
            }
        });

        let status = self.install_status.clone();
        let button = self.install_button.clone();
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let mut ready = false;
            while let Ok(line) = receiver.try_recv() {
                if line == "READY" {
                    ready = true;
                } else {
                    status.set_text(&line);
                }
            }
            if ready {
                button.set_sensitive(true);
                button.set_label("Install or update");
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    /// Reads the resolved/installed binary for the runtime card.
    fn refresh_runtime(&self) {
        let configured = self.binary.text().trim().to_string();
        let configured = (!configured.is_empty()).then_some(configured.as_str());
        let environment = std::env::var("LLAMA_BIN").ok();
        let environment = environment.as_deref();
        let text = match llama_backend::llama_install::resolve(configured, environment) {
            Some(binary) => {
                let build = binary
                    .build
                    .map(|build| format!("b{build}"))
                    .or_else(|| binary.version.clone())
                    .unwrap_or_else(|| "unknown build".to_string());
                format!("{build} · {}", binary.path.display())
            }
            None => "No llama.cpp build found — press Install or update.".to_string(),
        };
        self.runtime.set_text(&text);
    }
}

/// Sets the API-key explanation for the current listen address.
fn update_api_key_note(note: &Label, api_key: &Switch, address: &str) {
    if llama_common::server_auth::requires_api_key(Some(address)) {
        note.set_text("Required: the server is reachable from your network. A key is generated and stored for you.");
        api_key.set_active(true);
        api_key.set_sensitive(false);
    } else {
        note.set_text("Optional on loopback. Enable to protect the local server with a key.");
        api_key.set_sensitive(true);
    }
}

fn cache_index(kind: &str) -> u32 {
    CACHE_TYPES
        .iter()
        .position(|candidate| *candidate == kind)
        .unwrap_or(1) as u32
}

/// Builds a settings page header plus its card container.
fn page(title: &str, subtitle: &str) -> GtkBox {
    let page = GtkBox::new(Orientation::Vertical, 8);
    page.set_margin_top(16);
    page.set_margin_bottom(16);
    page.set_margin_start(20);
    page.set_margin_end(20);
    let heading = Label::new(Some(title));
    heading.add_css_class("llama-settings-heading");
    heading.set_halign(gtk4::Align::Start);
    page.append(&heading);
    let subtitle = Label::new(Some(subtitle));
    subtitle.add_css_class("llama-caption");
    subtitle.set_halign(gtk4::Align::Start);
    subtitle.set_margin_bottom(6);
    page.append(&subtitle);
    page
}

/// Builds a rounded card with a title and description, returning the box the
/// caller appends controls to.
fn card(title: &str, description: &str) -> GtkBox {
    let outer = GtkBox::new(Orientation::Vertical, 6);
    outer.add_css_class("llama-card");
    outer.set_margin_top(4);
    outer.set_margin_bottom(4);
    let name = Label::new(Some(title));
    name.add_css_class("llama-card-title");
    name.set_halign(gtk4::Align::Start);
    outer.append(&name);
    if !description.is_empty() {
        let body = Label::new(Some(description));
        body.add_css_class("llama-caption");
        body.set_halign(gtk4::Align::Start);
        body.set_wrap(true);
        body.set_xalign(0.0);
        outer.append(&body);
    }
    outer
}

/// A label + switch row inside a card.
fn switch_row(title: &str, description: &str, switch: &Switch) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    let texts = GtkBox::new(Orientation::Vertical, 0);
    if !title.is_empty() {
        let name = Label::new(Some(title));
        name.add_css_class("llama-body");
        name.set_halign(gtk4::Align::Start);
        texts.append(&name);
    }
    if !description.is_empty() {
        let body = Label::new(Some(description));
        body.add_css_class("llama-caption");
        body.set_halign(gtk4::Align::Start);
        texts.append(&body);
    }
    row.append(&texts);
    let spacer = GtkBox::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    row.append(&spacer);
    row.append(switch);
    row
}

/// An entry with a trailing action button.
fn path_row(entry: &Entry, label: &str, action: impl Fn() + 'static) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.append(entry);
    let button = Button::with_label(label);
    button.connect_clicked(move |_| action());
    row.append(&button);
    row
}

/// Renders the enrolled-folder rows with remove buttons.
fn render_folders(folders: &Rc<RefCell<Vec<String>>>, container: &GtkBox) {
    let mut child = container.first_child();
    while let Some(widget) = child {
        let next = widget.next_sibling();
        container.remove(&widget);
        child = next;
    }
    let list = folders.borrow().clone();
    if list.is_empty() {
        let empty = Label::new(Some("No folders enrolled yet."));
        empty.add_css_class("llama-caption");
        empty.set_halign(gtk4::Align::Start);
        container.append(&empty);
        return;
    }
    for folder in list {
        let row = GtkBox::new(Orientation::Horizontal, 6);
        let label = Label::new(Some(&folder));
        label.add_css_class("llama-body");
        label.set_halign(gtk4::Align::Start);
        label.set_hexpand(true);
        label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        let remove = Button::from_icon_name("edit-delete-symbolic");
        remove.add_css_class("llama-icon-button");
        remove.set_tooltip_text(Some("Remove this folder"));
        let folders = folders.clone();
        let container = container.clone();
        let key = folder.clone();
        let container_for_button = container.clone();
        remove.connect_clicked(move |_| {
            folders.borrow_mut().retain(|entry| entry != &key);
            render_folders(&folders, &container_for_button);
        });
        row.append(&label);
        row.append(&remove);
        container.append(&row);
    }
}

/// Opens a folder chooser and writes the chosen path into `entry`.
fn pick_folder(window: &ApplicationWindow, entry: &Entry) {
    let entry = entry.clone();
    pick_folder_with(window, move |path| entry.set_text(&path));
}

fn pick_folder_with(window: &ApplicationWindow, action: impl Fn(String) + 'static) {
    let dialog = gtk4::FileDialog::builder().title("Choose a folder").build();
    let window = window.clone();
    dialog.select_folder(
        Some(&window),
        None::<&gtk4::gio::Cancellable>,
        move |result| {
            if let Ok(file) = result {
                if let Some(path) = file.path() {
                    action(path.to_string_lossy().into_owned());
                }
            }
        },
    );
}

/// Opens a file chooser and writes the chosen path into `entry`.
fn pick_file(window: &ApplicationWindow, entry: &Entry) {
    let dialog = gtk4::FileDialog::builder()
        .title("Choose llama.cpp executable")
        .build();
    let entry = entry.clone();
    dialog.open(
        Some(window),
        None::<&gtk4::gio::Cancellable>,
        move |result| {
            if let Ok(file) = result {
                if let Some(path) = file.path() {
                    entry.set_text(&path.to_string_lossy());
                }
            }
        },
    );
}
