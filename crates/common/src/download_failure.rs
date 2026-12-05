//! Pure, total classifier mapping a download failure's raw inputs into an
//! actionable category, a short user-facing headline, actionable guidance, and
//! the original technical detail (preserved verbatim).
//!
//! Kept dependency-free and side-effect-free so it is unit-testable and can
//! never throw into the download path: every input is optional, and a
//! classification problem must never mask the original failure.

use crate::paths;

/// The actionable bucket a download failure falls into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadFailureKind {
    /// Authentication/authorization problem (HTTP 401/403, or a
    /// "gated"/"forbidden"/"unauthorized" message).
    Gated,
    /// The model/repo doesn't exist (HTTP 404 or "not found").
    NotFound,
    /// The model cache drive ran out of space (ENOSPC / "no space left").
    DiskFull,
    /// The connection dropped before the download finished.
    ConnectionLost,
    /// The llama.cpp server isn't running.
    ServerNotRunning,
    /// The server rejected the request for another reason (other 4xx).
    RequestRejected,
    /// Anything else — the raw detail + app log remain the fallback.
    Unknown,
}

/// A classified download failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadFailure {
    pub kind: DownloadFailureKind,
    pub headline: String,
    pub guidance: String,
    pub raw_detail: Option<String>,
}

const DISK_FULL_PATTERNS: &[&str] = &[
    "no space left",
    "not enough space",
    "insufficient space",
    "disk full",
    "enospc",
];

const CONNECTION_LOST_PATTERNS: &[&str] = &[
    "connection reset",
    "connection refused",
    "broken pipe",
    "response ended prematurely",
    "error occurred while sending",
    "forcibly closed",
    "httplib failed",
    "cannot make get request",
    "aborted",
];

const GATED_PATTERNS: &[&str] = &[
    "get failed (401",
    "get failed (403",
    "status code: 401",
    "status code: 403",
    "unauthorized",
    "forbidden",
    "gated",
    "logged in",
];

const NOT_FOUND_PATTERNS: &[&str] = &[
    "get failed (404",
    "status code: 404",
    "not found",
    "does not exist",
];

const SERVER_NOT_RUNNING_PATTERNS: &[&str] = &["server is not running"];

/// Classifies a download failure. All inputs are optional. Never throws.
pub fn classify(
    http_status: Option<u16>,
    detail: Option<&str>,
    exception_type: Option<&str>,
) -> DownloadFailure {
    let raw_detail = detail
        .filter(|text| !text.trim().is_empty())
        .map(ToOwned::to_owned);

    // 1-2. A definitive HTTP status from the POST rejection is the strongest
    // signal.
    if matches!(http_status, Some(401) | Some(403)) {
        return create(DownloadFailureKind::Gated, raw_detail);
    }
    if http_status == Some(404) {
        return create(DownloadFailureKind::NotFound, raw_detail);
    }

    // 3. Message patterns run before the remaining status buckets so the common
    // llama.cpp wire shape (a 500 wrapper around a "GET failed (401): ..." HF
    // text) still classifies as Gated.
    if matches_any(detail, DISK_FULL_PATTERNS) {
        return create(DownloadFailureKind::DiskFull, raw_detail);
    }
    if matches_any(detail, CONNECTION_LOST_PATTERNS)
        || is_exception(exception_type, "SocketException")
    {
        return create(DownloadFailureKind::ConnectionLost, raw_detail);
    }
    if matches_any(detail, GATED_PATTERNS) {
        return create(DownloadFailureKind::Gated, raw_detail);
    }
    if matches_any(detail, NOT_FOUND_PATTERNS) {
        return create(DownloadFailureKind::NotFound, raw_detail);
    }
    if matches_any(detail, SERVER_NOT_RUNNING_PATTERNS) {
        return create(DownloadFailureKind::ServerNotRunning, raw_detail);
    }

    // 4. Other client errors → the server rejected the request.
    if let Some(status) = http_status {
        if (400..500).contains(&status) {
            return create(DownloadFailureKind::RequestRejected, raw_detail);
        }
    }

    // 5. A transport exception with no other clue → connection lost.
    if is_exception(exception_type, "HttpRequestException") {
        return create(DownloadFailureKind::ConnectionLost, raw_detail);
    }

    // 6. Fallback — the raw detail + app log carry the diagnosis.
    create(DownloadFailureKind::Unknown, raw_detail)
}

