//! Discovery of models inside user-enrolled folders.
//!
//! A recursive walk finds main GGUFs and pairs each with at most one
//! `mmproj` projector and one draft sidecar from the same directory. Enrolled
//! models are rendered into the preset INI, so the server can load them where
//! they live — nothing is copied or moved.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::presets::EnrolledModel;

/// llama.cpp's speculative-decoding draft prefixes.
const DRAFT_PREFIXES: [&str; 3] = ["mtp-", "dspark-", "dflash-"];

/// Scans the enrolled roots recursively, skipping anything under the excluded
/// roots. Missing or unreadable roots are skipped; directory symlinks are not
/// followed (file symlinks count), so a loop cannot spiral the walk.
pub fn scan(roots: &[String], exclude_under: &[String]) -> Vec<EnrolledModel> {
    let excluded: Vec<PathBuf> = exclude_under
        .iter()
        .filter(|root| !root.trim().is_empty())
        .map(PathBuf::from)
        .collect();

    let mut by_path: BTreeMap<PathBuf, (Option<PathBuf>, Option<PathBuf>)> = BTreeMap::new();
    let mut stack: Vec<PathBuf> = roots
        .iter()
        .filter(|root| !root.trim().is_empty())
        .map(PathBuf::from)
        .collect();

    while let Some(dir) = stack.pop() {
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = Vec::new();
        let mut subdirs: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // `file_type` does not follow symlinks: a symlinked file is a
            // symlink here, not a file. Resolve it explicitly; directory links
            // are skipped entirely.
            if file_type.is_symlink() {
                if path.is_file() {
                    files.push(path);
                }
                continue;
            }
            if file_type.is_dir() {
                subdirs.push(path);
            } else {
                files.push(path);
            }
        }
        files.sort();

        for file in files {
            let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !name.to_ascii_lowercase().ends_with(".gguf") || !is_main_model_file(name) {
                continue;
            }
            if excluded.iter().any(|exclude| file.starts_with(exclude)) {
                continue;
            }
            by_path.entry(file).or_insert((None, None));
        }

        for subdir in subdirs {
            stack.push(subdir);
        }
    }

    // Pair sidecars from the same directory.
    let mut by_dir: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for path in by_path.keys() {
        if let Some(parent) = path.parent() {
            by_dir
                .entry(parent.to_path_buf())
                .or_default()
                .push(path.clone());
        }
    }
    for (dir, mains) in by_dir {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut ggufs: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
            })
            .collect();
        ggufs.sort();

        for main in mains {
            let quant = extract_quant(&main);
            let mut mmproj: Option<PathBuf> = None;
            let mut draft: Option<PathBuf> = None;
            for candidate in &ggufs {
                if candidate == &main {
                    continue;
                }
                let Some(name) = candidate.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if is_mmproj_name(name) {
                    // Prefer a projector carrying the model's quant tag; the
                    // first candidate otherwise wins.
                    let better = mmproj.is_none()
                        || (quant.is_some()
                            && extract_quant(candidate).is_some()
                            && extract_quant(candidate) == quant);
                    if better {
                        mmproj = Some(candidate.clone());
                    }
                } else if is_draft_name(name) && draft.is_none() {
                    draft = Some(candidate.clone());
                }
            }
            if let Some(pair) = by_path.get_mut(&main) {
                *pair = (mmproj, draft);
            }
        }
    }

    name_and_order(by_path)
}

/// A cheap fingerprint of every GGUF file under `roots`: the sorted paths
/// plus each file's length and modification time.
///
/// The shell polls this instead of holding an inotify watch, so the equivalent
/// of the Windows `EnrolledFolderWatcher` works on filesystems without change
/// notifications (SMB/NFS) too. Two equal fingerprints mean a recursive scan
/// would return the same models.
pub fn fingerprint(roots: &[String]) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::time::UNIX_EPOCH;

    let mut paths: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<PathBuf> = roots
        .iter()
        .filter(|root| !root.trim().is_empty())
        .map(PathBuf::from)
        .collect();

    while let Some(dir) = stack.pop() {
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // Directory symlinks are skipped (no loops); file symlinks count.
            if file_type.is_symlink() {
                if path.is_file() && is_gguf_file(&path) {
                    paths.push(path);
                }
                continue;
            }
            if file_type.is_dir() {
                stack.push(path);
            } else if is_gguf_file(&path) {
                paths.push(path);
            }
        }
    }
    paths.sort();

    let mut hasher = DefaultHasher::new();
    for path in paths {
        path.hash(&mut hasher);
        if let Ok(metadata) = std::fs::metadata(&path) {
            metadata.len().hash(&mut hasher);
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0);
            modified.hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn is_gguf_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gguf"))
}

