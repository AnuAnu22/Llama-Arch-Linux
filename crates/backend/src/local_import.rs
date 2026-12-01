//! Importing a model file the user opened into the managed models directory.
//!
//! The llama router only resolves ids in its registry: files under its models
//! directory (or the Hugging Face cache). An arbitrary path answers 404, so
//! "open with" links (or copies) the model into the models dir and the
//! registry re-scans on `GET /models?reload=1` — no server restart.
//!
//! Hard link first: opening a 40 GB model must not duplicate 40 GB of disk.
//! Hard links need no elevation and are free on the same filesystem; the copy
//! fallback covers other volumes and link-hostile filesystems.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// How [`import`] materialized the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportOutcome {
    /// New hard links were created in the models folder.
    Linked,
    /// The files were copied (hard link impossible).
    Copied,
    /// An identical import is already present.
    AlreadyPresent,
}

/// The result of importing one opened model file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportResult {
    pub outcome: ImportOutcome,
    pub model_id: String,
    pub target_path: PathBuf,
    pub replaced_existing: bool,
    pub file_count: usize,
}

pub const SHARD_MARKER: &str = "-of-";
const DRAFT_PREFIXES: [&str; 3] = ["mtp-", "dspark-", "dflash-"];

/// Imports `source_path` into `models_dir`, preserving sidecars (mmproj,
/// draft, shards) when they sit next to the model.
pub fn import(source_path: &Path, models_dir: &Path) -> Result<ImportResult, String> {
    if !source_path.is_file() {
        return Err(format!(
            "model file not found: {}",
            source_path.display()
        ));
    }

    let source = if is_mmproj_path(source_path) {
        resolve_main_model_for_sidecar(source_path)?
    } else {
        source_path.to_path_buf()
    };

    let files = collect_model_files(&source)?;
    let model_id = derive_model_id(&source);
    std::fs::create_dir_all(models_dir)
        .map_err(|error| format!("could not create {}: {error}", models_dir.display()))?;

    if files.len() == 1 {
        import_single_file(&source, &model_id, models_dir)
    } else {
        import_model_directory(&files, &model_id, models_dir)
    }
}

/// The `.gguf` files that make up the opened model: the main file plus at most
/// one mmproj, one draft sidecar, and every shard of a multi-shard set.
pub fn collect_model_files(main_file: &Path) -> Result<Vec<PathBuf>, String> {
    let dir = main_file
        .parent()
        .ok_or_else(|| "the model file has no parent directory".to_string())?;
    let shard_base = shard_set_base(main_file);
    let quant_stem = shard_base
        .clone()
        .unwrap_or_else(|| file_stem(main_file));
    let main_name = main_file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut result = vec![main_file.to_path_buf()];
    let mut mmproj: Option<PathBuf> = None;
    let mut draft: Option<PathBuf> = None;
    let mut shards: BTreeSet<PathBuf> = BTreeSet::new();

    let entries = std::fs::read_dir(dir)
        .map_err(|error| format!("could not read {}: {error}", dir.display()))?;
    let mut names: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("gguf"))
        })
        .collect();
    names.sort_by(|left, right| {
        left.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .cmp(&right.file_name().unwrap_or_default().to_string_lossy())
    });

    for file in names {
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.eq_ignore_ascii_case(&main_name) {
            continue;
        }

        if is_mmproj_name(&name) {
            let replace = match &mmproj {
                None => true,
                Some(existing) => {
                    quant_tag_matches(&name, &quant_stem)
                        && !quant_tag_matches(
                            &existing
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy(),
                            &quant_stem,
                        )
                }
            };
            if replace {
                mmproj = Some(file);
            }
            continue;
        }

        if DRAFT_PREFIXES
            .iter()
            .any(|prefix| name.to_ascii_lowercase().starts_with(prefix))
        {
            if draft.is_none() {
                draft = Some(file);
            }
            continue;
        }

        if let Some(base) = &shard_base {
            if is_shard_of(&name, base) {
                shards.insert(file);
            }
        }
    }

    result.extend(shards);
    if let Some(draft) = draft {
        result.push(draft);
    }
    if let Some(mmproj) = mmproj {
        result.push(mmproj);
    }
    Ok(result)
}

/// True when the path's file name contains "mmproj".
pub fn is_mmproj_path(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase().contains("mmproj"))
        .unwrap_or(false)
}

/// The base of a multi-shard set (`base-00001-of-00002.gguf` → `base`), or
/// `None` for a single-file model.
pub fn shard_set_base(path: &Path) -> Option<String> {
    let stem = file_stem(path);
    let marker = stem.to_ascii_lowercase().find(SHARD_MARKER)?;
    let head = &stem[..marker];
    let tail = &stem[marker + SHARD_MARKER.len()..];
    let dash = head.rfind('-')?;
    let index = &head[dash + 1..];
    if index.chars().all(|character| character.is_ascii_digit())
        && !index.is_empty()
        && !tail.is_empty()
        && tail.chars().all(|character| character.is_ascii_digit())
    {
        Some(head[..dash].to_string())
    } else {
        None
    }
}

