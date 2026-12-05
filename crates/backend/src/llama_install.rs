//! llama.cpp binary provisioning: resolve the engine the app will launch,
//! verify it meets the pinned runtime floor, and install/repair it through the
//! official `llama.app` install script.
//!
//! Mirrors the Windows `LlamaManager` resolution rules: an explicit override
//! wins, then a supported `llama` on `PATH` (the user's own engine), then the
//! app-managed install. The pin is a **floor**, never a match — a newer build
//! is accepted as-is and never downgraded.
//!
//! Unlike the Windows installer (which fetches the exact pinned tag), a
//! missing or stale binary is installed from the bucket's `latest`, so fresh
//! installs get current builds. The pin then only rejects results that are
//! older than the app supports.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The minimum supported llama.cpp build (a floor, not an exact match).
pub const PINNED_BUILD: &str = "b12765";

/// The only URL the install script may be fetched from.
pub const INSTALL_URL: &str = "https://llama.app/install.sh";

/// Upper bound on the install script body; the real file is a few KB.
pub const MAX_SCRIPT_BYTES: usize = 1 * 1024 * 1024;

/// Where a resolved binary came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOrigin {
    /// Explicit path from the user's settings.
    Configured,
    /// Explicit path from the `LLAMA_BIN` environment variable.
    Environment,
    /// A `llama` found on `PATH` (includes `~/.local/bin` after an install).
    Path,
    /// The app-managed copy under `~/.llama-app`.
    Managed,
}

impl BinaryOrigin {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::Environment => "environment",
            Self::Path => "PATH",
            Self::Managed => "managed",
        }
    }
}

/// A located llama binary and what is known about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBinary {
    pub path: PathBuf,
    pub origin: BinaryOrigin,
    /// The full first version line, when readable.
    pub version: Option<String>,
    /// The parsed build number, when recognizable.
    pub build: Option<u32>,
}

impl ResolvedBinary {
    /// The pinned floor, parsed once from [`PINNED_BUILD`].
    pub fn is_supported(&self) -> bool {
        self.build.is_some_and(|build| build >= pinned_build())
    }
}

/// The numeric form of [`PINNED_BUILD`].
pub fn pinned_build() -> u32 {
    parse_build(PINNED_BUILD).expect("PINNED_BUILD is a valid b-number")
}

/// Extracts the build number from a llama version line, mirroring the Windows
/// `LlamaVersion.ParseInstalledBuild` label precedence:
/// `build: 9553` / `(build 11941, …` / `version: 6726` / a bare `b9553`.
///
/// The dev-build sentinel (`0xFFFFFFFF` / `4294967295`) is not a release and
/// returns `None`, matching the Windows pin check.
pub fn parse_build(version_line: &str) -> Option<u32> {
    for needle in ["build", "version"] {
        if let Some(build) = number_after(version_line, needle) {
            return Some(build);
        }
    }
    bare_build(version_line)
}

fn number_after(text: &str, needle: &str) -> Option<u32> {
    let mut search_from = 0;
    while let Some(offset) = text[search_from..].find(needle) {
        let start = search_from + offset + needle.len();
        let rest = text[start..].trim_start_matches([':', ' ', '\t', '(']);
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(value) = digits.parse::<u32>() {
            if valid_build(value) {
                return Some(value);
            }
        }
        search_from = start;
    }
    None
}

/// A usable build number: neither zero nor the dev-build sentinel.
fn valid_build(value: u32) -> bool {
    value != 0 && value != u32::MAX
}

fn bare_build(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'b' || bytes[index] == b'B' {
            let boundary_before = index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
            let digits_start = index + 1;
            let mut end = digits_start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let len = end - digits_start;
            let boundary_after = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
            if boundary_before && boundary_after && (2..=7).contains(&len) {
                if let Ok(value) = text[digits_start..end].parse::<u32>() {
                    if valid_build(value) {
                        return Some(value);
                    }
                }
            }
            index = end.max(digits_start);
            continue;
        }
        index += 1;
    }
    None
}

/// The app-managed install directory (`~/.llama-app`).
pub fn managed_dir() -> Option<PathBuf> {
    llama_common::paths::home_dir().map(|home| home.join(".llama-app"))
}

/// The user-local bin directory the installer copies into.
pub fn user_local_bin() -> Option<PathBuf> {
    llama_common::paths::home_dir().map(|home| home.join(".local/bin"))
}

/// Resolves `llama` over `PATH` (first hit wins).
pub fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Reads the version line of `binary` by running `llama version`.
pub fn read_version(binary: &Path) -> Option<String> {
    let output = Command::new(binary).arg("version").output().ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = if stdout.trim().is_empty() {
        stderr
    } else {
        stdout
    };
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    Some(line.trim().to_string())
}

fn probe(path: PathBuf, origin: BinaryOrigin) -> Option<ResolvedBinary> {
    if !path.is_file() {
        return None;
    }
    let version = read_version(&path);
    let build = version.as_deref().and_then(parse_build);
    Some(ResolvedBinary {
        path,
        origin,
        version,
        build,
    })
}

