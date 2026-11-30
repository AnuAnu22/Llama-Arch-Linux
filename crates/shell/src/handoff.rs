//! Second-instance handoff handling for the Linux port: a signalled
//! background listener that consumes a pending handoff request and forwards
//! it to the app (chat overlay / model load / install).

use std::path::PathBuf;

use llama_common::instance_handoff::{self, HandoffKind, HandoffRequest};

/// Outcome of a handoff delivery.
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

/// Consumes pending handoffs from a listening socket.
pub fn drain_handoffs() -> Vec<HandoffRequest> {
    let socket = instance_handoff::listen().expect("bind handoff socket");
    let mut buffer = [0u8; 64];
    let mut received = Vec::new();
    while let Ok(read) = socket.recv(&mut buffer) {
        if read == 0 {
            break;
        }
        let request = instance_handoff::try_consume();
        received.push(request);
    }
    received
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

/// Returns the pending handoff file location (exposed for diagnostics).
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
                text: "hello there".to_string()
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
                quant: Some("Q4_K_M".to_string())
            }
        );
    }

    #[test]
    fn outcome_maps_none_to_nothing() {
        assert_eq!(outcome(&HandoffRequest::NONE), HandoffOutcome::None);
    }
}
