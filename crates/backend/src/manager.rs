//! Application-level manager that owns the managed server lifecycle.

use std::time::Duration;

use crate::client::chat_completion;
use crate::client::ChatCompletionResponse;
use crate::client::ChatMessage;
use crate::download::DownloadHandle;
use crate::models::{self, ServerModel};
use crate::LlamaServer;
use crate::LlamaServerConfig;
use crate::ServerStatus;

/// How long `start` waits for a freshly spawned server to become healthy.
pub const START_TIMEOUT: Duration = Duration::from_secs(30);

/// Owns the managed llama server: adopt-or-spawn at startup, status, stop,
/// and chat entry points.
#[derive(Debug)]
pub struct LlamaManager {
    server: LlamaServer,
}

impl LlamaManager {
    pub fn new(config: LlamaServerConfig) -> Self {
        Self {
            server: LlamaServer::new(config),
        }
    }

    pub fn server(&self) -> &LlamaServer {
        &self.server
    }

    pub fn config(&self) -> &LlamaServerConfig {
        self.server.config()
    }

    /// Starts the managed server: adopts a running instance when one is
    /// present, otherwise spawns a fresh one and waits for health.
    pub fn start(&mut self) -> Result<ServerStatus, String> {
        if self.server.adopt() {
            return Ok(self.server.status());
        }
        let attempt = self.server.spawn().map_err(|error| error.to_string());
        if let Err(error) = attempt {
            return Err(format!("failed to spawn llama server: {error}"));
        }
        if self.server.wait_for_health(START_TIMEOUT) {
            return Ok(ServerStatus::Running);
        }
        let tail = self.server.failure_tail(20);
        self.server.stop();
        let reason = if tail.is_empty() {
            "no output captured".to_string()
        } else {
            tail.join(" | ")
        };
        Err(format!("llama server did not become healthy: {reason}"))
    }

    /// The current status of the managed server.
    pub fn status(&self) -> ServerStatus {
        self.server.status()
    }

    /// Stops the managed server. Returns whether a process was owned.
    pub fn stop(&mut self) -> bool {
        self.server.stop()
    }

    /// Restarts the server with a new configuration.
    pub fn restart(&mut self, config: LlamaServerConfig) -> Result<ServerStatus, String> {
        self.server
            .restart(config)
            .map_err(|error| format!("failed to spawn llama server: {error}"))?;
        if self.server.wait_for_health(START_TIMEOUT) {
            Ok(ServerStatus::Running)
        } else {
            Err("llama server did not become healthy after restart".to_string())
        }
    }

    /// The most recent captured output lines, newest first.
    pub fn failure_tail(&self, max_lines: usize) -> Vec<String> {
        self.server.failure_tail(max_lines)
    }

    /// The server's model list (`GET /models`).
    pub fn models(&self) -> Result<Vec<ServerModel>, String> {
        models::list_models(self.server.config(), false)
    }

    /// Re-reads presets and returns the server's model list
    /// (`GET /models?reload=1`).
    pub fn reload_models(&self) -> Result<Vec<ServerModel>, String> {
        models::list_models(self.server.config(), true)
    }

    /// Loads a model (downloading it first when it is not in the cache).
    pub fn load_model(
        &mut self,
        model_id: &str,
        context_length: Option<i64>,
    ) -> Result<(), String> {
        if self.status() != ServerStatus::Running {
            return Err("llama server is not running".to_string());
        }
        models::load_model(self.server.config(), model_id, context_length)
    }

    /// Unloads a model from memory.
    pub fn unload_model(&mut self, model_id: &str) -> Result<(), String> {
        if self.status() != ServerStatus::Running {
            return Err("llama server is not running".to_string());
        }
        models::unload_model(self.server.config(), model_id)
    }

    /// Deletes a cached model and its files.
    pub fn delete_model(&mut self, model_id: &str) -> Result<(), String> {
        if self.status() != ServerStatus::Running {
            return Err("llama server is not running".to_string());
        }
        models::delete_model(self.server.config(), model_id)
    }

    /// Starts a model download and returns a pollable handle.
    pub fn start_download(&self, model_id: &str) -> DownloadHandle {
        DownloadHandle::start(self.server.config().clone(), model_id)
    }

    /// Sends a chat completion through the managed server.
    pub fn chat(
        &mut self,
        model: &str,
        messages: &[ChatMessage],
    ) -> Result<ChatCompletionResponse, String> {
        if self.status() != ServerStatus::Running {
            return Err("llama server is not running".to_string());
        }
        chat_completion(self.server.config(), model, messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_starts_as_stopped_without_a_server() {
        let mut manager = LlamaManager::new(LlamaServerConfig::default());
        assert_eq!(manager.status(), ServerStatus::Stopped);
        assert!(!manager.stop());
        assert_eq!(manager.status(), ServerStatus::Stopped);
    }

    #[test]
    fn manager_refuses_chat_while_stopped() {
        let mut manager = LlamaManager::new(LlamaServerConfig::default());
        let result = manager.chat(
            "org/model:Q4_K_M",
            &[ChatMessage {
                role: "user".to_string(),
                content: "hi".to_string(),
            }],
        );
        assert!(result.is_err());
    }
}