/// The pure selection rule over a candidate set: a supported `PATH` hit wins,
/// otherwise the managed install, otherwise the `PATH` hit (which the caller
/// will repair). Matches Windows `PreferManagedBinary`.
pub fn choose(candidates: Vec<ResolvedBinary>) -> Option<ResolvedBinary> {
    let path_hit = candidates
        .iter()
        .find(|candidate| candidate.origin == BinaryOrigin::Path);
    let managed_hit = candidates
        .iter()
        .find(|candidate| candidate.origin == BinaryOrigin::Managed);

    if let Some(hit) = path_hit.filter(|hit| hit.is_supported()) {
        return Some(hit.clone());
    }
    managed_hit.or(path_hit).cloned()
}

/// Resolves the binary the app should launch, without installing anything.
///
/// Precedence: explicit setting → `LLAMA_BIN` → supported `PATH` hit → managed
/// install → `PATH` hit.
pub fn resolve(configured: Option<&str>, environment: Option<&str>) -> Option<ResolvedBinary> {
    if let Some(path) = explicit_path(configured) {
        return probe(path, BinaryOrigin::Configured);
    }
    if let Some(path) = explicit_path(environment) {
        return probe(path, BinaryOrigin::Environment);
    }

    let mut candidates = Vec::new();
    if let Some(path) = find_on_path("llama") {
        if let Some(resolved) = probe(path, BinaryOrigin::Path) {
            candidates.push(resolved);
        }
    }
    if let Some(path) = managed_dir().map(|dir| dir.join("llama")) {
        if let Some(resolved) = probe(path, BinaryOrigin::Managed) {
            // Do not double-count a managed binary that PATH also reaches.
            let duplicate = candidates
                .iter()
                .any(|existing| same_file(&existing.path, &resolved.path));
            if !duplicate {
                candidates.push(resolved);
            }
        }
    }
    choose(candidates)
}

fn explicit_path(value: Option<&str>) -> Option<PathBuf> {
    let value = value.map(str::trim).filter(|value| !value.is_empty())?;
    let path = PathBuf::from(value);
    path.is_file().then_some(path)
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

/// Whether the resolved binary must be installed/repaired before launch.
pub fn needs_install(resolved: Option<&ResolvedBinary>) -> bool {
    match resolved {
        None => true,
        Some(binary) => !binary.is_supported(),
    }
}

/// Fetches the install script from the pinned HTTPS URL. Redirects are not
/// followed, the body is bounded, and its SHA-256 is returned for the log —
/// the same provenance policy as the Windows `InstallScriptIntegrity`.
pub fn fetch_install_script() -> Result<(Vec<u8>, String), String> {
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(60))
        .build();

    let response = match agent
        .get(INSTALL_URL)
        .set("User-Agent", llama_common::http_user_agent::value())
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Status(status, _)) => {
            return Err(format!(
                "installer fetch refused the request (HTTP {status})"
            ));
        }
        Err(error) => return Err(format!("installer fetch failed: {error}")),
    };

    if response.status() != 200 {
        return Err(format!(
            "installer fetch expected HTTP 200 from {INSTALL_URL}, got {}",
            response.status()
        ));
    }

    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_SCRIPT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("reading the install script failed: {error}"))?;
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err(format!(
            "install script exceeds the {MAX_SCRIPT_BYTES}-byte cap"
        ));
    }

    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&bytes);
    let mut hash = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hash, "{byte:02x}");
    }
    Ok((bytes, hash))
}

