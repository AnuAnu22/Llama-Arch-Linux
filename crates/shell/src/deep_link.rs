//! Deep-link activation handling for the Linux port: decides what a
//! `llama://` activation should do next (open the overlay, load a model, or
//! install a repo).

pub use llama_common::deep_link::{DeepLinkKind, DeepLinkRequest};

/// The user-visible action a deep link resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLinkAction {
    /// Open the chat overlay, prefilled with the prompt.
    OpenChat { prompt: Option<String> },
    /// Load a server-known model and open the chat on it.
    LoadModel { model_id: String },
    /// Install a Hugging Face repo (with optional explicit quant).
    Install { repo: String, quant: Option<String> },
    /// Nothing we act on.
    Ignore,
}

/// Resolves a parsed deep link into the next user-visible action.
pub fn resolve(request: &DeepLinkRequest) -> DeepLinkAction {
    match request.kind {
        DeepLinkKind::Chat => DeepLinkAction::OpenChat {
            prompt: request.prompt.clone(),
        },
        DeepLinkKind::LoadModel => DeepLinkAction::LoadModel {
            model_id: request.model_id.clone().unwrap_or_default(),
        },
        DeepLinkKind::Install => DeepLinkAction::Install {
            repo: request.repo.clone().unwrap_or_default(),
            quant: request.quant.clone(),
        },
        DeepLinkKind::None => DeepLinkAction::Ignore,
    }
}

/// True when the activation carries something worth acting on.
pub fn is_actionable(action: &DeepLinkAction) -> bool {
    !matches!(action, DeepLinkAction::Ignore)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_link_resolves_to_open_chat() {
        let action = resolve(&DeepLinkRequest::for_chat(Some("hello".to_string())));
        assert_eq!(
            action,
            DeepLinkAction::OpenChat {
                prompt: Some("hello".to_string())
            }
        );
    }

    #[test]
    fn install_link_resolves_to_install() {
        let action = resolve(&DeepLinkRequest::for_install(
            "org/model-GGUF".to_string(),
            Some("Q4_K_M".to_string()),
        ));
        assert_eq!(
            action,
            DeepLinkAction::Install {
                repo: "org/model-GGUF".to_string(),
                quant: Some("Q4_K_M".to_string())
            }
        );
    }

    #[test]
    fn model_link_resolves_to_load() {
        let action = resolve(&DeepLinkRequest::for_model(
            "org/model-GGUF:Q4_K_M".to_string(),
        ));
        assert_eq!(
            action,
            DeepLinkAction::LoadModel {
                model_id: "org/model-GGUF:Q4_K_M".to_string()
            }
        );
    }

    #[test]
    fn an_unactionable_link_resolves_to_ignore() {
        let request = DeepLinkRequest {
            kind: DeepLinkKind::None,
            prompt: None,
            model_id: None,
            repo: None,
            quant: None,
        };
        assert_eq!(resolve(&request), DeepLinkAction::Ignore);
        assert!(!is_actionable(&DeepLinkAction::Ignore));
    }
}
