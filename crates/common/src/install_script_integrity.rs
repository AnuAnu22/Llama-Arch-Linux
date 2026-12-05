//! Provenance policy for the downloaded installer script.
//!
//! The app executes that script (on Windows straight from memory via
//! PowerShell `-EncodedCommand`; on Linux the equivalent shell installer runs
//! from a bounded in-memory copy), so a compromised endpoint, DNS answer, or
//! system-trusted TLS-inspection proxy would otherwise be arbitrary code
//! execution. This module centralizes the checks in one pure, unit-testable
//! place:
//!
//! * the response must be a direct `200` from exactly the pinned HTTPS URL —
//!   redirects are surfaced, not followed;
//! * the body is bounded and its SHA-256 is recorded for audit.
//!
//! There is deliberately no hash pin: the installer is revised independently
//! of the app, so a build-time pin goes stale. The exact-URL, no-redirect,
//! bounded-size policy is the standing gate; the logged hash keeps each
//! install auditable after the fact.

use sha2::{Digest, Sha256};
use url::Url;

/// Why an installer response may be refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallScriptVerdict {
    /// The response is acceptable.
    Ok,
    /// A non-200 response (the server rejected the request).
    HttpError,
    /// A 3xx response — redirects are not followed.
    Redirected,
    /// The response did not come from the pinned HTTPS URL/host/path.
    WrongUri,
    /// The advertised (or actual) body exceeds [`MAX_BYTES`].
    TooLarge,
}

/// The one URL the installer may be fetched from.
pub const EXPECTED_SCRIPT_URL: &str = "https://llama.app/install.ps1";
/// Expected host (case-insensitive).
pub const EXPECTED_HOST: &str = "llama.app";
/// Expected absolute path.
pub const EXPECTED_PATH: &str = "/install.ps1";
/// Hard cap on the downloaded script.
pub const MAX_BYTES: usize = 1024 * 1024;

/// True when the verdict allows the script to run.
pub fn is_ok(verdict: InstallScriptVerdict) -> bool {
    verdict == InstallScriptVerdict::Ok
}

/// Validates a response line for the installer fetch. `final_uri` is the URI
/// the response actually came from (equal to the request URI when redirects
/// are disabled).
pub fn validate_response(
    status_code: u16,
    final_uri: Option<&Url>,
    content_length: Option<u64>,
) -> InstallScriptVerdict {
    if (300..400).contains(&status_code) {
        return InstallScriptVerdict::Redirected;
    }
    if status_code != 200 {
        return InstallScriptVerdict::HttpError;
    }
    let Some(uri) = final_uri else {
        return InstallScriptVerdict::WrongUri;
    };
    if !is_expected_uri(uri) {
        return InstallScriptVerdict::WrongUri;
    }
    if let Some(length) = content_length {
        if length == 0 || length > MAX_BYTES as u64 {
            return InstallScriptVerdict::TooLarge;
        }
    }
    InstallScriptVerdict::Ok
}

/// True only for HTTPS on [`EXPECTED_HOST`] (default port) with exactly
/// [`EXPECTED_PATH`] and no query/fragment.
pub fn is_expected_uri(uri: &Url) -> bool {
    if !uri.scheme().eq_ignore_ascii_case("https") {
        return false;
    }
    if !uri
        .host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case(EXPECTED_HOST))
    {
        return false;
    }
    if uri.port().is_some() {
        return false;
    }
    if uri.query().is_some() || uri.fragment().is_some() {
        return false;
    }
    uri.path() == EXPECTED_PATH
}

/// Lower-case hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Human-readable reason for refusing a script.
pub fn describe(verdict: InstallScriptVerdict) -> &'static str {
    match verdict {
        InstallScriptVerdict::HttpError => "the server returned a non-200 response",
        InstallScriptVerdict::Redirected => {
            "the server redirected the download (redirects are refused)"
        }
        InstallScriptVerdict::WrongUri => "the response did not come from the pinned installer URL",
        InstallScriptVerdict::TooLarge => "the script exceeds the size limit",
        InstallScriptVerdict::Ok => "the response was accepted",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("url")
    }

    #[test]
    fn expected_uri_is_accepted() {
        assert!(is_expected_uri(&url(EXPECTED_SCRIPT_URL)));
    }

    #[test]
    fn wrong_uris_are_rejected() {
        for text in [
            "http://llama.app/install.ps1",
            "https://evil.example/install.ps1",
            "https://llama.app/install.ps1?x=1",
            "https://llama.app/install.ps1#frag",
            "https://llama.app/other.ps1",
            "https://llama.app:8443/install.ps1",
            "https://sub.llama.app/install.ps1",
        ] {
            assert!(!is_expected_uri(&url(text)), "{text}");
        }
    }

    #[test]
    fn redirects_are_refused() {
        for status in [301, 302, 303, 307, 308] {
            assert_eq!(
                validate_response(status, Some(&url(EXPECTED_SCRIPT_URL)), None),
                InstallScriptVerdict::Redirected
            );
        }
    }

    #[test]
    fn non_200_is_an_http_error() {
        for status in [201, 400, 404, 500] {
            assert_eq!(
                validate_response(status, Some(&url(EXPECTED_SCRIPT_URL)), None),
                InstallScriptVerdict::HttpError
            );
        }
    }

    #[test]
    fn wrong_uri_and_missing_uri_are_refused() {
        assert_eq!(
            validate_response(200, None, None),
            InstallScriptVerdict::WrongUri
        );
        assert_eq!(
            validate_response(200, Some(&url("https://evil.example/x")), None),
            InstallScriptVerdict::WrongUri
        );
    }

    #[test]
    fn oversized_and_empty_bodies_are_refused() {
        assert_eq!(
            validate_response(200, Some(&url(EXPECTED_SCRIPT_URL)), Some(0)),
            InstallScriptVerdict::TooLarge
        );
        assert_eq!(
            validate_response(
                200,
                Some(&url(EXPECTED_SCRIPT_URL)),
                Some(MAX_BYTES as u64 + 1)
            ),
            InstallScriptVerdict::TooLarge
        );
    }

    #[test]
    fn a_valid_response_is_ok() {
        assert_eq!(
            validate_response(200, Some(&url(EXPECTED_SCRIPT_URL)), Some(4096)),
            InstallScriptVerdict::Ok
        );
        assert!(is_ok(InstallScriptVerdict::Ok));
        assert!(!is_ok(InstallScriptVerdict::TooLarge));
    }

    #[test]
    fn sha256_is_lowercase_hex() {
        let hash = sha256_hex(b"");
        assert_eq!(
            hash,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert!(hash
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn every_verdict_has_a_description() {
        for verdict in [
            InstallScriptVerdict::Ok,
            InstallScriptVerdict::HttpError,
            InstallScriptVerdict::Redirected,
            InstallScriptVerdict::WrongUri,
            InstallScriptVerdict::TooLarge,
        ] {
            assert!(!describe(verdict).is_empty());
        }
    }
}
