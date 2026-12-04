//! Hands a request from a second instance to the running one: an "Open With"
//! or shared model file, shared text, a deep-link model id, or an install
//! request.
//!
//! Linux equivalent of the Windows named-event handoff: the second instance
//! writes the payload to a handoff file and signals a per-session Unix
//! datagram socket; the running instance listens on the socket and consumes
//! the file. A signal that arrives before the listener exists is harmless —
//! the file remains and is consumed at the end of startup.
//!
//! File format: a kind marker line (`model` / `text` / `image` / `modelid` /
//! `install`) followed by the payload — a single path or id line for models,
//! a repo line plus an optional explicit-quant line for installs, and the
//! remainder of the file for (multi-line) text. A file with no recognized
//! marker is a bare model path — the pre-share format.

use std::path::{Path, PathBuf};

use crate::gguf_file;
use crate::paths;

/// What a second instance hands to the running one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffKind {
    /// A model file to import and load (Open With, a shared `.gguf`).
    ModelPath,
    /// Shared text to place in the chat overlay's composer.
    Text,
    /// A shared image to attach in the chat overlay.
    Image,
    /// A server-known model id (from a `llama://model/` deep link) to load.
    ModelId,
    /// A Hugging Face repo id and optional explicit quant to install.
    Install,
    /// No payload — a plain second launch, which re-opens the window.
    None,
}

/// A request consumed by the running instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffRequest {
    pub kind: HandoffKind,
    pub model_path: Option<String>,
    pub text: Option<String>,
    pub model_id: Option<String>,
    pub repo: Option<String>,
    pub quant: Option<String>,
}

impl HandoffRequest {
    pub const NONE: Self = Self {
        kind: HandoffKind::None,
        model_path: None,
        text: None,
        model_id: None,
        repo: None,
        quant: None,
    };

    pub fn for_model(path: impl Into<String>) -> Self {
        Self {
            kind: HandoffKind::ModelPath,
            model_path: Some(path.into()),
            ..Self::NONE
        }
    }

    pub fn for_text(text: impl Into<String>) -> Self {
        Self {
            kind: HandoffKind::Text,
            text: Some(text.into()),
            ..Self::NONE
        }
    }

    pub fn for_image(path: impl Into<String>) -> Self {
        Self {
            kind: HandoffKind::Image,
            model_path: Some(path.into()),
            ..Self::NONE
        }
    }

    pub fn for_model_id(model_id: impl Into<String>) -> Self {
        Self {
            kind: HandoffKind::ModelId,
            model_id: Some(model_id.into()),
            ..Self::NONE
        }
    }

    pub fn for_install(repo: impl Into<String>, quant: Option<String>) -> Self {
        Self {
            kind: HandoffKind::Install,
            repo: Some(repo.into()),
            quant,
            ..Self::NONE
        }
    }
}

/// The pending-request marker under the state directory.
pub fn pending_path() -> PathBuf {
    paths::state_dir().join(".open-with")
}

/// The per-session datagram socket path.
pub fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| paths::state_dir());
    base.join("llama").join("open-with.sock")
}

/// Records a pending model-file request, replacing any previous.
pub fn write_model(model_path: &str) -> bool {
    write(&HandoffRequest::for_model(model_path), &pending_path())
}

/// Records a pending shared-text request, replacing any previous.
pub fn write_text(text: &str) -> bool {
    write(&HandoffRequest::for_text(text), &pending_path())
}

/// Records a pending shared-image request, replacing any previous.
pub fn write_image(image_path: &str) -> bool {
    write(&HandoffRequest::for_image(image_path), &pending_path())
}

/// Records a pending model-id request, replacing any previous.
pub fn write_model_id(model_id: &str) -> bool {
    write(&HandoffRequest::for_model_id(model_id), &pending_path())
}

