//! Forced catalogue supplements: model families the app surfaces even when the
//! remote catalogue does not carry them yet. Each supplement names the original
//! Hugging Face repo (for branding) and the repo that actually holds the GGUF
//! files (which can be a mirror).

use llama_huggingface::{HubClient, ModelBuild, ModelFamily, ModelFamilySize, RepoFile};

use crate::{extract_quant, format_bytes};

/// A forced catalogue entry.
#[derive(Debug, Clone, Copy)]
pub struct ForcedModel {
    /// Family display name, e.g. "Aion 1.0 Instruct".
    pub name: &'static str,
    /// Brand/publisher label, e.g. "Microsoft".
    pub brand: &'static str,
    /// Original Hugging Face repo id (drives branding).
    pub source: &'static str,
    /// Absolute Hugging Face repo URL that holds the GGUF files.
    pub target_url: &'static str,
    /// One-line family description.
    pub description: &'static str,
    /// License label.
    pub license: &'static str,
    /// Human-readable parameter count.
    pub params: &'static str,
    /// Whether the family is surfaced as featured.
    pub featured: bool,
}

/// Microsoft's on-device small language model: the catalogue does not list it
/// yet, so the app supplements it from the `ggml-org` GGUF mirror while
/// branding it with the original `microsoft` repo.
pub const AION: ForcedModel = ForcedModel {
    name: "Aion 1.0 Instruct",
    brand: "Microsoft",
    source: "microsoft/Aion-1.0-Instruct-2.3B",
    target_url: "https://huggingface.co/ggml-org/Aion-1.0-Instruct-2.3B",
    description: "Microsoft's 2.3B on-device small language model for summarization, rewriting and chat, with a 32K context window.",
    license: "MIT",
    params: "2.3B",
    featured: true,
};

/// Every forced supplement, in append order.
pub const ALL: [ForcedModel; 1] = [AION];

