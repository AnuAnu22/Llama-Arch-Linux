//! The chat window: a GTK4 window hosting a WebKitGTK 6.0 web view that points
//! at the llama server chat surface.

use gtk4::prelude::*;
use gtk4::{Application, ApplicationWindow};
use webkit6::prelude::*;
use webkit6::WebView;

/// The chat window owns the web view and loads the llama chat URL into it.
pub struct LlamaChatWindow {
    window: ApplicationWindow,
    webview: WebView,
}

impl LlamaChatWindow {
    pub fn new(app: &Application, url: String) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Llama")
            .build();
        let webview = WebView::new();
        if let Some(settings) = WebViewExt::settings(&webview) {
            settings.set_enable_write_console_messages_to_stdout(true);
            settings.set_enable_developer_extras(true);
        }
        webview.connect_load_changed(|view, event| {
            eprintln!("[webview] load event: {event:?} uri={:?}", view.uri());
            if event == webkit6::LoadEvent::Finished {
                view.evaluate_javascript(
                    "JSON.stringify({title: document.title, text: (document.body && document.body.innerText || '').slice(0, 200), nodes: document.querySelectorAll('*').length})",
                    None,
                    None,
                    None::<&gtk4::gio::Cancellable>,
                    |result| match result {
                        Ok(value) => eprintln!("[webview] js probe: {value}"),
                        Err(err) => eprintln!("[webview] js probe failed: {err}"),
                    },
                );
            }
        });
        webview.connect_load_failed(|view, event, uri, err| {
            eprintln!(
                "[webview] load failed: event={event:?} uri={uri:?} error={err} view_uri={:?}",
                view.uri()
            );
            false
        });
        webview.connect_web_process_terminated(|view, reason| {
            eprintln!(
                "[webview] web process terminated: reason={reason:?} uri={:?}",
                view.uri()
            );
        });
        webview.load_uri(&url);
        window.set_child(Some(&webview));
        window.set_default_size(1200, 800);
        Self { window, webview }
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn load_url(&self, url: &str) {
        self.webview.load_uri(url);
    }
}
