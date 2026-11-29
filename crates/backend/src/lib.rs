//! llama.cpp server lifecycle management for the Linux port.
//!
//! Prototype scope: spawn a managed `llama serve` process, wait for the
//! server health endpoint, and stop the process cleanly.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// Default port the managed llama server binds to (matches the Windows app).
pub const DEFAULT_SERVER_PORT: u16 = 9931;

/// Where the managed `llama` executable is looked up by default.
pub fn default_server_binary() -> PathBuf {
    let path = std::env::var_os("LLAMA_BIN").map(PathBuf::from);
    path.unwrap_or_else(|| PathBuf::from("llama"))
}

/// Configuration for the managed llama server.
#[derive(Debug, Clone)]
pub struct LlamaServerConfig {
    pub binary: PathBuf,
    pub model: Option<PathBuf>,
    pub port: u16,
}

impl Default for LlamaServerConfig {
    fn default() -> Self {
        Self {
            binary: default_server_binary(),
            model: None,
            port: DEFAULT_SERVER_PORT,
        }
    }
}

impl LlamaServerConfig {
    pub fn from_env() -> Self {
        let port = std::env::var("LLAMA_PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(DEFAULT_SERVER_PORT);
        let binary = std::env::var_os("LLAMA_BIN").map(PathBuf::from).unwrap_or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                .unwrap_or_else(|| PathBuf::from("."))
                .join("llama")
        });
        let model = std::env::var_os("LLAMA_MODEL").map(PathBuf::from);
        Self { binary, model, port }
    }
}

/// Handle to a running (or just-spawned) llama server process.
pub struct LlamaServerHandle {
    child: Child,
}

impl LlamaServerHandle {
    pub fn child(&self) -> &Child {
        &self.child
    }

    pub fn wait(&mut self) -> Option<std::process::ExitStatus> {
        self.child.wait().ok()
    }
}

impl Drop for LlamaServerHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Managed llama server.
#[derive(Debug, Clone)]
pub struct LlamaServer {
    config: LlamaServerConfig,
}

impl Default for LlamaServer {
    fn default() -> Self {
        Self::new(LlamaServerConfig::default())
    }
}

impl LlamaServer {
    pub fn new(config: LlamaServerConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &LlamaServerConfig {
        &self.config
    }

    /// Spawn the llama server process.
    pub fn spawn(&self) -> std::io::Result<LlamaServerHandle> {
        let mut cmd = Command::new(&self.config.binary);
        cmd.arg("serve");
        if let Some(model) = &self.config.model {
            cmd.arg("--model").arg(model);
        }
        cmd.arg("--host").arg("127.0.0.1");
        cmd.arg("--port").arg(self.config.port.to_string());
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn().map(|child| LlamaServerHandle { child })
    }

    /// Poll the server health endpoint until it answers or the timeout elapses.
    pub fn wait_for_health(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if probe_health(self.config.port) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    }

    /// Stop the server process.
    pub fn stop(&mut self, handle: &mut LlamaServerHandle) {
        let _ = handle.child.kill();
        let _ = handle.child.wait();
    }
}

/// Minimal HTTP health probe against the llama server.
fn probe_health(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let request = format!("GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut buf = String::new();
    let _ = stream.read_to_string(&mut buf);
    buf.starts_with("HTTP/1.1 200")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_port_is_9931() {
        assert_eq!(DEFAULT_SERVER_PORT, 9931);
    }

    #[test]
    fn config_defaults() {
        let cfg = LlamaServerConfig::default();
        assert_eq!(cfg.port, DEFAULT_SERVER_PORT);
        assert!(cfg.binary.as_os_str().len() > 0);
        assert!(cfg.model.is_none());
    }

    #[test]
    fn config_from_env_uses_defaults() {
        // Environment is process-global; only assert on the parsed port when unset.
        // (In practice the dev shell always has LLAMA_PORT unset.)
        let cfg = LlamaServerConfig::from_env();
        assert_eq!(cfg.port, DEFAULT_SERVER_PORT);
    }
}
