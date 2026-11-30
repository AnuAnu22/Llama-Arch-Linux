//! The single HTTP User-Agent every HTTP client the app creates must reuse:
//! `llama-linux/<version> (<kernel>; <arch>)` — the Linux analogue of the
//! Windows app's `llama-win/...` token, so backends (Hugging Face Hub, GitHub
//! releases, the local llama-server) can tell our traffic apart from curl,
//! browsers, and other llama.cpp tooling, and see which app version, kernel,
//! and machine architecture it came from. This is the only usage signal the
//! app sends: there is no telemetry.

use std::sync::OnceLock;

/// The application version baked in at build time.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The User-Agent header value, e.g. `llama-linux/0.1.0 (6.12.0; x86_64)`.
pub fn value() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED.get_or_init(|| {
        format!(
            "llama-linux/{} ({}; {})",
            VERSION,
            kernel_release(),
            std::env::consts::ARCH
        )
    })
}

/// The running kernel release, or `unknown` when it cannot be read.
fn kernel_release() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_has_the_expected_shape() {
        let ua = value();
        assert!(ua.starts_with("llama-linux/"), "{ua}");
        assert!(ua.contains('('), "{ua}");
        assert!(ua.contains(';'), "{ua}");
        assert!(ua.ends_with(')'), "{ua}");
    }

    #[test]
    fn value_is_stable_across_calls() {
        assert_eq!(value(), value());
    }

    #[test]
    fn kernel_release_is_never_blank() {
        assert!(!kernel_release().trim().is_empty());
    }
}