/// Records a pending install request, replacing any previous.
pub fn write_install(repo: &str, quant: Option<&str>) -> bool {
    write(
        &HandoffRequest::for_install(repo, quant.map(ToOwned::to_owned)),
        &pending_path(),
    )
}

/// Testable core of the `write_*` functions with an explicit request path.
pub fn write(request: &HandoffRequest, pending: &Path) -> bool {
    let payload = match request.kind {
        HandoffKind::ModelPath => format!("model\n{}", request.model_path.as_deref().unwrap_or("")),
        HandoffKind::Text => format!("text\n{}", request.text.as_deref().unwrap_or("")),
        HandoffKind::Image => format!("image\n{}", request.model_path.as_deref().unwrap_or("")),
        HandoffKind::ModelId => format!("modelid\n{}", request.model_id.as_deref().unwrap_or("")),
        HandoffKind::Install => {
            let mut payload = format!("install\n{}", request.repo.as_deref().unwrap_or(""));
            if let Some(quant) = request.quant.as_deref().filter(|value| !value.is_empty()) {
                payload.push('\n');
                payload.push_str(quant);
            }
            payload
        }
        HandoffKind::None => return false,
    };

    let Some(parent) = pending.parent() else {
        return false;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }

    let temp = pending.with_extension("tmp");
    let write_result = std::fs::write(&temp, payload)
        .and_then(|_| std::fs::rename(&temp, pending));
    if write_result.is_err() {
        let _ = std::fs::remove_file(&temp);
        return false;
    }
    true
}

/// Takes the pending request, if any — the file is deleted whether or not it
/// parses. Returns [`HandoffRequest::NONE`] when nothing was waiting.
pub fn try_consume() -> HandoffRequest {
    try_consume_at(&pending_path())
}

/// Testable [`try_consume`] with an explicit request path.
pub fn try_consume_at(pending: &Path) -> HandoffRequest {
    let content = match std::fs::read_to_string(pending) {
        Ok(content) => content,
        Err(_) => return HandoffRequest::NONE,
    };
    let _ = std::fs::remove_file(pending);
    parse(&content)
}

/// Parses the handoff payload. CRLF line endings are tolerated. Pure.
pub fn parse(content: &str) -> HandoffRequest {
    let content = content.trim();
    if content.is_empty() {
        return HandoffRequest::NONE;
    }

    let (marker, payload) = match content.split_once('\n') {
        Some((marker, payload)) => (marker.trim_end_matches('\r'), payload),
        None => (content, ""),
    };

    match marker {
        "model" => {
            let path = payload.trim();
            if path.is_empty() {
                HandoffRequest::NONE
            } else {
                HandoffRequest::for_model(path)
            }
        }
        "text" => {
            if payload.is_empty() {
                HandoffRequest::NONE
            } else {
                HandoffRequest::for_text(payload)
            }
        }
        "image" => {
            let path = payload.trim();
            if path.is_empty() {
                HandoffRequest::NONE
            } else {
                HandoffRequest::for_image(path)
            }
        }
        "modelid" => {
            let id = payload.trim();
            if id.is_empty() {
                HandoffRequest::NONE
            } else {
                HandoffRequest::for_model_id(id)
            }
        }
        "install" => {
            let lines: Vec<&str> = payload.trim().split('\n').collect();
            let repo = lines.first().map(|line| line.trim()).unwrap_or("");
            if repo.is_empty() || lines.len() > 2 {
                return HandoffRequest::NONE;
            }
            let quant = lines
                .get(1)
                .map(|line| line.trim())
                .filter(|line| !line.is_empty())
                .map(ToOwned::to_owned);
            HandoffRequest::for_install(repo, quant)
        }
        _ => {
            // No marker: the original Open With format — a bare model path.
            if gguf_file::is_gguf(Some(content)) {
                HandoffRequest::for_model(content)
            } else {
                HandoffRequest::NONE
            }
        }
    }
}

