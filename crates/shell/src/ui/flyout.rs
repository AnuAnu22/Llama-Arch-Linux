//! Native GTK4 tray flyout mirroring the Windows `MainWindow`: brand header,
//! models card (installed rows / browse families / details), Hub search, footer.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{Align, Box, Button, DrawingArea, Image, Label, Orientation, ScrolledWindow, SearchEntry, Spinner, ApplicationWindow};

/// How long a freshly shown flyout must stay focused before a deactivation
/// counts as "the user clicked away". Mirrors the Windows app's post-show
/// grace, which swallows the focus-reclaim deactivation that follows a show.
const DEACTIVATE_GRACE: Duration = Duration::from_millis(250);

/// How long after a click-away dismissal a tray click is treated as the same
/// gesture (the click that closed the flyout must not immediately reopen it).
const DEACTIVATE_HIDE_GRACE: Duration = Duration::from_millis(300);

use llama_catalog::ModelFamily;
use llama_huggingface::HubSearchResult;

use crate::ui::assets;
use crate::ui::state::{FlyoutState, InstalledModel};

pub const FLUTTER_WIDTH: i32 = 420;
pub const FLUTTER_HEIGHT: i32 = 560;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlyoutCommand {
    OpenSettings,
    OpenChat,
    Quit,
    Relaunch,
}

type CommandHandler = Rc<dyn Fn(&FlyoutCommand) + 'static>;
type QuitHandler = Rc<dyn Fn() + 'static>;
type ChatHandler = Rc<dyn Fn(&str) + 'static>;
type EscapeHandler = Rc<dyn Fn() + 'static>;
type UnloadHandler = Rc<dyn Fn(&str) + 'static>;
type DownloadHandler = Rc<dyn Fn(&str) + 'static>;
type DetailsHandler = Rc<dyn Fn(&str) + 'static>;

pub struct LlamaFlyout {
    pub window: ApplicationWindow,
    pub state: Arc<FlyoutState>,
    pub root: Box,
    pub header: Box,
    pub logo_button: Button,
    pub logo_image: Image,
    pub actions: Box,
    pub settings_button: Button,
    pub quit_button: Button,
    pub card: ScrolledWindow,
    pub card_content: Box,
    pub models_page: Box,
    pub models_scrolled: ScrolledWindow,
    pub models_list: Box,
    pub empty_label: Label,
    pub browse_status: Box,
    pub browse_status_ring: Spinner,
    pub browse_status_text: Label,
    pub retry_catalog_button: Button,
    pub hub: Box,
    pub hub_search: SearchEntry,
    pub hub_results: Box,
    pub hub_results_list: Box,
    pub hub_status_text: Label,
    pub hub_status_ring: Spinner,
    pub hub_close_button: Button,
    pub footer: Box,
    pub status_dot: DrawingArea,
    pub version_label: Label,
    pub relaunch_button: Button,
    pub details_host: Box,
    pub details_title: Label,
    pub details_body: Box,
    pub details_back: Button,
    pub server_link: Button,
    /// When the window last became active; `None` means it has not yet been
    /// focused since the last show, so a deactivation must not hide it.
    pub activation: Rc<Cell<Option<Instant>>>,
    /// When a click outside last dismissed the flyout; the tray toggle uses
    /// this to avoid reopening the panel from the very click that closed it.
    pub last_deactivate_hide: Rc<Cell<Option<Instant>>>,
    pub settings_handler: CommandHandler,
    pub quit_handler: QuitHandler,
    pub chat_handler: ChatHandler,
    pub unload_handler: UnloadHandler,
    pub download_handler: DownloadHandler,
    pub details_handler: DetailsHandler,
    pub escape_handler: EscapeHandler,
}

