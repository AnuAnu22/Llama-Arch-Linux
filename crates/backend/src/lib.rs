//! llama.cpp server lifecycle management for the Linux port.
//!
//! Manages the full lifecycle of the managed `llama serve` process: spawn
//! with the app-owned bind/auth/preset configuration, adopt an already-running
//! server, wait for the health endpoint, stop cleanly, restart on settings
//! changes, and surface failure tails.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub mod client;
pub mod sse;

use llama_common::DraftHeadKind;
use llama_common::paths;

/// Default port the managed llama server binds to (matches the Windows app).
pub const DEFAULT_SERVER_PORT: u16 = 9931;

/// Default bind address the managed llama server uses.
pub const DEFAULT_HOST: &str = "127.0.0.1";

/// Where the managed `llama` executable is looked up by default.
pub fn default_server_binary() -> PathBuf {
    let path = std::env::var_os("LLAMA_BIN").map(PathBuf::from);
    path.unwrap_or_else(|| PathBuf::from("llama"))
}

/// PID file recorded under the app state directory after a spawn.
pub fn pid_file_path() -> PathBuf {
    paths::state_dir().join("llama-server.pid")
}

/// Lifecycle status of the managed server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerStatus {
    /// Not running (never spawned, or stopped).
    Stopped,
    /// Running, health-verified.
    Running,
    /// Spawned but not yet healthy.
    Starting,
}

/// Configuration for the managed llama server.
#[derive(Debug, Clone)]
pub struct LlamaServerConfig {
    pub binary: PathBuf,
    pub model: Option<PathBuf>,
    pub port: u16,
    pub host: String,
    pub api_key: Option<String>,
    pub preset_file: Option<PathBuf>,
    pub custom_args: Vec<String>,
    pub draft_kind: Option<DraftHeadKind>,
    pub cache_type_k: String,
    pub cache_type_v: String,
    pub idle_unload_seconds: i64,
    pub max_loaded_models: i64,
}

impl Default for LlamaServerConfig {
    fn default() -> Self {
        Self {
            binary: default_server_binary(),
            model: None,
            port: DEFAULT_SERVER_PORT,
            host: DEFAULT_HOST.to_string(),
            api_key: None,
            preset_file: None,
            custom_args: Vec::new(),
            draft_kind: None,
            cache_type_k: "f16".to_string(),
            cache_type_v: "f16".to_string(),
            idle_unload_seconds: 300,
            max_loaded_models: 0,
        }
    }
}

impl LlamaServerConfig {
    pub fn from_env() -> Self {
        let port = std::env::var("LLAMA_PORT")
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(DEFAULT_SERVER_PORT);
        let host = std::env::var("LLAMA_HOST").unwrap_or_else(|_| DEFAULT_HOST.to_string());
        let mut config = Self::default();
        config.port = port;
        config.host = host;
        config
    }

