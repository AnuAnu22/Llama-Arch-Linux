//! Progress reporting for a model download.
//!
//! llama.cpp may emit a complete progress map on one SSE event and only the
//! active file on the next; treating each event as a fresh complete map drops
//! every omitted file and makes a multi-GB download appear to restart. The
//! accumulator retains those files, keeps per-file byte counts/totals stable,
//! and carries a high-water fraction for late-discovered sidecars.

use std::collections::BTreeMap;

use serde_json::Value;

/// One progress report for a model download.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDownloadProgress {
    /// Repo id of the model being downloaded.
    pub model: String,
    /// Bytes fetched so far (summed across all files in a multi-file repo).
    pub downloaded_bytes: i64,
    /// Total bytes to fetch; 0 when the server hasn't reported a size yet.
    pub total_bytes: i64,
    /// True, once the download has completed successfully.
    pub done: bool,
    /// True if the download failed.
    pub failed: bool,
    /// Human-readable status / error message, when relevant. On a failure this
    /// carries the raw technical detail verbatim.
    pub message: Option<String>,
    /// HTTP status of a rejected POST, when one was observed.
    pub http_status: Option<u16>,
    /// Runtime type name of a failure that surfaced as an exception.
    pub exception_type: Option<String>,
    /// A stateful aggregate fraction, when supplied by the accumulator. Raw
    /// byte counts remain available for speed/ETA accounting; the override only
    /// prevents the displayed fraction moving backward.
    pub fraction_override: Option<f64>,
}

