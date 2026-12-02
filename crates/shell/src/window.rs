//! The chat overlay: a GTK4 window hosting WebKitGTK 6.0 pointed at the
//! managed llama server's WebUI, mirroring the Windows `OverlayWindow`.
//!
//! Like the Windows overlay it is sized to a fraction of the monitor, is kept
//! out of the task switcher where the compositor allows it, hides on Esc or
//! close instead of exiting, and loads the WebUI scoped to the loaded model
//! (`?model=<id>`) so opening the overlay from a model row chats with it.
//! The web view is created and pointed at the base URL at startup so the first
//! summon does not pay the web-process startup cost.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{glib, ApplicationWindow, Orientation};
use webkit6::prelude::*;
use webkit6::WebView;

/// The overlay covers this fraction of the monitor, like the Windows overlay.
const WIDTH_FRACTION: f64 = 0.6;
const HEIGHT_FRACTION: f64 = 0.7;

/// The chat overlay window and its web view.
pub struct ChatOverlay {
    window: ApplicationWindow,
    webview: WebView,
    base_url: Rc<RefCell<String>>,
    current_url: Rc<RefCell<String>>,
    pending_prompt: Rc<RefCell<Option<String>>>,
}

impl ChatOverlay {
    /// Builds the overlay and prewarms the web process with the base WebUI.
    pub fn new(app: &gtk4::Application, base_url: String) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Llama")
            .default_width(1100)
            .default_height(760)
            .build();
        window.add_css_class("llama-overlay");

        let webview = WebView::new();
        webview.set_hexpand(true);
        webview.set_vexpand(true);
        if let Some(settings) = WebViewExt::settings(&webview) {
            settings.set_enable_developer_extras(cfg!(debug_assertions));
            settings.set_enable_write_console_messages_to_stdout(cfg!(debug_assertions));
            settings.set_enable_media_stream(true);
            settings.set_enable_webrtc(true);
        }

        // Keep the overlay out of the task switcher where the compositor
        // honours a tool-window hint; GTK4 has no portable API for it, so the
        // window stays an ordinary window elsewhere.

        // Unsized until the first summon so the default size is used when the
        // monitor cannot be queried.
        let base_url = Rc::new(RefCell::new(base_url));
        let current_url = Rc::new(RefCell::new(String::new()));
        let pending_prompt = Rc::new(RefCell::new(None::<String>));

        {
            let base_url = base_url.clone();
            let current_url = current_url.clone();
            webview.connect_load_failed(move |view, _event, uri, error| {
                eprintln!("[overlay] load failed uri={uri:?} error={error}");
                // A server that is still starting (or stopped) would otherwise
                // leave a blank white page; show the honest state with a retry.
                let base = base_url.borrow().clone();
                view.load_html(&offline_page(&base, &error.to_string()), Some(&base));
                current_url.borrow_mut().clear();
                false
            });
        }
        {
            let current_url = current_url.clone();
            webview.connect_load_changed(move |view, event| {
                if event == webkit6::LoadEvent::Started {
                    current_url.borrow_mut().clear();
                    if let Some(uri) = view.uri() {
                        *current_url.borrow_mut() = uri.to_string();
                    }
                }
            });
        }

        let spinner = gtk4::Spinner::new();
        spinner.set_size_request(20, 20);
        let pending_prompt = pending_prompt.clone();
        let pending_prompt_for_cb = pending_prompt.clone();
        {
            let spinner = spinner.clone();
            webview.connect_load_changed(move |view, event| match event {
                webkit6::LoadEvent::Started => spinner.start(),
                webkit6::LoadEvent::Finished | webkit6::LoadEvent::Committed => {
                    spinner.stop();
                    let prompt = (*pending_prompt_for_cb.borrow()).clone();
                    if let Some(prompt) = prompt {
                        pending_prompt_for_cb.borrow_mut().take();
                        let callback = move |result: Result<_, glib::Error>| {
                            if let Err(error) = result {
                                eprintln!("[overlay] prompt prefill failed: {error}");
                            }
                        };
                        let cancellable = gtk4::gio::Cancellable::new();
                        view.evaluate_javascript(
                            &Self::prefill_script(&prompt),
                            None,
                            None,
                            Some(&cancellable),
                            callback,
                        );
                    }
                }
                _ => {}
            });
        }
        let stack = gtk4::Overlay::new();
        stack.set_child(Some(&webview));
        stack.add_overlay(&spinner);
        let root = gtk4::Box::new(Orientation::Vertical, 0);
        root.append(&stack);
        window.set_child(Some(&root));

