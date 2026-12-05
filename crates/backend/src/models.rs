//! The running llama server's model API: list, load, unload, delete.
//!
//! These are the router endpoints (`/models`, `/models/load`, `/models/unload`)
//! the Windows app drives; the manager composes them with the SSE stream for
//! progress.

use std::time::Duration;

use serde::Deserialize;

use crate::LlamaServerConfig;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// A model the running llama server knows about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerModel {
    /// Server model id, e.g. `ggml-org/gemma-3-4b-it-GGUF:Q4_K_M`.
    pub id: String,
    /// Absolute path to the GGUF on disk, when known.
    pub path: Option<String>,
    /// Load state: `unloaded`, `downloading`, `incomplete`, `loading`,
    /// `loaded`, or `sleeping`.
    pub status: String,
    /// The last load attempt failed (the child crashed or refused the model).
    pub failed: bool,
    /// The failed child's exit code, when reported.
    pub exit_code: Option<i64>,
    /// Declared input modalities (`text`, `image`, …).
    pub input_modalities: Vec<String>,
    /// Where the server found the model, e.g. `cache`.
    pub source: Option<String>,
    /// Whether the server allows removing this model.
    pub can_remove: bool,
}

impl ServerModel {
    /// Loaded or asleep (an asleep model wakes on the next request).
    pub fn is_loaded(&self) -> bool {
        self.status.eq_ignore_ascii_case("loaded") || self.is_sleeping()
    }

    /// Freed after the idle timeout but still the active model.
    pub fn is_sleeping(&self) -> bool {
        self.status.eq_ignore_ascii_case("sleeping")
    }

    /// A load is in progress.
    pub fn is_loading(&self) -> bool {
        self.status.eq_ignore_ascii_case("loading")
    }

    /// The server is fetching the model's files.
    pub fn is_downloading(&self) -> bool {
        self.status.eq_ignore_ascii_case("downloading")
    }

    /// An interrupted download left partial files; posting the id again
    /// resumes it, but it cannot be loaded yet.
    pub fn is_incomplete(&self) -> bool {
        self.status.eq_ignore_ascii_case("incomplete")
    }

    /// The model accepts images.
    pub fn supports_image(&self) -> bool {
        self.input_modalities
            .iter()
            .any(|modality| modality.eq_ignore_ascii_case("image"))
    }
}

#[derive(Debug, Deserialize)]
struct ModelsResponseDto {
    #[serde(default)]
    data: Option<Vec<ServerModelDto>>,
}

#[derive(Debug, Default, Deserialize)]
struct ServerModelDto {
    #[serde(default)]
    id: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    status: Option<ModelStatusDto>,
    #[serde(default)]
    architecture: Option<ArchitectureDto>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    can_remove: bool,
}

#[derive(Debug, Default, Deserialize)]
struct ModelStatusDto {
    #[serde(default)]
    value: String,
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    exit_code: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
struct ArchitectureDto {
    #[serde(default)]
    input_modalities: Option<Vec<String>>,
}

/// Parses a `GET /models` body. `Err` means the body was not a valid models
/// response, deliberately distinct from a valid empty list.
pub fn parse_models(json: &str) -> Result<Vec<ServerModel>, String> {
    let response: ModelsResponseDto =
        serde_json::from_str(json).map_err(|error| error.to_string())?;
    let data = response
        .data
        .ok_or_else(|| "models response has no data array".to_string())?;
    Ok(data.into_iter().map(map_model).collect())
}

fn map_model(dto: ServerModelDto) -> ServerModel {
    let status = dto.status.unwrap_or_default();
    let architecture = dto.architecture.unwrap_or_default();
    ServerModel {
        id: dto.id,
        path: dto.path,
        status: status.value,
        failed: status.failed,
        exit_code: status.exit_code,
        input_modalities: architecture.input_modalities.unwrap_or_default(),
        source: dto.source,
        can_remove: dto.can_remove,
    }
}

/// Fetches the server's model list (`GET /models`; `reload` re-reads presets).
pub fn list_models(config: &LlamaServerConfig, reload: bool) -> Result<Vec<ServerModel>, String> {
    let path = if reload {
        "/models?reload=1"
    } else {
        "/models"
    };
    let body = get_text(config, path)?;
    parse_models(&body)
}

/// Asks the server to load (or download and load) a model.
pub fn load_model(
    config: &LlamaServerConfig,
    model_id: &str,
    context_length: Option<i64>,
) -> Result<(), String> {
    let body = model_request_body(model_id, context_length);
    post_ok(config, "/models/load", &body)
}

/// Asks the server to unload a model from memory.
pub fn unload_model(config: &LlamaServerConfig, model_id: &str) -> Result<(), String> {
    post_ok(
        config,
        "/models/unload",
        &model_request_body(model_id, None),
    )
}

/// Cancels an in-flight download (best-effort: the model may already have
/// finished). Uses `/models/unload`, which aborts without deleting partial
/// files so posting the id again resumes the download.
pub fn cancel_download(config: &LlamaServerConfig, model_id: &str) -> bool {
    if unload_model(config, model_id).is_ok() {
        return true;
    }
    match model_id.split_once(':') {
        Some((repo, _)) => unload_model(config, repo).is_ok(),
        None => false,
    }
}

/// Removes a cached model and its files (`DELETE /models?model=…`).
pub fn delete_model(config: &LlamaServerConfig, model_id: &str) -> Result<(), String> {
    let url = format!(
        "{}/models?model={}",
        base_url(config),
        percent_encode(model_id)
    );
    let response = agent()
        .delete(&url)
        .set("Authorization", &bearer(config))
        .call()
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if (200..300).contains(&status) {
        Ok(())
    } else {
        let body = response.into_string().unwrap_or_default();
        Err(format!("HTTP {status}: {body}"))
    }
}

/// The JSON body the model endpoints accept.
pub fn model_request_body(model_id: &str, context_length: Option<i64>) -> String {
    match context_length {
        Some(context) => serde_json::json!({
            "model": model_id,
            "ctx_size": context,
        })
        .to_string(),
        None => serde_json::json!({ "model": model_id }).to_string(),
    }
}

/// True when an SSE event for `event_id` belongs to `wanted_id`: exact id, the
/// catch-all `*`, or the same repo part with or without a quant suffix.
pub fn same_download_model(event_id: &str, wanted_id: &str) -> bool {
    if event_id == "*" || event_id.eq_ignore_ascii_case(wanted_id) {
        return true;
    }
    let event_repo = event_id.split(':').next().unwrap_or(event_id);
    let wanted_repo = wanted_id.split(':').next().unwrap_or(wanted_id);
    event_repo.eq_ignore_ascii_case(wanted_repo)
}

fn base_url(config: &LlamaServerConfig) -> String {
    format!("http://{}:{}", config.health_host(), config.port)
}

fn bearer(config: &LlamaServerConfig) -> String {
    format!("Bearer {}", config.api_key.as_deref().unwrap_or(""))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT)
        .build()
}