/// Whether a file is a main model (not a projector, draft head, or shard
/// continuation).
pub fn is_main_model_file(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    if is_mmproj_name(file_name) || lower.starts_with("mtp-") || lower.starts_with("dspark-") {
        return false;
    }
    if lower.starts_with("dflash-") {
        return false;
    }
    // Count a shard set once, by its first shard.
    if let Some(index) = shard_index(file_name) {
        return index == 1;
    }
    true
}

/// The 1-based shard index for `base-00001-of-00002.gguf`, when the name is a
/// shard member.
pub fn shard_index(file_name: &str) -> Option<u32> {
    let stem = file_name
        .strip_suffix(".gguf")
        .or_else(|| file_name.strip_suffix(".GGUF"))?;
    let marker = stem.to_ascii_lowercase().find("-of-")?;
    let head = &stem[..marker];
    let tail = &stem[marker + 4..];
    if tail.is_empty() || !tail.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    let dash = head.rfind('-')?;
    let index = &head[dash + 1..];
    if index.is_empty() || !index.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    index.parse().ok()
}

/// The base name of a shard set (`base-00001-of-00002.gguf` → `base`).
pub fn shard_set_base(file_name: &str) -> Option<String> {
    shard_index(file_name)?;
    let stem = file_name.strip_suffix(".gguf")?;
    let marker = stem.to_ascii_lowercase().find("-of-")?;
    let head = &stem[..marker];
    let dash = head.rfind('-')?;
    Some(head[..dash].to_string())
}

fn is_mmproj_name(file_name: &str) -> bool {
    file_name.to_ascii_lowercase().contains("mmproj")
}

fn is_draft_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    DRAFT_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// Extracts a quant tag (`Q4_K_M`, `mxfp4`, …) from a file name.
fn extract_quant(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    stem.split('-')
        .map(str::trim)
        .find(|part| {
            part.len() > 1
                && (part.starts_with('Q') || part.to_ascii_lowercase().starts_with("mxfp"))
        })
        .map(str::to_string)
}

