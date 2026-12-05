//! Checks whether a newer Llama release exists on GitHub by querying the
//! releases API for the latest non-prerelease, non-draft release and comparing
//! its tag against the running app version.
//!
//! The result is cached in memory for an hour so the UI (whose window may be
//! rebuilt on each open) doesn't hammer the API — GitHub rate-limits anonymous
//! requests. Every failure (network, JSON, unparsable tag, …) yields `None`
//! and logs a warning: the update banner is a best-effort decoration and must
//! never fault the app.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;
use url::Url;

use crate::http_user_agent;
use crate::log;

/// A newer application release found on GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdate {
    /// The release tag as published (e.g. `v0.11.0`).
    pub tag: String,
    /// The release page URL.
    pub release_page_url: Url,
}

const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/ggml-org/llama-windows/releases/latest";
const CACHE_TTL: Duration = Duration::from_secs(60 * 60);

struct Cache {
    update: Option<AppUpdate>,
    has_result: bool,
    cached_at: Instant,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// A parsed release, reduced to the fields the check needs.
#[derive(Debug, Clone, Deserialize)]
pub struct LatestRelease {
    #[serde(default)]
    pub tag_name: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
}

/// A numeric version comparable across 3-part tags and 4-part build versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: i64,
    pub minor: i64,
    pub build: i64,
    pub revision: i64,
}

impl Version {
    /// Parses a dotted numeric version with 1–4 components.
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.split('.').collect();
        if parts.is_empty() || parts.len() > 4 {
            return None;
        }
        let mut numbers = [0i64; 4];
        for (index, part) in parts.iter().enumerate() {
            if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            numbers[index] = part.parse().ok()?;
        }
        Some(Self {
            major: numbers[0],
            minor: numbers[1],
            build: numbers[2],
            revision: numbers[3],
        })
    }
}

/// Returns an [`AppUpdate`] when the latest GitHub release is newer than
/// `current`, otherwise `None` (up to date, or the check failed).
pub fn get_latest_update(current: Version) -> Option<AppUpdate> {
    if let Some(cached) = cached_result() {
        return cached;
    }

    let update = match fetch_latest_release() {
        Ok(release) => evaluate(&release, current),
        Err(error) => {
            log::warn(format!(
                "app update check failed; banner stays hidden: {error}"
            ));
            return None;
        }
    };

    store_result(update.clone());
    match &update {
        Some(found) => log::info(format!(
            "app update available: {} (running {:?}) → {}",
            found.tag, current, found.release_page_url
        )),
        None => log::info(format!("app is up to date (running {:?})", current)),
    }
    update
}

fn fetch_latest_release() -> Result<LatestRelease, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(15))
        .build();

    let response = agent
        .get(LATEST_RELEASE_URL)
        .set("User-Agent", http_user_agent::value())
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| error.to_string())?;

    let body = response.into_string().map_err(|error| error.to_string())?;
    serde_json::from_str(&body).map_err(|error| error.to_string())
}

/// Maps a parsed release to an [`AppUpdate`] — `None` when the payload is
/// incomplete or its tag isn't newer than `current`.
pub fn evaluate(release: &LatestRelease, current: Version) -> Option<AppUpdate> {
    // /releases/latest already excludes these, but trust nothing.
    if release.prerelease || release.draft {
        return None;
    }
    let tag = release
        .tag_name
        .as_deref()
        .filter(|tag| !tag.trim().is_empty())?;
    let page = release
        .html_url
        .as_deref()
        .and_then(|url| Url::parse(url).ok())
        .filter(is_trusted_release_page)?;

    let latest = parse_tag_version(tag)?;
    if latest <= current {
        return None;
    }

    Some(AppUpdate {
        tag: tag.trim().to_string(),
        release_page_url: page,
    })
}

/// The release page is handed to a hyperlink (system browser), so it is
/// treated as untrusted input even though the GitHub API generates it: HTTPS
/// on `github.com` only — a crafted `html_url` must not launch an arbitrary
/// scheme handler or send the user off-site.
pub fn is_trusted_release_page(url: &Url) -> bool {
    if !url.scheme().eq_ignore_ascii_case("https") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    host.eq_ignore_ascii_case("github.com") || host.to_ascii_lowercase().ends_with(".github.com")
}