fn get_text(config: &LlamaServerConfig, path: &str) -> Result<String, String> {
    let url = format!("{}{path}", base_url(config));
    let response = agent()
        .get(&url)
        .set("Authorization", &bearer(config))
        .set("User-Agent", llama_common::http_user_agent::value())
        .set("Accept", "application/json")
        .call()
        .map_err(|error| error.to_string())?;
    let status = response.status();
    let body = response.into_string().map_err(|error| error.to_string())?;
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(format!("HTTP {status}: {body}"))
    }
}

fn post_ok(config: &LlamaServerConfig, path: &str, body: &str) -> Result<(), String> {
    let url = format!("{}{path}", base_url(config));
    let response = agent()
        .post(&url)
        .set("Authorization", &bearer(config))
        .set("User-Agent", llama_common::http_user_agent::value())
        .set("Content-Type", "application/json")
        .send_string(body)
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if (200..300).contains(&status) {
        Ok(())
    } else {
        let body = response.into_string().unwrap_or_default();
        Err(format!("HTTP {status}: {body}"))
    }
}

fn percent_encode(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '~') {
                character.to_string()
            } else {
                format!("%{:02X}", character as u32 & 0xFF)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"data":[
        {"id":"org/a-GGUF:Q4_K_M","path":"/models/a.gguf","status":{"value":"loaded"},
         "architecture":{"input_modalities":["text","image"]},"source":"cache","can_remove":true},
        {"id":"org/b-GGUF:Q8_0","status":{"value":"unloaded","failed":true,"exit_code":3221226505}}
    ]}"#;

    #[test]
    fn parses_models_and_derives_state() {
        let models = parse_models(SAMPLE).expect("parse");
        assert_eq!(models.len(), 2);
        assert!(models[0].is_loaded());
        assert!(models[0].supports_image());
        assert!(models[0].can_remove);
        assert_eq!(models[0].source.as_deref(), Some("cache"));
        assert!(!models[1].is_loaded());
        assert!(models[1].failed);
        assert_eq!(models[1].exit_code, Some(3_221_226_505));
    }

    #[test]
    fn model_state_predicates_cover_every_server_value() {
        let model = |status: &str| ServerModel {
            id: "m".to_string(),
            path: None,
            status: status.to_string(),
            failed: false,
            exit_code: None,
            input_modalities: Vec::new(),
            source: None,
            can_remove: false,
        };
        assert!(model("loaded").is_loaded());
        assert!(model("sleeping").is_loaded());
        assert!(model("sleeping").is_sleeping());
        assert!(model("loading").is_loading());
        assert!(model("downloading").is_downloading());
        assert!(model("incomplete").is_incomplete());
        assert!(!model("unloaded").is_loaded());
    }

    #[test]
    fn a_response_without_data_is_an_error_not_an_empty_list() {
        assert!(parse_models("{}").is_err());
        assert_eq!(parse_models(r#"{"data":[]}"#).expect("empty"), Vec::new());
        assert!(parse_models("not json").is_err());
    }

    #[test]
    fn request_body_carries_the_model_and_optional_context() {
        assert_eq!(
            model_request_body("org/a-GGUF:Q4_K_M", None),
            r#"{"model":"org/a-GGUF:Q4_K_M"}"#
        );
        let with_context = model_request_body("org/a", Some(8192));
        assert!(with_context.contains("\"ctx_size\":8192"));
    }

    #[test]
    fn sse_events_match_on_the_repo_part() {
        assert!(same_download_model(
            "org/a-GGUF:Q4_K_M",
            "org/a-GGUF:Q4_K_M"
        ));
        assert!(same_download_model("org/a-GGUF", "org/a-GGUF:Q4_K_M"));
        assert!(same_download_model("org/a-GGUF:Q4_K_M", "org/a-GGUF"));
        assert!(same_download_model("*", "anything"));
        assert!(!same_download_model("org/b-GGUF", "org/a-GGUF"));
    }

    #[test]
    fn percent_encodes_model_ids_for_the_delete_query() {
        assert_eq!(percent_encode("org/a-GGUF:Q4_K_M"), "org%2Fa-GGUF%3AQ4_K_M");
    }
}
