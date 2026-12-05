//! Parser for `llama://` protocol activations.
//!
//! Supported forms:
//!
//! * `llama://chat` — open the chat overlay.
//! * `llama://chat?prompt=<urlencoded>` — open the overlay with the composer
//!   prefilled.
//! * `llama://model/<id>` — load a server-known model and open the chat on it.
//! * `llama://install?repo=<urlencoded>[&quant=<urlencoded>]` — install a
//!   Hugging Face repo's model.
//!
//! Deep-link payloads are remote-controlled data, so the parser is strict:
//! unknown schemes/hosts, oversized payloads, and unparsable URIs all yield
//! [`DeepLinkRequest::NONE`]. Model ids are not resolved here; the dispatcher
//! matches them against the server's model list before anything is loaded.

use percent_encoding::percent_decode_str;
use url::Url;

/// The result of parsing a `llama://` deep link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeepLinkKind {
    /// Not a deep link we act on.
    None,
    /// Open the chat overlay, with a prefilled composer when a prompt is present.
    Chat,
    /// Load a server-known model and open the chat on it.
    LoadModel,
    /// Download a Hugging Face repo's model.
    Install,
}

/// A parsed deep link: exactly one of `prompt` / `model_id` / `repo` is set,
/// per [`DeepLinkKind`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepLinkRequest {
    pub kind: DeepLinkKind,
    pub prompt: Option<String>,
    pub model_id: Option<String>,
    pub repo: Option<String>,
    pub quant: Option<String>,
}

impl DeepLinkRequest {
    pub const NONE: Self = Self {
        kind: DeepLinkKind::None,
        prompt: None,
        model_id: None,
        repo: None,
        quant: None,
    };

    pub fn for_chat(prompt: Option<String>) -> Self {
        Self {
            kind: DeepLinkKind::Chat,
            prompt,
            model_id: None,
            repo: None,
            quant: None,
        }
    }

    pub fn for_model(model_id: String) -> Self {
        Self {
            kind: DeepLinkKind::LoadModel,
            prompt: None,
            model_id: Some(model_id),
            repo: None,
            quant: None,
        }
    }

    pub fn for_install(repo: String, quant: Option<String>) -> Self {
        Self {
            kind: DeepLinkKind::Install,
            prompt: None,
            model_id: None,
            repo: Some(repo),
            quant,
        }
    }
}

/// The custom URI scheme.
pub const SCHEME: &str = "llama";
/// The `chat` host.
pub const CHAT_HOST: &str = "chat";
/// The `model` host.
pub const MODEL_HOST: &str = "model";
/// The `install` host.
pub const INSTALL_HOST: &str = "install";

/// Maximum accepted prompt length.
pub const MAX_PROMPT_CHARS: usize = 64 * 1024;
/// Maximum accepted model-id length.
pub const MAX_MODEL_ID_CHARS: usize = 300;
/// Maximum accepted repo-id length for install links.
pub const MAX_REPO_CHARS: usize = 200;
/// Maximum accepted explicit quant-label length.
pub const MAX_QUANT_CHARS: usize = 64;

/// Parses a protocol-activation URI. Never panics.
pub fn parse(uri: Option<&str>) -> DeepLinkRequest {
    let Some(uri) = uri else {
        return DeepLinkRequest::NONE;
    };
    if uri.trim().is_empty() {
        return DeepLinkRequest::NONE;
    }

    let Ok(parsed) = Url::parse(uri) else {
        return DeepLinkRequest::NONE;
    };
    if !parsed.scheme().eq_ignore_ascii_case(SCHEME) {
        return DeepLinkRequest::NONE;
    }

    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    match host.as_str() {
        CHAT_HOST => DeepLinkRequest::for_chat(prompt_from_query(parsed.query())),
        MODEL_HOST => {
            let Some(path) = decode(parsed.path()) else {
                return DeepLinkRequest::NONE;
            };
            let id = path.trim_start_matches('/');
            if id.is_empty() || id.len() > MAX_MODEL_ID_CHARS {
                return DeepLinkRequest::NONE;
            }
            DeepLinkRequest::for_model(id.to_string())
        }
        INSTALL_HOST => install_from_query(parsed.query()),
        _ => DeepLinkRequest::NONE,
    }
}

