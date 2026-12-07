//! Hugging Face Hub client for the Linux port.

pub mod family;
pub mod gguf;
pub mod quant;

use std::io::Read as _;
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

/// First header sample per engram probe. Every GGUF header but Qwen4's — whose
/// 248k-token vocabulary alone takes ~11 MB — fits comfortably.
const PROBE_HEAD_BYTES: u64 = 64 * 1024;

/// Hard cap when a header outgrows the first sample.
const PROBE_HEAD_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Header probes run concurrently, this many at a time.
const PROBE_THREADS: usize = 6;

/// Whether a partial header sample already hints at an engram/PLE table — the
/// condition for paying for a larger fetch when the sample was truncated.
fn looks_like_engram(bytes: &[u8]) -> bool {
    const HINTS: [&[u8]; 4] = [
        b"per_layer_token",
        b"engram",
        b"qwen4exp",
        // Architecture-specific PLE metadata keys.
        b".ple.",
    ];
    HINTS
        .iter()
        .any(|hint| bytes.windows(hint.len()).any(|window| window == *hint))
}

/// Error type for Hub operations.
#[derive(Debug, Error)]
pub enum HubError {
    #[error("hub search failed: {0}")]
    Search(String),

    #[error("failed to list repo files: {0}")]
    RepoFiles(String),

    #[error("failed to read repo info: {0}")]
    RepoInfo(String),

    #[error("failed to read a file header: {0}")]
    FileHead(String),

    #[error("network error: {0}")]
    Network(#[from] ureq::Error),
}

impl HubError {
    /// The numeric HTTP status when the Hub answered with a non-success code.
    pub fn http_status(&self) -> Option<i32> {
        match self {
            Self::Search(detail) => detail
                .strip_prefix("HTTP ")
                .and_then(|rest| {
                    rest.split(|character: char| !character.is_ascii_digit())
                        .next()
                })
                .and_then(|code| code.parse().ok()),
            _ => None,
        }
    }

    /// True when the failure was a transport problem rather than an HTTP
    /// status the Hub returned.
    pub fn is_network(&self) -> bool {
        matches!(self, Self::Network(_))
    }
}

/// A Hugging Face repository representing a single downloadable model build
/// (one quant of one size of one model family).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// Hugging Face repo id, e.g. `ggml-org/gpt-oss-20b-GGUF`.
    pub name: String,

    /// Server model id = `<repo>:<quant>` (or just `<repo>` when `quant` is
    /// empty) — the form `POST /models/load` requires.
    pub server_model_id: String,

    pub description: String,
    pub license: String,
    pub parameters: String,
    pub size: String,
    pub size_bytes: u64,
    pub input_modalities: Vec<String>,
    pub featured: bool,
    pub display_name: String,
    pub brand: String,
    pub quant: String,

    /// Bytes of an engram/PLE table llama.cpp keeps resident on disk instead
    /// of in RAM or VRAM (Qwen4's `per_layer_token_embd`). Zero for models
    /// without one, and until the repository page probes the header.
    pub engram_bytes: u64,

    /// On-disk GGUF path when this repository describes an installed build.
    pub local_path: Option<std::path::PathBuf>,
}

impl Repository {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        license: impl Into<String>,
        parameters: impl Into<String>,
        size: impl Into<String>,
        size_bytes: u64,
    ) -> Self {
        let name = name.into();
        let quant = String::new();
        let server_model_id = name.clone();
        Self {
            name,
            server_model_id,
            description: description.into(),
            license: license.into(),
            parameters: parameters.into(),
            size: size.into(),
            size_bytes,
            input_modalities: Vec::new(),
            featured: false,
            display_name: String::new(),
            brand: String::new(),
            quant,
            engram_bytes: 0,
            local_path: None,
        }
    }

    /// Attaches the on-disk GGUF path (installed builds).
    pub fn with_local_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.local_path = Some(path.into());
        self
    }

    /// The canonical server model id, with the quant suffix appended when set.
    pub fn with_quant(mut self, quant: impl Into<String>) -> Self {
        let quant = quant.into();
        self.server_model_id = if quant.is_empty() {
            self.name.clone()
        } else {
            format!("{}:{}", self.name, quant)
        };
        self.quant = quant;
        self
    }

    /// Records how many bytes of this build stay on disk as an engram table.
    pub fn with_engram_bytes(mut self, bytes: u64) -> Self {
        self.engram_bytes = bytes;
        self
    }
}

