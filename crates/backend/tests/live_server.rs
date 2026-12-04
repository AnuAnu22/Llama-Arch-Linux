//! Live lifecycle test for the managed llama server.
//!
//! Ignored by default because it starts a real `llama serve` process. Run it
//! with a model available:
//!
//! ```sh
//! LLAMA_BIN=$(command -v llama) LLAMA_TEST_MODEL=/path/to/model.gguf \
//!     cargo test -p llama-backend --test live_server -- --ignored --nocapture
//! ```

use std::time::Duration;

use llama_backend::{LlamaServer, LlamaServerConfig, ServerStatus};

const TEST_PORT: u16 = 19_931;

fn config() -> LlamaServerConfig {
    let binary = std::env::var_os("LLAMA_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "llama".into());
    LlamaServerConfig {
        binary,
        model: std::env::var_os("LLAMA_TEST_MODEL").map(std::path::PathBuf::from),
        port: TEST_PORT,
        host: "127.0.0.1".to_string(),
        api_key: None,
        preset_file: None,
        custom_args: vec![
            "--no-webui".to_string(),
            "--ctx-size".to_string(),
            "512".to_string(),
        ],
        draft_kind: None,
        cache_type_k: "f16".to_string(),
        cache_type_v: "f16".to_string(),
        idle_unload_seconds: -1,
        max_loaded_models: 0,
        models_dir: None,
        cache_directory: None,
    }
}

#[test]
#[ignore = "spawns a real llama server; run with --ignored"]
fn spawns_health_checks_and_stops_a_real_server() {
    let mut server = LlamaServer::new(config());
    assert_eq!(server.status(), ServerStatus::Stopped);

    server.spawn().expect("spawn llama server");
    let started = std::time::Instant::now();
    let healthy = server.wait_for_health(Duration::from_secs(120));
    if !healthy {
        let tail = server.failure_tail(30);
        server.stop();
        panic!("server never became healthy after {started:?}: {tail:#?}");
    }
    assert_eq!(server.status(), ServerStatus::Running);
    assert!(
        !server.failure_tail(200).is_empty(),
        "server output should be captured"
    );

    assert!(server.stop(), "stop should report an owned process");
    assert_eq!(server.status(), ServerStatus::Stopped);
    assert!(!llama_backend::server_is_alive(TEST_PORT));
}
