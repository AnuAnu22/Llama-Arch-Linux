//! Navigation policy for the chat WebView.
//!
//! The window is chromeless with no address bar, so a page that navigates (or
//! is redirected) off the local llama server would be rendered with the app's
//! visual authority and the user could not tell. Only the running server's own
//! origin may display inside the view; anything else is cancelled, and new
//! windows are handed to the system browser — and only for plain http(s).

use url::Url;

/// True when `uri` is a document on the local llama server: plain http, the
/// exact connect host, and the exact port.
pub fn is_server_origin(uri: Option<&Url>, host: &str, port: u16) -> bool {
    let Some(uri) = uri else {
        return false;
    };
    if !uri.scheme().eq_ignore_ascii_case("http") {
        return false;
    }
    if !uri
        .host_str()
        .is_some_and(|value| value.eq_ignore_ascii_case(host))
    {
        return false;
    }
    uri.port_or_known_default() == Some(port)
}

/// True when `uri` may be handed to the system browser from a new-window
/// request: absolute http(s) only — anything else (`file:`, custom schemes)
/// is dropped.
pub fn is_openable_external(uri: Option<&Url>) -> bool {
    uri.is_some_and(|uri| {
        uri.scheme().eq_ignore_ascii_case("http") || uri.scheme().eq_ignore_ascii_case("https")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("url")
    }

    #[test]
    fn server_origin_matches_exact_host_and_port() {
        assert!(is_server_origin(
            Some(&url("http://127.0.0.1:9931/")),
            "127.0.0.1",
            9931
        ));
        assert!(is_server_origin(
            Some(&url("http://localhost:9931/chat")),
            "localhost",
            9931
        ));
    }

    #[test]
    fn server_origin_rejects_other_ports_hosts_and_schemes() {
        assert!(!is_server_origin(
            Some(&url("http://127.0.0.1:9932/")),
            "127.0.0.1",
            9931
        ));
        assert!(!is_server_origin(
            Some(&url("http://evil.example:9931/")),
            "127.0.0.1",
            9931
        ));
        assert!(!is_server_origin(
            Some(&url("https://127.0.0.1:9931/")),
            "127.0.0.1",
            9931
        ));
        assert!(!is_server_origin(None, "127.0.0.1", 9931));
    }

    #[test]
    fn default_port_is_recognized() {
        assert!(is_server_origin(
            Some(&url("http://127.0.0.1/")),
            "127.0.0.1",
            80
        ));
    }

    #[test]
    fn external_navigation_allows_only_http_and_https() {
        assert!(is_openable_external(Some(&url("https://example.com"))));
        assert!(is_openable_external(Some(&url("http://example.com"))));
        assert!(!is_openable_external(Some(&url("file:///etc/passwd"))));
        assert!(!is_openable_external(Some(&url("javascript:alert(1)"))));
        assert!(!is_openable_external(None));
    }
}