impl LlamaFlyout {
    pub fn new(
        app: &gtk4::Application,
        state: Arc<FlyoutState>,
        settings_handler: CommandHandler,
        quit_handler: QuitHandler,
        chat_handler: ChatHandler,
        unload_handler: UnloadHandler,
        download_handler: DownloadHandler,
        details_handler: DetailsHandler,
        escape_handler: EscapeHandler,
    ) -> Self {
        let window = ApplicationWindow::builder().application(app).build();
        window.set_title(Some("Llama"));
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_default_size(FLUTTER_WIDTH, FLUTTER_HEIGHT);
        window.add_css_class("llama-flyout");
        // Pin the flyout to the bottom-right corner above the panel where the
        // session supports layer-shell; otherwise the compositor places it.
        crate::ui::layer_shell::anchor_bottom_right(window.upcast_ref());

        let logo_key = assets::brand_logo_key(assets::dark_theme());
        let logo_image = Image::from_pixbuf(assets::pixbuf(logo_key).as_ref());
        logo_image.set_pixel_size(20);

        let logo_button = Button::new();
        logo_button.set_child(Some(&logo_image));
        logo_button.set_tooltip_text(Some("Open llama.app"));
        let logo_window = window.clone();
        logo_button.connect_clicked(move |_| {
            // The Windows app hides the flyout and opens llama.app.
            logo_window.set_visible(false);
            let _ = gio::AppInfo::launch_default_for_uri(
                "https://llama.app",
                None::<&gio::AppLaunchContext>,
            );
        });

        let settings_button = Button::new();
        settings_button.set_icon_name("preferences-system-symbolic");
        settings_button.set_tooltip_text(Some("Settings"));
        settings_button.add_css_class("llama-icon-button");
        let settings_command = settings_handler.clone();
        let settings_window = window.clone();
        settings_button.connect_clicked(move |_| {
            // Hide first so the settings dialog isn't drawn behind the flyout.
            settings_window.set_visible(false);
            let callback: &dyn Fn(&FlyoutCommand) = &*settings_command;
            callback(&FlyoutCommand::OpenSettings);
        });

        let quit_button = Button::new();
        quit_button.set_icon_name("application-exit-symbolic");
        quit_button.set_tooltip_text(Some("Quit"));
        quit_button.add_css_class("llama-icon-button");
        let quit_callback = quit_handler.clone();
        quit_button.connect_clicked(move |_| {
            let callback: &dyn Fn() = &*quit_callback;
            callback();
        });

        let actions = Box::new(Orientation::Horizontal, 2);
        actions.append(&settings_button);
        actions.append(&quit_button);

        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let header = Box::new(Orientation::Horizontal, 8);
        header.append(&logo_button);
        header.append(&spacer);
        header.append(&actions);
        header.set_margin_top(10);
        header.set_margin_bottom(8);
        header.set_margin_start(16);
        header.set_margin_end(16);

        let divider = Box::new(Orientation::Horizontal, 0);
        let divider_line = Box::new(Orientation::Horizontal, 0);
        divider_line.set_size_request(1, 1);
        divider_line.add_css_class("llama-divider");
        divider.append(&divider_line);
        divider.set_margin_start(16);
        divider.set_margin_end(16);

        // ---- Models card: heading, scrollable installed/family list, status.
        let models_list = Box::new(Orientation::Vertical, 0);
        models_list.add_css_class("llama-models-list");

        let models_scrolled = ScrolledWindow::new();
        models_scrolled.set_child(Some(&models_list));
        models_scrolled.set_vexpand(true);

        let heading_row = Box::new(Orientation::Horizontal, 8);
        let models_heading = Label::new(Some("Models"));
        models_heading.add_css_class("llama-heading");
        let server_link = Button::new();
        server_link.set_icon_name("document-open-symbolic");
        server_link.set_tooltip_text(Some("Open chat"));
        server_link.add_css_class("llama-icon-button");
        let chat_command = chat_handler.clone();
        server_link.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*chat_command;
            callback("");
        });
        heading_row.append(&models_heading);
        heading_row.append(&server_link);
        heading_row.set_margin_top(0);
        heading_row.set_margin_bottom(4);

        let status_panel = Box::new(Orientation::Vertical, 8);
        status_panel.set_valign(Align::Center);
        status_panel.set_visible(false);
        let browse_status_ring = Spinner::new();
        browse_status_ring.set_size_request(16, 16);
        let browse_status_text = Label::new(Some("Loading models…"));
        browse_status_text.add_css_class("llama-caption");
        let retry_catalog_button = Button::new();
        retry_catalog_button.set_label("Try again");
        retry_catalog_button.set_visible(false);
        status_panel.append(&browse_status_ring);
        status_panel.append(&browse_status_text);
        status_panel.append(&retry_catalog_button);

        let empty_label = Label::new(Some("Starting the llama server…"));
        empty_label.add_css_class("llama-body");
        empty_label.set_valign(Align::Center);
        empty_label.set_vexpand(true);
        models_list.append(&empty_label);

        let models_page = Box::new(Orientation::Vertical, 0);
        models_page.append(&heading_row);
        models_page.append(&models_scrolled);
        models_page.append(&status_panel);

        // ---- Details page: replaces the models page while a row is open.
        let details_back = Button::new();
        details_back.set_icon_name("go-previous-symbolic");
        details_back.set_tooltip_text(Some("Back to models"));
        details_back.add_css_class("llama-icon-button");
        let details_title = Label::new(None);
        details_title.add_css_class("llama-heading");
        details_title.set_halign(Align::Start);
        details_title.set_hexpand(true);
        let details_header = Box::new(Orientation::Horizontal, 6);
        details_header.append(&details_back);
        details_header.append(&details_title);
        let details_body = Box::new(Orientation::Vertical, 6);
        let details_host = Box::new(Orientation::Vertical, 6);
        details_host.append(&details_header);
        details_host.append(&details_body);
        details_host.set_visible(false);
        let back_page = models_page.clone();
        let back_details = details_host.clone();
        let back_details_for_button = back_details.clone();
        let back_page_for_button = back_page.clone();
        details_back.connect_clicked(move |_| {
            back_details_for_button.set_visible(false);
            back_page_for_button.set_visible(true);
        });

        // Esc steps back from the details page, then dismisses the flyout —
        // the exact convention documented in MainWindow.EscapeAccelerator.
        let key_controller = gtk4::EventControllerKey::new();
        {
            let escape_window = window.clone();
            let escape_details = back_details.clone();
            let escape_models = back_page.clone();
            let escape_command = escape_handler.clone();
            key_controller.connect_key_pressed(move |_, key, _, _| {
                if key != gtk4::gdk::Key::Escape {
                    return glib::Propagation::Proceed;
                }
                if escape_details.is_visible() {
                    escape_details.set_visible(false);
                    escape_models.set_visible(true);
                } else {
                    escape_window.set_visible(false);
                    let callback: &dyn Fn() = &*escape_command;
                    callback();
                }
                glib::Propagation::Stop
            });
        }
        window.add_controller(key_controller);

        // The flyout is a tray panel: a close request (window manager close,
        // or a layer-shell `closed` event) hides it instead of destroying it,
        // so the tray can summon it again.
        window.connect_close_request(|window| {
            window.set_visible(false);
            glib::Propagation::Stop
        });

        // Clicking anywhere outside the flyout dismisses it, like a Windows 11
        // tray flyout. The activation timestamp is cleared on show so the
        // focus-reclaim deactivation that can follow a show is ignored.
        let activation: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let last_deactivate_hide: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        {
            let activation = activation.clone();
            let last_deactivate_hide = last_deactivate_hide.clone();
            window.connect_is_active_notify(move |window| {
                if window.is_active() {
                    activation.set(Some(Instant::now()));
                } else if let Some(activated_at) = activation.get() {
                    if activated_at.elapsed() >= DEACTIVATE_GRACE {
                        activation.set(None);
                        last_deactivate_hide.set(Some(Instant::now()));
                        window.set_visible(false);
                    }
                }
            });
        }

        let card_content = Box::new(Orientation::Vertical, 0);
        card_content.append(&models_page);
        card_content.append(&details_host);

        let card = ScrolledWindow::new();
        card.set_child(Some(&card_content));
        card.set_vexpand(true);
        card.set_margin_top(12);
        card.set_margin_bottom(12);
        card.set_margin_start(16);
        card.set_margin_end(16);
        card.add_css_class("llama-card");

        // ---- Hub search.
        let hub_search = SearchEntry::new();
        hub_search.set_placeholder_text(Some("Search models ..."));
        hub_search.set_hexpand(true);

        let hub_status_ring = Spinner::new();
        hub_status_ring.set_size_request(14, 14);
        hub_status_ring.set_visible(false);
        let hub_status_text = Label::new(Some("Searching Hugging Face for models…"));
        hub_status_text.add_css_class("llama-caption");
        let hub_close_button = Button::new();
        hub_close_button.set_icon_name("edit-clear-symbolic");
        hub_close_button.set_tooltip_text(Some("Hide search results"));

        let hub_results_panel = Box::new(Orientation::Vertical, 4);
        hub_results_panel.set_visible(false);
        let hub_status_row = Box::new(Orientation::Horizontal, 6);
        hub_status_row.append(&hub_status_ring);
        hub_status_row.append(&hub_status_text);
        hub_status_row.append(&hub_close_button);
        let hub_results_scrolled = ScrolledWindow::new();
        hub_results_scrolled.set_max_content_height(190);
        let hub_results_list = Box::new(Orientation::Vertical, 4);
        hub_results_scrolled.set_child(Some(&hub_results_list));
        hub_results_panel.append(&hub_status_row);
        hub_results_panel.append(&hub_results_scrolled);

        let hub = Box::new(Orientation::Vertical, 6);
        let hub_search_row = Box::new(Orientation::Horizontal, 4);
        let hf_tile = Image::from_pixbuf(assets::pixbuf("huggingface").as_ref());
        hf_tile.set_pixel_size(32);
        hub_search_row.append(&hf_tile);
        hub_search_row.append(&hub_search);
        hub.append(&hub_search_row);
        hub.append(&hub_results_panel);
        hub.set_margin_top(0);
        hub.set_margin_bottom(12);
        hub.set_margin_start(16);
        hub.set_margin_end(16);

        // ---- Footer.
        let status_dot = DrawingArea::new();
        status_dot.set_size_request(8, 8);
        status_dot.add_css_class("llama-dot");

        let version_label = Label::new(Some("0.1.0 · llama.cpp b12765"));
        version_label.add_css_class("llama-caption");

        let relaunch_button = Button::new();
        relaunch_button.set_icon_name("view-refresh-symbolic");
        relaunch_button.set_tooltip_text(Some("Relaunch the llama server"));
        relaunch_button.add_css_class("llama-icon-button");
        relaunch_button.set_visible(false);
        let relaunch_command = settings_handler.clone();
        relaunch_button.connect_clicked(move |_| {
            let callback: &dyn Fn(&FlyoutCommand) = &*relaunch_command;
            callback(&FlyoutCommand::Relaunch);
        });

        let footer = Box::new(Orientation::Horizontal, 6);
        footer.append(&status_dot);
        footer.append(&version_label);
        footer.append(&relaunch_button);
        footer.set_margin_top(8);
        footer.set_margin_bottom(10);
        footer.set_margin_start(16);
        footer.set_margin_end(16);
        footer.set_valign(Align::Center);

        // ---- Root container.
        let root = Box::new(Orientation::Vertical, 0);
        root.append(&header);
        root.append(&divider);
        root.append(&card);
        root.append(&hub);
        root.append(&footer);

        window.set_child(Some(&root));

        Self {
            window,
            state,
            root,
            header,
            logo_button,
            logo_image,
            actions,
            settings_button,
            quit_button,
            card,
            card_content,
            models_page,
            models_scrolled,
            models_list,
            empty_label,
            browse_status: status_panel,
            browse_status_ring,
            browse_status_text,
            retry_catalog_button,
            hub,
            hub_search,
            hub_results: hub_results_panel,
            hub_results_list,
            hub_status_text,
            hub_status_ring,
            hub_close_button,
            footer,
            status_dot,
            version_label,
            relaunch_button,
            details_host,
            details_title,
            details_body,
            details_back,
            server_link,
            activation,
            last_deactivate_hide,
            settings_handler,
            quit_handler,
            chat_handler,
            unload_handler,
            download_handler,
            details_handler,
            escape_handler,
        }
    }

    // ------------------------------------------------------------------
    // Window lifecycle
    // ------------------------------------------------------------------

    pub fn present(&self) {
        // A fresh show must be focused before a deactivation may hide it; this
        // mirrors the Windows post-show grace against focus reclaim.
        self.activation.set(None);
        self.window.present();
    }

    pub fn hide(&self) {
        self.activation.set(None);
        self.window.set_visible(false);
    }

    /// Whether the flyout is currently on screen.
    pub fn is_visible(&self) -> bool {
        self.window.is_visible()
    }

    /// Tray left-click behaviour: showing a hidden flyout, hiding a visible
    /// one. A click that *caused* the click-away dismissal is swallowed.
    pub fn toggle(&self) {
        if self.window.is_visible() {
            self.hide();
            return;
        }
        if self.was_just_hidden_by_deactivate() {
            return;
        }
        self.present();
    }

    /// True when the flyout was dismissed by a click outside within the grace
    /// window (see [`DEACTIVATE_HIDE_GRACE`]).
    pub fn was_just_hidden_by_deactivate(&self) -> bool {
        self.last_deactivate_hide
            .get()
            .is_some_and(|hidden_at| hidden_at.elapsed() < DEACTIVATE_HIDE_GRACE)
    }

    pub fn open_settings(&self) {
        let command = FlyoutCommand::OpenSettings;
        let handler = self.settings_handler.clone();
        let callback: &dyn Fn(&FlyoutCommand) = &*handler;
        callback(&command);
    }

    pub fn quit(&self) {
        let handler = self.quit_handler.clone();
        let callback: &dyn Fn() = &*handler;
        callback();
    }

    pub fn open_chat_with(&self, model_id: &str) {
        let handler = self.chat_handler.clone();
        let callback: &dyn Fn(&str) = &*handler;
        callback(model_id);
    }

    pub fn unload_model(&self, model_id: &str) {
        let handler = self.unload_handler.clone();
        let callback: &dyn Fn(&str) = &*handler;
        callback(model_id);
    }

    pub fn download_model(&self, model_id: &str) {
        let handler = self.download_handler.clone();
        let callback: &dyn Fn(&str) = &*handler;
        callback(model_id);
    }

    pub fn open_details(&self, key: &str) {
        let handler = self.details_handler.clone();
        let callback: &dyn Fn(&str) = &*handler;
        callback(key);
    }

    pub fn request_escape(&self) {
        let handler = self.escape_handler.clone();
        let callback: &dyn Fn() = &*handler;
        callback();
    }

    // ------------------------------------------------------------------
    // Status surfaces
    // ------------------------------------------------------------------

    pub fn update_status(&self, status: &str, cpp_version: Option<&str>) {
        let css_class = match status {
            "running" => "llama-dot-green",
            "starting" | "installing" => "llama-dot-amber",
            "stopped" => "llama-dot-gray",
            _ => "llama-dot-red",
        };
        self.status_dot.remove_css_class("llama-dot-green");
        self.status_dot.remove_css_class("llama-dot-amber");
        self.status_dot.remove_css_class("llama-dot-gray");
        self.status_dot.remove_css_class("llama-dot-red");
        self.status_dot.add_css_class(css_class);
        // The relaunch repair button is only meaningful when the server is
        // down (the Windows app shows it in exactly that state).
        self.relaunch_button
            .set_visible(matches!(status, "error" | "stopped"));
        self.version_label.set_text(&format!(
            "{} · llama.cpp {}",
            env!("CARGO_PKG_VERSION"),
            cpp_version.unwrap_or("unknown")
        ));
    }

    /// The status line above the footer's version label.
    pub fn set_empty_text(&self, text: &str) {
        self.empty_label.set_text(text);
    }

    pub fn set_browse_status(&self, visible: bool, text: &str) {
        self.browse_status.set_visible(visible);
        self.browse_status_text.set_text(text);
    }

    pub fn set_hub_results_visible(&self, visible: bool) {
        self.hub_results.set_visible(visible);
        self.hub_status_ring.set_visible(!visible);
    }

    pub fn set_hub_query(&self, query: &str) {
        self.hub_search.set_text(query);
    }

    pub fn set_hub_searching(&self, searching: bool, status_text: &str) {
        self.hub_status_ring.set_visible(searching);
        self.hub_status_text.set_text(status_text);
        if !searching {
            self.hub_results.set_visible(false);
        }
    }

    pub fn set_hub_results(&self, results: &[HubSearchResult]) {
        clear_box(&self.hub_results_list);
        for result in results {
            self.hub_results_list.append(&self.hub_row(result));
        }
    }

    // ------------------------------------------------------------------
    // Models list
    // ------------------------------------------------------------------

    pub fn refresh_installed(&self) {
        self.clear_list();
        let installed = self.state.installed.borrow().clone();
        let active = self.state.download_rows();
        if installed.is_empty() && active.is_empty() {
            self.models_list.append(&self.empty_label);
            return;
        }
        for model in &installed {
            self.models_list.append(&self.installed_row(model));
        }
        for (model_id, subtitle) in &active {
            if installed.iter().any(|model| model.id == *model_id) {
                continue;
            }
            self.models_list
                .append(&self.download_row(model_id, subtitle));
        }
    }

    pub fn show_browse(&self, families: &[ModelFamily]) {
        self.clear_list();
        if families.is_empty() {
            self.models_list.append(&self.empty_label);
            return;
        }
        for family in families {
            self.models_list.append(&self.family_row(family));
        }
    }

    /// Starts a download and shows its row immediately.
    pub fn start_download_action(&self, model_id: &str) {
        self.state.start_download(model_id.to_string(), None);
        self.refresh_installed();
    }

    /// Unloads a model through the server, then refreshes the rows.
    pub fn unload_action(&self, model_id: &str) {
        if let Err(error) = self.state.unload(model_id) {
            eprintln!("unload {model_id} failed: {error}");
        }
        self.refresh_installed();
    }

    /// Opens the details page for an installed model or a catalog family.
    pub fn show_details(&self, key: &str) {
        let model = self
            .state
            .installed
            .borrow()
            .iter()
            .find(|model| model.id == key)
            .cloned();
        if let Some(model) = model {
            self.set_details_installed(&model);
            return;
        }
        let family = self
            .state
            .families
            .borrow()
            .iter()
            .find(|family| family.name == key)
            .cloned();
        if let Some(family) = family {
            self.set_details_family(&family);
        }
    }

    pub fn hide_details(&self) {
        self.details_host.set_visible(false);
        self.models_page.set_visible(true);
    }

    pub fn set_details_installed(&self, model: &InstalledModel) {
        self.details_title.set_text(&model.id);
        clear_box(&self.details_body);
        let content = self.installed_details(model);
        self.details_body.append(&content);
        self.models_page.set_visible(false);
        self.details_host.set_visible(true);
    }

    pub fn set_details_family(&self, family: &ModelFamily) {
        self.details_title.set_text(&family.name);
        clear_box(&self.details_body);
        let content = self.family_details(family);
        self.details_body.append(&content);
        self.models_page.set_visible(false);
        self.details_host.set_visible(true);
    }

    fn clear_list(&self) {
        clear_box(&self.models_list);
    }

    fn installed_row(&self, model: &InstalledModel) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);

        let texts = Box::new(Orientation::Vertical, 0);
        let title = Label::new(Some(&model.id));
        title.add_css_class("llama-body");
        title.set_max_width_chars(20);
        let subtitle = Label::new(Some(&Self::installed_subtitle(model)));
        subtitle.add_css_class("llama-caption");
        texts.append(&title);
        texts.append(&subtitle);

        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let chat = Button::from_icon_name("document-open-symbolic");
        chat.set_tooltip_text(Some("Chat"));
        let chat_handler = self.chat_handler.clone();
        let chat_model_id = model.id.clone();
        chat.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*chat_handler;
            callback(&chat_model_id);
        });

        let unload = Button::with_label("Unload");
        unload.set_tooltip_text(Some("Unload the model"));
        let unload_handler = self.unload_handler.clone();
        let unload_model_id = model.id.clone();
        unload.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*unload_handler;
            callback(&unload_model_id);
        });

        row.append(&texts);
        row.append(&spacer);
        row.append(&chat);
        row.append(&unload);
        row
    }

    fn family_row(&self, family: &ModelFamily) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);

        let texts = Box::new(Orientation::Vertical, 0);
        let title = Label::new(Some(&family.name));
        title.add_css_class("llama-body");
        title.set_max_width_chars(20);
        let subtitle = Label::new(Some(&format!("{} models", family.sizes.len())));
        subtitle.add_css_class("llama-caption");
        texts.append(&title);
        texts.append(&subtitle);

        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let details = Button::from_icon_name("document-open-symbolic");
        details.set_tooltip_text(Some("Details"));
        let details_handler = self.details_handler.clone();
        let family_key = family.name.clone();
        details.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*details_handler;
            callback(&family_key);
        });

        row.append(&texts);
        row.append(&spacer);
        row.append(&details);
        row
    }

    fn hub_row(&self, result: &HubSearchResult) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);

        let texts = Box::new(Orientation::Vertical, 0);
        let title = Label::new(Some(&result.id));
        title.add_css_class("llama-body");
        title.set_max_width_chars(24);
        let subtitle = Label::new(Some(&format!(
            "{} downloads · {} likes",
            result.downloads, result.likes
        )));
        subtitle.add_css_class("llama-caption");
        texts.append(&title);
        texts.append(&subtitle);

        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let get = Button::with_label("Get");
        let download_handler = self.download_handler.clone();
        let model_id = result.id.clone();
        get.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*download_handler;
            callback(&model_id);
        });

        row.append(&texts);
        row.append(&spacer);
        row.append(&get);
        row
    }

    fn download_row(
        &self,
        model_id: &str,
        subtitle: &crate::ui::widgets::ProgressText,
    ) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);

        let texts = Box::new(Orientation::Vertical, 0);
        let title = Label::new(Some(model_id));
        title.add_css_class("llama-body");
        title.set_max_width_chars(24);
        let subtitle_label = subtitle.label.clone();
        subtitle_label.add_css_class("llama-caption");
        if subtitle_label.text().is_empty() {
            subtitle_label.set_text("Starting download…");
        }
        texts.append(&title);
        texts.append(&subtitle_label);

        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let spinner = Spinner::new();
        spinner.set_size_request(16, 16);
        spinner.start();

        row.append(&texts);
        row.append(&spacer);
        row.append(&spinner);
        row
    }

    fn installed_subtitle(model: &InstalledModel) -> String {
        if model.failed {
            let code = model.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
            return format!("failed · exit {code}");
        }
        let state = model
            .download_state()
            .map(|state| state.label())
            .unwrap_or_else(|| "Unknown".into());
        if let Some(path) = &model.path {
            format!("{state} · {path}")
        } else {
            state
        }
    }

    fn installed_details(&self, model: &InstalledModel) -> Box {
        let content = Box::new(Orientation::Vertical, 8);
        let subtitle = Label::new(Some(&Self::installed_subtitle(model)));
        subtitle.add_css_class("llama-caption");
        subtitle.set_halign(Align::Start);
        subtitle.set_wrap(true);
        content.append(&subtitle);

        let configured = self
            .state
            .settings
            .borrow()
            .model_context_lengths
            .get(&model.id)
            .copied();
        let context_label = match configured {
            Some(context) => format!("context: {context}"),
            None => "context: default".to_string(),
        };
        let context_label = Label::new(Some(&context_label));
        context_label.add_css_class("llama-caption");
        context_label.set_halign(Align::Start);
        content.append(&context_label);

        if !model.input_modalities.is_empty() {
            let modalities = Label::new(Some(&format!(
                "input: {}",
                model.input_modalities.join(", ")
            )));
            modalities.add_css_class("llama-caption");
            modalities.set_halign(Align::Start);
            content.append(&modalities);
        }

        let actions = Box::new(Orientation::Horizontal, 6);
        let chat = Button::with_label("Chat");
        let chat_handler = self.chat_handler.clone();
        let chat_model_id = model.id.clone();
        chat.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*chat_handler;
            callback(&chat_model_id);
        });
        let unload = Button::with_label("Unload");
        let unload_handler = self.unload_handler.clone();
        let unload_model_id = model.id.clone();
        unload.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*unload_handler;
            callback(&unload_model_id);
        });
        actions.append(&chat);
        actions.append(&unload);
        actions.set_margin_top(4);
        content.append(&actions);
        content
    }

    fn family_details(&self, family: &ModelFamily) -> Box {
        let content = Box::new(Orientation::Vertical, 8);
        if !family.description.is_empty() {
            let description = Label::new(Some(&family.description));
            description.add_css_class("llama-body");
            description.set_wrap(true);
            description.set_halign(Align::Start);
            content.append(&description);
        }
        let meta = Label::new(Some(&format!(
            "{} · {}",
            family.brand,
            if family.license.is_empty() {
                "unknown license".to_string()
            } else {
                family.license.clone()
            }
        )));
        meta.add_css_class("llama-caption");
        meta.set_halign(Align::Start);
        content.append(&meta);

        for size in &family.sizes {
            let size_label = Label::new(Some(&size.name));
            size_label.add_css_class("llama-heading");
            size_label.set_halign(Align::Start);
            size_label.set_margin_top(4);
            content.append(&size_label);

            for build in &size.builds {
                let row = Box::new(Orientation::Horizontal, 8);
                row.add_css_class("llama-row");
                let texts = Box::new(Orientation::Vertical, 0);
                let title = Label::new(Some(&crate::ui::format::friendly_quant(Some(&build.quant))));
                title.add_css_class("llama-body");
                title.set_halign(Align::Start);
                let subtitle = Label::new(Some(&format!("{} · {}", build.quant, build.size)));
                subtitle.add_css_class("llama-caption");
                subtitle.set_halign(Align::Start);
                texts.append(&title);
                texts.append(&subtitle);
                let spacer = Box::new(Orientation::Horizontal, 0);
                spacer.set_hexpand(true);
                let get = Button::with_label("Get");
                let download_handler = self.download_handler.clone();
                let model_id = format!("{}:{}", build.repo, build.quant);
                get.connect_clicked(move |_| {
                    let callback: &dyn Fn(&str) = &*download_handler;
                    callback(&model_id);
                });
                row.append(&texts);
                row.append(&spacer);
                row.append(&get);
                content.append(&row);
            }
        }
        content
    }
}

/// Removes every child widget from a box container.
fn clear_box(container: &Box) {
    let mut child = container.first_child();
    while let Some(widget) = child {
        let next = widget.next_sibling();
        container.remove(&widget);
        child = next;
    }
}
