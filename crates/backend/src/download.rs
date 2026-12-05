//! Model download driver: POST `/models` while consuming `/models/sse`
//! progress events.
//!
//! Runs on a worker thread and reports through a channel so the GTK main loop
//! can poll it without blocking.

use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use llama_common::model_download_progress::{
    ModelDownloadProgress, ModelDownloadProgressAccumulator,
};
use serde_json::Value;

use crate::models;
use crate::LlamaServerConfig;

/// One observed download update.
#[derive(Debug, Clone, PartialEq)]
pub enum DownloadEvent {
    /// Byte progress for the active download.
    Progress(ModelDownloadProgress),
    /// The server reported a completed download.
    Finished,
    /// The server reported a failure, with its detail when provided.
    Failed(String),
    /// The caller cancelled the download.
    Cancelled,
}

impl DownloadEvent {
    /// Whether this event ends the download.
    pub fn is_terminal(&self) -> bool {
        !matches!(self, DownloadEvent::Progress(_))
    }
}

/// A running download: poll [`DownloadHandle::try_recv`] for progress and call
/// [`DownloadHandle::cancel`] to stop it.
pub struct DownloadHandle {
    events: Receiver<DownloadEvent>,
    cancel: Arc<AtomicBool>,
    config: LlamaServerConfig,
    model_id: String,
}

