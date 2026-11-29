//! Application entry for the llama Linux shell.

use std::time::Duration;

use gtk4::gio::prelude::*;
use gtk4::{glib, Application};
use llama_backend::{LlamaServer, LlamaServerConfig};

use crate::window::LlamaChatWindow;

/// Default chat surface URL served by the managed llama server.
pub const DEFAULT_CHAT_URL: &str = "http://127.0.0.1:9931/";

/// How long to wait for the managed server before giving up.
const SERVER_START_TIMEOUT: Duration = Duration::from_secs(30);

/// Run the GTK application: start the managed llama server, then host it in a
/// WebKitGTK web view.
pub fn run() -> glib::ExitCode {
    let mut server = LlamaServer::new(LlamaServerConfig::from_env());
    let mut handle = server.spawn().expect("failed to spawn llama server");
    let ready = server.wait_for_health(SERVER_START_TIMEOUT);
    if !ready {
        eprintln!("llama server did not become healthy in time");
        server.stop(&mut handle);
        return glib::ExitCode::FAILURE;
    }
    eprintln!("llama server is healthy");

    let app = Application::builder()
        .application_id("org.ggml.llama.linux")
        .build();
    app.connect_activate(|app| {
        let window = LlamaChatWindow::new(app, DEFAULT_CHAT_URL.to_string());
        window.present();
    });
    app.run()
}