/// True when `repo` is a safe Hub repo id to install: one or two segments
/// drawn from `[A-Za-z0-9._-]`, no `.`/`..` segment, no backslash, bounded
/// length.
pub fn is_safe_repo(repo: Option<&str>) -> bool {
    let Some(repo) = repo else {
        return false;
    };
    if repo.trim().is_empty() || repo.len() > MAX_REPO_CHARS {
        return false;
    }

    let parts: Vec<&str> = repo.split('/').collect();
    if parts.is_empty() || parts.len() > 2 {
        return false;
    }
    for part in parts {
        if part.is_empty() || part == "." || part == ".." {
            return false;
        }
        if !part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return false;
        }
    }
    true
}

fn is_safe_quant(quant: &str) -> bool {
    quant
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn install_from_query(query: Option<&str>) -> DeepLinkRequest {
    let Some(query) = query else {
        return DeepLinkRequest::NONE;
    };
    if query.len() <= 1 {
        return DeepLinkRequest::NONE;
    }

    let mut repo: Option<String> = None;
    let mut quant: Option<String> = None;
    let mut quant_seen = false;

    for pair in query.split('&') {
        let Some((key_raw, value_raw)) = pair.split_once('=') else {
            continue;
        };
        let Some(key) = decode(key_raw) else {
            continue;
        };

        if key.eq_ignore_ascii_case("repo") {
            if repo.is_some() {
                continue; // first repo parameter wins
            }
            if value_raw.len() > MAX_REPO_CHARS {
                return DeepLinkRequest::NONE;
            }
            let Some(value) = decode(value_raw) else {
                return DeepLinkRequest::NONE;
            };
            if !is_safe_repo(Some(&value)) {
                return DeepLinkRequest::NONE;
            }
            repo = Some(value);
        } else if key.eq_ignore_ascii_case("quant") && !quant_seen {
            quant_seen = true;
            if value_raw.len() > MAX_QUANT_CHARS {
                return DeepLinkRequest::NONE;
            }
            let Some(value) = decode(value_raw) else {
                return DeepLinkRequest::NONE;
            };
            if value.is_empty() {
                continue; // empty means model-card/default selection
            }
            if value.len() > MAX_QUANT_CHARS || !is_safe_quant(&value) {
                return DeepLinkRequest::NONE;
            }
            quant = Some(value);
        }
    }

    match repo {
        Some(repo) => DeepLinkRequest::for_install(repo, quant),
        None => DeepLinkRequest::NONE,
    }
}

fn prompt_from_query(query: Option<&str>) -> Option<String> {
    let query = query?;
    if query.len() <= 1 {
        return None;
    }

    for pair in query.split('&') {
        let Some((key_raw, value_raw)) = pair.split_once('=') else {
            continue;
        };
        let Some(key) = decode(key_raw) else {
            continue;
        };
        if !key.eq_ignore_ascii_case("prompt") {
            continue;
        }
        let value = decode(value_raw)?;
        if value.len() > MAX_PROMPT_CHARS {
            return None;
        }
        return if value.is_empty() { None } else { Some(value) };
    }
    None
}

fn decode(value: &str) -> Option<String> {
    percent_decode_str(value)
        .decode_utf8()
        .ok()
        .map(|decoded| decoded.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_links_produce_chat_requests() {
        let cases = [
            ("llama://chat", None),
            ("llama://chat?prompt=Hello%20world", Some("Hello world")),
            ("llama://chat?prompt=", None),
            ("llama://chat?prompt", None),
            ("llama://chat?other=1&prompt=second", Some("second")),
            ("llama://CHAT?prompt=hi", Some("hi")),
            ("LLAMA://chat?prompt=hi", Some("hi")),
        ];
        for (uri, prompt) in cases {
            let link = parse(Some(uri));
            assert_eq!(link.kind, DeepLinkKind::Chat, "{uri}");
            assert_eq!(link.prompt.as_deref(), prompt, "{uri}");
            assert!(link.model_id.is_none());
        }
    }

    #[test]
    fn chat_prompt_is_percent_decoded_including_url_sensitive_chars() {
        let link = parse(Some(
            "llama://chat?prompt=a%26b%3Dc%2Bd%3Fe%3D%2520%22quoted%22",
        ));
        assert_eq!(link.prompt.as_deref(), Some("a&b=c+d?e=%20\"quoted\""));
    }

    #[test]
    fn chat_prompt_decodes_unicode() {
        let link = parse(Some("llama://chat?prompt=%F0%9F%A4%96%20hello"));
        assert_eq!(link.prompt.as_deref(), Some("🤖 hello"));
    }

    #[test]
    fn oversized_chat_prompt_is_dropped_but_chat_still_opens() {
        let prompt = "a".repeat(MAX_PROMPT_CHARS + 1);
        let link = parse(Some(&format!("llama://chat?prompt={prompt}")));
        assert_eq!(link.kind, DeepLinkKind::Chat);
        assert!(link.prompt.is_none());
    }

    #[test]
    fn model_links_produce_load_model_requests() {
        let cases = [
            (
                "llama://model/ggml-org%2Fgemma-4-E4B-it-GGUF%3AQ4_0",
                "ggml-org/gemma-4-E4B-it-GGUF:Q4_0",
            ),
            (
                "llama://model/ggml-org/gemma-4-E4B-it-GGUF:Q4_0",
                "ggml-org/gemma-4-E4B-it-GGUF:Q4_0",
            ),
            (
                "llama://model/MiMo-V2.6-Distill-Qwen-9B-Q8_0.gguf",
                "MiMo-V2.6-Distill-Qwen-9B-Q8_0.gguf",
            ),
            ("llama://MODEL/ggml-org%2Frepo%3AQ4_0", "ggml-org/repo:Q4_0"),
        ];
        for (uri, expected) in cases {
            let link = parse(Some(uri));
            assert_eq!(link.kind, DeepLinkKind::LoadModel, "{uri}");
            assert_eq!(link.model_id.as_deref(), Some(expected), "{uri}");
            assert!(link.prompt.is_none());
        }
    }

    #[test]
    fn empty_model_id_is_rejected() {
        assert_eq!(parse(Some("llama://model/")), DeepLinkRequest::NONE);
        assert_eq!(parse(Some("llama://model")), DeepLinkRequest::NONE);
    }

    #[test]
    fn oversized_model_id_is_rejected() {
        let id = "a".repeat(MAX_MODEL_ID_CHARS + 1);
        assert_eq!(
            parse(Some(&format!("llama://model/{id}"))),
            DeepLinkRequest::NONE
        );
    }

    #[test]
    fn install_links_produce_install_requests() {
        let cases = [
            (
                "llama://install?repo=unsloth/flint-GGUF",
                "unsloth/flint-GGUF",
            ),
            (
                "llama://install?repo=unsloth%2Fflint-GGUF",
                "unsloth/flint-GGUF",
            ),
            ("llama://install/?repo=gpt2", "gpt2"),
            (
                "llama://INSTALL?repo=Mixed-Case_Repo.1/x",
                "Mixed-Case_Repo.1/x",
            ),
            ("LLAMA://install?repo=org/name", "org/name"),
            (
                "llama://install?repo=first/one&repo=second/two",
                "first/one",
            ),
            ("llama://install?repo=org/name&other=ignored", "org/name"),
            ("llama://install?repo=org/name&quant=", "org/name"),
        ];
        for (uri, expected) in cases {
            let link = parse(Some(uri));
            assert_eq!(link.kind, DeepLinkKind::Install, "{uri}");
            assert_eq!(link.repo.as_deref(), Some(expected), "{uri}");
            assert!(link.quant.is_none(), "{uri}");
            assert!(link.prompt.is_none());
            assert!(link.model_id.is_none());
        }
    }

    #[test]
    fn explicit_gguf_file_links_preserve_their_quant() {
        let cases = [
            ("llama://install?repo=org/name&quant=Q4_K_M", "Q4_K_M"),
            ("llama://install?repo=org%2Fname&quant=Q4%5FK%5FM", "Q4_K_M"),
            (
                "llama://install?quant=UD-Q4_K_XL&repo=org/name",
                "UD-Q4_K_XL",
            ),
            ("llama://install?repo=org/name&quant=bf16", "bf16"),
            (
                "llama://install?repo=org/name&quant=Q8_0&quant=Q4_K_M",
                "Q8_0",
            ),
        ];
        for (uri, expected) in cases {
            let link = parse(Some(uri));
            assert_eq!(link.kind, DeepLinkKind::Install, "{uri}");
            assert_eq!(link.repo.as_deref(), Some("org/name"), "{uri}");
            assert_eq!(link.quant.as_deref(), Some(expected), "{uri}");
        }
    }

    #[test]
    fn unsafe_explicit_quant_is_rejected_not_replaced_by_a_default() {
        for uri in [
            "llama://install?repo=org/name&quant=Q4%20K%20M",
            "llama://install?repo=org/name&quant=Q4_K_M.gguf",
            "llama://install?repo=org/name&quant=Q4_K_M%26repo=other/repo",
            "llama://install?repo=org/name&quant=Q4_K_M%0AInjected",
        ] {
            assert_eq!(parse(Some(uri)), DeepLinkRequest::NONE, "{uri}");
        }
    }

    #[test]
    fn oversized_explicit_quant_is_rejected() {
        let quant = "Q".repeat(MAX_QUANT_CHARS + 1);
        assert_eq!(
            parse(Some(&format!(
                "llama://install?repo=org/name&quant={quant}"
            ))),
            DeepLinkRequest::NONE
        );
    }

    #[test]
    fn unsafe_or_missing_install_repo_is_rejected() {
        for uri in [
            "llama://install",
            "llama://install?repo=",
            "llama://install?other=1",
            "llama://install?repo=a/b/c",
            "llama://install?repo=a//b",
            "llama://install?repo=a/../b",
            "llama://install?repo=..",
            "llama://install?repo=a%5Cb",
            "llama://install?repo=my%20repo/x",
            "llama://install?repo=a/b:c",
            "llama://install?repo=a|b",
        ] {
            assert_eq!(parse(Some(uri)), DeepLinkRequest::NONE, "{uri}");
        }
    }

    #[test]
    fn oversized_install_repo_is_rejected() {
        let repo = format!("org/{}", "a".repeat(MAX_REPO_CHARS));
        assert_eq!(
            parse(Some(&format!("llama://install?repo={repo}"))),
            DeepLinkRequest::NONE
        );
    }

    #[test]
    fn install_repo_is_validated_like_safe_model_id_segments() {
        assert!(is_safe_repo(Some("gpt2")));
        assert!(is_safe_repo(Some("unsloth/flint-GGUF")));
        assert!(is_safe_repo(Some("org/a..b")));
        assert!(!is_safe_repo(None));
        assert!(!is_safe_repo(Some("")));
        assert!(!is_safe_repo(Some("a/../b")));
        assert!(!is_safe_repo(Some("a\\b")));
        assert!(!is_safe_repo(Some("a/b/c")));
        assert!(!is_safe_repo(Some("../x")));
    }

    #[test]
    fn foreign_or_malformed_links_are_rejected() {
        for uri in [
            None,
            Some(""),
            Some("   "),
            Some("not a uri"),
            Some("http://llama/chat"),
            Some("file:///C:/evil.gguf"),
            Some("llama://download/evil"),
        ] {
            assert_eq!(parse(uri), DeepLinkRequest::NONE, "{uri:?}");
        }
    }

    #[test]
    fn chat_link_ignores_excess_path_prompt_still_honored() {
        let link = parse(Some("llama://chat/extra?prompt=hi"));
        assert_eq!(link.kind, DeepLinkKind::Chat);
        assert_eq!(link.prompt.as_deref(), Some("hi"));
    }
}