/// Parses a release tag like `v0.11.0` (leading v optional). Prerelease or
/// decorated tags (`v0.11.0-beta`, `release-2`) intentionally yield `None`.
pub fn parse_tag_version(tag: &str) -> Option<Version> {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']);
    Version::parse(trimmed)
}

/// True when `latest` is strictly newer than `current`.
pub fn is_newer(latest: Version, current: Version) -> bool {
    latest > current
}

fn cached_result() -> Option<Option<AppUpdate>> {
    let guard = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    let cache = guard.as_ref()?;
    if cache.has_result && cache.cached_at.elapsed() < CACHE_TTL {
        Some(cache.update.clone())
    } else {
        None
    }
}

fn store_result(update: Option<AppUpdate>) {
    let mut guard = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    *guard = Some(Cache {
        update,
        has_result: true,
        cached_at: Instant::now(),
    });
}

/// Test hook: clears the in-memory result cache.
pub fn reset_cache() {
    let mut guard = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    *guard = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, url: &str, prerelease: bool, draft: bool) -> LatestRelease {
        LatestRelease {
            tag_name: Some(tag.to_string()),
            html_url: Some(url.to_string()),
            prerelease,
            draft,
        }
    }

    #[test]
    fn parses_plain_tags_with_optional_v() {
        assert_eq!(parse_tag_version("v0.11.0"), Version::parse("0.11.0"));
        assert_eq!(parse_tag_version("0.11.0"), Version::parse("0.11.0"));
        assert_eq!(parse_tag_version("V1.2.3.4"), Version::parse("1.2.3.4"));
    }

    #[test]
    fn decorated_tags_are_rejected() {
        for tag in ["v0.11.0-beta", "release-2", "v", "", "1.2.x", "1..2"] {
            assert_eq!(parse_tag_version(tag), None, "{tag}");
        }
    }

    #[test]
    fn version_comparison_handles_missing_components() {
        let latest = Version::parse("0.11.0").unwrap();
        let current = Version::parse("0.10.0.0").unwrap();
        assert!(is_newer(latest, current));

        let same = Version::parse("0.11.0.0").unwrap();
        assert!(!is_newer(latest, same));
    }

    #[test]
    fn evaluate_returns_a_newer_release() {
        let update = evaluate(
            &release(
                "v0.12.0",
                "https://github.com/ggml-org/llama-windows/releases/tag/v0.12.0",
                false,
                false,
            ),
            Version::parse("0.11.0").unwrap(),
        )
        .expect("newer");
        assert_eq!(update.tag, "v0.12.0");
    }

    #[test]
    fn evaluate_rejects_same_or_older_releases() {
        for tag in ["v0.11.0", "v0.10.9"] {
            assert!(evaluate(
                &release(
                    tag,
                    "https://github.com/ggml-org/llama-windows/releases",
                    false,
                    false
                ),
                Version::parse("0.11.0").unwrap(),
            )
            .is_none());
        }
    }

    #[test]
    fn evaluate_rejects_prerelease_and_draft() {
        let current = Version::parse("0.1.0").unwrap();
        for (prerelease, draft) in [(true, false), (false, true)] {
            assert!(evaluate(
                &release(
                    "v9.0.0",
                    "https://github.com/ggml-org/llama-windows/releases",
                    prerelease,
                    draft
                ),
                current,
            )
            .is_none());
        }
    }

    #[test]
    fn evaluate_rejects_untrusted_release_pages() {
        let current = Version::parse("0.1.0").unwrap();
        for url in [
            "http://github.com/x",
            "https://evil.example/x",
            "https://github.com.evil.example/x",
            "javascript:alert(1)",
        ] {
            assert!(
                evaluate(&release("v9.0.0", url, false, false), current).is_none(),
                "{url}"
            );
        }
    }

    #[test]
    fn trusted_release_pages_are_https_github_only() {
        assert!(is_trusted_release_page(
            &Url::parse("https://github.com/ggml-org/llama-windows/releases/tag/v1").unwrap()
        ));
        assert!(is_trusted_release_page(
            &Url::parse("https://objects.github.com/x").unwrap()
        ));
        assert!(!is_trusted_release_page(
            &Url::parse("https://github.com.evil.example/x").unwrap()
        ));
    }
}