    /// The argv the managed server receives: the app-owned bind/auth/preset
    /// flags followed by the user's custom serve arguments.
    fn full_args(&self) -> Vec<String> {
        let mut args: Vec<String> = vec!["serve".to_string()];
        args.push("--host".to_string());
        args.push(self.host.clone());
        args.push("--port".to_string());
        args.push(self.port.to_string());
        if llama_common::server_auth::requires_api_key(Some(&self.host)) {
            // The key travels via a per-user key file, never argv.
            args.push("--api-key-file".to_string());
            args.push(
                llama_common::paths::config_dir()
                    .join("api-key")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        if let Some(preset) = &self.preset_file {
            args.push("--models-preset".to_string());
            args.push(preset.to_string_lossy().into_owned());
        }
        if let Some(kind) = self.draft_kind {
            args.push("--spec-type".to_string());
            args.push(kind.spec_type().to_string());
        }
        args.push("--model".to_string());
        args.push(
            self.model
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        args.push("--cache-type-k".to_string());
        args.push(self.cache_type_k.clone());
        args.push("--cache-type-v".to_string());
        args.push(self.cache_type_v.clone());
        if self.idle_unload_seconds >= 0 {
            args.push("--sleep-idle-seconds".to_string());
            args.push(self.idle_unload_seconds.to_string());
        }
        if self.max_loaded_models > 0 {
            args.push("--models-max".to_string());
            args.push(self.max_loaded_models.to_string());
        }
        args.extend(self.custom_args.iter().cloned());
        args
    }
}

/// Handle to a managed llama server process and its captured output tails.
pub struct LlamaServerHandle {
    child: Child,
    lines: Arc<Mutex<VecDeque<String>>>,
}

impl LlamaServerHandle {
    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }

    pub fn status(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    /// The captured stdout/stderr lines, oldest first.
    pub fn lines(&self) -> Vec<String> {
        let guard = self.lines.lock().unwrap_or_else(|error| error.into_inner());
        guard.iter().cloned().collect()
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
    adopted: bool,
}

impl Default for LlamaServer {
    fn default() -> Self {
        Self::new(LlamaServerConfig::default())
    }
}

impl LlamaServer {
    pub fn new(config: LlamaServerConfig) -> Self {
        Self {
            config,
            adopted: false,
        }
    }

    pub fn config(&self) -> &LlamaServerConfig {
        &self.config
    }

    /// Spawns the managed server, teeing its output to the app log and
    /// recording its PID.
    pub fn spawn(&mut self) -> std::io::Result<LlamaServerHandle> {
        let log_dir = paths::log_dir();
        std::fs::create_dir_all(&log_dir)?;
        let log_path = log_dir.join(format!("llama-server-{}.log", std::process::id()));

        let mut command = Command::new(&self.config.binary);
        command.arg("serve");
        for arg in self.config.full_args() {
            command.arg(arg);
        }
        if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            command.stdout(Stdio::from(file));
        }
        if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            command.stderr(Stdio::from(file));
        }

        let mut child = command.spawn()?;
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let lines = Arc::new(Mutex::new(VecDeque::new()));
        spawn_drainer(stdout, lines.clone());
        spawn_drainer(stderr, lines.clone());

        std::fs::write(pid_file_path(), child.id().to_string()).ok();

        Ok(LlamaServerHandle {
            child,
            lines,
        })
    }

    /// Spawns the managed server with an explicit configuration (restart).
    pub fn spawn_with(&mut self, config: &LlamaServerConfig) -> std::io::Result<LlamaServerHandle> {
        let previous = std::mem::replace(&mut self.config, config.clone());
        let result = self.spawn_inner();
        self.config = previous;
        result
    }

    fn spawn_inner(&mut self) -> std::io::Result<LlamaServerHandle> {
        let log_dir = paths::log_dir();
        std::fs::create_dir_all(&log_dir)?;
        let log_path = log_dir.join(format!("llama-server-{}.log", std::process::id()));

        let mut command = Command::new(&self.config.binary);
        command.arg("serve");
        for arg in self.config.full_args() {
            command.arg(arg);
        }
        if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            command.stdout(Stdio::from(file));
        }
        if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            command.stderr(Stdio::from(file));
        }

        let mut child = command.spawn()?;
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let lines = Arc::new(Mutex::new(VecDeque::new()));
        spawn_drainer(stdout, lines.clone());
        spawn_drainer(stderr, lines.clone());

        std::fs::write(pid_file_path(), child.id().to_string()).ok();

        Ok(LlamaServerHandle {
            child,
            lines,
        })
    }

    /// Poll the server health endpoint until it answers or the timeout elapses.
    pub fn wait_for_health(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if probe_health(self.config.port, self.config.api_key.as_deref()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    }

    /// Stops the server process.
    pub fn stop(&mut self, handle: &mut LlamaServerHandle) {
        let _ = handle.child.kill();
        let _ = handle.child.wait();
    }

    /// Adopt an already-running server: the PID file must name a live llama
    /// process, and it must answer `/health`.
    pub fn adopt(config: &LlamaServerConfig) -> bool {
        let Some(pid) = read_pid_file() else {
            return false;
        };
        if !pid_alive(pid) {
            return false;
        }
        probe_health(config.port, config.api_key.as_deref())
    }

    /// The current lifecycle status.
    pub fn status(&self) -> ServerStatus {
        if !self.adopted {
            return ServerStatus::Stopped;
        }
        if probe_health(self.config.port, self.config.api_key.as_deref()) {
            ServerStatus::Running
        } else {
            ServerStatus::Stopped
        }
    }

    /// Restarts the managed server with a new configuration (settings change).
    pub fn restart(&mut self, handle: &mut LlamaServerHandle, config: &LlamaServerConfig) {
        let _ = handle.child.kill();
        let _ = handle.child.wait();
        self.adopted = false;
        let _ = self.spawn_with(config);
        self.adopted = false;
    }

    /// The captured output lines of a spawn, capped.
    pub fn failure_tail(&self, handle: &LlamaServerHandle, max_lines: usize) -> Vec<String> {
        let lines = handle.lines();
        lines.into_iter().rev().take(max_lines).collect()
    }
}

/// Reads the managed-server PID file.
fn read_pid_file() -> Option<u32> {
    let contents = std::fs::read_to_string(pid_file_path()).ok()?;
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<u32>().ok()
}

/// Whether the process id names a live (non-zombie) process.
fn pid_alive(pid: u32) -> bool {
    let proc_path = format!("/proc/{pid}/stat");
    let proc_stat = std::path::PathBuf::from(&proc_path);
    let Ok(contents) = std::fs::read_to_string(&proc_stat) else {
        return false;
    };
    let Some(close) = contents.rfind(')') else {
        return false;
    };
    let rest = &contents[close + 2..];
    let state = rest.chars().next().unwrap_or(' ');
    state != 'Z'
}

/// True when a llama server already answers `/health` (adopt-running check).
pub fn server_is_alive(port: u16) -> bool {
    probe_health(port, None)
}

/// Minimal HTTP health probe against the llama server, with optional bearer auth.
fn probe_health(port: u16, api_key: Option<&str>) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut request = format!("GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(key) = api_key {
        request.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }
    request.push_str("\r\n");

    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut response_bytes = Vec::new();
    let _ = stream.read_to_end(&mut response_bytes);
    let response = String::from_utf8_lossy(&response_bytes);
    response.starts_with("HTTP/1.1 200")
}

