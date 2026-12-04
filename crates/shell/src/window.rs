//! The chat overlay: a GTK4 window hosting WebKitGTK 6.0 pointed at the
//! managed llama server's WebUI, mirroring the Windows `OverlayWindow`.
//!
//! Like the Windows overlay it is sized to a fraction of the monitor under the
//! pointer, is kept out of the task switcher where the compositor allows it,
//! hides on Esc, close, or click-away instead of exiting, and loads the WebUI
//! scoped to the loaded model (`?model=<id>`) so opening the overlay from a
//! model row chats with it. Navigation is confined to the server's origin and
//! external links are handed to the browser. The web view is created and
//! pointed at the base URL at startup so the first summon does not pay the
//! web-process startup cost.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use base64::Engine;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib, ApplicationWindow, Orientation};
use webkit6::prelude::*;
use webkit6::WebView;

/// The overlay covers this fraction of the monitor, like the Windows overlay.
const WIDTH_FRACTION: f64 = 0.6;
const HEIGHT_FRACTION: f64 = 0.7;

/// Deactivation inside this window after a summon is ignored: focus churn
/// around a programmatic show (the tray menu closing, a share sheet
/// dismissing) must not flash the overlay shut.
const HIDE_GRACE: Duration = Duration::from_millis(250);

/// Longer grace for programmatic summons (deep-link/share handoffs), where the
/// dismissing source window can race the overlay for focus.
const PROGRAMMATIC_HIDE_GRACE: Duration = Duration::from_millis(1500);

/// The llama.cpp WebUI composer placeholder. Used to pick the right textarea
/// when the page has more than one.
const COMPOSER_PLACEHOLDER: &str = "Ask anything...";

/// Shared content waiting to be placed in the WebUI composer.
#[derive(Clone)]
enum PendingShare {
    Prompt(String),
    Image {
        path: String,
        mime: &'static str,
        file_name: String,
    },
}

/// The chat overlay window and its web view.
pub struct ChatOverlay {
    window: ApplicationWindow,
    webview: WebView,
    base_url: Rc<RefCell<String>>,
    current_url: Rc<RefCell<String>>,
    pending_share: Rc<RefCell<Option<PendingShare>>>,
    share_attempts: Rc<Cell<u32>>,
    share_generation: Rc<Cell<u64>>,
    shown_at: Rc<Cell<Option<Instant>>>,
    hide_grace: Rc<Cell<Duration>>,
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

        let base_url = Rc::new(RefCell::new(base_url));
        let current_url = Rc::new(RefCell::new(String::new()));
        let pending_share = Rc::new(RefCell::new(None::<PendingShare>));
        let share_attempts = Rc::new(Cell::new(0));
        let share_generation = Rc::new(Cell::new(0));
        let shown_at = Rc::new(Cell::new(None::<Instant>));
        let hide_grace = Rc::new(Cell::new(HIDE_GRACE));

