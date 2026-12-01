//! llama-shell: GTK4 + WebKitGTK chat shell for the Linux port.

pub mod app;
pub mod deep_link;
pub mod handoff;
pub mod secret;
pub mod settings;
pub mod ui;
pub mod window;

pub use llama_backend::{LlamaServer, DEFAULT_SERVER_PORT};