fn matches_any(detail: Option<&str>, patterns: &[&str]) -> bool {
    let Some(detail) = detail else {
        return false;
    };
    if detail.is_empty() {
        return false;
    }
    let lowered = detail.to_lowercase();
    patterns.iter().any(|pattern| lowered.contains(pattern))
}

fn is_exception(exception_type: Option<&str>, name: &str) -> bool {
    exception_type.is_some_and(|value| value.eq_ignore_ascii_case(name))
}

fn create(kind: DownloadFailureKind, raw_detail: Option<String>) -> DownloadFailure {
    let (headline, guidance) = match kind {
        DownloadFailureKind::Gated => (
            "This model needs permission to download.",
            "Add your Hugging Face access token in Settings — only needed for private or gated repos.".to_string(),
        ),
        DownloadFailureKind::NotFound => (
            "The model wasn't found on Hugging Face.",
            "Check the model and quant, or try a different one.".to_string(),
        ),
        DownloadFailureKind::DiskFull => (
            "Not enough disk space to download the model.",
            "Free up space on the model cache drive and retry.".to_string(),
        ),
        DownloadFailureKind::ConnectionLost => (
            "The connection dropped during the download.",
            "Check that the llama.cpp server is still running, then retry.".to_string(),
        ),
        DownloadFailureKind::ServerNotRunning => (
            "The llama.cpp server isn't running.",
            "Start the server and retry the download.".to_string(),
        ),
        DownloadFailureKind::RequestRejected => (
            "The server rejected the download request.",
            "Check the app log for the server's response, then retry.".to_string(),
        ),
        DownloadFailureKind::Unknown => (
            "The download failed for an unknown reason.",
            format!("Check the app log for details ({}).", paths::log_dir().display()),
        ),
    };

    DownloadFailure {
        kind,
        headline: headline.to_string(),
        guidance,
        raw_detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(
        status: Option<u16>,
        detail: Option<&str>,
        exception: Option<&str>,
    ) -> DownloadFailureKind {
        classify(status, detail, exception).kind
    }

    #[test]
    fn auth_status_maps_to_gated() {
        assert_eq!(kind(Some(401), None, None), DownloadFailureKind::Gated);
        assert_eq!(kind(Some(403), None, None), DownloadFailureKind::Gated);
    }

    #[test]
    fn not_found_status_maps_to_not_found() {
        assert_eq!(kind(Some(404), None, None), DownloadFailureKind::NotFound);
    }

    #[test]
    fn other_4xx_status_maps_to_request_rejected() {
        assert_eq!(
            kind(Some(400), None, None),
            DownloadFailureKind::RequestRejected
        );
    }

    #[test]
    fn patternless_5xx_status_maps_to_unknown() {
        assert_eq!(kind(Some(500), None, None), DownloadFailureKind::Unknown);
    }

    #[test]
    fn no_input_maps_to_unknown_with_no_raw_detail() {
        let failure = classify(None, None, None);
        assert_eq!(failure.kind, DownloadFailureKind::Unknown);
        assert!(failure.raw_detail.is_none());
        assert!(!failure.headline.trim().is_empty());
        assert!(!failure.guidance.trim().is_empty());
    }

    #[test]
    fn gated_text_wins_over_a_5xx_wrapper() {
        let detail = "GET failed (401): {\"error\":\"Repository Gated\"}";
        let failure = classify(Some(500), Some(detail), None);
        assert_eq!(failure.kind, DownloadFailureKind::Gated);
        assert_eq!(failure.raw_detail.as_deref(), Some(detail));
    }

    #[test]
    fn not_found_text_wins_over_a_5xx_wrapper() {
        assert_eq!(
            kind(Some(500), Some("GET failed (404): not found"), None),
            DownloadFailureKind::NotFound
        );
    }

    #[test]
    fn disk_full_wording_maps_to_disk_full() {
        for detail in [
            "no space left on device",
            "Error writing file: not enough space",
            "ENOSPC: failed to write",
            "Disk full while writing",
        ] {
            assert_eq!(
                kind(None, Some(detail), None),
                DownloadFailureKind::DiskFull,
                "{detail}"
            );
        }
    }

    #[test]
    fn connection_wording_maps_to_connection_lost() {
        for detail in [
            "HTTPLIB failed: Connection reset by peer",
            "error: cannot make GET request",
            "The response ended prematurely",
            "An error occurred while sending the request",
            "Operation aborted",
        ] {
            assert_eq!(
                kind(None, Some(detail), None),
                DownloadFailureKind::ConnectionLost,
                "{detail}"
            );
        }
    }

    #[test]
    fn gated_wording_maps_to_gated() {
        for detail in [
            "GET failed (401): invalid token",
            "401 Unauthorized",
            "403 Forbidden",
            "Repository is Gated",
            "You are not logged in",
            "Download 'https://huggingface.co/x/y' failed with status code: 401",
        ] {
            assert_eq!(
                kind(None, Some(detail), None),
                DownloadFailureKind::Gated,
                "{detail}"
            );
        }
    }

    #[test]
    fn not_found_wording_maps_to_not_found() {
        for detail in [
            "Download 'https://huggingface.co/x/y' failed with status code: 404",
            "Repository not found",
            "model does not exist",
            "GET failed (404): nope",
        ] {
            assert_eq!(
                kind(None, Some(detail), None),
                DownloadFailureKind::NotFound,
                "{detail}"
            );
        }
    }

    #[test]
    fn server_not_running_wording_maps_to_server_not_running() {
        assert_eq!(
            kind(None, Some("Server is not running"), None),
            DownloadFailureKind::ServerNotRunning
        );
    }

    #[test]
    fn socket_exception_alone_maps_to_connection_lost() {
        assert_eq!(
            kind(None, None, Some("SocketException")),
            DownloadFailureKind::ConnectionLost
        );
    }

    #[test]
    fn http_request_exception_alone_maps_to_connection_lost() {
        assert_eq!(
            kind(None, None, Some("HttpRequestException")),
            DownloadFailureKind::ConnectionLost
        );
    }

    #[test]
    fn exception_type_is_case_insensitive() {
        assert_eq!(
            kind(None, None, Some("socketexception")),
            DownloadFailureKind::ConnectionLost
        );
    }

    #[test]
    fn unknown_fallback_carries_the_raw_detail_verbatim() {
        let detail = "some totally unmapped server text: 0x8000_1234";
        let failure = classify(Some(500), Some(detail), Some("InvalidOperationException"));
        assert_eq!(failure.kind, DownloadFailureKind::Unknown);
        assert_eq!(failure.raw_detail.as_deref(), Some(detail));
        assert!(!failure.headline.trim().is_empty());
        assert!(!failure.guidance.trim().is_empty());
    }

    #[test]
    fn every_kind_has_headline_and_guidance() {
        let cases = [
            (Some(401), None, None, DownloadFailureKind::Gated),
            (Some(404), None, None, DownloadFailureKind::NotFound),
            (
                None,
                Some("no space left on device"),
                None,
                DownloadFailureKind::DiskFull,
            ),
            (
                None,
                None,
                Some("SocketException"),
                DownloadFailureKind::ConnectionLost,
            ),
            (
                None,
                Some("Server is not running"),
                None,
                DownloadFailureKind::ServerNotRunning,
            ),
            (Some(400), None, None, DownloadFailureKind::RequestRejected),
            (None, None, None, DownloadFailureKind::Unknown),
        ];
        for (status, detail, exception, expected) in cases {
            let failure = classify(status, detail, exception);
            assert_eq!(failure.kind, expected);
            assert!(!failure.headline.trim().is_empty());
            assert!(!failure.guidance.trim().is_empty());
        }
    }

    #[test]
    fn blank_or_null_detail_never_yields_raw_detail() {
        for detail in [None, Some(""), Some("   "), Some("\n\t")] {
            assert!(classify(None, detail, None).raw_detail.is_none());
        }
    }

    #[test]
    fn very_large_detail_is_preserved_verbatim() {
        let detail = "x".repeat(500_000);
        let failure = classify(Some(500), Some(&detail), None);
        assert_eq!(failure.raw_detail.as_deref(), Some(detail.as_str()));
    }

    #[test]
    fn detail_is_preserved_verbatim_without_trimming() {
        let detail = "  GET failed (401): token  ";
        let failure = classify(None, Some(detail), None);
        assert_eq!(failure.raw_detail.as_deref(), Some(detail));
    }
}