        // Navigation policy: the window is chromeless, so a page from anywhere
        // but the local llama server must never render with the app's visual
        // authority. New-window requests go to the system browser, http(s) only.
        {
            let base_url = base_url.clone();
            webview.connect_decide_policy(move |_, decision, decision_type| {
                match decision_type {
                    webkit6::PolicyDecisionType::NavigationAction => {
                        let Some(navigation) = decision
                            .downcast_ref::<webkit6::NavigationPolicyDecision>()
                            .and_then(|decision| decision.navigation_action())
                        else {
                            return false;
                        };
                        let target = navigation
                            .request()
                            .and_then(|request| request.uri())
                            .and_then(|uri| url::Url::parse(&uri).ok());
                        if target.as_ref().is_some_and(|uri| {
                            // The app-generated offline page is loaded via
                            // `load_html` and reports about:/data: URIs.
                            matches!(uri.scheme(), "about" | "data")
                                || server_origin(uri, &base_url.borrow())
                        }) {
                            return false;
                        }
                        eprintln!(
                            "[overlay] refused navigation to {}",
                            target
                                .as_ref()
                                .map(url::Url::as_str)
                                .unwrap_or("<unparsable>")
                        );
                        decision.ignore();
                        true
                    }
                    webkit6::PolicyDecisionType::NewWindowAction => {
                        let Some(navigation) = decision
                            .downcast_ref::<webkit6::NavigationPolicyDecision>()
                            .and_then(|decision| decision.navigation_action())
                        else {
                            return false;
                        };
                        let target = navigation
                            .request()
                            .and_then(|request| request.uri())
                            .and_then(|uri| url::Url::parse(&uri).ok());
                        if target.as_ref().is_some_and(|uri| {
                            llama_common::web_origin_policy::is_openable_external(Some(uri))
                        }) {
                            if let Some(uri) = target.as_ref() {
                                open_external(uri.as_str());
                            }
                        }
                        decision.ignore();
                        true
                    }
                    _ => false,
                }
            });
        }
        // JS `window.open`/target=_blank arrives through `create`; there is no
        // second web view, so hand http(s) links to the browser and drop the
        // rest.
        {
            webview.connect_create(move |_, navigation| {
                let target = navigation
                    .request()
                    .and_then(|request| request.uri())
                    .and_then(|uri| url::Url::parse(&uri).ok());
                if target.as_ref().is_some_and(|uri| {
                    llama_common::web_origin_policy::is_openable_external(Some(uri))
                }) {
                    if let Some(uri) = target.as_ref() {
                        open_external(uri.as_str());
                    }
                }
                None
            });
        }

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