/// One downloadable build: a quant of a specific GGUF repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelBuild {
    /// Quantization label, e.g. `Q4_K_M`, `mxfp4`.
    pub quant: String,
    /// Human-readable download size, e.g. `12.1 GB`.
    pub size: String,
    /// Raw size in bytes (0 when unknown).
    pub size_bytes: u64,
    /// Hugging Face repo id, e.g. `ggml-org/gemma-3-4b-it-GGUF`.
    pub repo: String,
}

impl ModelBuild {
    pub fn new(
        quant: impl Into<String>,
        size: impl Into<String>,
        size_bytes: u64,
        repo: impl Into<String>,
    ) -> Self {
        Self {
            quant: quant.into(),
            size: size.into(),
            size_bytes,
            repo: repo.into(),
        }
    }
}

/// One parameter size of a family (e.g. "4B"), with its builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFamilySize {
    /// Size display name from the catalog, e.g. "Gemma 3 4B".
    pub name: String,
    /// Human-readable parameter count, e.g. "4B".
    pub params: String,
    pub input_modalities: Vec<String>,
    pub builds: Vec<ModelBuild>,
}

impl ModelFamilySize {
    pub fn vision(&self) -> bool {
        self.input_modalities
            .iter()
            .any(|m| m.eq_ignore_ascii_case("image"))
    }
}

/// One model family from the catalog (e.g. "Gemma 3") — the unit the browse
/// list renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFamily {
    pub name: String,
    pub brand: String,
    pub description: String,
    pub license: String,
    pub featured: bool,
    pub sizes: Vec<ModelFamilySize>,
}

impl ModelFamily {
    pub fn vision(&self) -> bool {
        self.sizes.iter().any(|size| size.vision())
    }
}

/// An anonymous or token-authenticated user profile summary.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HubUserInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar_url: String,
}

impl HubUserInfo {
    pub fn anonymous() -> Self {
        Self {
            id: String::new(),
            name: "anonymous".to_string(),
            avatar_url: String::new(),
        }
    }
}

/// A search hit for a downloadable model build.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HubSearchResult {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub downloads: i64,
    #[serde(default)]
    pub likes: i64,
    #[serde(default, rename = "lastModified")]
    pub last_modified: Option<String>,
}