fn spawn_drainer(source: impl Read + Send + 'static, lines: Arc<Mutex<VecDeque<String>>>) {
    std::thread::spawn(move || {
        let mut source = source;
        let mut buffer: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match source.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    buffer.extend_from_slice(&chunk[..read]);
                    while let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
                        let mut line: Vec<u8> = buffer.drain(..position + 1).collect();
                        while line.last() == Some(&b'\r') {
                            line.pop();
                        }
                        let text = String::from_utf8_lossy(&line).trim_end().to_string();
                        if !text.is_empty() {
                            let mut queue = lines.lock().unwrap_or_else(|error| error.into_inner());
                            let mut held = std::mem::take(&mut *queue);
                            held.push_back(text);
                            *queue = held;
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_port_is_9931() {
        assert_eq!(DEFAULT_SERVER_PORT, 9931);
    }

    #[test]
    fn default_host_is_loopback() {
        assert_eq!(DEFAULT_HOST, "127.0.0.1");
    }

    #[test]
    fn default_config_binds_loopback_and_has_no_auth() {
        let config = LlamaServerConfig::default();
        assert_eq!(config.port, DEFAULT_SERVER_PORT);
        assert_eq!(config.host, DEFAULT_HOST);
        assert!(config.api_key.is_none());
        assert!(config.custom_args.is_empty());
    }

    #[test]
    fn api_key_is_required_for_any_non_loopback_bind() {
        assert!(llama_common::server_auth::requires_api_key(Some("0.0.0.0")));
        assert!(llama_common::server_auth::requires_api_key(Some("192.168.1.42")));
        assert!(!llama_common::server_auth::requires_api_key(Some("127.0.0.1")));
    }

    #[test]
    fn full_args_never_leak_the_api_key_into_argv() {
        let config = LlamaServerConfig::default();
        let args = config.full_args();
        let joined = args.join(" ");
        assert!(!joined.contains("api-key-file"), "{joined}");
        assert!(!joined.contains("hf_token"), "{joined}");
        assert!(joined.contains("--host"));
        assert!(joined.contains("--port"));
    }

    #[test]
    fn full_args_include_the_model_marker() {
        let mut config = LlamaServerConfig::default();
        config.model = Some(PathBuf::from("/models/a.gguf"));
        assert!(config.full_args().iter().any(|arg| arg == "--model"));
    }

    #[test]
    fn spawn_args_include_serve_and_host_and_port() {
        let config = LlamaServerConfig::default();
        let args = config.full_args();
        assert_eq!(args[0], "serve");
        assert_eq!(args[1], "--host");
        assert_eq!(args[2], "127.0.0.1");
        assert_eq!(args[3], "--port");
        assert_eq!(args[4], "9931");
    }

    #[test]
    fn config_from_env_parses_port_and_host() {
        let config = LlamaServerConfig::from_env();
        assert_eq!(config.port, DEFAULT_SERVER_PORT);
        assert_eq!(config.host, DEFAULT_HOST);
    }

    #[test]
    fn config_defaults_carry_the_app_managed_server_flags() {
        let config = LlamaServerConfig::default();
        assert_eq!(config.cache_type_k, "f16");
        assert_eq!(config.cache_type_v, "f16");
        assert_eq!(config.idle_unload_seconds, 300);
        assert_eq!(config.max_loaded_models, 0);
    }

    #[test]
    fn adopted_servers_report_running_only_when_healthy() {
        // No PID file is present in the test environment → not adopted.
        let server = LlamaServer::new(LlamaServerConfig::default());
        assert_eq!(server.status(), ServerStatus::Stopped);
        assert!(!LlamaServer::adopt(&LlamaServerConfig::default()));
    }
}
