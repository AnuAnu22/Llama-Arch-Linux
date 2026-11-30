//! Model catalogue for the Linux port.
//!
//! The catalogue is fetched from the same remote endpoint the Windows app
//! uses (`https://llama.app/v1/catalog.json`), flattened into one
//! [`Repository`] per downloadable build, and supplemented with forced model
//! families that the remote catalogue does not carry yet. Local models are
//! discovered by scanning the Hugging Face cache layout.

pub mod aion;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

pub use llama_huggingface::ModelBuild;
pub use llama_huggingface::ModelFamily;
pub use llama_huggingface::ModelFamilySize;
pub use llama_huggingface::Repository;

/// Remote catalogue endpoint (matches the Windows app).
pub const CATALOG_URL: &str = "https://llama.app/v1/catalog.json";

/// The Hugging Face Hub base URL used for repo listings.
pub const HUB_URL: &str = "https://huggingface.co";

/// Catalogue errors.
#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("catalog request failed: {0}")]
    Network(String),

    #[error("catalog response was invalid: {0}")]
    Parse(String),
}

#[derive(Debug, Default, Clone, Deserialize)]
struct CatalogFamilyDto {
    #[serde(default)]
    name: String,
    #[serde(default)]
    brand: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    featured: bool,
    #[serde(default)]
    sizes: Vec<CatalogSizeDto>,
}

#[derive(Debug, Default, Clone, Deserialize)]
struct CatalogSizeDto {
    #[serde(default)]
    name: String,
    #[serde(default)]
    params: String,
    #[serde(default)]
    vision: bool,
    #[serde(default, rename = "inputModalities")]
    input_modalities: Option<Vec<String>>,
    #[serde(default)]
    builds: Vec<CatalogBuildDto>,
}

#[derive(Debug, Default, Clone, Deserialize)]
struct CatalogBuildDto {
    #[serde(default)]
    quant: String,
    #[serde(default)]
    size: String,
    #[serde(default, rename = "sizeBytes")]
    size_bytes: u64,
    #[serde(default)]
    repo: String,
}

/// Fetches and parses the remote catalogue into families, then appends any
/// forced family the catalogue does not already carry.
pub fn fetch_families(token: Option<&str>) -> Result<Vec<ModelFamily>, CatalogError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .build();
    let mut request = agent
        .get(CATALOG_URL)
        .set("User-Agent", llama_common::http_user_agent::value())
        .set("Accept", "application/json");
    if let Some(token) = token.filter(|token| !token.trim().is_empty()) {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    let response = request
        .call()
        .map_err(|error| CatalogError::Network(error.to_string()))?;
    let body = response
        .into_string()
        .map_err(|error| CatalogError::Network(error.to_string()))?;
    let mut families = parse_families(&body)?;
    aion::append_missing(&mut families, HUB_URL, token);
    Ok(families)
}

/// Parses catalogue JSON into families (no network, no supplements).
pub fn parse_families(json: &str) -> Result<Vec<ModelFamily>, CatalogError> {
    let entries: Vec<CatalogFamilyDto> =
        serde_json::from_str(json).map_err(|error| CatalogError::Parse(error.to_string()))?;
    Ok(entries.into_iter().map(to_family).collect())
}