/// A file inside a repository tree.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RepoFile {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub size_bytes: u64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub struct RepoInfo {
    #[serde(default)]
    pub siblings: Option<Vec<RepoSibling>>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub struct RepoSibling {
    #[serde(rename = "rfilename")]
    pub rfilename: String,
    #[serde(rename = "size")]
    pub size: Option<u64>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub struct HubUserInfoDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

/// A single entry in a repository tree response.
///
/// The tree endpoint names files in `path` (the info endpoint's siblings use
/// `rfilename` instead).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HubTreeEntry {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// The Hub HTTP client: search, repo file listing, repo info, and whoami.
#[derive(Debug, Clone)]
pub struct HubClient {
    base_url: String,
    token: Option<String>,
}

impl HubClient {
    pub fn new(base_url: impl Into<String>, token: Option<String>) -> Self {
        Self {
            base_url: base_url.into(),
            token: token.filter(|token| !token.trim().is_empty()),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Anonymous Hub search, with the given limit.
    pub fn search_models(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HubSearchResult>, HubError> {
        self.search_models_page(query, limit, 0)
    }

    /// Hub search with pagination: `skip` results are dropped server-side.
    pub fn search_models_page(
        &self,
        query: &str,
        limit: usize,
        skip: usize,
    ) -> Result<Vec<HubSearchResult>, HubError> {
        let base = self.base_url.trim_end_matches('/');
        // filter=gguf restricts results to repositories that ship GGUF files
        // (the only form the llama server can fetch); sort=downloads ranks the
        // relevance-ordered results by popularity.
        let url = format!(
            "{base}/api/models?search={}&filter=gguf&sort=downloads&direction=-1&limit={limit}&skip={skip}",
            percent_encode(query)
        );
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build();
        let mut request = agent
            .get(&url)
            .set("User-Agent", llama_common::http_user_agent::value())
            .set("Accept", "application/json");
        if let Some(token) = &self.token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let response = request.call().map_err(|error| HubError::Network(error))?;

        let status = response.status();
        if !(200..300).contains(&status) {
            let body = response.into_string().unwrap_or_default();
            return Err(HubError::Search(format!("HTTP {status}: {body}")));
        }

        let body = response
            .into_string()
            .map_err(|error| HubError::Search(error.to_string()))?;
        serde_json::from_str::<Vec<HubSearchResult>>(&body)
            .map_err(|error| HubError::Search(error.to_string()))
    }

    /// Lists the GGUF files of a repo tree.
    ///
    /// The Hub only accepts a revision as a path segment (`/tree/<revision>`)
    /// — the `?revision=` query form 404s — and a `None` revision falls back
    /// to `main`. The listing is recursive because GGUF files often live in
    /// subfolders (e.g. a per-quant folder per family).
    pub fn list_repo_files(
        &self,
        repo: &str,
        revision: Option<&str>,
    ) -> Result<Vec<RepoFile>, HubError> {
        let base = self.base_url.trim_end_matches('/');
        let revision = revision.unwrap_or("main");
        let url = format!(
            "{base}/api/models/{repo}/tree/{}?recursive=true",
            percent_encode(revision)
        );
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build();
        let mut request = agent
            .get(&url)
            .set("User-Agent", llama_common::http_user_agent::value())
            .set("Accept", "application/json");
        if let Some(token) = &self.token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let response = request
            .call()
            .map_err(|error| HubError::RepoFiles(error.to_string()))?;

        let status = response.status();
        if !(200..300).contains(&status) {
            let body = response.into_string().unwrap_or_default();
            return Err(HubError::RepoFiles(format!("HTTP {status}: {body}")));
        }
        let body = response
            .into_string()
            .map_err(|error| HubError::RepoFiles(error.to_string()))?;
        let entries: Vec<HubTreeEntry> =
            serde_json::from_str(&body).map_err(|error| HubError::RepoFiles(error.to_string()))?;
        Ok(entries
            .into_iter()
            .filter(|entry| entry.path.to_ascii_lowercase().ends_with(".gguf"))
            .map(|entry| RepoFile {
                path: entry.path,
                size_bytes: entry.size.unwrap_or(0),
            })
            .collect())
    }

    /// Lists a repo's GGUF files with their blob sizes (`?blobs=true`).
    pub fn list_repo_file_sizes(&self, repo: &str) -> Result<Vec<RepoFile>, HubError> {
        let info = self.get_repo_info_with_blobs(repo, true)?;
        Ok(info
            .siblings
            .unwrap_or_default()
            .into_iter()
            .filter(|sibling| sibling.rfilename.to_ascii_lowercase().ends_with(".gguf"))
            .map(|sibling| RepoFile {
                path: sibling.rfilename,
                size_bytes: sibling.size.unwrap_or(0),
            })
            .collect())
    }

    /// Range-GETs up to `len` bytes from the start of a repo file.
    ///
    /// Used to read a GGUF header without downloading the multi-GB payload.
    /// The read is hard-capped at `len` even if the host ignores `Range`.
    pub fn read_file_prefix(&self, repo: &str, path: &str, len: u64) -> Result<Vec<u8>, HubError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let base = self.base_url.trim_end_matches('/');
        let url = format!("{base}/{repo}/resolve/main/{path}");
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .build();
        let mut request = agent
            .get(&url)
            .set("User-Agent", llama_common::http_user_agent::value())
            .set("Range", &format!("bytes=0-{}", len - 1));
        if let Some(token) = &self.token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let response = request
            .call()
            .map_err(|error| HubError::FileHead(error.to_string()))?;

        let status = response.status();
        if !(200..300).contains(&status) {
            let body = response.into_string().unwrap_or_default();
            return Err(HubError::FileHead(format!("HTTP {status}: {body}")));
        }
        let mut buffer = Vec::with_capacity(len as usize);
        std::io::Read::take(response.into_reader(), len)
            .read_to_end(&mut buffer)
            .map_err(|error| HubError::FileHead(error.to_string()))?;
        Ok(buffer)
    }

    /// Sizes every build's engram/PLE table from its trailing shard's header.
    ///
    /// The table is what llama.cpp maps from disk instead of loading into RAM
    /// or VRAM, so the fit verdict must deduct it. Probes run a few at a time;
    /// a failed probe leaves `engram_bytes` at zero (no deduction — the
    /// conservative answer).
    pub fn probe_engram_tables(&self, builds: &mut [Repository], files: &[RepoFile]) {
        let mut probes: Vec<(usize, String, String, u64)> = Vec::new();
        for (index, build) in builds.iter().enumerate() {
            let Some(shard) = quant::last_shard(files, &build.quant) else {
                continue;
            };
            if shard.size_bytes == 0 {
                continue;
            }
            probes.push((
                index,
                build.name.clone(),
                shard.path.clone(),
                shard.size_bytes,
            ));
        }
        if probes.is_empty() {
            return;
        }

        let found = std::sync::Mutex::new(Vec::<(usize, u64)>::new());
        std::thread::scope(|scope| {
            for chunk in probes.chunks(PROBE_THREADS) {
                let found = &found;
                scope.spawn(move || {
                    for (index, repo, path, size) in chunk {
                        if let Some(bytes) = self.probe_engram_bytes(repo, path, *size) {
                            if let Ok(mut found) = found.lock() {
                                found.push((*index, bytes));
                            }
                        }
                    }
                });
            }
        });
        for (index, bytes) in found.into_inner().unwrap_or_default() {
            if let Some(build) = builds.get_mut(index) {
                build.engram_bytes = bytes;
            }
        }
    }

    /// Reads the trailing shard's header and returns the table's byte size.
    fn probe_engram_bytes(&self, repo: &str, path: &str, file_size: u64) -> Option<u64> {
        let mut want = PROBE_HEAD_BYTES.min(file_size);
        loop {
            let bytes = self.read_file_prefix(repo, path, want).ok()?;
            match gguf::parse_header(&bytes) {
                Ok(header) => return gguf::engram_bytes(&header, file_size),
                Err(gguf::GgufError::Truncated) => {
                    // The header outgrew the sample. Only fetch further when
                    // the partial bytes already hint at an engram table —
                    // Qwen4's tokenizer makes its header ~11 MB, and a model
                    // that isn't engram-based has no reason to pay for that.
                    if !looks_like_engram(&bytes)
                        || want >= file_size
                        || want >= PROBE_HEAD_MAX_BYTES
                    {
                        return None;
                    }
                    want = want
                        .saturating_mul(4)
                        .min(file_size)
                        .min(PROBE_HEAD_MAX_BYTES);
                }
                Err(_) => return None,
            }
        }
    }

    /// Reads a repo's info (its siblings + sizes).
    pub fn get_repo_info(&self, repo: &str) -> Result<RepoInfo, HubError> {
        self.get_repo_info_with_blobs(repo, false)
    }

    fn get_repo_info_with_blobs(&self, repo: &str, blobs: bool) -> Result<RepoInfo, HubError> {
        let base = self.base_url.trim_end_matches('/');
        let url = if blobs {
            format!("{base}/api/models/{repo}?blobs=true")
        } else {
            format!("{base}/api/models/{repo}")
        };
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build();
        let mut request = agent
            .get(&url)
            .set("User-Agent", llama_common::http_user_agent::value())
            .set("Accept", "application/json");
        if let Some(token) = &self.token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let response = request
            .call()
            .map_err(|error| HubError::RepoInfo(error.to_string()))?;

        let status = response.status();
        if !(200..300).contains(&status) {
            let body = response.into_string().unwrap_or_default();
            return Err(HubError::RepoInfo(format!("HTTP {status}: {body}")));
        }
        let body = response
            .into_string()
            .map_err(|error| HubError::RepoInfo(error.to_string()))?;
        serde_json::from_str(&body).map_err(|error| HubError::RepoInfo(error.to_string()))
    }

    /// Who is the current user? `None` for anonymous.
    pub fn who_am_i(&self) -> Result<Option<HubUserInfo>, HubError> {
        let base = self.base_url.trim_end_matches('/');
        let url = format!("{base}/api/whoami");
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build();
        let mut request = agent
            .get(&url)
            .set("User-Agent", llama_common::http_user_agent::value())
            .set("Accept", "application/json");
        if let Some(token) = &self.token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let response = request
            .call()
            .map_err(|error| HubError::RepoInfo(error.to_string()))?;

        let status = response.status();
        if !(200..300).contains(&status) {
            return Err(HubError::RepoInfo(format!("HTTP {status}")));
        }
        let body = response
            .into_string()
            .map_err(|error| HubError::RepoInfo(error.to_string()))?;
        let user: HubUserInfoDto =
            serde_json::from_str(&body).map_err(|error| HubError::RepoInfo(error.to_string()))?;
        if user.id.is_empty() {
            return Ok(None);
        }
        Ok(Some(HubUserInfo {
            id: user.id,
            name: user.name.unwrap_or_default(),
            avatar_url: user.avatar_url.unwrap_or_default(),
        }))
    }
}

/// Formats a byte count with decimal units: whole KB/MB and one fractional
/// digit at GB/TB (matches the catalogue's pre-formatted strings).
pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000_000 {
        format!("{:.1} TB", bytes as f64 / 1_000_000_000_000.0)
    } else if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.0} MB", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.0} KB", bytes as f64 / 1_000.0)
    } else {
        format!("{bytes} B")
    }
}

