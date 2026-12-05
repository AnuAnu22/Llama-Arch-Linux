//! Pure, platform-neutral utilities for the Llama Linux port.
//!
//! This crate mirrors the dependency-free parts of `LlamaApp.Common`: deep-link
//! parsing, argument tokenization, disk-space probes, failure classifiers,
//! listen-address handling, handoff payloads, secret protection, draft-head
//! detection, download progress accumulation, installer integrity, update
//! checks, and filesystem conventions. Everything here is unit-testable without
//! a display server, a running llama server, or network access.

pub mod argument_tokenizer;
pub mod deep_link;
pub mod disk_space;
pub mod download_failure;
pub mod draft_heads;
pub mod gguf_file;
pub mod http_user_agent;
pub mod hub_search_failure;
pub mod install_script_integrity;
pub mod instance_handoff;
pub mod listen_addresses;
pub mod log;
pub mod model_brand_names;
pub mod model_download_progress;
pub mod paths;
pub mod secret_protector;
pub mod serve_argument_policy;
pub mod server_auth;
pub mod shared_image;
pub mod update_checker;
pub mod web_origin_policy;

pub use argument_tokenizer::{tokenize, TokenizeError};
pub use deep_link::{DeepLinkKind, DeepLinkRequest};
pub use disk_space::{has_enough_space, try_get_available_free_bytes};
pub use download_failure::{
    classify as classify_download_failure, DownloadFailure, DownloadFailureKind,
};
pub use draft_heads::DraftHeadKind;
pub use gguf_file::{first_gguf_path, has_gguf_magic, is_gguf};
pub use hub_search_failure::{
    classify as classify_hub_search_failure, HubSearchFailure, HubSearchFailureKind,
};
pub use instance_handoff::{HandoffKind, HandoffRequest};
pub use listen_addresses::{ListenAddress, ListenAddresses, ResolvedAddress};
pub use model_download_progress::{ModelDownloadProgress, ModelDownloadProgressAccumulator};
pub use serve_argument_policy::{
    find_reserved_flag, redact_for_log, validate as validate_serve_arguments,
};
pub use server_auth::{generate_api_key, is_api_key_required, requires_api_key};
pub use update_checker::{is_newer, parse_tag_version, AppUpdate, LatestRelease, Version};