fn to_family(dto: CatalogFamilyDto) -> ModelFamily {
    ModelFamily {
        name: dto.name,
        brand: dto.brand,
        // The catalogue marks a highlight in each description as markdown
        // bold; the app shows descriptions as plain text.
        description: dto.description.replace("**", ""),
        license: dto.license,
        featured: dto.featured,
        sizes: dto
            .sizes
            .into_iter()
            .map(|size| ModelFamilySize {
                name: size.name,
                params: size.params,
                // Released v1 catalogues contain only vision. Normalize here;
                // an explicit list (including empty) overrides the flag.
                input_modalities: size.input_modalities.unwrap_or_else(|| {
                    if size.vision {
                        vec!["text".to_string(), "image".to_string()]
                    } else {
                        vec!["text".to_string()]
                    }
                }),
                builds: size
                    .builds
                    .into_iter()
                    .map(|build| ModelBuild {
                        quant: build.quant,
                        size: build.size,
                        size_bytes: build.size_bytes,
                        repo: build.repo,
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Flattens the family → size → build hierarchy into one repository per
/// downloadable build.
pub fn flatten(families: &[ModelFamily]) -> Vec<Repository> {
    let mut repos = Vec::with_capacity(families.len() * 4);
    for family in families {
        for size in &family.sizes {
            for build in &size.builds {
                let repo = Repository::new(
                    build.repo.clone(),
                    family.description.clone(),
                    family.license.clone(),
                    size.params.clone(),
                    build.size.clone(),
                    build.size_bytes,
                )
                .with_quant(build.quant.clone());
                repos.push(Repository {
                    input_modalities: size.input_modalities.clone(),
                    featured: family.featured,
                    display_name: size.name.clone(),
                    brand: family.brand.clone(),
                    ..repo
                });
            }
        }
    }
    repos
}

/// Fetches the remote catalogue and returns one repository per build.
pub fn fetch(token: Option<&str>) -> Result<Vec<Repository>, CatalogError> {
    Ok(flatten(&fetch_families(token)?))
}

/// Scans the Hugging Face cache for downloaded GGUF models, enriching each
/// entry with catalogue metadata when its repo id matches.
pub fn fetch_local(cache_directory: &Path, token: Option<&str>) -> Vec<Repository> {
    fetch_local_with_catalog(cache_directory, token, None)
}

/// [`fetch_local`] with an optional pre-fetched catalogue lookup; callers that
/// already hold the catalogue avoid a second network request.
pub fn fetch_local_with_catalog(
    cache_directory: &Path,
    token: Option<&str>,
    catalog: Option<&[Repository]>,
) -> Vec<Repository> {
    if !cache_directory.is_dir() {
        return Vec::new();
    }
    let owned_catalog;
    let catalog = match catalog {
        Some(catalog) => catalog,
        None => {
            owned_catalog = fetch(token).unwrap_or_default();
            &owned_catalog
        }
    };
    let lookup: Vec<&Repository> = catalog.iter().collect();

    let Ok(entries) = std::fs::read_dir(cache_directory) else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for entry in entries.flatten() {
        let model_dir = entry.path();
        let Some(dir_name) = model_dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(rest) = dir_name.strip_prefix("models--") else {
            continue;
        };
        if !model_dir.is_dir() {
            continue;
        }
        let repo_id = rest.replace("--", "/");

        let snapshots_dir = model_dir.join("snapshots");
        let Ok(snapshots) = std::fs::read_dir(&snapshots_dir) else {
            continue;
        };
        for snapshot in snapshots.flatten() {
            let snapshot_dir = snapshot.path();
            let Ok(files) = std::fs::read_dir(&snapshot_dir) else {
                continue;
            };
            for file in files.flatten() {
                let path = file.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("gguf") {
                    continue;
                }
                // Follows symlinks/hardlinks to the blob; a broken link (an
                // incomplete download) yields no size.
                let size_bytes = std::fs::metadata(&path).ok().map(|meta| meta.len());
                let file_name = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_string();

                let matched = lookup
                    .iter()
                    .find(|repo| repo.name.eq_ignore_ascii_case(&repo_id))
                    .copied();

                let mut repo = match matched {
                    Some(matched) => {
                        let mut repo = Repository::new(
                            matched.name.clone(),
                            matched.description.clone(),
                            matched.license.clone(),
                            matched.parameters.clone(),
                            size_bytes
                                .map(format_bytes)
                                .unwrap_or_else(|| matched.size.clone()),
                            size_bytes.unwrap_or(matched.size_bytes),
                        )
                        .with_quant(matched.quant.clone());
                        repo.input_modalities = matched.input_modalities.clone();
                        repo.featured = matched.featured;
                        repo.display_name = matched.display_name.clone();
                        repo.brand = matched.brand.clone();
                        repo
                    }
                    None => {
                        let mut repo = Repository::new(
                            repo_id.clone(),
                            String::new(),
                            "Unknown",
                            String::new(),
                            size_bytes.map(format_bytes).unwrap_or_default(),
                            size_bytes.unwrap_or(0),
                        )
                        .with_quant(extract_quant(&file_name).unwrap_or_default());
                        repo.display_name = file_name.clone();
                        repo.brand = repo_id
                            .split('/')
                            .next()
                            .unwrap_or_default()
                            .to_string();
                        repo
                    }
                };
                repo.local_path = Some(path);
                results.push(repo);
            }
        }
    }
    results
}

/// Extracts a quant label from a GGUF filename, e.g. `model-Q4_K_M.gguf` →
/// `Q4_K_M`. Returns `None` when the name carries no recognisable label.
pub fn extract_quant(file_name: &str) -> Option<String> {
    file_name
        .split('-')
        .map(str::trim)
        .find(|part| {
            part.len() > 1
                && (part.starts_with('Q') || part.to_ascii_lowercase().starts_with("mxfp"))
        })
        .map(str::to_string)
}

/// Formats a byte count with decimal units, matching the catalogue's
/// pre-formatted strings: whole KB/MB and one fractional digit at GB/TB.
pub fn format_bytes(bytes: u64) -> String {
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

/// The default Hugging Face cache root for the current user.
pub fn default_cache_directory() -> PathBuf {
    std::env::var_os("HF_HUB_CACHE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
                .map(|base| base.join("huggingface/hub"))
        })
        .unwrap_or_else(|| PathBuf::from(".cache/huggingface/hub"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"[
        {
            "name": "Gemma 3",
            "brand": "Google",
            "description": "A **great** family.",
            "license": "Gemma Terms",
            "featured": true,
            "sizes": [
                {
                    "name": "Gemma 3 4B",
                    "params": "4B",
                    "vision": true,
                    "builds": [
                        { "quant": "Q4_K_M", "size": "2.5 GB", "sizeBytes": 2526080992, "repo": "ggml-org/gemma-3-4b-it-GGUF" }
                    ]
                }
            ]
        }
    ]"#;

    #[test]
    fn parses_and_normalizes_the_catalogue() {
        let families = parse_families(SAMPLE).expect("parse");
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].name, "Gemma 3");
        assert_eq!(families[0].description, "A great family.");
        assert_eq!(
            families[0].sizes[0].input_modalities,
            vec!["text".to_string(), "image".to_string()]
        );
        assert!(families[0].sizes[0].vision());
    }

    #[test]
    fn explicit_input_modalities_override_the_legacy_vision_flag() {
        let json = r#"[{"name":"X","sizes":[{"name":"X 1B","vision":true,"inputModalities":["text"],"builds":[]}]}]"#;
        let families = parse_families(json).expect("parse");
        assert_eq!(families[0].sizes[0].input_modalities, vec!["text".to_string()]);
    }

    #[test]
    fn flattens_one_repository_per_build_with_server_model_ids() {
        let families = parse_families(SAMPLE).expect("parse");
        let repos = flatten(&families);
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "ggml-org/gemma-3-4b-it-GGUF");
        assert_eq!(
            repos[0].server_model_id,
            "ggml-org/gemma-3-4b-it-GGUF:Q4_K_M"
        );
        assert_eq!(repos[0].display_name, "Gemma 3 4B");
        assert_eq!(repos[0].parameters, "4B");
        assert_eq!(repos[0].brand, "Google");
        assert!(repos[0].featured);
        assert!(repos[0].local_path.is_none());
    }

    #[test]
    fn empty_catalogue_is_valid() {
        assert!(parse_families("[]").expect("parse").is_empty());
    }

    #[test]
    fn invalid_catalogue_reports_a_parse_error() {
        assert!(matches!(
            parse_families("{\"nope\":true}"),
            Err(CatalogError::Parse(_))
        ));
    }

    #[test]
    fn extracts_quant_labels_from_file_names() {
        assert_eq!(extract_quant("gemma-3-4b-it-Q4_K_M").as_deref(), Some("Q4_K_M"));
        assert_eq!(extract_quant("Aion-1.0-Instruct-2.3B-mxfp4").as_deref(), Some("mxfp4"));
        assert_eq!(extract_quant("plain-name"), None);
        assert_eq!(extract_quant("model-Q8_0"), Some("Q8_0".to_string()));
    }

    #[test]
    fn formats_bytes_with_decimal_units() {
        assert_eq!(format_bytes(2526080992), "2.5 GB");
        assert_eq!(format_bytes(12_100_000_000), "12.1 GB");
        assert_eq!(format_bytes(1_500_000_000_000), "1.5 TB");
        assert_eq!(format_bytes(2_500_000), "2 MB");
        assert_eq!(format_bytes(900), "900 B");
    }

    #[test]
    fn missing_cache_directory_scans_to_empty() {
        assert!(fetch_local(Path::new("/nonexistent/llama-cache"), None).is_empty());
    }

    #[test]
    fn scans_a_huggingface_cache_layout_without_network() {
        let root = std::path::PathBuf::from("/tmp/opencode/llama-catalog-cache");
        let _ = std::fs::remove_dir_all(&root);
        let snapshot = root.join("models--org--demo-GGUF/snapshots/abc123");
        std::fs::create_dir_all(&snapshot).expect("mkdir");
        std::fs::write(snapshot.join("demo-Q4_K_M.gguf"), vec![0u8; 2048]).expect("write");

        let repos = fetch_local_with_catalog(&root, None, Some(&[]));
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "org/demo-GGUF");
        assert_eq!(repos[0].quant, "Q4_K_M");
        assert_eq!(repos[0].size, "2 KB");
        assert_eq!(repos[0].size_bytes, 2048);
        assert!(repos[0].local_path.as_ref().is_some_and(|path| path.exists()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn catalogs_duplicate_repo_builds_under_one_name() {
        let json = r#"[{"name":"X","brand":"B","sizes":[{"name":"X 1B","params":"1B","builds":[
            {"quant":"Q4_K_M","size":"1 GB","sizeBytes":1000000000,"repo":"org/x-GGUF"},
            {"quant":"Q8_0","size":"2 GB","sizeBytes":2000000000,"repo":"org/x-GGUF"}
        ]}]}]"#;
        let repos = flatten(&parse_families(json).expect("parse"));
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].name, repos[1].name);
        assert_ne!(repos[0].server_model_id, repos[1].server_model_id);
    }
}