/// Minimal percent-encoding for query strings.
fn percent_encode(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
                c.to_string()
            } else {
                format!("%{:02X}", c as u8)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn repository_server_model_id_without_quant_is_the_bare_repo() {
        let repo = Repository::new("org/model-GGUF", "desc", "mit", "4B", "12.1 GB", 12);
        assert_eq!(repo.server_model_id, "org/model-GGUF");
        assert_eq!(repo.name, "org/model-GGUF");
    }

    #[test]
    fn with_quant_appends_the_suffix() {
        let repo = Repository::new("org/model-GGUF", "desc", "mit", "4B", "12.1 GB", 12);
        assert_eq!(
            repo.with_quant("Q4_K_M").server_model_id,
            "org/model-GGUF:Q4_K_M"
        );
    }

    #[test]
    fn percent_encode_leaves_safe_characters_alone() {
        assert_eq!(percent_encode("gpt-oss"), "gpt-oss");
        assert_eq!(percent_encode("qwen_2"), "qwen_2");
        assert_eq!(percent_encode("a b"), "a%20b");
    }

    #[test]
    fn anonymous_user_info_is_well_formed() {
        let user = HubUserInfo::anonymous();
        assert!(user.id.is_empty());
        assert_eq!(user.name, "anonymous");
    }

    #[test]
    fn malformed_repo_info_deserializes_to_defaults() {
        let info: RepoInfo = serde_json::from_str("{}").expect("default repo info");
        assert!(info.siblings.is_none());
    }

    #[test]
    fn malformed_tree_deserializes_to_defaults() {
        let entries: Vec<HubTreeEntry> = serde_json::from_str("{}").unwrap_or_default();
        assert!(entries.is_empty());
    }

    #[test]
    fn malformed_user_info_deserializes_to_anonymous() {
        let user: HubUserInfoDto = serde_json::from_str("{}").expect("default user info");
        assert!(user.id.is_empty());
    }

    /// A fake Hub: records the request path and replies with a fixed body.
    fn fake_hub(body: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buffer = [0u8; 8192];
            let read = std::io::Read::read(&mut stream, &mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or_default()
                .to_string();
            let _ = sender.send(path);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.flush();
        });
        (format!("http://127.0.0.1:{port}"), receiver)
    }

    #[test]
    fn list_repo_files_requests_main_recursive_and_keeps_gguf_only() {
        let body = r#"[
            {"type":"directory","path":"quants","size":null},
            {"type":"file","path":"quants/model-Q4_K_M.gguf","size":2940000000},
            {"type":"file","path":"model.bin","size":9000000}
        ]"#;
        let (base, paths) = fake_hub(body);
        let client = HubClient::new(base, None);
        let files = client
            .list_repo_files("org/model-GGUF", None)
            .expect("list");
        let path = paths.recv().expect("request path");
        assert_eq!(path, "/api/models/org/model-GGUF/tree/main?recursive=true");
        assert_eq!(
            files,
            vec![RepoFile {
                path: "quants/model-Q4_K_M.gguf".into(),
                size_bytes: 2940000000
            }]
        );
    }

    #[test]
    fn list_repo_files_percent_encodes_an_explicit_revision() {
        let (base, paths) = fake_hub("[]");
        let client = HubClient::new(base, None);
        let files = client
            .list_repo_files("org/model-GGUF", Some("feature branch"))
            .expect("list");
        assert!(files.is_empty());
        let path = paths.recv().expect("request path");
        assert_eq!(
            path,
            "/api/models/org/model-GGUF/tree/feature%20branch?recursive=true"
        );
    }
}
