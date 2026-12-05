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
pub mod download;
pub mod enrolled;
pub mod fit;
pub mod llama_install;
pub mod local_import;
pub mod manager;
pub mod memory;
pub mod models;
pub mod presets;
pub mod snapshot;
pub mod sse;

use llama_common::paths;
use llama_common::DraftHeadKind;

/// Default port the managed llama server binds to (matches the Windows app).
pub const DEFAULT_SERVER_PORT: u16 = 9931;

/// Default bind address the managed llama server uses.
pub const DEFAULT_HOST: &str = "127.0.0.1";

/// How many captured output lines are kept per managed server.
pub const LOG_TAIL_LIMIT: usize = 400;

/// How long a single health probe may block before it counts as a failure.
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Where the managed `llama` executable is looked up by default.
pub fn default_server_binary() -> PathBuf {
    let path = std::env::var_os("LLAMA_BIN").map(PathBuf::from);
    path.unwrap_or_else(|| PathBuf::from("llama"))
}

/// PID file recorded under the app state directory after a spawn.
pub fn pid_file_path() -> PathBuf {
    paths::state_dir().join("llama-server.pid")
}

/// Log file that receives the managed server's combined output.
pub fn server_log_path() -> PathBuf {
    paths::log_dir().join("llama-server.log")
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
    /// Directory the router scans for local model files (the "open with"
    /// imports). `None` leaves the router's default in charge.
    pub models_dir: Option<PathBuf>,
    /// Hugging Face cache the spawned server should use (`HF_HUB_CACHE`).
    /// `None` leaves the environment's value in charge.
    pub cache_directory: Option<PathBuf>,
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
            models_dir: None,
            cache_directory: None,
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

    /// The host the health probe connects to: wildcard binds are reached over
    /// loopback.
    fn health_host(&self) -> &str {
        match self.host.as_str() {
            "0.0.0.0" | "::" | "[::]" | "" => DEFAULT_HOST,
            host => host,
        }
    }

    /// The argv the managed server receives: `serve`, the app-owned
    /// bind/auth/preset flags, and the user's custom serve arguments last so
    /// they can override the app defaults.
    pub fn full_args(&self) -> Vec<String> {
        let mut args: Vec<String> = vec!["serve".to_string()];
        args.push("--host".to_string());
        args.push(self.host.clone());
        args.push("--port".to_string());
        args.push(self.port.to_string());
        // Router mode uses the model's chat template through the Jinja engine;
        // without this the WebUI cannot format modern chat templates.
        args.push("--jinja".to_string());
        if let Some(models_dir) = &self.models_dir {
            // The router scans this directory on every GET /models, so an
            // imported .gguf becomes loadable without a server restart.
            args.push("--models-dir".to_string());
            args.push(models_dir.to_string_lossy().into_owned());
        }
        if llama_common::server_auth::requires_api_key(Some(&self.host)) {
            // The key travels via a per-user key file, never argv.
            args.push("--api-key-file".to_string());
            args.push(
                paths::config_dir()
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
        if let Some(model) = &self.model {
            args.push("--model".to_string());
            args.push(model.to_string_lossy().into_owned());
        }
        args.push("--cache-type-k".to_string());
        args.push(self.cache_type_k.clone());
        args.push("--cache-type-v".to_string());
        args.push(self.cache_type_v.clone());
        if self.idle_unload_seconds >= 0 {
            args.push("--sleep-idle-seconds".to_string());
            args.push(self.idle_unload_seconds.to_string());
        }
        // Always emitted as a pair, like the Windows app: 0 means unlimited
        // count, and the margin is the free-memory budget reserved for the OS
        // and decoder children before a load.
        args.push("--models-max".to_string());
        args.push(self.max_loaded_models.max(0).to_string());
        args.push("--models-memory-margin".to_string());
        args.push("1024".to_string());
        args.extend(self.custom_args.iter().cloned());
        args
    }
}

/// Handle to a managed llama server process and its captured output tails.
#[derive(Debug)]
pub struct LlamaServerHandle {
    child: Child,
    lines: Arc<Mutex<VecDeque<String>>>,
}

impl LlamaServerHandle {
    /// The process id of the managed child.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// The child's exit status when it has already terminated.
    pub fn exit_status(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    /// The captured stdout/stderr lines, oldest first.
    pub fn lines(&self) -> Vec<String> {
        let guard = self.lines.lock().unwrap_or_else(|error| error.into_inner());
        guard.iter().cloned().collect()
    }

    /// Kills and reaps the child process.
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for LlamaServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Managed llama server: owns the spawned child (or an adopted instance) and
/// answers lifecycle and health questions about it.
#[derive(Debug)]
pub struct LlamaServer {
    config: LlamaServerConfig,
    handle: Option<LlamaServerHandle>,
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
            handle: None,
            adopted: false,
        }
    }

    pub fn config(&self) -> &LlamaServerConfig {
        &self.config
    }

    /// Replaces the configuration (applied on the next [`Self::restart`]).
    pub fn set_config(&mut self, config: LlamaServerConfig) {
        self.config = config;
    }

    /// Spawns the managed server, teeing its output to the app log and
    /// recording its PID. Spawning an already-managed server is a no-op.
    pub fn spawn(&mut self) -> std::io::Result<()> {
        if self.handle.is_some() {
            return Ok(());
        }
        let log_path = server_log_path();
        if let Some(parent) = log_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // The router refuses to start when --models-dir does not exist, so the
        // app owns creating it (the import flow then hard-links into it).
        if let Some(models_dir) = &self.config.models_dir {
            std::fs::create_dir_all(models_dir)?;
        }

        let mut command = Command::new(&self.config.binary);
        command
            .args(self.config.full_args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // The Windows app points the server at the configured cache, so
        // `/models` and the downloader agree on where models live.
        if let Some(cache) = &self.config.cache_directory {
            if !cache.as_os_str().is_empty() {
                command.env("HF_HUB_CACHE", cache);
            }
        }
        let mut child = command.spawn()?;
        let pid = child.id();
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");

        let lines = Arc::new(Mutex::new(VecDeque::new()));
        spawn_drainer(stdout, lines.clone(), Some(log_path.clone()));
        spawn_drainer(stderr, lines.clone(), Some(log_path));

        std::fs::write(pid_file_path(), pid.to_string()).ok();

        self.handle = Some(LlamaServerHandle { child, lines });
        self.adopted = false;
        Ok(())
    }

    /// Poll the server health endpoint until it answers or the timeout elapses.
    pub fn wait_for_health(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if probe_health(&self.config) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    }

    /// Stops the managed server. Returns whether this server owned a process.
    pub fn stop(&mut self) -> bool {
        let owned = self.handle.take();
        self.adopted = false;
        let _ = std::fs::remove_file(pid_file_path());
        match owned {
            Some(mut handle) => {
                handle.stop();
                true
            }
            None => false,
        }
    }

    /// Adopt an already-running server: the PID file must name a live llama
    /// process, and it must answer `/health`.
    pub fn adopt(&mut self) -> bool {
        if self.handle.is_some() {
            self.adopted = false;
            return true;
        }
        let Some(pid) = read_pid_file() else {
            return false;
        };
        if !pid_alive(pid) {
            let _ = std::fs::remove_file(pid_file_path());
            return false;
        }
        if !probe_health(&self.config) {
            return false;
        }
        self.adopted = true;
        true
    }

    /// The current lifecycle status.
    pub fn status(&self) -> ServerStatus {
        match &self.handle {
            Some(handle) if pid_alive(handle.pid()) => {
                if probe_health(&self.config) {
                    ServerStatus::Running
                } else {
                    ServerStatus::Starting
                }
            }
            Some(_) => ServerStatus::Stopped,
            None if self.adopted => {
                if probe_health(&self.config) {
                    ServerStatus::Running
                } else {
                    ServerStatus::Stopped
                }
            }
            None => ServerStatus::Stopped,
        }
    }

    /// Restarts the managed server with a new configuration (settings change).
    pub fn restart(&mut self, config: LlamaServerConfig) -> std::io::Result<()> {
        self.stop();
        self.config = config;
        self.spawn()
    }

    /// The most recent captured output lines, newest first.
    pub fn failure_tail(&self, max_lines: usize) -> Vec<String> {
        let Some(handle) = &self.handle else {
            return Vec::new();
        };
        handle.lines().into_iter().rev().take(max_lines).collect()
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
    let Ok(contents) = std::fs::read_to_string(proc_path) else {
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
    let config = LlamaServerConfig {
        port,
        ..LlamaServerConfig::default()
    };
    probe_health(&config)
}

/// Minimal HTTP health probe against the llama server, with optional bearer auth.
pub fn probe_health(config: &LlamaServerConfig) -> bool {
    let Ok(mut stream) = TcpStream::connect((config.health_host(), config.port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(HEALTH_PROBE_TIMEOUT));
    let mut request = format!("GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(key) = config.api_key.as_deref() {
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

/// Drains a child pipe, mirroring each line into the app log and a capped
/// in-memory tail.
fn spawn_drainer(
    source: impl Read + Send + 'static,
    lines: Arc<Mutex<VecDeque<String>>>,
    log_path: Option<PathBuf>,
) {
    std::thread::spawn(move || {
        let mut log = log_path.and_then(|path| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()
        });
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
                        if text.is_empty() {
                            continue;
                        }
                        if let Some(file) = log.as_mut() {
                            let _ = writeln!(file, "{text}");
                            let _ = file.flush();
                        }
                        let mut queue = lines.lock().unwrap_or_else(|error| error.into_inner());
                        if queue.len() >= LOG_TAIL_LIMIT {
                            queue.pop_front();
                        }
                        queue.push_back(text);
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
        assert!(llama_common::server_auth::requires_api_key(Some(
            "192.168.1.42"
        )));
        assert!(!llama_common::server_auth::requires_api_key(Some(
            "127.0.0.1"
        )));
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
    fn full_args_include_the_model_marker_only_when_a_model_is_set() {
        let mut config = LlamaServerConfig::default();
        assert!(!config.full_args().iter().any(|arg| arg == "--model"));
        config.model = Some(PathBuf::from("/models/a.gguf"));
        let args = config.full_args();
        let position = args
            .iter()
            .position(|arg| arg == "--model")
            .expect("--model");
        assert_eq!(args[position + 1], "/models/a.gguf");
    }

    #[test]
    fn full_args_start_with_exactly_one_serve_verb() {
        let args = LlamaServerConfig::default().full_args();
        assert_eq!(args[0], "serve");
        assert_eq!(args.iter().filter(|arg| *arg == "serve").count(), 1);
        assert_eq!(args[1], "--host");
        assert_eq!(args[2], "127.0.0.1");
        assert_eq!(args[3], "--port");
        assert_eq!(args[4], "9931");
    }

    #[test]
    fn custom_args_are_appended_last_so_they_win() {
        let mut config = LlamaServerConfig::default();
        config.custom_args = vec!["--ctx-size".to_string(), "8192".to_string()];
        let args = config.full_args();
        assert_eq!(args[args.len() - 2], "--ctx-size");
        assert_eq!(args[args.len() - 1], "8192");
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
    fn wildcard_binds_probe_over_loopback() {
        let mut config = LlamaServerConfig::default();
        config.host = "0.0.0.0".to_string();
        assert_eq!(config.health_host(), "127.0.0.1");
        config.host = "192.168.1.42".to_string();
        assert_eq!(config.health_host(), "192.168.1.42");
    }

    #[test]
    fn adopted_servers_report_running_only_when_healthy() {
        // No PID file is present in the test environment → not adopted.
        let mut server = LlamaServer::new(LlamaServerConfig::default());
        assert_eq!(server.status(), ServerStatus::Stopped);
        assert!(!server.adopt());
    }

    #[test]
    fn stopping_a_never_started_server_reports_no_owned_process() {
        let mut server = LlamaServer::new(LlamaServerConfig::default());
        assert!(!server.stop());
        assert!(server.failure_tail(10).is_empty());
    }
}