/// The model id the router derives from an import: the file stem, with a
/// multi-shard suffix stripped.
pub fn derive_model_id(path: &Path) -> String {
    if let Some(base) = shard_set_base(path) {
        return base;
    }
    let stem = file_stem(path);
    if stem.is_empty() {
        format!("imported-{}", std::process::id())
    } else {
        stem
    }
}

/// Whether a file name belongs to the shard set with the given base.
pub fn is_shard_of(file_name: &str, shard_base: &str) -> bool {
    shard_set_base(Path::new(file_name))
        .map(|base| base.eq_ignore_ascii_case(shard_base))
        .unwrap_or(false)
}

/// The trailing `-Q4_K_M` style quant tag of a model stem, if any.
pub fn extract_quant_tag(model_stem: &str) -> Option<String> {
    let dash = model_stem.rfind('-')?;
    let tag = &model_stem[dash + 1..];
    if (2..=6).contains(&tag.len())
        && tag.chars().any(|character| character.is_ascii_digit())
        && tag
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        Some(tag.to_string())
    } else {
        None
    }
}

/// Resolves the ultimate target of a symbolic link (the Hugging Face cache
/// stores snapshots as symlinks into `blobs/`) so a hard link aliases the real
/// file rather than a relative symlink that would break in the models dir.
pub fn resolve_link_target(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn import_single_file(source: &Path, model_id: &str, models_dir: &Path) -> Result<ImportResult, String> {
    let target = models_dir.join(format!("{model_id}.gguf"));
    if same_file(source, &target) {
        return Ok(ImportResult {
            outcome: ImportOutcome::AlreadyPresent,
            model_id: model_id.to_string(),
            target_path: target,
            replaced_existing: false,
            file_count: 1,
        });
    }
    if target.exists() {
        if is_same_content(source, &target) {
            return Ok(ImportResult {
                outcome: ImportOutcome::AlreadyPresent,
                model_id: model_id.to_string(),
                target_path: target,
                replaced_existing: false,
                file_count: 1,
            });
        }
        std::fs::remove_file(&target)
            .map_err(|error| format!("could not replace {}: {error}", target.display()))?;
    }
    let linked = link_or_copy(source, &target)?;
    Ok(ImportResult {
        outcome: if linked {
            ImportOutcome::Linked
        } else {
            ImportOutcome::Copied
        },
        model_id: model_id.to_string(),
        target_path: target,
        replaced_existing: false,
        file_count: 1,
    })
}

fn import_model_directory(
    files: &[PathBuf],
    model_id: &str,
    models_dir: &Path,
) -> Result<ImportResult, String> {
    let target_dir = models_dir.join(model_id);
    let mut replaced = false;
    if target_dir.is_dir() {
        let identical = files.iter().all(|source| {
            target_dir
                .join(source.file_name().unwrap_or_default())
                .exists()
        });
        if identical {
            return Ok(ImportResult {
                outcome: ImportOutcome::AlreadyPresent,
                model_id: model_id.to_string(),
                target_path: target_dir.join(
                    files[0]
                        .file_name()
                        .unwrap_or_default(),
                ),
                replaced_existing: false,
                file_count: files.len(),
            });
        }
        std::fs::remove_dir_all(&target_dir).map_err(|error| {
            format!("could not replace {}: {error}", target_dir.display())
        })?;
        replaced = true;
    }
    std::fs::create_dir_all(&target_dir).map_err(|error| {
        format!("could not create {}: {error}", target_dir.display())
    })?;

    let mut all_linked = true;
    for source in files {
        let name = source
            .file_name()
            .ok_or_else(|| "a source file has no name".to_string())?;
        let target = target_dir.join(name);
        all_linked &= link_or_copy(source, &target)?;
    }

    Ok(ImportResult {
        outcome: if all_linked {
            ImportOutcome::Linked
        } else {
            ImportOutcome::Copied
        },
        model_id: model_id.to_string(),
        target_path: target_dir.join(files[0].file_name().unwrap_or_default()),
        replaced_existing: replaced,
        file_count: files.len(),
    })
}

/// Hard-links the resolved source to `target`; copies when linking fails.
fn link_or_copy(source: &Path, target: &Path) -> Result<bool, String> {
    let resolved = resolve_link_target(source);
    if std::fs::hard_link(&resolved, target).is_ok() {
        return Ok(true);
    }
    std::fs::copy(source, target)
        .map_err(|error| format!("could not copy {}: {error}", source.display()))?;
    Ok(false)
}

fn resolve_main_model_for_sidecar(sidecar: &Path) -> Result<PathBuf, String> {
    let dir = sidecar
        .parent()
        .ok_or_else(|| "the sidecar file has no parent directory".to_string())?;
    let mut candidates = Vec::new();
    let entries = std::fs::read_dir(dir)
        .map_err(|error| format!("could not read {}: {error}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("gguf"))
        {
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_mmproj_name(&name)
            || DRAFT_PREFIXES
                .iter()
                .any(|prefix| name.to_ascii_lowercase().starts_with(prefix))
            || name.to_ascii_lowercase().contains(SHARD_MARKER)
        {
            continue;
        }
        candidates.push(path);
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        _ => Err(format!(
            "'{}' is a multimodal projector sidecar, not a model. Open the model file it belongs to instead.",
            sidecar.file_name().unwrap_or_default().to_string_lossy()
        )),
    }
}

fn is_mmproj_name(name: &str) -> bool {
    name.to_ascii_lowercase().contains("mmproj")
}

fn quant_tag_matches(name: &str, model_stem: &str) -> bool {
    extract_quant_tag(model_stem)
        .map(|tag| name.contains(&tag))
        .unwrap_or(false)
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn is_same_content(left: &Path, right: &Path) -> bool {
    let (Ok(left_meta), Ok(right_meta)) = (std::fs::metadata(left), std::fs::metadata(right)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if left_meta.ino() == right_meta.ino() && left_meta.dev() == right_meta.dev() {
            return true;
        }
    }
    left_meta.len() == right_meta.len()
        && left_meta.modified().ok() == right_meta.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "llama-import-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn single_file_import_links_or_copies_and_derives_the_stem() {
        let root = temp_dir("single");
        let source = root.join("MyModel-Q4_K_M.gguf");
        std::fs::write(&source, b"gguf").unwrap();
        let models = root.join("models");

        let result = import(&source, &models).unwrap();
        assert_eq!(result.model_id, "MyModel-Q4_K_M");
        assert_eq!(result.file_count, 1);
        assert!(models.join("MyModel-Q4_K_M.gguf").exists());
        assert!(matches!(
            result.outcome,
            ImportOutcome::Linked | ImportOutcome::Copied
        ));

        let again = import(&source, &models).unwrap();
        assert_eq!(again.outcome, ImportOutcome::AlreadyPresent);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn shard_set_imports_every_shard_into_a_directory() {
        let root = temp_dir("shards");
        let source = root.join("Big-00001-of-00002.gguf");
        std::fs::write(&source, b"one").unwrap();
        std::fs::write(root.join("Big-00002-of-00002.gguf"), b"two").unwrap();
        let models = root.join("models");

        let result = import(&source, &models).unwrap();
        assert_eq!(result.model_id, "Big");
        assert_eq!(result.file_count, 2); // main + the other shard
        assert!(models.join("Big/Big-00001-of-00002.gguf").exists());
        assert!(models.join("Big/Big-00002-of-00002.gguf").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sidecars_are_imported_with_the_model_and_keep_their_names() {
        let root = temp_dir("sidecars");
        let source = root.join("Vision-Q4_K_M.gguf");
        std::fs::write(&source, b"model").unwrap();
        std::fs::write(root.join("mmproj-Vision-Q4_K_M.gguf"), b"proj").unwrap();
        std::fs::write(root.join("mtp-Vision.gguf"), b"draft").unwrap();
        let models = root.join("models");

        let result = import(&source, &models).unwrap();
        assert_eq!(result.model_id, "Vision-Q4_K_M");
        assert_eq!(result.file_count, 3);
        assert!(models
            .join("Vision-Q4_K_M/mmproj-Vision-Q4_K_M.gguf")
            .exists());
        assert!(models.join("Vision-Q4_K_M/mtp-Vision.gguf").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn opening_an_mmproj_resolves_the_single_main_model() {
        let root = temp_dir("mmproj");
        let main = root.join("Vision-Q4_K_M.gguf");
        let sidecar = root.join("mmproj-Vision-Q4_K_M.gguf");
        std::fs::write(&main, b"model").unwrap();
        std::fs::write(&sidecar, b"proj").unwrap();
        let models = root.join("models");

        let result = import(&sidecar, &models).unwrap();
        assert_eq!(result.model_id, "Vision-Q4_K_M");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ambiguous_mmproj_is_rejected() {
        let root = temp_dir("ambiguous");
        std::fs::write(root.join("a.gguf"), b"a").unwrap();
        std::fs::write(root.join("b.gguf"), b"b").unwrap();
        let sidecar = root.join("mmproj-x.gguf");
        std::fs::write(&sidecar, b"p").unwrap();
        assert!(import(&sidecar, &root.join("models")).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn shard_base_and_quant_tag_parse() {
        assert_eq!(
            shard_set_base(Path::new("Big-00001-of-00002.gguf")),
            Some("Big".to_string())
        );
        assert_eq!(shard_set_base(Path::new("plain.gguf")), None);
        assert_eq!(
            extract_quant_tag("Vision-Q4_K_M"),
            Some("Q4_K_M".to_string())
        );
        assert_eq!(extract_quant_tag("Vision-Instruct"), None);
    }
}
