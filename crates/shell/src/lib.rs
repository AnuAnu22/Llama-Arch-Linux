//! llama-shell: GTK4 + WebKitGTK chat shell for the Linux port.

pub mod app;
pub mod autostart;
pub mod deep_link;
pub mod desktop_entry;
pub mod handoff;
pub mod hotkey;
pub mod secret;
pub mod settings;
pub mod tray;
pub mod ui;
pub mod window;

pub use llama_backend::{LlamaServer, DEFAULT_SERVER_PORT};
