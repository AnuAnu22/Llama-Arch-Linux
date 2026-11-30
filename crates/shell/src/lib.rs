//! llama-shell: GTK4 + WebKitGTK chat shell for the Linux port.

pub mod app;
pub mod secret;
pub mod settings;
pub mod window;

pub use llama_backend::{LlamaServer, DEFAULT_SERVER_PORT};
