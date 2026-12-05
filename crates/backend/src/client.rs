//! Minimal HTTP client surface of the managed llama server: chat
//! completions and model listing. The manager composes these into
//! load/download/chat orchestration.

use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::LlamaServerConfig;

/// One message in a chat completion request.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// The chat completion request the llama server accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub stream: bool,
}

/// A chat completion reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionResponse {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub choices: Vec<ChatChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatChoice {
    #[serde(default)]
    pub message: ChatMessage,
}

/// Sends a chat completion to the managed server and returns the reply.
pub fn chat_completion(
    config: &LlamaServerConfig,
    model: &str,
    messages: &[ChatMessage],
) -> Result<ChatCompletionResponse, String> {
    let url = format!("http://127.0.0.1:{}/v1/chat/completions", config.port);
    let payload = serde_json::json!({
        "model": model,
        "messages": messages
            .iter()
            .map(|message| {
                serde_json::json!({ "role": message.role, "content": message.content })
            })
            .collect::<Vec<_>>(),
        "stream": false,
    });
    let response = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(300))
        .build()
        .post(&url)
        .set("Content-Type", "application/json")
        .set("User-Agent", llama_common::http_user_agent::value())
        .set(
            "Authorization",
            &format!("Bearer {}", config.api_key.as_deref().unwrap_or("")),
        )
        .send_json(&payload)
        .map_err(|error| error.to_string())?;

    let status = response.status();
    if !(200..300).contains(&status) {
        let body = response.into_string().unwrap_or_default();
        return Err(format!("chat completion failed: HTTP {status}: {body}"));
    }
    let body = response.into_string().map_err(|error| error.to_string())?;
    serde_json::from_str(&body).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_message_round_trips() {
        let message = ChatMessage {
            role: "user".to_string(),
            content: "Hello".to_string(),
        };
        let json = serde_json::to_string(&message).expect("serialize");
        let parsed: ChatMessage = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, message);
    }

    #[test]
    fn completion_response_parses_a_server_reply() {
        let json = r#"{
            "id": "chatcmpl-1",
            "choices": [
                { "message": { "role": "assistant", "content": "hi there" } }
            ]
        }"#;
        let response: ChatCompletionResponse = serde_json::from_str(json).expect("parse");
        assert_eq!(response.id.as_deref(), Some("chatcmpl-1"));
        assert_eq!(response.choices.len(), 1);
        assert_eq!(response.choices[0].message.content, "hi there");
    }
}