/// Runs the install script through `sh`. When `version` is `Some`, the script
/// is pinned to that tag; when `None`, it installs the bucket's `latest` (the
/// behaviour of the documented `curl … | sh` one-liner).
pub fn run_install_script(script: &[u8], version: Option<&str>) -> Result<String, String> {
    let mut command = Command::new("sh");
    command
        .arg("-s")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(version) = version {
        command.env("LLAMA_VERSION", version);
    } else {
        command.env_remove("LLAMA_VERSION");
    }
    // A SKIP_INSTALL exported by the user's shell would make the script a
    // no-op and leave us without a binary; provisioning owns that decision.
    command.env_remove("SKIP_INSTALL");

    let mut child = command
        .spawn()
        .map_err(|error| format!("could not start the install script: {error}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script)
            .map_err(|error| format!("could not feed the install script: {error}"))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|error| format!("install script did not finish: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

    if output.status.success() {
        Ok(stdout)
    } else {
        let detail = stderr.trim();
        if detail.is_empty() {
            Err(format!(
                "install script exited with {}",
                output.status.code().unwrap_or(-1)
            ))
        } else {
            Err(detail.to_string())
        }
    }
}

/// Ensures a usable llama binary: resolves, reads the version, and installs
/// through `llama.app/install.sh` only when the binary is missing or below the
/// pinned floor. Never downgrades a newer build; installs `latest`, not the
/// pin.
pub fn ensure(
    configured: Option<&str>,
    environment: Option<&str>,
    log: &mut dyn FnMut(&str),
) -> Result<ResolvedBinary, String> {
    let resolved = resolve(configured, environment);
    if let Some(binary) = &resolved {
        log(&format!(
            "found llama ({}) at {} [build {}]",
            binary.origin.label(),
            binary.path.display(),
            binary
                .build
                .map(|build| build.to_string())
                .unwrap_or_else(|| "unknown".into())
        ));
        if binary.is_supported() {
            return Ok(binary.clone());
        }
        log(&format!(
            "llama at {} is below the required {PINNED_BUILD}; installing the current build",
            binary.path.display()
        ));
    } else {
        log("no llama binary found; installing from llama.app");
    }

    let (script, hash) = fetch_install_script()?;
    log(&format!(
        "install script fetched from {INSTALL_URL}: {} bytes, sha256={hash}",
        script.len()
    ));
    // No LLAMA_VERSION: install the bucket's latest, like the documented
    // one-liner. The pin is enforced on the result below.
    let output = run_install_script(&script, None)?;
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        log(line);
    }

    let resolved = resolve(configured, environment).ok_or_else(|| {
        "the install script completed but no llama binary could be resolved".to_string()
    })?;
    if !resolved.is_supported() {
        return Err(format!(
            "installed llama at {} is still below the required {PINNED_BUILD} (version: {})",
            resolved.path.display(),
            resolved.version.as_deref().unwrap_or("<unreadable>")
        ));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binary(origin: BinaryOrigin, build: Option<u32>) -> ResolvedBinary {
        ResolvedBinary {
            path: PathBuf::from(format!("/fake/{:?}/{build:?}", origin)),
            origin,
            version: None,
            build,
        }
    }

    #[test]
    fn parses_every_version_line_shape() {
        assert_eq!(
            parse_build("version: 1.1.0-dev (build 12826, commit 8e23278c7)"),
            Some(12826)
        );
        assert_eq!(
            parse_build("llama-server (llama) b9553 (abcdef)"),
            Some(9553)
        );
        assert_eq!(parse_build("version: 6726 (abcdef)"), Some(6726));
        assert_eq!(parse_build("build: 9553"), Some(9553));
        assert_eq!(parse_build("build 11941, commit 19ff817fb"), Some(11941));
        assert_eq!(parse_build("b12765"), Some(12765));
        assert_eq!(parse_build("no version here"), None);
        assert_eq!(parse_build("version: 0xFFFFFFFF (deadbeef)"), None);
        assert_eq!(parse_build(""), None);
    }

    #[test]
    fn build_label_wins_over_semver_and_sentinels_are_rejected() {
        // Semver "version: 0.7.0-dev" must not parse as build 0.
        assert_eq!(
            parse_build("version: 0.7.0-dev (build 11941, commit 19ff817fb)"),
            Some(11941)
        );
        assert_eq!(parse_build("build 4294967295"), None);
        assert_eq!(parse_build("b12"), Some(12));
        assert_eq!(parse_build("b1"), None); // too short to be a build number
    }

    #[test]
    fn pinned_build_parses() {
        assert_eq!(pinned_build(), 12765);
    }

    #[test]
    fn supported_is_a_floor_not_a_match() {
        assert!(!binary(BinaryOrigin::Path, None).is_supported());
        assert!(!binary(BinaryOrigin::Path, Some(12764)).is_supported());
        assert!(binary(BinaryOrigin::Path, Some(12765)).is_supported());
        assert!(binary(BinaryOrigin::Path, Some(12826)).is_supported());
    }

    #[test]
    fn supported_path_hit_beats_managed_install() {
        let chosen = choose(vec![
            binary(BinaryOrigin::Managed, Some(12826)),
            binary(BinaryOrigin::Path, Some(12765)),
        ])
        .expect("a candidate");
        assert_eq!(chosen.origin, BinaryOrigin::Path);
    }

    #[test]
    fn unsupported_path_hit_falls_back_to_managed() {
        let chosen = choose(vec![
            binary(BinaryOrigin::Path, Some(1000)),
            binary(BinaryOrigin::Managed, Some(12826)),
        ])
        .expect("a candidate");
        assert_eq!(chosen.origin, BinaryOrigin::Managed);
    }

    #[test]
    fn unsupported_path_hit_is_kept_when_nothing_else_exists() {
        let chosen = choose(vec![binary(BinaryOrigin::Path, Some(1000))]).expect("a candidate");
        assert_eq!(chosen.origin, BinaryOrigin::Path);
        assert!(!chosen.is_supported());
    }

    #[test]
    fn needs_install_covers_missing_and_stale() {
        assert!(needs_install(None));
        assert!(needs_install(Some(&binary(BinaryOrigin::Path, Some(1)))));
        assert!(!needs_install(Some(&binary(
            BinaryOrigin::Path,
            Some(20000)
        ))));
    }
}