/// Signals the running instance that a request needs its attention. Best-effort:
/// when no instance is listening the signal is dropped (the handoff file, if
/// any, is picked up at the end of startup instead).
pub fn signal() {
    let path = socket_path();
    if let Ok(socket) = std::os::unix::net::UnixDatagram::unbound() {
        let _ = socket.send_to(b"wake", &path);
    }
}

/// Binds the per-session listener socket, replacing a stale one. The caller
/// owns the returned socket and consumes it on a background thread. The
/// socket stays blocking: an idle listener must not spin, and every wake
/// datagram is a cheap wake-up either way.
pub fn listen() -> std::io::Result<std::os::unix::net::UnixDatagram> {
    let path = socket_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(&path);
    std::os::unix::net::UnixDatagram::bind(&path)
}

/// Flushes the pending request and signals — the second-instance entry point.
pub fn submit(request: &HandoffRequest) -> bool {
    if request.kind == HandoffKind::None {
        signal();
        return true;
    }
    if !write(request, &pending_path()) {
        return false;
    }
    signal();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_pending(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "llama-handoff-{}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn model_round_trip() {
        let path = temp_pending("model");
        assert!(write(&HandoffRequest::for_model("/models/a.gguf"), &path));
        let request = try_consume_at(&path);
        assert_eq!(request.kind, HandoffKind::ModelPath);
        assert_eq!(request.model_path.as_deref(), Some("/models/a.gguf"));
        assert!(!path.exists(), "the handoff file is consumed");
    }

    #[test]
    fn text_preserves_multiple_lines() {
        let request = parse("text\nline one\nline two\n");
        assert_eq!(request.kind, HandoffKind::Text);
        assert_eq!(request.text.as_deref(), Some("line one\nline two"));
    }

    #[test]
    fn image_and_model_id_markers_parse() {
        let image = parse("image\n/tmp/a.png");
        assert_eq!(image.kind, HandoffKind::Image);
        assert_eq!(image.model_path.as_deref(), Some("/tmp/a.png"));

        let model = parse("modelid\nowner/repo:Q4_0");
        assert_eq!(model.kind, HandoffKind::ModelId);
        assert_eq!(model.model_id.as_deref(), Some("owner/repo:Q4_0"));
    }

    #[test]
    fn install_with_and_without_quant() {
        let plain = parse("install\nunsloth/flint-GGUF");
        assert_eq!(plain.kind, HandoffKind::Install);
        assert_eq!(plain.repo.as_deref(), Some("unsloth/flint-GGUF"));
        assert!(plain.quant.is_none());

        let quant = parse("install\norg/name\nQ4_K_M");
        assert_eq!(quant.repo.as_deref(), Some("org/name"));
        assert_eq!(quant.quant.as_deref(), Some("Q4_K_M"));
    }

    #[test]
    fn install_with_too_many_lines_is_rejected() {
        assert_eq!(
            parse("install\norg/name\nQ4_K_M\nextra"),
            HandoffRequest::NONE
        );
    }

    #[test]
    fn bare_model_path_is_the_legacy_format() {
        let request = parse("/models/a.gguf");
        assert_eq!(request.kind, HandoffKind::ModelPath);
        assert_eq!(request.model_path.as_deref(), Some("/models/a.gguf"));
    }

    #[test]
    fn unrecognized_content_yields_none() {
        assert_eq!(parse(""), HandoffRequest::NONE);
        assert_eq!(parse("   "), HandoffRequest::NONE);
        assert_eq!(parse("not a marker\npayload"), HandoffRequest::NONE);
    }

    #[test]
    fn crlf_line_endings_are_tolerated() {
        let request = parse("model\r\n/models/a.gguf\r\n");
        assert_eq!(request.kind, HandoffKind::ModelPath);
        assert_eq!(request.model_path.as_deref(), Some("/models/a.gguf"));
    }

    #[test]
    fn missing_pending_file_is_none() {
        assert_eq!(
            try_consume_at(&temp_pending("missing")),
            HandoffRequest::NONE
        );
    }
}