impl DownloadHandle {
    /// Starts downloading `model_id` (a `repo:quant` server model id).
    pub fn start(config: LlamaServerConfig, model_id: impl Into<String>) -> Self {
        let (sender, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let model_id = model_id.into();

        let worker_config = config.clone();
        let worker_model = model_id.clone();
        let worker_cancel = cancel.clone();
        std::thread::spawn(move || {
            run_download(worker_config, &worker_model, worker_cancel, sender);
        });

        Self {
            events,
            cancel,
            config,
            model_id,
        }
    }

    /// The server model id being downloaded.
    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    /// Non-blocking receive; `None` while no event is queued.
    pub fn try_recv(&self) -> Option<DownloadEvent> {
        match self.events.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Blocking receive with a timeout (for tests and simple callers).
    pub fn recv_timeout(&self, timeout: Duration) -> Option<DownloadEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    /// Requests cancellation; returns immediately. The worker reports
    /// [`DownloadEvent::Cancelled`] once the stream unwinds.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        // Unloading the model aborts the server-side download promptly, which
        // also ends the SSE stream the worker is blocked on.
        models::cancel_download(&self.config, &self.model_id);
    }
}

fn run_download(
    config: LlamaServerConfig,
    model_id: &str,
    cancel: Arc<AtomicBool>,
    sender: mpsc::Sender<DownloadEvent>,
) {
    let base = format!("http://{}:{}", config.health_host(), config.port);
    let bearer = format!("Bearer {}", config.api_key.as_deref().unwrap_or(""));

    // Open the stream first so the earliest progress events are not missed.
    let sse_agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .build();
    let sse = sse_agent
        .get(&format!("{base}/models/sse"))
        .set("Authorization", &bearer)
        .set("User-Agent", llama_common::http_user_agent::value())
        .set("Accept", "text/event-stream")
        .call();
    let sse = match sse {
        Ok(response) => response,
        Err(error) => {
            let _ = sender.send(DownloadEvent::Failed(format!(
                "event stream unavailable: {error}"
            )));
            return;
        }
    };

    // Start the download.
    let post_agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build();
    let post = post_agent
        .post(&format!("{base}/models"))
        .set("Authorization", &bearer)
        .set("User-Agent", llama_common::http_user_agent::value())
        .set("Content-Type", "application/json")
        .send_string(&models::model_request_body(model_id, None));
    if let Err(error) = post {
        let message = match error {
            ureq::Error::Status(status, response) => {
                let body = response.into_string().unwrap_or_default();
                format!("server rejected the request (HTTP {status}): {body}")
            }
            other => other.to_string(),
        };
        let _ = sender.send(DownloadEvent::Failed(message));
        return;
    }

    let reader = BufReader::new(sse.into_reader());
    let mut accumulator = ModelDownloadProgressAccumulator::new();
    let mut pending = String::new();
    let mut terminal = false;

    for line in reader.lines() {
        if cancel.load(Ordering::SeqCst) {
            let _ = sender.send(DownloadEvent::Cancelled);
            return;
        }
        let Ok(line) = line else { break };
        let line = line.strip_suffix('\r').unwrap_or(&line);
        if line.is_empty() {
            if pending.is_empty() {
                continue;
            }
            let payload = std::mem::take(&mut pending);
            match handle_payload(&payload, model_id, &mut accumulator, &sender) {
                PayloadOutcome::Continue => {}
                PayloadOutcome::Terminal => {
                    terminal = true;
                    break;
                }
            }
            continue;
        }
        if let Some(data) = line.strip_prefix("data:") {
            let value = data.strip_prefix(' ').unwrap_or(data);
            if !pending.is_empty() {
                pending.push('\n');
            }
            pending.push_str(value);
        }
    }

    if cancel.load(Ordering::SeqCst) {
        let _ = sender.send(DownloadEvent::Cancelled);
    } else if !terminal {
        let _ = sender.send(DownloadEvent::Failed(
            "download stream ended before completion".to_string(),
        ));
    }
}

enum PayloadOutcome {
    Continue,
    Terminal,
}

fn handle_payload(
    payload: &str,
    model_id: &str,
    accumulator: &mut ModelDownloadProgressAccumulator,
    sender: &mpsc::Sender<DownloadEvent>,
) -> PayloadOutcome {
    let Ok(envelope) = serde_json::from_str::<StreamEnvelope>(payload) else {
        return PayloadOutcome::Continue;
    };
    if envelope.event.is_empty() || !models::same_download_model(&envelope.model, model_id) {
        return PayloadOutcome::Continue;
    }
    match envelope.event.as_str() {
        "download_progress" => {
            let progress = accumulator.observe(model_id, &envelope.data);
            let _ = sender.send(DownloadEvent::Progress(progress));
            PayloadOutcome::Continue
        }
        "download_finished" => {
            let _ = sender.send(DownloadEvent::Progress(ModelDownloadProgress {
                model: model_id.to_string(),
                downloaded_bytes: 0,
                total_bytes: 0,
                done: true,
                failed: false,
                message: Some("Download complete".to_string()),
                http_status: None,
                exception_type: None,
                fraction_override: Some(1.0),
            }));
            let _ = sender.send(DownloadEvent::Finished);
            PayloadOutcome::Terminal
        }
        "download_failed" => {
            let detail = extract_failure_detail(&envelope.data)
                .unwrap_or_else(|| "Download failed".to_string());
            let _ = sender.send(DownloadEvent::Failed(detail));
            PayloadOutcome::Terminal
        }
        _ => PayloadOutcome::Continue,
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct StreamEnvelope {
    #[serde(default)]
    event: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    data: Value,
}

/// Extracts the human-readable error text from a `download_failed` payload:
/// a string `error`, an `{error: {message}}` object, or a string `message`.
pub fn extract_failure_detail(data: &Value) -> Option<String> {
    let object = data.as_object()?;
    if let Some(error) = object.get("error") {
        if let Some(text) = error.as_str().filter(|text| !text.trim().is_empty()) {
            return Some(text.to_string());
        }
        if let Some(text) = error
            .get("message")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
        {
            return Some(text.to_string());
        }
    }
    object
        .get("message")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn extracts_failure_details_from_every_payload_shape() {
        assert_eq!(
            extract_failure_detail(&json!({"error": "boom"})).as_deref(),
            Some("boom")
        );
        assert_eq!(
            extract_failure_detail(&json!({"error": {"message": "nested"}})).as_deref(),
            Some("nested")
        );
        assert_eq!(
            extract_failure_detail(&json!({"message": "top"})).as_deref(),
            Some("top")
        );
        assert_eq!(extract_failure_detail(&json!({})), None);
        assert_eq!(extract_failure_detail(&json!("bare string")), None);
        assert_eq!(extract_failure_detail(&Value::Null), None);
    }

    #[test]
    fn terminal_events_are_distinguished() {
        assert!(DownloadEvent::Finished.is_terminal());
        assert!(DownloadEvent::Failed("x".into()).is_terminal());
        assert!(DownloadEvent::Cancelled.is_terminal());
        assert!(!DownloadEvent::Progress(ModelDownloadProgress {
            model: "m".into(),
            downloaded_bytes: 1,
            total_bytes: 2,
            done: false,
            failed: false,
            message: None,
            http_status: None,
            exception_type: None,
            fraction_override: None,
        })
        .is_terminal());
    }

    /// A fake llama server: one SSE connection plus accepted POSTs.
    fn fake_server(
        model_id: &'static str,
        connections: usize,
        hold_open: Duration,
    ) -> (u16, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = std::thread::spawn(move || {
            let mut handlers = Vec::new();
            for _ in 0..connections {
                let Ok((stream, _)) = listener.accept() else {
                    break;
                };
                handlers.push(std::thread::spawn(move || {
                    serve_connection(stream, model_id, hold_open);
                }));
            }
            for handler in handlers {
                let _ = handler.join();
            }
        });
        (port, handle)
    }

    fn serve_connection(mut stream: std::net::TcpStream, model_id: &str, hold_open: Duration) {
        let mut buffer = [0u8; 8192];
        let read = stream.read(&mut buffer).unwrap_or(0);
        let request = String::from_utf8_lossy(&buffer[..read]).to_string();
        if request.starts_with("GET /models/sse") {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
            );
            let progress = json!({
                "event": "download_progress",
                "model": model_id,
                "data": { "progress": { "a.gguf": { "done": 25, "total": 100 } } }
            });
            let _ = write!(stream, "data: {progress}\n\n");
            let _ = stream.flush();
            std::thread::sleep(hold_open);
            let finished = json!({ "event": "download_finished", "model": model_id, "data": {} });
            let _ = write!(stream, "data: {finished}\n\n");
            let _ = stream.flush();
        } else {
            let response = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    }

    #[test]
    fn streams_progress_and_finishes_against_a_fake_server() {
        let (port, server) = fake_server("org/a-GGUF:Q4_K_M", 2, Duration::from_millis(50));
        let mut config = LlamaServerConfig::default();
        config.port = port;
        let download = DownloadHandle::start(config, "org/a-GGUF:Q4_K_M");

        let mut saw_progress = false;
        let mut finished = false;
        for _ in 0..20 {
            match download.recv_timeout(Duration::from_secs(2)) {
                Some(DownloadEvent::Progress(progress)) => {
                    if !progress.done {
                        saw_progress = true;
                        assert_eq!(progress.downloaded_bytes, 25);
                        assert_eq!(progress.total_bytes, 100);
                    }
                }
                Some(DownloadEvent::Finished) => {
                    finished = true;
                    break;
                }
                Some(other) => panic!("unexpected event: {other:?}"),
                None => break,
            }
        }
        assert!(saw_progress, "no progress event");
        assert!(finished, "no finished event");
        server.join().expect("server thread");
    }

    #[test]
    fn cancel_reports_cancelled() {
        let (port, server) = fake_server("org/a-GGUF:Q4_K_M", 3, Duration::from_secs(4));
        let mut config = LlamaServerConfig::default();
        config.port = port;
        let download = DownloadHandle::start(config, "org/a-GGUF:Q4_K_M");
        // Wait for the download to start, then cancel it.
        let _ = download.recv_timeout(Duration::from_secs(1));
        download.cancel();
        let mut cancelled = false;
        for _ in 0..30 {
            match download.recv_timeout(Duration::from_secs(1)) {
                Some(DownloadEvent::Cancelled) => {
                    cancelled = true;
                    break;
                }
                Some(_) | None => continue,
            }
        }
        assert!(cancelled);
        server.join().expect("server thread");
    }
}
