//! Second-instance handoff handling for the Linux port.
//!
//! Mirrors the Windows named-event handoff: the activation that should be
//! handled by an already-running instance (an "Open With" model file, a
//! deep-link payload, an install request) lands in a pending handoff file
//! plus a per-session Unix datagram signal; the running instance's listener
//! picks it up and forwards it to the UI pump.
//!
//! A fresh instance checks whether a listener is already alive *before*
//! binding its own socket: when one is, this process is the second instance
//! and just writes its request into the pending slot before exiting — the
//! primary consumes it after its listener starts.

use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::sync::mpsc;

use llama_common::instance_handoff::{self, HandoffKind, HandoffRequest};

/// Outcome of a handoff delivery, mapped onto user-visible behavior.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffOutcome {
    /// A chat prompt was delivered.
    Chat { text: String },
    /// A model was delivered.
    Model { path: String },
    /// An install request was delivered.
    Install { repo: String, quant: Option<String> },
    /// No pending request.
    None,
}

/// True when another instance is listening for handoffs on this session.
///
/// Sends a probe datagram to the listener socket; a live listener accepts
/// (and queues) it, a missing or dead socket fails. Cheap and lock-free.
pub fn listener_alive() -> bool {
    let path = instance_handoff::socket_path();
    let Ok(socket) = UnixDatagram::unbound() else {
        return false;
    };
    socket.send_to(b"ping", &path).is_ok()
}

/// Starts the listener thread that consumes pending handoffs and reports
/// them on `sender`. The thread owns the socket for the process lifetime.
pub fn start_listener(sender: mpsc::Sender<HandoffRequest>) -> std::thread::JoinHandle<()> {
    let socket = instance_handoff::listen().expect("bind llama handoff socket");
    std::thread::Builder::new()
        .name("llama-handoff".to_string())
        .spawn(move || {
            // Only real requests cross the channel: a wake datagram (or the
            // `listener_alive` probe) usually carries no pending request, and
            // forwarding those `None` values in a loop would flood the UI
            // pump. `recv` blocks, so an idle listener costs nothing.
            let mut buffer = [0u8; 64];
            loop {
                let _ = socket.recv(&mut buffer);
                let request = instance_handoff::try_consume();
                if request.kind != HandoffKind::None {
                    let _ = sender.send(request);
                }
            }
        })
        .expect("spawn llama-handoff thread")
}

/// The pending handoff for this process's activation, if any: a `llama://`
/// deep link, or a bare `.gguf` path (the "Open With" format).
pub fn request_from_args() -> HandoffRequest {
    for arg in std::env::args().skip(1) {
        if arg.starts_with("llama://") {
            let request = llama_common::deep_link::parse(Some(&arg));
            return match crate::deep_link::resolve(&request) {
                crate::deep_link::DeepLinkAction::OpenChat { prompt } => {
                    HandoffRequest::for_text(prompt.unwrap_or_default())
                }
                crate::deep_link::DeepLinkAction::LoadModel { model_id } => {
                    HandoffRequest::for_model_id(model_id)
                }
                crate::deep_link::DeepLinkAction::Install {
                    repo,
                    quant,
                } => HandoffRequest::for_install(repo, quant.clone()),
                crate::deep_link::DeepLinkAction::Ignore => HandoffRequest::NONE,
            };
        }

        let candidate = arg.trim().trim_matches('"');
        if llama_common::gguf_file::is_gguf(Some(candidate))
            && std::path::Path::new(candidate).exists()
        {
            return HandoffRequest::for_model(candidate);
        }
    }
    HandoffRequest::NONE
}

/// Maps a handoff request to the user-visible outcome it represents.
pub fn outcome(request: &HandoffRequest) -> HandoffOutcome {
    match request.kind {
        HandoffKind::Text => HandoffOutcome::Chat {
            text: request.text.clone().unwrap_or_default(),
        },
        HandoffKind::ModelPath => HandoffOutcome::Model {
            path: request.model_path.clone().unwrap_or_default(),
        },
        HandoffKind::Install => HandoffOutcome::Install {
            repo: request.repo.clone().unwrap_or_default(),
            quant: request.quant.clone(),
        },
        HandoffKind::None => HandoffOutcome::None,
        _ => HandoffOutcome::None,
    }
}

/// Returns the pending-request file location (exposed for diagnostics).
pub fn pending_path() -> PathBuf {
    instance_handoff::pending_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_maps_text_handoffs_to_chat() {
        let request = HandoffRequest::for_text("hello there");
        assert_eq!(
            outcome(&request),
            HandoffOutcome::Chat {
                text: "hello there".to_string(),
            }
        );
    }

    #[test]
    fn outcome_maps_install_handoffs() {
        let request = HandoffRequest::for_install("org/model-GGUF", Some("Q4_K_M".to_string()));
        assert_eq!(
            outcome(&request),
            HandoffOutcome::Install {
                repo: "org/model-GGUF".to_string(),
                quant: Some("Q4_K_M".to_string()),
            }
        );
    }

    #[test]
    fn outcome_maps_none_to_nothing() {
        assert_eq!(outcome(&HandoffRequest::NONE), HandoffOutcome::None);
    }
}