        let spinner = gtk4::Spinner::new();
        spinner.set_size_request(20, 20);
        {
            let current_url = current_url.clone();
            let spinner = spinner.clone();
            let webview_for_focus = webview.clone();
            let pending_share = pending_share.clone();
            let share_attempts = share_attempts.clone();
            let share_generation = share_generation.clone();
            webview.connect_load_changed(move |view, event| match event {
                webkit6::LoadEvent::Started => {
                    spinner.start();
                    current_url.borrow_mut().clear();
                    if let Some(uri) = view.uri() {
                        *current_url.borrow_mut() = uri.to_string();
                    }
                }
                webkit6::LoadEvent::Finished | webkit6::LoadEvent::Committed => {
                    spinner.stop();
                    if event == webkit6::LoadEvent::Finished {
                        focus_composer(&webview_for_focus);
                        try_deliver_share(
                            &webview_for_focus,
                            pending_share.clone(),
                            share_attempts.clone(),
                            share_generation.clone(),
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
                if key == gdk::Key::Escape {
                    window.set_visible(false);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        window.add_controller(esc);
        {
            let shown_at = shown_at.clone();
            let hide_grace = hide_grace.clone();
            window.connect_is_active_notify(move |window| {
                if window.is_active() {
                    return;
                }
                // Dismiss on click-away, but never inside the summon's grace
                // window (the source menu/share sheet is still dismissing).
                let ready = shown_at
                    .get()
                    .map(|shown| shown.elapsed() > hide_grace.get())
                    .unwrap_or(true);
                if ready {
                    window.set_visible(false);
                }
            });
        }
        window.connect_close_request(|window| {
            window.set_visible(false);
            glib::Propagation::Stop
        });

        let overlay = Self {
            window,
            webview,
            base_url,
            current_url,
            pending_share,
            share_attempts,
            share_generation,
            shown_at,
            hide_grace,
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
                let escaped = glib::uri_escape_string(id, None::<&str>, true);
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
        self.summon_inner(model_id, HIDE_GRACE);
    }

    fn summon_inner(&self, model_id: Option<&str>, grace: Duration) {
        self.size_to_monitor();
        self.shown_at.set(Some(Instant::now()));
        self.hide_grace.set(grace);
        let url = self.url_for(model_id);
        if self.current_url.borrow().as_str() != url {
            self.load(&url);
        } else {
            // The page is already live: focus and place any share immediately
            // instead of waiting for a load event that will not fire.
            focus_composer(&self.webview);
            try_deliver_share(
                &self.webview,
                self.pending_share.clone(),
                self.share_attempts.clone(),
                self.share_generation.clone(),
            );
        }
        self.window.present();
        self.webview.grab_focus();
    }

    /// Opens the overlay for `model_id` and queues `prompt` for the
    /// composer's WebKit page (deep-link handoffs deliver a chat prompt
    /// straight into it).
    pub fn summon_with_prompt(&self, model_id: Option<&str>, prompt: &str) {
        self.queue_share(PendingShare::Prompt(prompt.to_string()));
        self.summon_inner(model_id, PROGRAMMATIC_HIDE_GRACE);
    }

    /// Opens the overlay and attaches a shared image to the chat composer
    /// through the WebUI's synthetic-paste path.
    pub fn summon_with_image(&self, model_id: Option<&str>, path: &str) {
        let file_name = std::path::Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("image")
            .to_string();
        self.queue_share(PendingShare::Image {
            path: path.to_string(),
            mime: llama_common::shared_image::mime_type_for(path),
            file_name,
        });
        self.summon_inner(model_id, PROGRAMMATIC_HIDE_GRACE);
    }

    fn queue_share(&self, share: PendingShare) {
        *self.pending_share.borrow_mut() = Some(share);
        self.share_attempts.set(0);
        self.share_generation.set(self.share_generation.get() + 1);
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

    /// Sizes the overlay to 60% × 70% of the work area of the monitor under
    /// the pointer, centered — the Windows `CenterOnScreen` behaviour, so the
    /// spotlight follows the user across a multi-monitor setup.
    fn size_to_monitor(&self) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitor = pointer_monitor(&display);
        let Some(monitor) = monitor else { return };
        let geometry = monitor.geometry();
        let width = (geometry.width() as f64 * WIDTH_FRACTION).round() as i32;
        let height = (geometry.height() as f64 * HEIGHT_FRACTION).round() as i32;
        self.window.set_default_size(width.max(520), height.max(360));
    }
}

/// The monitor under the pointer, falling back to the largest monitor when no
/// pointer surface is available (e.g. a touch-only or headless session).
fn pointer_monitor(display: &gdk::Display) -> Option<gdk::Monitor> {
    let surface = display
        .default_seat()
        .and_then(|seat| seat.pointer())
        .and_then(|pointer| pointer.surface_at_position().0);
    if let Some(surface) = surface {
        if let Some(monitor) = display.monitor_at_surface(&surface) {
            return Some(monitor);
        }
    }
    let monitors = display.monitors();
    let mut best: Option<gdk::Monitor> = None;
    for index in 0..monitors.n_items() {
        let Some(monitor) = monitors.item(index).and_downcast::<gdk::Monitor>() else {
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
    best
}

/// Hands an external link to the desktop's default browser.
fn open_external(uri: &str) {
    gtk4::UriLauncher::new(uri).launch(
        None::<&gtk4::Window>,
        None::<&gio::Cancellable>,
        |result| {
            if let Err(error) = result {
                eprintln!("[overlay] could not open {error}");
            }
        },
    );
}

/// True when `uri` belongs to the server described by `base`.
fn server_origin(uri: &url::Url, base: &str) -> bool {
    let Ok(base) = url::Url::parse(base) else {
        return false;
    };
    let Some(host) = base.host_str() else {
        return false;
    };
    llama_common::web_origin_policy::is_server_origin(
        Some(uri),
        host,
        base.port_or_known_default().unwrap_or(80),
    )
}

/// Moves a shared prompt/image into the WebUI composer, retrying until the
/// chat screen exists (a share can arrive before a model is loaded).
fn try_deliver_share(
    webview: &WebView,
    pending: Rc<RefCell<Option<PendingShare>>>,
    attempts: Rc<Cell<u32>>,
    generation: Rc<Cell<u64>>,
) {
    let Some(share) = pending.borrow().clone() else {
        return;
    };
    let generation_now = generation.get();
    let script = match &share {
        PendingShare::Prompt(prompt) => prompt_script(prompt),
        PendingShare::Image {
            path,
            mime,
            file_name,
        } => {
            let Ok(bytes) = std::fs::read(path) else {
                eprintln!("[overlay] cannot read shared image {path}");
                *pending.borrow_mut() = None;
                return;
            };
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(bytes);
            image_paste_script(&encoded, mime, file_name)
        }
    };

    let webview_retry = webview.clone();
    let pending_retry = pending.clone();
    let attempts_retry = attempts.clone();
    let generation_retry = generation.clone();
    webview.evaluate_javascript(
        &script,
        None,
        None,
        None::<&gtk4::gio::Cancellable>,
        move |result| {
            if generation_retry.get() != generation_now {
                return;
            }
            let placed = result.map(|value| value.to_boolean()).unwrap_or(false);
            if placed {
                *pending_retry.borrow_mut() = None;
                attempts_retry.set(0);
                return;
            }
            let attempt = attempts_retry.get() + 1;
            attempts_retry.set(attempt);
            if attempt >= 10 {
                eprintln!(
                    "[overlay] gave up delivering shared content — the chat never became ready"
                );
                *pending_retry.borrow_mut() = None;
                return;
            }
            glib::timeout_add_local_once(Duration::from_millis(600), move || {
                try_deliver_share(
                    &webview_retry,
                    pending_retry,
                    attempts_retry,
                    generation_retry,
                );
            });
        },
    );
}

/// Focuses the WebUI composer so the user can type immediately after the
/// overlay opens.
fn focus_composer(webview: &WebView) {
    webview.evaluate_javascript(
        &focus_script(),
        None,
        None,
        None::<&gtk4::gio::Cancellable>,
        |_| {},
    );
}

/// JSON-encodes a string for embedding in generated JavaScript.
fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

/// The composer lookup shared by the prompt, focus, and image scripts.
fn composer_lookup() -> String {
    format!(
        "const textareas = Array.from(document.querySelectorAll('textarea'));\
         if (textareas.length === 0) return false;\
         const composer = textareas.find(t => t.placeholder === {placeholder}) || \
         textareas[textareas.length - 1];",
        placeholder = json_string(COMPOSER_PLACEHOLDER)
    )
}

/// JS that places `prompt` into the composer and fires the input event the
/// Svelte binding listens for. Returns plain true/false.
fn prompt_script(prompt: &str) -> String {
    format!(
        "(function() {{ {lookup} \
         const setter = Object.getOwnPropertyDescriptor(\
         window.HTMLTextAreaElement.prototype, 'value').set;\
         setter.call(composer, {prompt});\
         composer.dispatchEvent(new Event('input', {{bubbles: true}}));\
         return true; }})();",
        lookup = composer_lookup(),
        prompt = json_string(prompt),
    )
}

/// JS that focuses the composer and parks the caret at the end.
fn focus_script() -> String {
    format!(
        "(function() {{ {lookup} \
         composer.focus();\
         composer.setSelectionRange(composer.value.length, composer.value.length);\
         return document.activeElement === composer; }})();",
        lookup = composer_lookup(),
    )
}

/// JS that attaches an image by dispatching a synthetic paste with a `File` on
/// a constructed `DataTransfer` — the composer's `onPaste` handler feeds it
/// into the WebUI attachment pipeline. Returns plain true/false.
fn image_paste_script(base64: &str, mime: &str, file_name: &str) -> String {
    format!(
        "(function() {{ {lookup} \
         const bytes = Uint8Array.from(atob({b64}), c => c.charCodeAt(0));\
         const file = new File([bytes], {name}, {{ type: {mime} }});\
         const data = new DataTransfer();\
         data.items.add(file);\
         composer.dispatchEvent(new ClipboardEvent('paste', {{\
         clipboardData: data, bubbles: true, cancelable: true }}));\
         return true; }})();",
        lookup = composer_lookup(),
        b64 = json_string(base64),
        name = json_string(file_name),
        mime = json_string(mime),
    )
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