impl ModelDownloadProgress {
    /// Fraction completed (0..1), or 0 when the total isn't known yet.
    pub fn fraction(&self) -> f64 {
        match self.fraction_override {
            Some(fraction) => fraction.clamp(0.0, 1.0),
            None => {
                if self.total_bytes > 0 {
                    (self.downloaded_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
        }
    }
}

/// Accumulates one download attempt's per-URL SSE events.
///
/// Create a new instance for every download or watch attempt. A deliberate
/// retry therefore starts at zero rather than being hidden by the previous
/// attempt's high-water mark. Per-file counts are also high-water marks within
/// the attempt: transient SSE snapshots cannot move the UI backward.
#[derive(Debug, Default)]
pub struct ModelDownloadProgressAccumulator {
    files: BTreeMap<String, (i64, i64)>,
    fraction: f64,
}

impl ModelDownloadProgressAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Merges one `download_progress` data payload.
    pub fn observe(&mut self, model: &str, data: &Value) -> ModelDownloadProgress {
        if let Some(progress) = data.get("progress").and_then(Value::as_object) {
            for (url, entry) in progress {
                let Some(entry) = entry.as_object() else {
                    continue;
                };

                let previous = self.files.get(url).copied().unwrap_or((0, 0));
                let mut done = previous.0;
                let mut total = previous.1;

                if let Some(reported) = read_non_negative_int64(entry.get("done")) {
                    done = done.max(reported);
                }
                if let Some(reported) = read_non_negative_int64(entry.get("total")) {
                    total = total.max(reported);
                }
                if total > 0 {
                    done = done.min(total);
                }

                self.files.insert(url.clone(), (done, total));
            }
        }

        let mut downloaded: i64 = 0;
        let mut total_bytes: i64 = 0;
        for (done, total) in self.files.values() {
            downloaded = saturating_add(downloaded, *done);
            total_bytes = saturating_add(total_bytes, *total);
        }

        if total_bytes > 0 {
            let observed = (downloaded as f64 / total_bytes as f64).min(1.0);
            self.fraction = self.fraction.max(observed);
        }

        ModelDownloadProgress {
            model: model.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            done: false,
            failed: false,
            message: None,
            http_status: None,
            exception_type: None,
            fraction_override: if total_bytes > 0 {
                Some(self.fraction)
            } else {
                None
            },
        }
    }
}

fn read_non_negative_int64(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    value.as_i64().filter(|value| *value >= 0)
}

fn saturating_add(left: i64, right: i64) -> i64 {
    left.saturating_add(right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fraction_is_zero_without_a_total() {
        let progress = ModelDownloadProgress {
            model: "x".into(),
            downloaded_bytes: 10,
            total_bytes: 0,
            done: false,
            failed: false,
            message: None,
            http_status: None,
            exception_type: None,
            fraction_override: None,
        };
        assert_eq!(progress.fraction(), 0.0);
    }

    #[test]
    fn fraction_uses_the_override_when_present() {
        let progress = ModelDownloadProgress {
            model: "x".into(),
            downloaded_bytes: 10,
            total_bytes: 100,
            done: false,
            failed: false,
            message: None,
            http_status: None,
            exception_type: None,
            fraction_override: Some(0.75),
        };
        assert_eq!(progress.fraction(), 0.75);
    }

    #[test]
    fn accumulates_files_across_partial_events() {
        let mut accumulator = ModelDownloadProgressAccumulator::new();
        let first = accumulator.observe(
            "org/repo",
            &json!({ "progress": {
                "a.gguf": { "done": 10, "total": 100 },
                "b.gguf": { "done": 5, "total": 50 }
            }}),
        );
        assert_eq!(first.downloaded_bytes, 15);
        assert_eq!(first.total_bytes, 150);

        // A later event only mentions the active file; the omitted one is kept.
        let second = accumulator.observe(
            "org/repo",
            &json!({ "progress": { "a.gguf": { "done": 40, "total": 100 } } }),
        );
        assert_eq!(second.downloaded_bytes, 45);
        assert_eq!(second.total_bytes, 150);
    }

    #[test]
    fn per_file_counts_never_move_backward() {
        let mut accumulator = ModelDownloadProgressAccumulator::new();
        accumulator.observe(
            "m",
            &json!({ "progress": { "a": { "done": 80, "total": 100 } } }),
        );
        let progress = accumulator.observe(
            "m",
            &json!({ "progress": { "a": { "done": 20, "total": 100 } } }),
        );
        assert_eq!(progress.downloaded_bytes, 80);
    }

    #[test]
    fn fraction_never_moves_backward_when_a_file_is_discovered() {
        let mut accumulator = ModelDownloadProgressAccumulator::new();
        let first = accumulator.observe(
            "m",
            &json!({ "progress": { "a": { "done": 90, "total": 100 } } }),
        );
        assert!((first.fraction_override.unwrap() - 0.9).abs() < 1e-9);

        let second = accumulator.observe(
            "m",
            &json!({ "progress": {
                "a": { "done": 90, "total": 100 },
                "b": { "done": 0, "total": 100 }
            }}),
        );
        assert!((second.fraction_override.unwrap() - 0.9).abs() < 1e-9);
    }

    #[test]
    fn ignores_negative_and_non_numeric_values() {
        let mut accumulator = ModelDownloadProgressAccumulator::new();
        let progress = accumulator.observe(
            "m",
            &json!({ "progress": { "a": { "done": -5, "total": "x" } } }),
        );
        assert_eq!(progress.downloaded_bytes, 0);
        assert_eq!(progress.total_bytes, 0);
        assert!(progress.fraction_override.is_none());
    }

    #[test]
    fn ignores_malformed_payloads() {
        let mut accumulator = ModelDownloadProgressAccumulator::new();
        for payload in [
            json!({}),
            json!({ "progress": 1 }),
            json!({ "progress": { "a": 2 } }),
        ] {
            let progress = accumulator.observe("m", &payload);
            assert_eq!(progress.downloaded_bytes, 0);
        }
    }

    #[test]
    fn done_is_clamped_to_total() {
        let mut accumulator = ModelDownloadProgressAccumulator::new();
        let progress = accumulator.observe(
            "m",
            &json!({ "progress": { "a": { "done": 150, "total": 100 } } }),
        );
        assert_eq!(progress.downloaded_bytes, 100);
    }
}
