//! Native GTK4 tray flyout mirroring the Windows `MainWindow`: brand header,
//! models card (installed rows / browse families / details), Hub search, footer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box, Button, DrawingArea, Image, Label, Orientation, ScrolledWindow,
    SearchEntry, Spinner,
};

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
type LoadHandler = Rc<dyn Fn(&str) + 'static>;
type DownloadHandler = Rc<dyn Fn(&str) + 'static>;
type DetailsHandler = Rc<dyn Fn(&str) + 'static>;
type RetryHandler = Rc<dyn Fn() + 'static>;
type DeleteHandler = Rc<dyn Fn(&str) + 'static>;
type OptionsHandler = Rc<dyn Fn(&str, Option<i64>, Option<String>) + 'static>;
type HubQueryHandler = Rc<dyn Fn(&str, usize) + 'static>;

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
    pub card: Box,
    pub card_content: Box,
    pub models_page: Box,
    pub models_scrolled: ScrolledWindow,
    pub models_list: Box,
    /// The one-line machine summary under the "Models" heading: total RAM and
    /// the accelerator (or "CPU only") the fit badges are based on.
    pub hardware_label: Label,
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
    /// "Downloads to <dir>" plus the link that opens the settings window, so
    /// the destination is visible before the first download rather than only
    /// buried in a dialog.
    pub cache_hint: Label,
    /// The soft-amber "update available" banner above the models card.
    pub update_banner: Box,
    pub update_label: Label,
    pub update_url: Rc<RefCell<String>>,
    pub footer: Box,
    pub status_dot: DrawingArea,
    pub version_label: Label,
    pub runtime_label: Label,
    pub relaunch_button: Button,
    /// Footer device indicator: GPU card glyph when the probe found an
    /// accelerator, CPU chip when it ran without one, nothing when it never
    /// ran.
    pub device_indicator: Image,
    /// Footer API-key lock: closed while the server requires a key, open
    /// otherwise. Clicking copies the key to the clipboard.
    pub api_key_button: Button,
    pub api_key_label: Label,
    pub details_host: Box,
    pub details_scrolled: ScrolledWindow,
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
    pub load_handler: LoadHandler,
    pub download_handler: DownloadHandler,
    pub pause_handler: DownloadHandler,
    pub cancel_handler: DownloadHandler,
    pub details_handler: DetailsHandler,
    pub retry_handler: RetryHandler,
    pub delete_handler: DeleteHandler,
    pub options_handler: OptionsHandler,
    pub hub_query_handler: HubQueryHandler,
    /// Opens a Hub search result: fetches its GGUF files and lists the quants.
    pub hub_repo_handler: DetailsHandler,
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
        load_handler: LoadHandler,
        download_handler: DownloadHandler,
        pause_handler: DownloadHandler,
        cancel_handler: DownloadHandler,
        details_handler: DetailsHandler,
        retry_handler: RetryHandler,
        delete_handler: DeleteHandler,
        options_handler: OptionsHandler,
        hub_query_handler: HubQueryHandler,
        hub_repo_handler: DetailsHandler,
        escape_handler: EscapeHandler,
    ) -> Self {
        let window = ApplicationWindow::builder().application(app).build();
        window.set_title(Some("Llama"));
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_default_size(FLUTTER_WIDTH, -1);
        // Non-resizable: the window tracks the content's natural height, so
        // the Hub panel grows the flyout rather than squeezing the models
        // card (the macOS menu's sizing; the Windows flyout is a fixed 560).
        window.set_size_request(FLUTTER_WIDTH, -1);
        window.add_css_class("llama-flyout");
        // Pin the flyout to the bottom-right corner above the panel where the
        // session supports layer-shell; otherwise the compositor places it.
        crate::ui::layer_shell::anchor_bottom_right(window.upcast_ref());

        let logo_key = assets::brand_logo_key(assets::dark_theme());
        let logo_image = Image::from_pixbuf(assets::pixbuf(logo_key).as_ref());
        logo_image.set_pixel_size(20);

        let logo_button = Button::new();
        logo_button.set_child(Some(&logo_image));
        logo_button.add_css_class("llama-logo-button");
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
        let screen_height = gtk4::gdk::Display::default()
            .map(|display| {
                let monitors = display.monitors();
                let mut height = 0;
                for index in 0..monitors.n_items() {
                    if let Some(monitor) = monitors.item(index).and_downcast::<gtk4::gdk::Monitor>()
                    {
                        height = height.max(monitor.geometry().height());
                    }
                }
                height
            })
            .filter(|height| *height > 0)
            .unwrap_or(1080);
        let list_cap = (screen_height - 560).clamp(220, 480);
        let models_list = Box::new(Orientation::Vertical, 0);
        models_list.add_css_class("llama-models-list");

        let models_scrolled = ScrolledWindow::new();
        models_scrolled.set_child(Some(&models_list));
        models_scrolled.set_vexpand(true);
        models_scrolled.set_propagate_natural_height(true);
        models_scrolled.set_max_content_height(list_cap);
        models_scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        models_scrolled.set_overlay_scrolling(true);
        models_list.set_margin_bottom(8);

        let heading_row = Box::new(Orientation::Horizontal, 8);
        let models_heading = Label::new(Some("Models"));
        models_heading.add_css_class("llama-heading");
        let server_link = Button::new();
        server_link.set_icon_name("external-link-symbolic");
        server_link.set_tooltip_text(Some("Open chat"));
        server_link.add_css_class("llama-icon-button");
        let chat_command = chat_handler.clone();
        server_link.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*chat_command;
            callback("");
        });
        heading_row.append(&models_heading);
        let heading_spacer = Box::new(Orientation::Horizontal, 0);
        heading_spacer.set_hexpand(true);
        heading_row.append(&heading_spacer);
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

        let hardware_label = Label::new(Some("Detecting this machine's memory…"));
        hardware_label.add_css_class("llama-hardware");
        hardware_label.set_halign(Align::Start);
        hardware_label.set_xalign(0.0);
        hardware_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        hardware_label.set_margin_bottom(6);

        let models_page = Box::new(Orientation::Vertical, 0);
        models_page.set_vexpand(true);
        models_page.append(&heading_row);
        models_page.append(&hardware_label);
        let models_overlay = gtk4::Overlay::new();
        models_overlay.set_child(Some(&models_scrolled));
        models_overlay.add_overlay(&scroll_fade(&models_scrolled));
        models_page.append(&models_overlay);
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
        let details_scrolled = ScrolledWindow::new();
        details_scrolled.set_child(Some(&details_body));
        details_scrolled.set_vexpand(true);
        details_scrolled.set_propagate_natural_height(true);
        details_scrolled.set_max_content_height(list_cap + 20);
        details_scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        details_scrolled.set_overlay_scrolling(true);
        let details_host = Box::new(Orientation::Vertical, 6);
        details_host.set_vexpand(true);
        details_host.append(&details_header);
        let details_overlay = gtk4::Overlay::new();
        details_overlay.set_child(Some(&details_scrolled));
        details_overlay.add_overlay(&scroll_fade(&details_scrolled));
        details_host.append(&details_overlay);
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
                    // Auto-hide on window deactivation, once the grace period
                    // after activation has elapsed (Windows parity).
                    if activated_at.elapsed() >= DEACTIVATE_GRACE {
                        activation.set(None);
                        last_deactivate_hide.set(Some(Instant::now()));
                        window.set_visible(false);
                    }
                }
            });
        }

        let card_content = Box::new(Orientation::Vertical, 0);
        card_content.set_vexpand(true);
        card_content.append(&models_page);
        card_content.append(&details_host);

        let card = Box::new(Orientation::Vertical, 0);
        card.set_vexpand(true);
        card.set_margin_top(12);
        card.set_margin_bottom(12);
        card.set_margin_start(16);
        card.set_margin_end(16);
        card.add_css_class("llama-card");
        card.add_css_class("llama-flyout-card");
        card.append(&card_content);

        // ---- Hub search.
        let hub_search = SearchEntry::new();
        hub_search.set_placeholder_text(Some("Search models ..."));
        hub_search.set_hexpand(true);
        hub_search.add_css_class("llama-search");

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
        hub_results_scrolled.set_propagate_natural_height(true);
        hub_results_scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        hub_results_scrolled.set_overlay_scrolling(true);
        let hub_results_list = Box::new(Orientation::Vertical, 4);
        hub_results_scrolled.set_child(Some(&hub_results_list));
        let hub_results_overlay = gtk4::Overlay::new();
        hub_results_overlay.set_child(Some(&hub_results_scrolled));
        hub_results_overlay.add_overlay(&scroll_fade(&hub_results_scrolled));
        hub_results_panel.append(&hub_status_row);
        hub_results_panel.append(&hub_results_overlay);

        let hub = Box::new(Orientation::Vertical, 6);
        let hub_search_row = Box::new(Orientation::Horizontal, 4);
        let hf_tile = Box::new(Orientation::Vertical, 0);
        hf_tile.add_css_class("llama-logo-tile");
        hf_tile.set_size_request(32, 32);
        hf_tile.set_valign(Align::Center);
        if let Some(pixbuf) = assets::pixbuf("huggingface") {
            let mark = Image::from_pixbuf(Some(&pixbuf));
            mark.set_pixel_size(18);
            mark.set_halign(Align::Center);
            mark.set_valign(Align::Center);
            hf_tile.append(&mark);
        }
        hub_search_row.append(&hf_tile);
        hub_search_row.append(&hub_search);

        let cache_hint = Label::new(None);
        cache_hint.add_css_class("llama-cache-hint");
        cache_hint.set_halign(Align::Start);
        cache_hint.set_hexpand(true);
        cache_hint.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        let cache_change = Button::with_label("Change");
        cache_change.add_css_class("llama-link");
        cache_change.set_tooltip_text(Some("Choose where model files are downloaded"));
        let cache_command = settings_handler.clone();
        cache_change.connect_clicked(move |_| {
            let callback: &dyn Fn(&FlyoutCommand) = &*cache_command;
            callback(&FlyoutCommand::OpenSettings);
        });
        let cache_row = Box::new(Orientation::Horizontal, 6);
        cache_row.set_margin_start(36);
        cache_row.append(&cache_hint);
        cache_row.append(&cache_change);

        hub.append(&hub_search_row);
        hub.append(&cache_row);
        hub.append(&hub_results_panel);
        hub.set_margin_top(0);
        hub.set_margin_bottom(12);
        hub.set_margin_start(16);
        hub.set_margin_end(16);

        // ---- Update banner: the Windows "update available" strip, shown only
        // when GitHub reports a release newer than the running version.
        let update_banner = Box::new(Orientation::Horizontal, 8);
        update_banner.add_css_class("llama-update-banner");
        update_banner.set_visible(false);
        update_banner.set_margin_start(16);
        update_banner.set_margin_end(16);
        update_banner.set_margin_bottom(8);
        let update_icon = Image::from_icon_name("software-update-available-symbolic");
        update_icon.set_pixel_size(16);
        update_icon.set_valign(Align::Center);
        let update_label = Label::new(None);
        update_label.set_xalign(0.0);
        update_label.set_hexpand(true);
        update_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        update_label.add_css_class("llama-update-label");
        let update_open = Button::with_label("Release notes");
        update_open.add_css_class("llama-update-link");
        update_open.set_valign(Align::Center);
        let update_url: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        {
            let update_url = update_url.clone();
            update_open.connect_clicked(move |_| {
                let url = update_url.borrow().clone();
                if url.is_empty() {
                    return;
                }
                let _ = gio::AppInfo::launch_default_for_uri(&url, None::<&gio::AppLaunchContext>);
            });
        }
        update_banner.append(&update_icon);
        update_banner.append(&update_label);
        update_banner.append(&update_open);

        // ---- Footer.
        let status_dot = DrawingArea::new();
        status_dot.set_size_request(8, 8);
        status_dot.set_halign(Align::Center);
        status_dot.set_valign(Align::Center);
        status_dot.add_css_class("llama-dot");

        let version_label = Label::new(Some("0.1.0"));
        version_label.add_css_class("llama-footer-version");

        let runtime_label = Label::new(Some("llama.cpp b12765"));
        runtime_label.add_css_class("llama-footer-runtime");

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

        let device_indicator = Image::from_icon_name("video-card-symbolic");
        device_indicator.add_css_class("llama-device-indicator");
        device_indicator.set_visible(false);
        device_indicator.set_tooltip_text(Some("Probing for GPU acceleration…"));

        let api_key_label = Label::new(None);
        api_key_label.add_css_class("llama-caption");
        api_key_label.set_visible(false);
        let api_key_for_copy = state.clone();
        let api_key_button = Button::new();
        api_key_button.set_icon_name("system-lock-screen-symbolic");
        api_key_button.add_css_class("llama-icon-button");
        api_key_button.set_valign(Align::Center);
        api_key_button.set_tooltip_text(Some("Copy the server API key to the clipboard"));
        {
            let api_key_for_copy = api_key_for_copy.clone();
            let label_for_flash = api_key_label.clone();
            let window_for_copy = window.clone();
            api_key_button.connect_clicked(move |_| {
                let key = api_key_for_copy.settings.borrow().server_api_key.clone();
                let copied = crate::ui::flyout::copy_to_clipboard(
                    &window_for_copy.upcast_ref::<gtk4::Widget>(),
                    &key,
                );
                label_for_flash.set_text(if copied { "Copied!" } else { "" });
                let label_for_flash = label_for_flash.clone();
                glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                    label_for_flash.set_text("");
                });
            });
        }

        let footer = Box::new(Orientation::Horizontal, 6);
        footer.add_css_class("llama-footer");
        footer.append(&status_dot);
        footer.append(&version_label);
        footer.append(&runtime_label);
        let footer_spacer = Box::new(Orientation::Horizontal, 0);
        footer_spacer.set_hexpand(true);
        footer.append(&footer_spacer);
        footer.append(&relaunch_button);
        footer.append(&device_indicator);
        footer.append(&api_key_label);
        footer.append(&api_key_button);
        footer.set_margin_top(8);
        footer.set_margin_bottom(10);
        footer.set_margin_start(16);
        footer.set_margin_end(16);
        footer.set_valign(Align::Center);

        // ---- Root container.
        let root = Box::new(Orientation::Vertical, 0);
        root.add_css_class("llama-surface");
        root.append(&header);
        root.append(&divider);
        root.append(&update_banner);
        root.append(&card);
        root.append(&hub);
        root.append(&footer);

        window.set_child(Some(&root));

        let flyout = Self {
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
            hardware_label,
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
            cache_hint,
            update_banner,
            update_label,
            update_url,
            footer,
            status_dot,
            version_label,
            runtime_label,
            relaunch_button,
            device_indicator,
            api_key_button,
            api_key_label,
            details_host,
            details_scrolled,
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
            load_handler,
            download_handler,
            pause_handler,
            cancel_handler,
            details_handler,
            retry_handler,
            delete_handler,
            options_handler,
            hub_query_handler,
            hub_repo_handler,
            escape_handler,
        };

        {
            let handler = flyout.retry_handler.clone();
            flyout.retry_catalog_button.connect_clicked(move |_| {
                let callback: &dyn Fn() = &*handler;
                callback();
            });
        }
        {
            let panel = flyout.hub_results.clone();
            let entry = flyout.hub_search.clone();
            flyout.hub_close_button.connect_clicked(move |_| {
                panel.set_visible(false);
                entry.set_text("");
            });
        }

        flyout
    }

    /// Wires the debounced Hub search box and load-more rows.
    pub fn connect_hub_search(self: &Rc<Self>) {
        let generation = Rc::new(Cell::new(0u64));
        let handler = self.hub_query_handler.clone();
        let entry = self.hub_search.clone();
        let panel = self.hub_results.clone();
        entry.clone().connect_search_changed(move |entry| {
            let query = entry.text().trim().to_string();
            let current = generation.get() + 1;
            generation.set(current);
            if query.is_empty() {
                panel.set_visible(false);
                return;
            }
            let generation = generation.clone();
            let entry = entry.clone();
            let handler = handler.clone();
            glib::timeout_add_local_once(Duration::from_millis(300), move || {
                if generation.get() != current {
                    return;
                }
                let query = entry.text().trim().to_string();
                if query.is_empty() {
                    return;
                }
                let callback: &dyn Fn(&str, usize) = &*handler;
                callback(&query, 0);
            });
        });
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

    /// Shows the in-app update strip (Windows `UpdateBanner`) with a link to
    /// the release page.
    pub fn show_update(&self, tag: &str, url: &str) {
        self.update_label
            .set_text(&format!("Version {tag} is available"));
        *self.update_url.borrow_mut() = url.to_string();
        self.update_banner.set_visible(true);
    }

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
        self.version_label.set_text(env!("CARGO_PKG_VERSION"));
        self.runtime_label
            .set_text(&format!("llama.cpp {}", cpp_version.unwrap_or("unknown")));
    }

    /// Maps the `--list-devices` probe onto the footer's device indicator:
    /// the GPU card glyph when an accelerator was found, the CPU chip when the
    /// probe ran without one, nothing when it never did. Mirrors the Windows
    /// `DeviceStatusPresentation`.
    pub fn update_devices(&self, devices: &[llama_backend::memory::LlamaDevice]) {
        let gpu = devices
            .iter()
            .find(|device| device.kind != llama_backend::memory::DeviceKind::Cpu);
        if let Some(gpu) = gpu {
            self.device_indicator.set_visible(true);
            self.device_indicator
                .set_icon_name(Some("computer-symbolic"));
            self.device_indicator
                .remove_css_class("llama-device-indicator-cpu");
            self.device_indicator
                .add_css_class("llama-device-indicator-gpu");
            self.device_indicator.set_tooltip_text(Some(&format!(
                "GPU acceleration available: {} ({} free)",
                gpu.name,
                llama_backend::memory::format_bytes(gpu.free_bytes)
            )));
        } else if !devices.is_empty() {
            self.device_indicator.set_visible(true);
            self.device_indicator
                .set_icon_name(Some("computer-symbolic"));
            self.device_indicator
                .remove_css_class("llama-device-indicator-gpu");
            self.device_indicator
                .add_css_class("llama-device-indicator-cpu");
            self.device_indicator
                .set_tooltip_text(Some("No accelerator detected — models run on the CPU"));
        } else {
            self.device_indicator.set_visible(false);
        }
    }

    /// Shows the server API-key lock state in the footer (Windows
    /// `ApiKeyLockButton`): closed while the server requires a key, open
    /// otherwise, and click-to-copy with a "Copied!" flash.
    pub fn update_api_key(&self, settings: &crate::settings::Settings) {
        let listen = settings.listen_address.trim();
        let required = llama_common::server_auth::is_api_key_required(
            settings.require_server_api_key,
            Some(listen),
        );
        self.api_key_button.set_visible(true);
        self.api_key_button.set_icon_name(if required {
            "system-lock-screen-symbolic"
        } else {
            "changes-allow-symbolic"
        });
        self.api_key_button.set_tooltip_text(if required {
            Some("Server API key required — click to copy to the clipboard")
        } else {
            Some("Server API key not required")
        });
    }

    /// The status line above the footer's version label.
    pub fn set_empty_text(&self, text: &str) {
        self.empty_label.set_text(text);
    }

    pub fn set_browse_status(&self, visible: bool, text: &str) {
        self.browse_status.set_visible(visible);
        self.browse_status_text.set_text(text);
        self.browse_status_ring.set_visible(visible);
        if visible {
            self.browse_status_ring.start();
        } else {
            self.browse_status_ring.stop();
        }
        self.retry_catalog_button.set_visible(false);
    }

    /// A catalog failure: stop the spinner and offer the retry button.
    pub fn set_catalog_error(&self, text: &str) {
        self.browse_status.set_visible(true);
        self.browse_status_text.set_text(text);
        self.browse_status_ring.stop();
        self.browse_status_ring.set_visible(false);
        self.retry_catalog_button.set_visible(true);
    }

    pub fn set_hub_results_visible(&self, visible: bool) {
        self.hub_results.set_visible(visible);
        if visible {
            self.hub_status_ring.set_visible(false);
        }
    }

    pub fn set_hub_query(&self, query: &str) {
        self.hub_search.set_text(query);
    }

    pub fn set_hub_searching(&self, searching: bool, status_text: &str) {
        self.hub_status_ring.set_visible(searching);
        if searching {
            self.hub_status_ring.start();
            self.hub_results_list.set_visible(false);
        } else {
            self.hub_status_ring.stop();
        }
        self.hub_status_text.set_text(status_text);
        self.hub_results.set_visible(true);
    }

    /// Renders one page of Hub results. `has_more` appends the "Show more"
    /// row, whose click fetches the next page at `results.len()`.
    pub fn set_hub_results_page(&self, results: &[HubSearchResult], query: &str, has_more: bool) {
        clear_box(&self.hub_results_list);
        for result in results {
            self.hub_results_list.append(&self.hub_row(result));
        }
        if has_more {
            self.hub_results_list
                .append(&self.hub_load_more_row(query, results.len()));
        }
        self.hub_status_ring.set_visible(false);
        self.hub_results.set_visible(true);
        self.hub_results_list.set_visible(true);
        self.models_scrolled.vadjustment().set_value(0.0);
    }

    /// Shows a Hub failure message instead of a result list.
    pub fn set_hub_error(&self, text: &str) {
        self.hub_status_ring.set_visible(false);
        self.hub_status_text.set_text(text);
        self.hub_results.set_visible(true);
        self.hub_results_list.set_visible(false);
        self.models_scrolled.vadjustment().set_value(0.0);
    }

    /// Points the download-destination hint at `directory`, so the flyout
    /// states where downloads land before the first one starts.
    pub fn set_cache_hint(&self, directory: &str) {
        self.cache_hint
            .set_text(&format!("Downloads to {directory}"));
        self.cache_hint.set_tooltip_text(Some(directory));
    }

    /// Renders the quantization page for one Hub repository inside the hub
    /// panel: a back row, then one row per GGUF build with a live fit badge
    /// and an explicit Download button. `status` is the line shown above the
    /// list (the count, or the reason the list is empty).
    pub fn set_hub_repo_page(
        &self,
        repo: &str,
        builds: &[llama_huggingface::Repository],
        status: &str,
    ) {
        self.hub_status_ring.stop();
        self.hub_status_ring.set_visible(false);
        self.hub_status_text.set_text(status);
        self.hub_results.set_visible(true);
        clear_box(&self.hub_results_list);

        // Header: back to the last search results (when there were any) and
        // the repository's display name.
        let header = Box::new(Orientation::Horizontal, 6);
        let query = self.state.hub.borrow().query.clone();
        if !query.is_empty() {
            let back = Button::with_label("Back");
            back.add_css_class("llama-link");
            back.set_tooltip_text(Some(&format!("Back to results for “{query}”")));
            let handler = self.hub_query_handler.clone();
            back.connect_clicked(move |_| {
                let callback: &dyn Fn(&str, usize) = &*handler;
                callback(&query, 0);
            });
            header.append(&back);
        }
        let title = Label::new(Some(llama_huggingface::family::display_name(repo)));
        title.add_css_class("llama-row-title");
        title.set_max_width_chars(30);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title.set_tooltip_text(Some(repo));
        header.append(&title);
        header.set_halign(Align::Start);
        self.hub_results_list.append(&header);

        // Download preflight feedback (disk space, then memory fit), shared by
        // every row's Download button.
        let preflight = Label::new(None);
        preflight.add_css_class("llama-caption");
        preflight.add_css_class("llama-preflight");
        preflight.set_wrap(true);
        preflight.set_halign(Align::Start);
        preflight.set_visible(false);
        self.hub_results_list.append(&preflight);

        if builds.is_empty() {
            let empty = Label::new(Some(
                "This repository has no labeled GGUF files to download.",
            ));
            empty.add_css_class("llama-caption");
            empty.set_halign(Align::Start);
            self.hub_results_list.append(&empty);
        }
        for build in builds {
            self.hub_results_list
                .append(&self.hub_repo_row(repo, build, &preflight));
        }
        self.hub_results_list.set_visible(true);
        self.models_scrolled.vadjustment().set_value(0.0);
    }

    /// One quantization row on a repository page: friendly quant name, the
    /// live fit badge, the download size with the estimated memory need, and
    /// the explicit Download button (or the added checkmark).
    fn hub_repo_row(
        &self,
        repo: &str,
        build: &llama_huggingface::Repository,
        preflight: &Label,
    ) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);

        let slug = llama_common::model_brand_names::brand_from_name(Some(repo)).unwrap_or("gguf");
        row.append(&Self::logo_tile(slug));

        let texts = Box::new(Orientation::Vertical, 0);
        texts.set_hexpand(true);
        let title = Label::new(Some(&crate::ui::format::friendly_quant(Some(&build.quant))));
        title.add_css_class("llama-row-title");
        title.set_halign(Align::Start);
        // The repo id carries the parameter count (e.g. "…-35B-A3B-…"), which
        // the estimator parses — including the MoE active count — for the
        // fit verdict.
        let verdict =
            self.state
                .fit_verdict(repo, &build.quant, build.size_bytes, build.engram_bytes);
        let badge = Label::new(Some(verdict.level.label()));
        badge.add_css_class("llama-fit");
        badge.add_css_class(verdict.level.css_class());
        badge.set_tooltip_text(Some(&verdict.note));
        let title_row = Box::new(Orientation::Horizontal, 6);
        title_row.append(&title);
        title_row.append(&badge);
        title_row.set_halign(Align::Start);
        let subtitle = Label::new(Some(&format!(
            "{} · {} · needs ≈ {}",
            build.quant,
            build.size,
            llama_backend::memory::format_bytes(verdict.required_bytes)
        )));
        subtitle.add_css_class("llama-caption");
        subtitle.set_halign(Align::Start);
        subtitle.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        subtitle.set_tooltip_text(Some(&verdict.note));
        texts.append(&title_row);
        texts.append(&subtitle);

        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        // Already added (installed or downloading): a static checkmark, the
        // Windows row's post-Get state.
        if self.state.is_build_added(&build.server_model_id) {
            let check = Image::from_icon_name("object-select-symbolic");
            check.set_tooltip_text(Some("Added"));
            check.set_valign(Align::Center);
            row.append(&texts);
            row.append(&spacer);
            row.append(&check);
            return row;
        }

        let download = Button::with_label("Download");
        let download_handler = self.download_handler.clone();
        let model_id = build.server_model_id.clone();
        let state = self.state.clone();
        let size_bytes = build.size_bytes;
        let engram_bytes = build.engram_bytes;
        let params = repo.to_string();
        let quant = build.quant.clone();
        let preflight = preflight.clone();
        download.connect_clicked(move |_| {
            // Block a multi-GB download the cache drive cannot hold or the
            // machine cannot run. An unknown size/probe fails open.
            let cache = state.settings.borrow().cache_directory.clone();
            let (enough, free) =
                llama_common::disk_space::has_enough_space(Some(&cache), size_bytes);
            if !enough {
                preflight.set_text(&format!(
                    "Not enough disk space: this build needs ≈ {}, but only {} is free.",
                    llama_backend::memory::format_bytes(size_bytes),
                    llama_backend::memory::format_bytes(free)
                ));
                preflight.set_visible(true);
                return;
            }
            let verdict = state.fit_verdict(&params, &quant, size_bytes, engram_bytes);
            if verdict.level == llama_backend::fit::HardwareFitLevel::NoWay {
                preflight.set_text(&format!(
                    "This build won't fit in this machine's memory — {}",
                    verdict.note
                ));
                preflight.set_visible(true);
                return;
            }
            preflight.set_visible(false);
            let callback: &dyn Fn(&str) = &*download_handler;
            callback(&model_id);
        });

        row.append(&texts);
        row.append(&spacer);
        row.append(&download);
        row
    }

    fn hub_load_more_row(&self, query: &str, skip: usize) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        let label = Label::new(Some("Show more results"));
        label.add_css_class("llama-body");
        label.set_halign(Align::Start);
        let button = Button::with_label("Show more");
        let handler = self.hub_query_handler.clone();
        let query = query.to_string();
        button.connect_clicked(move |_| {
            let callback: &dyn Fn(&str, usize) = &*handler;
            callback(&query, skip);
        });
        row.append(&label);
        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);
        row.append(&button);
        row
    }

    // ------------------------------------------------------------------
    // Models list
    // ------------------------------------------------------------------

    /// Rebuilds the one continuous list: installed models, in-flight
    /// downloads, then the "Browse more" separator and the featured catalog
    /// families (the machine's fitting families first, catalog order inside
    /// each half — the Windows list's ordering).
    pub fn refresh_installed(&self) {
        self.clear_list();
        let installed = self.state.installed.borrow().clone();
        let active = self.state.download_rows();

        // Snapshot and stable-partition the featured families: estimates that
        // don't fit sink below the ones that do, without reordering either
        // half. A family with no builds stays at full strength (fail open).
        let mut families: Vec<ModelFamily> = self
            .state
            .families
            .borrow()
            .iter()
            .filter(|family| family.featured)
            .cloned()
            .collect();
        let (fitting, rest): (Vec<_>, Vec<_>) = families
            .drain(..)
            .partition(|family| self.family_fits(family));

        if installed.is_empty() && active.is_empty() && fitting.is_empty() && rest.is_empty() {
            self.models_list.append(&self.empty_label);
            return;
        }
        // The server also lists an in-flight download as an installed model.
        // Its installed row would show the server snapshot (always 0%) and
        // hide the live row driving the real percentage, so skip it while the
        // download is tracked.
        for model in &installed {
            if active.iter().any(|(model_id, _, _)| model_id == &model.id) {
                continue;
            }
            self.models_list.append(&self.installed_row(model));
        }
        for (model_id, subtitle, paused) in &active {
            self.models_list
                .append(&self.download_row(model_id, subtitle, *paused));
        }
        if !fitting.is_empty() || !rest.is_empty() {
            if !installed.is_empty() || !active.is_empty() {
                self.models_list.append(&self.browse_separator());
            }
            for family in fitting.iter().chain(rest.iter()) {
                self.models_list.append(&self.family_row(family));
            }
        }
    }

    /// Whether any build of `family` is estimated to fit this machine.
    fn family_fits(&self, family: &ModelFamily) -> bool {
        let mut any_build = false;
        for size in &family.sizes {
            for build in &size.builds {
                any_build = true;
                if self
                    .state
                    .fit_verdict(&size.params, &build.quant, build.size_bytes, 0)
                    .level
                    != llama_backend::fit::HardwareFitLevel::NoWay
                {
                    return true;
                }
            }
        }
        // No builds: fail open rather than dimming something unknown.
        !any_build
    }

    /// The quiet "Browse more" transition between the user's models and the
    /// catalog, matching the Windows list separator.
    fn browse_separator(&self) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        let left = Box::new(Orientation::Horizontal, 0);
        left.add_css_class("llama-divider");
        left.set_size_request(1, 1);
        left.set_hexpand(true);
        let label = Label::new(Some("Browse more"));
        label.add_css_class("llama-caption");
        let right = Box::new(Orientation::Horizontal, 0);
        right.add_css_class("llama-divider");
        right.set_size_request(1, 1);
        right.set_hexpand(true);
        row.append(&left);
        row.append(&label);
        row.append(&right);
        row
    }

    /// Starts a download and shows its row immediately.
    pub fn start_download_action(&self, model_id: &str) {
        self.state.start_download(model_id.to_string(), None);
        self.refresh_installed();
    }

    /// Pauses an in-flight download (the partial file stays on disk for the
    /// resume glyph to pick back up).
    pub fn pause_download_action(&self, model_id: &str) {
        self.state.pause_download(model_id);
        self.refresh_installed();
    }

    /// Cancels an in-flight download and drops its row.
    pub fn cancel_download_action(&self, model_id: &str) {
        self.state.cancel_download(model_id);
        self.refresh_installed();
    }

    /// Loads a model through the server, then refreshes the rows.
    pub fn load_action(&self, model_id: &str) {
        if let Err(error) = self.state.load(model_id) {
            eprintln!("load {model_id} failed: {error}");
        }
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
        self.details_scrolled.vadjustment().set_value(0.0);
        let content = self.installed_details(model);
        self.details_body.append(&content);
        self.models_page.set_visible(false);
        self.details_host.set_visible(true);
    }

    pub fn set_details_family(&self, family: &ModelFamily) {
        self.details_title.set_text(&family.name);
        clear_box(&self.details_body);
        self.details_scrolled.vadjustment().set_value(0.0);
        let content = self.family_details(family);
        self.details_body.append(&content);
        self.models_page.set_visible(false);
        self.details_host.set_visible(true);
    }

    fn clear_list(&self) {
        clear_box(&self.models_list);
    }

    /// The 32px rounded brand tile every row leads with.
    fn logo_tile(slug: &str) -> Box {
        let tile = Box::new(Orientation::Vertical, 0);
        tile.add_css_class("llama-logo-tile");
        tile.set_size_request(30, 30);
        tile.set_valign(Align::Center);
        if let Some(pixbuf) = assets::brand_logo_pixbuf(slug, assets::dark_theme()) {
            let image = Image::from_pixbuf(Some(&pixbuf));
            image.set_pixel_size(20);
            image.set_halign(Align::Center);
            image.set_valign(Align::Center);
            tile.append(&image);
        }
        tile
    }

    fn installed_logo_slug(model: &InstalledModel) -> &'static str {
        llama_common::model_brand_names::brand_from_name(Some(&model.id)).unwrap_or("gguf")
    }

    fn family_logo_slug(family: &ModelFamily) -> &'static str {
        llama_common::model_brand_names::brand_from_name(Some(&family.brand))
            .or_else(|| llama_common::model_brand_names::brand_from_name(Some(&family.name)))
            .unwrap_or("gguf")
    }

    /// The row's navigation hit target: the brand tile plus the text block.
    /// The action icons live outside it, so no buttons are nested.
    fn row_body(&self, logo: &str, texts: &Box) -> Button {
        let body = Button::new();
        body.add_css_class("llama-row-body");
        body.set_hexpand(true);
        body.set_halign(Align::Fill);
        let content = Box::new(Orientation::Horizontal, 10);
        content.set_valign(Align::Center);
        content.append(&Self::logo_tile(logo));
        content.append(texts);
        body.set_child(Some(&content));
        body
    }

    fn installed_row(&self, model: &InstalledModel) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);
        row.set_tooltip_text(Some(&model.id));

        let texts = Box::new(Orientation::Vertical, 0);
        let title = Label::new(Some(&model.id));
        title.add_css_class("llama-installed-title");
        title.set_max_width_chars(24);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title.set_halign(Align::Start);
        let subtitle = Label::new(Some(&Self::installed_subtitle(model)));
        subtitle.add_css_class("llama-caption");
        subtitle.set_max_width_chars(28);
        subtitle.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        subtitle.set_halign(Align::Start);
        texts.append(&title);
        texts.append(&subtitle);

        let body = self.row_body(Self::installed_logo_slug(model), &texts);
        body.set_tooltip_text(Some("Open model details"));
        let details_handler = self.details_handler.clone();
        let details_model_id = model.id.clone();
        body.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*details_handler;
            callback(&details_model_id);
        });
        row.append(&body);

        let loaded = model
            .download_state()
            .is_some_and(|state| matches!(state, crate::ui::state::InstalledState::Loaded));
        if loaded {
            let chat = Button::from_icon_name("chat-message-new-symbolic");
            chat.set_tooltip_text(Some("Chat with model"));
            chat.add_css_class("llama-icon-button");
            let chat_handler = self.chat_handler.clone();
            let chat_model_id = model.id.clone();
            chat.connect_clicked(move |_| {
                let callback: &dyn Fn(&str) = &*chat_handler;
                callback(&chat_model_id);
            });
            row.append(&chat);

            let unload = Button::from_icon_name("media-playback-stop-symbolic");
            unload.set_tooltip_text(Some("Stop model"));
            unload.add_css_class("llama-icon-button");
            let unload_handler = self.unload_handler.clone();
            let unload_model_id = model.id.clone();
            unload.connect_clicked(move |_| {
                let callback: &dyn Fn(&str) = &*unload_handler;
                callback(&unload_model_id);
            });
            row.append(&unload);
        } else if model
            .download_state()
            .is_some_and(|state| matches!(state, crate::ui::state::InstalledState::Loading))
        {
            let spinner = Spinner::new();
            spinner.set_size_request(16, 16);
            spinner.start();
            row.append(&spinner);
        } else {
            let load = Button::from_icon_name("media-playback-start-symbolic");
            load.set_tooltip_text(Some("Load model"));
            load.add_css_class("llama-icon-button");
            let load_handler = self.load_handler.clone();
            let load_model_id = model.id.clone();
            load.connect_clicked(move |_| {
                let callback: &dyn Fn(&str) = &*load_handler;
                callback(&load_model_id);
            });
            row.append(&load);
        }
        row
    }

    fn family_row(&self, family: &ModelFamily) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);

        // Name │ parameter sizes, then the one-line catalog description —
        // variant-independent, as in the Windows family row.
        let mut params: Vec<&str> = Vec::new();
        for size in &family.sizes {
            if !size.params.is_empty() && !params.contains(&size.params.as_str()) {
                params.push(&size.params);
            }
        }
        let sizes = if params.is_empty() {
            format!("{} models", family.sizes.len())
        } else {
            params.join(" · ")
        };

        let texts = Box::new(Orientation::Vertical, 0);
        let title_row = Box::new(Orientation::Horizontal, 6);
        title_row.set_halign(Align::Start);
        let title = Label::new(Some(&family.name));
        title.add_css_class("llama-row-title");
        title.set_max_width_chars(20);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        let separator = Label::new(Some("│"));
        separator.add_css_class("llama-row-separator");
        let sizes_label = Label::new(Some(&sizes));
        sizes_label.add_css_class("llama-row-meta");
        sizes_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title_row.append(&title);
        title_row.append(&separator);
        title_row.append(&sizes_label);
        texts.append(&title_row);

        let description = Label::new(Some(&family.description));
        description.add_css_class("llama-row-description");
        description.set_halign(Align::Start);
        description.set_max_width_chars(40);
        description.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        texts.append(&description);

        let body = self.row_body(Self::family_logo_slug(family), &texts);
        body.set_tooltip_text(Some("Open family details"));
        let details_handler = self.details_handler.clone();
        let family_key = family.name.clone();
        body.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*details_handler;
            callback(&family_key);
        });
        row.append(&body);

        let chevron = Image::from_icon_name("go-next-symbolic");
        chevron.add_css_class("llama-chevron");
        chevron.set_valign(Align::Center);
        row.append(&chevron);
        row
    }

    fn hub_row(&self, result: &HubSearchResult) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);

        let texts = Box::new(Orientation::Vertical, 0);
        texts.set_hexpand(true);
        let title = Label::new(Some(llama_huggingface::family::display_name(&result.id)));
        title.add_css_class("llama-row-title");
        title.set_max_width_chars(26);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title.set_tooltip_text(Some(&result.id));
        let meta =
            llama_huggingface::family::meta_text(result, llama_huggingface::family::now_unix());
        let subtitle = Label::new(Some(&meta));
        subtitle.add_css_class("llama-hub-meta");
        subtitle.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        subtitle.set_tooltip_text(Some(&result.id));
        texts.append(&title);
        texts.append(&subtitle);

        // The Windows row's "Get" started a download straight from the search
        // results; here the row opens the repo's quantization page instead,
        // where each build gets a size, a fit verdict, and its own Download.
        let slug =
            llama_common::model_brand_names::brand_from_name(Some(&result.id)).unwrap_or("gguf");
        let body = self.row_body(slug, &texts);
        body.set_tooltip_text(Some("View quantizations"));
        let handler = self.hub_repo_handler.clone();
        let repo = result.id.clone();
        body.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*handler;
            callback(&repo);
        });
        row.append(&body);

        // Added (installed or downloading): a static checkmark, the Windows
        // row's post-Get state; otherwise a chevron pointing at the page.
        let tail = if self.state.is_installed_repo(&result.id)
            || self.state.has_download_repo(&result.id)
        {
            let check = Image::from_icon_name("object-select-symbolic");
            check.set_tooltip_text(Some("Added"));
            check
        } else {
            let chevron = Image::from_icon_name("go-next-symbolic");
            chevron.add_css_class("llama-chevron");
            chevron.set_tooltip_text(Some("View quantizations"));
            chevron
        };
        tail.set_valign(Align::Center);
        row.append(&tail);
        row
    }

    fn download_row(
        &self,
        model_id: &str,
        subtitle: &crate::ui::widgets::ProgressText,
        paused: bool,
    ) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        row.add_css_class("llama-row");
        row.set_margin_top(2);
        row.set_margin_bottom(2);

        let texts = Box::new(Orientation::Vertical, 0);
        texts.set_hexpand(true);
        let title = Label::new(Some(model_id));
        title.add_css_class("llama-row-title");
        title.set_max_width_chars(26);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title.set_tooltip_text(Some(model_id));
        let subtitle_label = subtitle.label.clone();
        subtitle_label.add_css_class("llama-caption");
        if subtitle_label.text().is_empty() {
            subtitle_label.set_text("Starting download…");
        }
        texts.append(&title);
        // The progress label is shared with the download entry so events can
        // update it in place; a rebuild may still find it parented to the row
        // being replaced, and GTK refuses to append a parented widget.
        subtitle_label.unparent();
        texts.append(&subtitle_label);

        let spacer = Box::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        if !paused {
            let spinner = Spinner::new();
            spinner.set_size_request(16, 16);
            spinner.start();
            row.append(&texts);
            row.append(&spacer);
            row.append(&spinner);

            let pause = Button::from_icon_name("media-playback-pause-symbolic");
            pause.set_tooltip_text(Some("Pause this download"));
            pause.add_css_class("llama-icon-button");
            let pause_handler = self.pause_handler.clone();
            let pause_id = model_id.to_string();
            pause.connect_clicked(move |_| {
                let callback: &dyn Fn(&str) = &*pause_handler;
                callback(&pause_id);
            });
            row.append(&pause);
        } else {
            row.append(&texts);
            row.append(&spacer);
            let resume = Button::from_icon_name("media-playback-start-symbolic");
            resume.set_tooltip_text(Some("Resume this download"));
            resume.add_css_class("llama-icon-button");
            let download_handler = self.download_handler.clone();
            let resume_id = model_id.to_string();
            resume.connect_clicked(move |_| {
                let callback: &dyn Fn(&str) = &*download_handler;
                callback(&resume_id);
            });
            row.append(&resume);
        }

        let cancel = Button::from_icon_name("window-close-symbolic");
        cancel.set_tooltip_text(Some("Cancel this download"));
        cancel.add_css_class("llama-icon-button");
        let cancel_handler = self.cancel_handler.clone();
        let cancel_id = model_id.to_string();
        cancel.connect_clicked(move |_| {
            let callback: &dyn Fn(&str) = &*cancel_handler;
            callback(&cancel_id);
        });
        row.append(&cancel);
        row
    }

    fn installed_subtitle(model: &InstalledModel) -> String {
        if model.failed {
            let code = model
                .exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "unknown".into());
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

        let (configured_context, configured_spec) = {
            let settings = self.state.settings.borrow();
            (
                settings.model_context_lengths.get(&model.id).copied(),
                settings
                    .model_speculative_types
                    .get(&model.id)
                    .cloned()
                    .unwrap_or_default(),
            )
        };

        // Per-model overrides, persisted to settings and the preset INI.
        let options = Box::new(Orientation::Vertical, 4);
        let context_row = Box::new(Orientation::Horizontal, 8);
        let context_heading = Label::new(Some("Context length"));
        context_heading.add_css_class("llama-body");
        context_heading.set_halign(Align::Start);
        let context_entry = gtk4::Entry::new();
        context_entry.set_placeholder_text(Some("default"));
        context_entry.set_width_chars(10);
        context_entry.set_tooltip_text(Some(
            "Tokens of context for this model; empty uses the server default (4096).",
        ));
        if let Some(context) = configured_context {
            context_entry.set_text(&context.to_string());
        }
        context_row.append(&context_heading);
        context_row.append(&context_entry);
        options.append(&context_row);

        let spec_row = Box::new(Orientation::Horizontal, 8);
        let spec_heading = Label::new(Some("Draft head"));
        spec_heading.add_css_class("llama-body");
        spec_heading.set_halign(Align::Start);
        let spec_labels = ["Default", "draft-dspark", "draft-dflash", "draft-mtp"];
        let spec_dropdown = gtk4::DropDown::from_strings(&spec_labels);
        let selected = spec_labels
            .iter()
            .position(|label| label.eq_ignore_ascii_case(&configured_spec))
            .unwrap_or(0);
        spec_dropdown.set_selected(selected as u32);
        spec_row.append(&spec_heading);
        spec_row.append(&spec_dropdown);
        options.append(&spec_row);

        let options_message = Label::new(None);
        options_message.add_css_class("llama-caption");
        options_message.set_halign(Align::Start);
        let save = Button::with_label("Save options");
        let handler = self.options_handler.clone();
        let save_model_id = model.id.clone();
        let save_entry = context_entry.clone();
        let save_dropdown = spec_dropdown.clone();
        let save_message = options_message.clone();
        save.connect_clicked(move |_| {
            let text = save_entry.text().trim().to_string();
            let context = if text.is_empty() {
                None
            } else {
                match text.parse::<i64>() {
                    Ok(value) if value > 0 => Some(value),
                    _ => {
                        save_message.set_text("Context must be a positive number of tokens.");
                        return;
                    }
                }
            };
            let spec = save_dropdown.selected();
            let speculative = if spec == 0 {
                None
            } else {
                spec_labels
                    .get(spec as usize)
                    .map(|label| label.to_string())
            };
            let callback: &dyn Fn(&str, Option<i64>, Option<String>) = &*handler;
            callback(&save_model_id, context, speculative);
            save_message.set_text("Saved — applies the next time this model loads.");
        });
        options.append(&save);
        options.append(&options_message);
        options.set_margin_top(4);
        content.append(&options);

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
        // Reveal the containing folder (not just the GGUF): mmproj and draft
        // sidecars live next to it, matching the Windows Explorer reveal.
        if let Some(path) = model.path.as_deref() {
            if let Some(directory) = std::path::Path::new(path).parent() {
                let directory = directory.to_path_buf();
                let reveal = Button::with_label("Show in folder");
                reveal.connect_clicked(move |_| {
                    let uri = gio::File::for_path(&directory).uri().to_string();
                    if !uri.is_empty() {
                        gtk4::UriLauncher::new(&uri).launch(
                            None::<&gtk4::Window>,
                            None::<&gio::Cancellable>,
                            |result| {
                                if let Err(error) = result {
                                    eprintln!("[flyout] could not open model folder: {error}");
                                }
                            },
                        );
                    }
                });
                actions.append(&reveal);
            }
        }
        let delete = Button::with_label("Delete model…");
        delete.set_tooltip_text(Some("Deletes the cached model files"));
        delete.add_css_class("destructive-action");
        let delete_handler = self.delete_handler.clone();
        let delete_model_id = model.id.clone();
        let delete_armed = Rc::new(Cell::new(false));
        let delete_armed_for_click = delete_armed.clone();
        let delete_for_click = delete.clone();
        delete.connect_clicked(move |_| {
            if !delete_armed_for_click.replace(true) {
                delete_for_click.set_label("Confirm delete");
                return;
            }
            let callback: &dyn Fn(&str) = &*delete_handler;
            callback(&delete_model_id);
        });
        actions.append(&chat);
        actions.append(&unload);
        actions.append(&delete);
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

        // Download preflight feedback (disk space, then memory fit), the
        // Linux equivalent of the Windows insufficient-space flyout.
        let preflight = Label::new(None);
        preflight.add_css_class("llama-caption");
        preflight.add_css_class("llama-preflight");
        preflight.set_wrap(true);
        preflight.set_halign(Align::Start);
        preflight.set_visible(false);
        content.append(&preflight);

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
                let title =
                    Label::new(Some(&crate::ui::format::friendly_quant(Some(&build.quant))));
                title.add_css_class("llama-body");
                title.set_halign(Align::Start);
                let verdict =
                    self.state
                        .fit_verdict(&size.params, &build.quant, build.size_bytes, 0);
                let badge = Label::new(Some(verdict.level.label()));
                badge.add_css_class("llama-fit");
                badge.add_css_class(verdict.level.css_class());
                badge.set_tooltip_text(Some(&verdict.note));
                let title_row = Box::new(Orientation::Horizontal, 6);
                title_row.append(&title);
                title_row.append(&badge);
                title_row.set_halign(Align::Start);
                let subtitle = Label::new(Some(&format!(
                    "{} · {} · needs ≈ {}",
                    build.quant,
                    build.size,
                    llama_backend::memory::format_bytes(verdict.required_bytes)
                )));
                subtitle.add_css_class("llama-caption");
                subtitle.set_halign(Align::Start);
                subtitle.set_tooltip_text(Some(&verdict.note));
                texts.append(&title_row);
                texts.append(&subtitle);
                let spacer = Box::new(Orientation::Horizontal, 0);
                spacer.set_hexpand(true);
                let get = Button::with_label("Get");
                let download_handler = self.download_handler.clone();
                let model_id = format!("{}:{}", build.repo, build.quant);
                let state = self.state.clone();
                let params = size.params.clone();
                let quant = build.quant.clone();
                let size_bytes = build.size_bytes;
                let preflight = preflight.clone();
                get.connect_clicked(move |_| {
                    // Block a multi-GB download the cache drive cannot hold
                    // or the machine cannot run. An unknown size/probe fails
                    // open, matching Windows.
                    let cache = state.settings.borrow().cache_directory.clone();
                    let (enough, free) =
                        llama_common::disk_space::has_enough_space(Some(&cache), size_bytes);
                    if !enough {
                        preflight.set_text(&format!(
                            "Not enough disk space: this build needs ≈ {}, but only {} is free.",
                            llama_backend::memory::format_bytes(size_bytes),
                            llama_backend::memory::format_bytes(free)
                        ));
                        preflight.set_visible(true);
                        return;
                    }
                    let verdict = state.fit_verdict(&params, &quant, size_bytes, 0);
                    if verdict.level == llama_backend::fit::HardwareFitLevel::NoWay {
                        preflight.set_text(&format!(
                            "This build won't fit in this machine's memory — {}",
                            verdict.note
                        ));
                        preflight.set_visible(true);
                        return;
                    }
                    preflight.set_visible(false);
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

/// A soft bottom fade over a scroller. It hides itself when the content fits
/// or the list is scrolled to the end, so the last row is never dimmed. This is
/// the macOS menu's "there is more below" affordance; without it the list ends
/// in a hard, half-row clip.
fn scroll_fade(scrolled: &ScrolledWindow) -> DrawingArea {
    let fade = DrawingArea::new();
    fade.set_height_request(26);
    fade.set_halign(Align::Fill);
    fade.set_valign(Align::End);
    fade.set_can_target(false);
    fade.set_draw_func(|_, cr, width, height| {
        let gradient = gtk4::cairo::LinearGradient::new(0.0, 0.0, 0.0, height as f64);
        gradient.add_color_stop_rgba(0.0, 28.0 / 255.0, 28.0 / 255.0, 30.0 / 255.0, 0.0);
        gradient.add_color_stop_rgba(1.0, 28.0 / 255.0, 28.0 / 255.0, 30.0 / 255.0, 0.97);
        let _ = cr.set_source(&gradient);
        cr.rectangle(0.0, 0.0, width as f64, height as f64);
        let _ = cr.fill();
    });

    let adjustment = scrolled.vadjustment();
    let update: Rc<dyn Fn()> = {
        let fade = fade.clone();
        let adjustment = adjustment.clone();
        Rc::new(move || {
            let remaining = adjustment.upper() - adjustment.page_size() - adjustment.value();
            fade.set_visible(remaining > 2.0);
        })
    };
    {
        let update = update.clone();
        adjustment.connect_changed(move |_| update());
    }
    {
        let update = update.clone();
        adjustment.connect_value_changed(move |_| update());
    }
    {
        let update = update.clone();
        scrolled.connect_map(move |_| update());
    }
    // The first allocation can land after `map`; re-check once the layout has
    // settled so the fade appears on the very first frame.
    {
        let update = update.clone();
        glib::idle_add_local_once(move || update());
    }
    update();
    fade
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

/// Copies `text` to the system clipboard through the display clipboard.
fn copy_to_clipboard(window: &gtk4::Widget, text: &str) -> bool {
    let clipboard = window.clipboard();
    let value = text.to_string();
    clipboard.set(&value);
    true
}