fn name_and_order(
    by_path: BTreeMap<PathBuf, (Option<PathBuf>, Option<PathBuf>)>,
) -> Vec<EnrolledModel> {
    let entries: Vec<(PathBuf, Option<PathBuf>, Option<PathBuf>, String)> = by_path
        .into_iter()
        .filter_map(|(path, (mmproj, draft))| {
            let stem = path.file_stem()?.to_str()?.to_string();
            Some((path, mmproj, draft, stem))
        })
        .collect();

    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, _, _, stem) in &entries {
        *counts.entry(stem.to_ascii_lowercase()).or_default() += 1;
    }
    let mut taken: std::collections::HashSet<String> = entries
        .iter()
        .filter(|(_, _, _, stem)| counts.get(&stem.to_ascii_lowercase()).copied() == Some(1))
        .map(|(_, _, _, stem)| stem.to_ascii_lowercase())
        .collect();

    let mut models = Vec::with_capacity(entries.len());
    for (path, mmproj, draft, stem) in entries {
        let shared = counts.get(&stem.to_ascii_lowercase()).copied().unwrap_or(1) > 1;
        let mut name = stem;
        if shared {
            let mut parent = path.parent();
            if let Some(first) = parent
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
            {
                name = format!("{first}-{name}");
                parent = parent.and_then(Path::parent);
            }
            let mut counter = 2;
            while taken.contains(&name.to_ascii_lowercase()) {
                if let Some(next) = parent
                    .and_then(Path::file_name)
                    .and_then(|name| name.to_str())
                {
                    name = format!("{next}-{name}");
                    parent = parent.and_then(Path::parent);
                } else {
                    name = format!("{name}-{counter}");
                    counter += 1;
                }
            }
        }
        taken.insert(name.to_ascii_lowercase());
        models.push(EnrolledModel {
            name,
            model_path: path,
            mmproj_path: mmproj,
            draft_path: draft,
        });
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: usize) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(path, vec![0u8; bytes]).expect("write");
    }

    #[test]
    fn shard_rules_match_digit_runs_on_both_sides() {
        assert_eq!(shard_index("big-00001-of-00002.gguf"), Some(1));
        assert_eq!(shard_index("big-00002-of-00002.gguf"), Some(2));
        assert_eq!(
            shard_set_base("big-00002-of-00002.gguf").as_deref(),
            Some("big")
        );
        assert_eq!(shard_index("big-of-many.gguf"), None);
        assert_eq!(shard_index("plain.gguf"), None);
    }

    #[test]
    fn main_model_rules_exclude_sidecars_and_later_shards() {
        assert!(is_main_model_file("model-Q4_K_M.gguf"));
        assert!(!is_main_model_file("mmproj-model.gguf"));
        assert!(!is_main_model_file("mtp-model.gguf"));
        assert!(!is_main_model_file("dspark-model.gguf"));
        assert!(!is_main_model_file("dflash-model.gguf"));
        assert!(is_main_model_file("big-00001-of-00002.gguf"));
        assert!(!is_main_model_file("big-00002-of-00002.gguf"));
    }

    #[test]
    fn scans_recursively_and_pairs_sidecars() {
        let root = PathBuf::from("/tmp/opencode/llama-enrolled-test");
        let _ = std::fs::remove_dir_all(&root);
        let models = root.join("models");
        write(&models.join("alpha-Q4_K_M.gguf"), 10);
        write(&models.join("mmproj-alpha-f16.gguf"), 5);
        write(&models.join("dspark-alpha.gguf"), 5);
        write(&models.join("alpha-Q4_K_M-00001-of-00002.gguf"), 10);
        write(&models.join("alpha-Q4_K_M-00002-of-00002.gguf"), 10);
        write(&models.join("nested/beta-Q8_0.gguf"), 10);

        let scanned = scan(&[models.to_string_lossy().into_owned()], &[]);
        let names: Vec<&str> = scanned.iter().map(|model| model.name.as_str()).collect();
        assert!(names.contains(&"alpha-Q4_K_M"));
        assert!(names.contains(&"beta-Q8_0"));

        let alpha = scanned
            .iter()
            .find(|model| model.name == "alpha-Q4_K_M")
            .expect("alpha");
        assert!(alpha.mmproj_path.is_some());
        assert!(alpha.draft_path.is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn excludes_the_cache_and_follows_file_symlinks() {
        let root = PathBuf::from("/tmp/opencode/llama-enrolled-exclude");
        let _ = std::fs::remove_dir_all(&root);
        let cache = root.join("cache");
        let folder = root.join("extra");
        write(&cache.join("cached-Q4_K_M.gguf"), 10);
        write(&folder.join("real-Q4_K_M.gguf"), 10);
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(
                folder.join("real-Q4_K_M.gguf"),
                folder.join("link-Q4_K_M.gguf"),
            )
            .expect("symlink");
        }

        let scanned = scan(
            &[root.to_string_lossy().into_owned()],
            &[cache.to_string_lossy().into_owned()],
        );
        let names: Vec<&str> = scanned.iter().map(|model| model.name.as_str()).collect();
        assert!(!names.contains(&"cached-Q4_K_M"));
        assert!(names.contains(&"real-Q4_K_M"));
        #[cfg(unix)]
        assert!(names.contains(&"link-Q4_K_M"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_stems_get_parent_prefixed_names() {
        let root = PathBuf::from("/tmp/opencode/llama-enrolled-dup");
        let _ = std::fs::remove_dir_all(&root);
        write(&root.join("a/model-Q4_K_M.gguf"), 10);
        write(&root.join("b/model-Q4_K_M.gguf"), 10);

        let scanned = scan(&[root.to_string_lossy().into_owned()], &[]);
        let names: Vec<&str> = scanned.iter().map(|model| model.name.as_str()).collect();
        assert!(names.contains(&"a-model-Q4_K_M"));
        assert!(names.contains(&"b-model-Q4_K_M"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_roots_scan_to_empty() {
        assert!(scan(&["/nonexistent/llama-enrolled".to_string()], &[]).is_empty());
    }

    #[test]
    fn fingerprint_tracks_gguf_changes_only() {
        let root = PathBuf::from("/tmp/opencode/llama-enrolled-fingerprint");
        let _ = std::fs::remove_dir_all(&root);
        write(&root.join("a-Q4_K_M.gguf"), 10);
        let roots = [root.to_string_lossy().into_owned()];
        let first = fingerprint(&roots);
        assert_eq!(first, fingerprint(&roots), "stable without changes");

        write(&root.join("notes.txt"), 10);
        assert_eq!(first, fingerprint(&roots), "non-GGUF files are ignored");

        write(&root.join("b-Q8_0.gguf"), 10);
        assert_ne!(first, fingerprint(&roots), "a new model changes it");

        std::fs::remove_file(root.join("b-Q8_0.gguf")).expect("remove");
        assert_eq!(
            first,
            fingerprint(&roots),
            "removal returns to the old state"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