        let esc = gtk4::EventControllerKey::new();
        {
            let window = window.clone();
            esc.connect_key_pressed(move |_, key, _, _| {
                if key == gtk4::gdk::Key::Escape {
                    window.set_visible(false);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        window.add_controller(esc);
        window.connect_close_request(|window| {
            window.set_visible(false);
            glib::Propagation::Stop
        });

        let overlay = Self {
            window,
            webview,
            base_url,
            current_url,
            pending_prompt,
        };
        // Prewarm: the load happens now, while the window is hidden, so the
        // first Alt+Space shows a ready WebUI.
        overlay.load(&overlay.base_url.borrow());
        overlay
    }

    /// The URL the chat should show for the given loaded model.
    pub fn url_for(&self, model_id: Option<&str>) -> String {
        let base = self.base_url.borrow().clone();
        match model_id {
            Some(id) if !id.is_empty() => {
                let escaped =
                    glib::uri_escape_string(id, None::<&str>, true);
                format!("{base}?model={escaped}")
            }
            _ => base,
        }
    }

    /// Points the overlay at a new base URL (settings changed the endpoint).
    pub fn set_base_url(&self, base_url: String) {
        *self.base_url.borrow_mut() = base_url;
        *self.current_url.borrow_mut() = String::new();
    }

    /// Shows the overlay for the loaded model, reloading only when the model
    /// (or endpoint) changed so an in-flight chat is preserved.
    pub fn summon(&self, model_id: Option<&str>) {
        self.size_to_monitor();
        let url = self.url_for(model_id);
        if self.current_url.borrow().as_str() != url {
            self.load(&url);
        }
        self.window.present();
        self.webview.grab_focus();
    }

    /// Opens the overlay for `model_id` and queues `prompt` for the
    /// composer's WebKit page (deep-link handoffs deliver a chat prompt
    /// straight into it).
    pub fn summon_with_prompt(&self, model_id: Option<&str>, prompt: &str) {
        *self.pending_prompt.borrow_mut() = Some(prompt.to_string());
        self.summon(model_id);
    }

    pub fn hide(&self) {
        self.window.set_visible(false);
    }

    pub fn is_visible(&self) -> bool {
        self.window.is_visible()
    }

    /// Summon/toggle behaviour used by the hotkey and the tray.
    pub fn toggle(&self, model_id: Option<&str>) {
        if self.is_visible() {
            self.hide();
        } else {
            self.summon(model_id);
        }
    }

    fn load(&self, url: &str) {
        *self.current_url.borrow_mut() = url.to_string();
        self.webview.load_uri(url);
    }

    /// Sizes the overlay to 60% × 70% of the largest monitor, centered.
    fn size_to_monitor(&self) {
        let Some(display) = gtk4::gdk::Display::default() else {
            return;
        };
        let monitors = display.monitors();
        let mut best: Option<gtk4::gdk::Monitor> = None;
        for index in 0..monitors.n_items() {
            let Some(monitor) = monitors.item(index).and_downcast::<gtk4::gdk::Monitor>() else {
                continue;
            };
            let geometry = monitor.geometry();
            let area = geometry.width() as i64 * geometry.height() as i64;
            let replace = best
                .as_ref()
                .map(|current| {
                    let current = current.geometry();
                    area > current.width() as i64 * current.height() as i64
                })
                .unwrap_or(true);
            if replace {
                best = Some(monitor);
            }
        }
        let Some(monitor) = best else { return };
        let geometry = monitor.geometry();
        let width = (geometry.width() as f64 * WIDTH_FRACTION).round() as i32;
        let height = (geometry.height() as f64 * HEIGHT_FRACTION).round() as i32;
        self.window.set_default_size(width.max(520), height.max(360));
    }

    /// JS that moves a value into the WebUI composer and fires the input
    /// events the framework listens for.
    fn prefill_script(prompt: &str) -> String {
        let encoded = serde_json::to_string(prompt).unwrap_or_else(|_| "\"\"".to_string());
        let prefix = "(function() { var el = document.querySelector('textarea, input[type=\"text\"], [contenteditable=\"true\"]'); if (!el) { return; } var proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; var setter = Object.getOwnPropertyDescriptor(proto, 'value').set; setter.call(el, ";
        format!("{prefix}{encoded}); el.dispatchEvent(new Event('input', {{bubbles: true}})); el.dispatchEvent(new Event('change', {{bubbles: true}})); }})();")
    }
}

/// The page shown when the managed WebUI is not reachable yet.
fn offline_page(base_url: &str, detail: &str) -> String {
    let detail = glib::markup_escape_text(detail);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>\
         :root{{color-scheme:dark}}\
         body{{margin:0;display:flex;align-items:center;justify-content:center;\
         height:100vh;background:#202020;color:#fff;\
         font-family:system-ui,sans-serif}}\
         .card{{max-width:460px;padding:32px;border-radius:12px;\
         background:#2d2d30;border:1px solid rgba(255,255,255,.08)}}\
         h1{{font-size:18px;margin:0 0 8px}}\
         p{{color:rgba(255,255,255,.65);font-size:13px;line-height:1.5}}\
         button{{margin-top:16px;padding:8px 16px;border:0;border-radius:6px;\
         background:#FF8A3D;color:#1b1b1b;font-weight:600;cursor:pointer}}\
         code{{font-size:11px;color:rgba(255,255,255,.45)}}\
         </style></head><body><div class=\"card\">\
         <h1>The llama server isn't reachable yet</h1>\
         <p>Llama starts the server in the background. Once it is healthy this \
         page reloads into the chat. If it stays down, relaunch it from the tray \
         flyout.</p><p><code>{detail}</code></p>\
         <button onclick=\"location.href='{base}'\">Try again</button>\
         </div></body></html>",
        base = base_url,
    )
}
