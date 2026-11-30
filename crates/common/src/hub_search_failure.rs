//! Pure, total classifier mapping a Hub search failure's raw inputs into an
//! actionable headline and guidance.
//!
//! Kept dependency-free and side-effect-free so it is unit-testable and can
//! never throw into the search path: every input is optional, the token flag is
//! a plain input (this crate never reads settings), and even malformed input
//! yields the generic fallback.

/// The actionable bucket a Hub search failure falls into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubSearchFailureKind {
    /// The Hub rate-limited the search (HTTP 429).
    RateLimited,
    /// The configured token was rejected (HTTP 401/403) while a token is set.
    InvalidToken,
    /// The Hub could not be reached (connection/timeout).
    Network,
    /// Anything else — the app log remains the fallback.
    Unknown,
}

/// A classified Hub search failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubSearchFailure {
    pub kind: HubSearchFailureKind,
    pub headline: String,
    pub guidance: String,
}

impl HubSearchFailure {
    /// Composing headline and guidance with one space reconstitutes the full
    /// status-line sentence.
    pub fn text(&self) -> String {
        format!("{} {}", self.headline, self.guidance)
    }
}

/// Classifies a Hub search failure. All inputs are optional; never throws.
pub fn classify(
    http_status: Option<i32>,
    exception_type: Option<&str>,
    token_configured: bool,
) -> HubSearchFailure {
    // A status is the strongest signal and is checked before the exception
    // type: a typed search exception is itself an HTTP exception, but its
    // status is far more specific.
    if http_status == Some(429) {
        return create(HubSearchFailureKind::RateLimited);
    }

    if matches!(http_status, Some(401) | Some(403)) {
        // Token guidance only makes sense when a token is configured; an
        // anonymous 401/403 is anomalous → the generic fallback.
        return create(if token_configured {
            HubSearchFailureKind::InvalidToken
        } else {
            HubSearchFailureKind::Unknown
        });
    }

    // Any other parseable status (e.g. 500) is a server-side failure we can't
    // act on specifically.
    if http_status.is_some() {
        return create(HubSearchFailureKind::Unknown);
    }

    if is_exception(exception_type, "HttpRequestException")
        || is_exception(exception_type, "TaskCanceledException")
        || is_exception(exception_type, "TimeoutException")
    {
        return create(HubSearchFailureKind::Network);
    }

    create(HubSearchFailureKind::Unknown)
}

fn is_exception(exception_type: Option<&str>, name: &str) -> bool {
    exception_type.is_some_and(|value| value.eq_ignore_ascii_case(name))
}

fn create(kind: HubSearchFailureKind) -> HubSearchFailure {
    let (headline, guidance) = match kind {
        HubSearchFailureKind::RateLimited => (
            "Searches are rate-limited without an account.",
            "Add a Hugging Face token in Settings to lift the limits.",
        ),
        HubSearchFailureKind::InvalidToken => (
            "The configured Hugging Face token looks invalid.",
            "Update or remove it in Settings.",
        ),
        HubSearchFailureKind::Network => (
            "Couldn't reach Hugging Face.",
            "Check your connection and try again.",
        ),
        HubSearchFailureKind::Unknown => ("Search failed.", "Try again."),
    };

    HubSearchFailure {
        kind,
        headline: headline.to_string(),
        guidance: guidance.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limited_status_classifies_as_rate_limited() {
        for token_configured in [true, false] {
            let failure = classify(Some(429), None, token_configured);
            assert_eq!(failure.kind, HubSearchFailureKind::RateLimited);
            assert!(failure.headline.to_lowercase().contains("rate-limited"));
            assert!(failure.guidance.to_lowercase().contains("token"));
            assert!(failure.guidance.contains("Settings"));
        }
    }

    #[test]
    fn auth_status_with_token_configured_classifies_as_invalid_token() {
        for status in [401, 403] {
            let failure = classify(Some(status), None, true);
            assert_eq!(failure.kind, HubSearchFailureKind::InvalidToken);
            assert!(failure.headline.to_lowercase().contains("token"));
            assert!(failure.headline.to_lowercase().contains("invalid"));
            assert!(failure.guidance.contains("Settings"));
        }
    }

    #[test]
    fn auth_status_without_token_does_not_show_token_guidance() {
        for status in [401, 403] {
            let failure = classify(Some(status), None, false);
            assert_eq!(failure.kind, HubSearchFailureKind::Unknown);
            assert_eq!(failure.text(), "Search failed. Try again.");
            assert!(!failure.text().to_lowercase().contains("token"));
        }
    }

    #[test]
    fn other_statuses_classify_as_unknown() {
        for (status, token_configured) in [(500, true), (500, false), (404, true), (503, false)] {
            let failure = classify(Some(status), None, token_configured);
            assert_eq!(failure.kind, HubSearchFailureKind::Unknown);
            assert_eq!(failure.text(), "Search failed. Try again.");
        }
    }

    #[test]
    fn transport_exception_types_keep_the_frozen_network_wording() {
        for exception_type in [
            "HttpRequestException",
            "TaskCanceledException",
            "TimeoutException",
            "HTTPREQUESTEXCEPTION",
        ] {
            let failure = classify(None, Some(exception_type), false);
            assert_eq!(failure.kind, HubSearchFailureKind::Network);
            assert_eq!(
                failure.text(),
                "Couldn't reach Hugging Face. Check your connection and try again."
            );
        }
    }

    #[test]
    fn unrecognized_failures_keep_the_frozen_unknown_wording() {
        for (status, exception_type) in [
            (None, None),
            (None, Some("SocketException")),
            (None, Some("SomeWeirdException")),
        ] {
            let failure = classify(status, exception_type, true);
            assert_eq!(failure.kind, HubSearchFailureKind::Unknown);
            assert_eq!(failure.text(), "Search failed. Try again.");
        }
    }

    #[test]
    fn classifier_is_total_over_a_matrix_of_garbage_inputs() {
        let statuses = [
            None,
            Some(-1),
            Some(0),
            Some(200),
            Some(429),
            Some(401),
            Some(403),
            Some(404),
            Some(500),
            Some(599),
            Some(i32::MAX),
        ];
        let exception_types = [
            None,
            Some(""),
            Some("HttpRequestException"),
            Some("TaskCanceledException"),
            Some("TimeoutException"),
            Some("SocketException"),
            Some("  "),
            Some("\0"),
            Some("nonsense"),
        ];

        for status in statuses {
            for exception_type in exception_types {
                for token_configured in [true, false] {
                    let failure = classify(status, exception_type, token_configured);
                    assert!(!failure.headline.trim().is_empty());
                    assert!(!failure.guidance.trim().is_empty());
                    if status == Some(429) {
                        assert_eq!(failure.kind, HubSearchFailureKind::RateLimited);
                    }
                }
            }
        }
    }
}