/// Parses the target repo id (`owner/name`) out of an absolute huggingface.co
/// URL. Returns `None` for anything that is not exactly a repo URL.
pub fn try_get_target_repo(target_url: &str) -> Option<String> {
    let rest = target_url
        .strip_prefix("https://huggingface.co/")
        .or_else(|| target_url.strip_prefix("http://huggingface.co/"))?;
    let rest = rest.trim_end_matches('/');
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// Whether the families already carry this supplement: same name
/// (case-insensitive), or any build already downloading from the target repo.
pub fn already_present(families: &[ModelFamily], model: &ForcedModel) -> bool {
    let target_repo = try_get_target_repo(model.target_url);
    families.iter().any(|family| {
        family.name.eq_ignore_ascii_case(model.name)
            || target_repo.as_deref().is_some_and(|target| {
                family.sizes.iter().any(|size| {
                    size.builds
                        .iter()
                        .any(|build| build.repo.eq_ignore_ascii_case(target))
                })
            })
    })
}

/// Materializes a supplement from a repo file listing: one build per GGUF file
/// with an extractable quant label, in listing order. Quant labels are never
/// invented — a file without one is skipped. Returns `None` when nothing
/// usable remains.
pub fn materialize(
    model: &ForcedModel,
    target_repo: &str,
    files: &[RepoFile],
) -> Option<ModelFamily> {
    let builds: Vec<ModelBuild> = files
        .iter()
        .filter(|file| file.path.to_ascii_lowercase().ends_with(".gguf"))
        .filter_map(|file| {
            let file_name = std::path::Path::new(&file.path)
                .file_stem()
                .and_then(|name| name.to_str())?;
            let quant = extract_quant(file_name)?;
            Some(ModelBuild {
                quant,
                size: if file.size_bytes == 0 {
                    String::new()
                } else {
                    format_bytes(file.size_bytes)
                },
                size_bytes: file.size_bytes,
                repo: target_repo.to_string(),
            })
        })
        .collect();

    if builds.is_empty() {
        return None;
    }

    Some(ModelFamily {
        name: model.name.to_string(),
        brand: model.brand.to_string(),
        description: model.description.to_string(),
        license: model.license.to_string(),
        featured: model.featured,
        sizes: vec![ModelFamilySize {
            name: format!("{} {}", model.name, model.params),
            params: model.params.to_string(),
            input_modalities: vec!["text".to_string()],
            builds,
        }],
    })
}

/// Materializes a supplement from the target repo's live file listing.
/// Returns `None` when the target is invalid, unavailable, or has no usable
/// GGUF builds — the base catalogue must never fail because of a supplement.
pub fn materialize_from_hub(
    model: &ForcedModel,
    hub_url: &str,
    token: Option<&str>,
) -> Option<ModelFamily> {
    let target_repo = try_get_target_repo(model.target_url)?;
    let client = HubClient::new(hub_url, token.map(str::to_string));
    let files = client.list_repo_files(&target_repo, None).ok()?;
    materialize(model, &target_repo, &files)
}

/// Appends every supplement the families do not already carry.
pub fn append_missing(families: &mut Vec<ModelFamily>, hub_url: &str, token: Option<&str>) {
    for model in ALL {
        if already_present(families, &model) {
            continue;
        }
        if let Some(family) = materialize_from_hub(&model, hub_url, token) {
            families.push(family);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<RepoFile> {
        vec![
            RepoFile {
                path: "Aion-1.0-Instruct-2.3B-Q4_K_M.gguf".to_string(),
                size_bytes: 1_500_000_000,
            },
            RepoFile {
                path: "README.md".to_string(),
                size_bytes: 10,
            },
            RepoFile {
                path: "Aion-1.0-Instruct-2.3B-Q8_0.gguf".to_string(),
                size_bytes: 2_500_000_000,
            },
        ]
    }

    #[test]
    fn parses_a_target_repo_url() {
        assert_eq!(
            try_get_target_repo("https://huggingface.co/ggml-org/Aion-1.0-Instruct-2.3B")
                .as_deref(),
            Some("ggml-org/Aion-1.0-Instruct-2.3B")
        );
        assert_eq!(
            try_get_target_repo("https://huggingface.co/ggml-org/Aion-1.0-Instruct-2.3B/")
                .as_deref(),
            Some("ggml-org/Aion-1.0-Instruct-2.3B")
        );
        assert!(try_get_target_repo("https://huggingface.co/ggml-org").is_none());
        assert!(try_get_target_repo("https://example.com/a/b").is_none());
        assert!(try_get_target_repo("not a url").is_none());
    }

    #[test]
    fn materializes_one_build_per_quantized_gguf() {
        let family = materialize(&AION, "ggml-org/Aion-1.0-Instruct-2.3B", &files())
            .expect("materialize");
        assert_eq!(family.name, "Aion 1.0 Instruct");
        assert_eq!(family.brand, "Microsoft");
        assert_eq!(family.sizes.len(), 1);
        assert_eq!(family.sizes[0].name, "Aion 1.0 Instruct 2.3B");
        assert_eq!(family.sizes[0].params, "2.3B");
        assert_eq!(family.sizes[0].builds.len(), 2);
        assert_eq!(family.sizes[0].builds[0].quant, "Q4_K_M");
        assert_eq!(family.sizes[0].builds[0].size, "1.5 GB");
        assert_eq!(
            family.sizes[0].builds[0].repo,
            "ggml-org/Aion-1.0-Instruct-2.3B"
        );
    }

    #[test]
    fn skips_files_without_a_quant_and_unusable_listings() {
        let no_quant = vec![RepoFile {
            path: "model.gguf".to_string(),
            size_bytes: 1,
        }];
        assert!(materialize(&AION, "org/repo", &no_quant).is_none());
        assert!(materialize(&AION, "org/repo", &[]).is_none());
    }

    #[test]
    fn detects_supplements_already_covered_by_name_or_repo() {
        let by_name = ModelFamily {
            name: "Aion 1.0 Instruct".to_string(),
            ..materialize(&AION, "ggml-org/Aion-1.0-Instruct-2.3B", &files()).unwrap()
        };
        assert!(already_present(&[by_name], &AION));

        let by_repo = ModelFamily {
            name: "Something else".to_string(),
            sizes: vec![ModelFamilySize {
                name: "x".to_string(),
                params: "x".to_string(),
                input_modalities: vec!["text".to_string()],
                builds: vec![ModelBuild {
                    quant: "Q4_K_M".to_string(),
                    size: "1 GB".to_string(),
                    size_bytes: 1_000_000_000,
                    repo: "ggml-org/Aion-1.0-Instruct-2.3B".to_string(),
                }],
            }],
            ..materialize(&AION, "ggml-org/Aion-1.0-Instruct-2.3B", &files()).unwrap()
        };
        assert!(already_present(&[by_repo], &AION));
        assert!(!already_present(&[], &AION));
    }
}
