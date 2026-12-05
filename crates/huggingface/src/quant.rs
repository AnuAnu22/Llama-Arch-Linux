//! GGUF build discovery and quantization selection for Hugging Face repos.
//!
//! Mirrors the Windows app's `QuantSelection`: group a repo's GGUF files into
//! one build per quant label (sidecars excluded, shard sets summed), then pick
//! the build to download — an explicit label wins verbatim; otherwise the
//! conservative ladder (Q4_K_M, then Q4_0) applies on an unknown budget and
//! the largest fitting build on a known one.

use std::sync::OnceLock;

use regex::Regex;

use crate::RepoFile;
use crate::Repository;

/// The conservative quant requested when nothing else can be identified.
pub const CONSERVATIVE_QUANT: &str = "Q4_K_M";

/// Hardware-fit levels shared by download selection and the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareFitLevel {
    /// Comfortably within the memory budget.
    Fit,
    /// Tight, slightly over, or unknown.
    Might,
    /// Past the budget by more than the estimate's error bars.
    NoWay,
}

/// Fit when the footprint is at most this fraction of the budget.
pub const COMFORT_FACTOR: f64 = 0.9;

/// Might (rather than NoWay) while the footprint is at most this fraction.
pub const OPTIMISM_FACTOR: f64 = 1.25;

/// The band decision: `required` against `budget`. An unknown requirement (0)
/// or budget (0) lands on [`HardwareFitLevel::Might`] — never a hard "no way"
/// on a guess we don't have.
pub fn classify_fit(required_bytes: u64, budget_bytes: u64) -> HardwareFitLevel {
    if required_bytes == 0 || budget_bytes == 0 {
        return HardwareFitLevel::Might;
    }
    let required = required_bytes as f64;
    let budget = budget_bytes as f64;
    if required <= budget * COMFORT_FACTOR {
        HardwareFitLevel::Fit
    } else if required <= budget * OPTIMISM_FACTOR {
        HardwareFitLevel::Might
    } else {
        HardwareFitLevel::NoWay
    }
}

/// True for files that are never a main weight: `mmproj` projectors,
/// `imatrix` calibration files, and standalone draft-head sidecars.
pub fn is_sidecar(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    if lower.contains("mmproj") || lower.contains("imatrix") {
        return true;
    }
    ["mtp-", "dflash-", "dspark-", "eagle3-"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// The complete quant label a filename carries, canonicalized to uppercase —
/// e.g. `model-Q4_K_M.gguf` → `Q4_K_M`, `GLM-4.5-Air-UD-Q4_K_M.gguf` →
/// `UD-Q4_K_M`, `Q4_K_M_XXL` retained. The last match wins (the quant is
/// conventionally the final label).
pub fn extract_quant_label(file_name: &str) -> Option<String> {
    let base = base_name(file_name);
    let regex = quant_label_regex();
    regex
        .find_iter(base)
        .last()
        .map(|matched| matched.as_str().to_ascii_uppercase())
}

/// [`extract_quant_label`] without the `UD-` prefix — the tag the server
/// model id (`repo:quant`) uses.
pub fn extract_quant_tag(file_name: &str) -> Option<String> {
    let label = extract_quant_label(file_name)?;
    Some(label.strip_prefix("UD-").unwrap_or(&label).to_string())
}

/// Groups a repo's files into one build per quant label: main-weight GGUFs
/// only (sidecars excluded), shard sets summed into their quant's total size,
/// builds sorted by label for determinism. Files without a recognizable label
/// are skipped — they can't be named in the `repo:quant` form the server
/// download requires.
pub fn builds_for(repo_id: &str, files: &[RepoFile]) -> Vec<Repository> {
    use std::collections::BTreeMap;

    let mut groups: BTreeMap<String, (u64, String)> = BTreeMap::new();
    for file in files {
        let name = base_name(&file.path);
        if !name.to_ascii_lowercase().ends_with(".gguf") || is_sidecar(name) {
            continue;
        }
        let Some(tag) = extract_quant_label(name) else {
            continue;
        };
        groups
            .entry(tag)
            .and_modify(|group| {
                group.0 = group.0.saturating_add(file.size_bytes);
                if file.path < group.1 {
                    group.1 = file.path.clone();
                }
            })
            .or_insert((file.size_bytes, file.path.clone()));
    }

    groups
        .into_iter()
        .map(|(tag, (size, _))| {
            Repository::new(
                repo_id,
                String::new(),
                String::new(),
                String::new(),
                crate::format_size(size),
                size,
            )
            .with_quant(tag)
        })
        .collect()
}

/// Chooses the build to install from `builds`.
///
/// - A non-empty `requested_quant` (from a specific GGUF file link) must match
///   exactly; no substitution is made.
/// - An unknown budget (0 or `u64::MAX`) uses the conservative ladder.
/// - A known budget prefers a fitting Q4_K_M/Q4_0, then the largest build
///   that is not a definite NoWay; `None` when nothing fits.
pub fn select_quant(
    builds: &[Repository],
    budget_bytes: u64,
    requested_quant: Option<&str>,
) -> Option<Repository> {
    if builds.is_empty() {
        return None;
    }
    if let Some(requested) = requested_quant.filter(|quant| !quant.trim().is_empty()) {
        return select_explicit(builds, requested);
    }
    if budget_bytes == 0 || budget_bytes == u64::MAX {
        return conservative_pick(builds);
    }

    let acceptable: Vec<&Repository> = builds
        .iter()
        .filter(|build| classify_fit(build.size_bytes, budget_bytes) != HardwareFitLevel::NoWay)
        .collect();
    if acceptable.is_empty() {
        return None;
    }

    let measurable: Vec<&Repository> = acceptable
        .iter()
        .copied()
        .filter(|build| build.size_bytes > 0)
        .collect();
    if !measurable.is_empty() {
        return preferred_pick(&measurable)
            .or_else(|| by_size(&measurable, true))
            .cloned();
    }
    conservative_pick(&acceptable.iter().copied().cloned().collect::<Vec<_>>())
}

fn select_explicit(builds: &[Repository], requested: &str) -> Option<Repository> {
    let requested = normalize_explicit_quant(requested)?;
    let exact: Vec<&Repository> = builds
        .iter()
        .filter(|build| {
            normalize_explicit_quant(&build.quant)
                .is_some_and(|quant| quant.eq_ignore_ascii_case(&requested))
        })
        .collect();
    if !exact.is_empty() {
        return by_size(&exact, true).cloned();
    }

    let canonical = extract_quant_tag(&requested)?;
    if canonical != requested {
        return None; // a prefixed/suffixed request must match that exact label
    }
    let compatible: Vec<&Repository> = builds
        .iter()
        .filter(|build| {
            extract_quant_tag(&build.quant).is_some_and(|tag| tag.eq_ignore_ascii_case(&canonical))
        })
        .collect();
    if compatible.is_empty() {
        None
    } else {
        by_size(&compatible, true).cloned()
    }
}

fn preferred_pick<'a>(pool: &[&'a Repository]) -> Option<&'a Repository> {
    for tag in [CONSERVATIVE_QUANT, "Q4_0"] {
        let tagged: Vec<&Repository> = pool
            .iter()
            .copied()
            .filter(|build| {
                extract_quant_tag(&build.quant)
                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(tag))
            })
            .collect();
        if !tagged.is_empty() {
            return by_size(&tagged, true);
        }
    }
    None
}

fn conservative_pick(pool: &[Repository]) -> Option<Repository> {
    let refs: Vec<&Repository> = pool.iter().collect();
    if let Some(preferred) = preferred_pick(&refs) {
        return Some(preferred.clone());
    }
    let known: Vec<&Repository> = refs
        .iter()
        .copied()
        .filter(|build| build.size_bytes > 0)
        .collect();
    if !known.is_empty() {
        return by_size(&known, false).cloned();
    }
    pool.iter()
        .min_by(|left, right| {
            left.quant
                .cmp(&right.quant)
                .then_with(|| left.name.cmp(&right.name))
        })
        .cloned()
}

fn by_size<'a>(pool: &[&'a Repository], largest: bool) -> Option<&'a Repository> {
    pool.iter().copied().min_by(|left, right| {
        let ordering = if largest {
            right.size_bytes.cmp(&left.size_bytes)
        } else {
            left.size_bytes.cmp(&right.size_bytes)
        };
        ordering
            .then_with(|| left.quant.cmp(&right.quant))
            .then_with(|| left.name.cmp(&right.name))
    })
}

fn normalize_explicit_quant(quant: &str) -> Option<String> {
    let regex = explicit_quant_regex();
    regex
        .find(quant)
        .map(|matched| matched.as_str().to_ascii_uppercase())
}

fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Hugging Face's GGUF label grammar, mirroring huggingface.js.
const QUANT_LABEL_PATTERN: &str = concat!(
    r"(?:UD-)?(?:F32|F16|Q4_0|Q4_1|Q4_1_SOME_F16|Q4_2|Q4_3|Q8_0|Q8_1|Q8_K_S|Q8_K_M|",
    r"Q5_0|Q5_1|Q2_K|Q3_K_S|Q3_K_M|Q3_K_L|Q4_K_S|Q4_K_M|Q5_K_S|Q5_K_M|Q6_K|",
    r"IQ2_XXS|IQ2_XS|Q2_K_S|IQ3_XS|IQ3_XXS|IQ1_S|IQ4_NL|IQ3_S|IQ3_M|IQ2_S|IQ2_M|",
    r"IQ4_XS|IQ1_M|BF16|Q4_0_4_4|Q4_0_4_8|Q4_0_8_8|TQ1_0|TQ2_0|Q2_0|F8_E4M3|",
    r"MXFP4_MOE|MXFP4|NVFP4|Q1_0|Q2_K_XL|Q3_K_XL|Q4_K_XL|Q5_K_XL|Q6_K_XL|Q8_K_XL)(?:_[A-Z]+)?"
);

fn quant_label_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(&format!("(?i){QUANT_LABEL_PATTERN}")).expect("valid quant label regex")
    })
}

fn explicit_quant_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(&format!("(?i)^{QUANT_LABEL_PATTERN}$")).expect("valid explicit quant regex")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64) -> RepoFile {
        RepoFile {
            path: path.to_string(),
            size_bytes: size,
        }
    }

    #[test]
    fn extracts_the_last_canonical_label_and_strips_ud_for_tags() {
        assert_eq!(
            extract_quant_label("model-Q4_K_M.gguf").as_deref(),
            Some("Q4_K_M")
        );
        assert_eq!(
            extract_quant_label("GLM-4.5-Air-UD-Q4_K_M.gguf").as_deref(),
            Some("UD-Q4_K_M")
        );
        assert_eq!(
            extract_quant_tag("GLM-4.5-Air-UD-Q4_K_M.gguf").as_deref(),
            Some("Q4_K_M")
        );
        assert_eq!(
            extract_quant_label("gpt-oss-20b-mxfp4.gguf").as_deref(),
            Some("MXFP4")
        );
        assert_eq!(extract_quant_label("readme.txt"), None);
        assert_eq!(extract_quant_label("model.gguf"), None);
    }

    #[test]
    fn groups_shards_and_skips_sidecars() {
        let files = vec![
            file("model-Q4_K_M-00001-of-00002.gguf", 100),
            file("model-Q4_K_M-00002-of-00002.gguf", 150),
            file("model-Q8_0.gguf", 400),
            file("mmproj-model-f16.gguf", 50),
            file("dspark-model.gguf", 50),
            file("imatrix.gguf", 5),
            file("model.gguf", 1000),
        ];
        let builds = builds_for("org/model-GGUF", &files);
        assert_eq!(builds.len(), 2);
        let q4 = builds
            .iter()
            .find(|build| build.quant == "Q4_K_M")
            .expect("q4");
        assert_eq!(q4.size_bytes, 250);
        assert_eq!(q4.size, "250 B");
        assert_eq!(q4.server_model_id, "org/model-GGUF:Q4_K_M");
    }

    #[test]
    fn unknown_budget_prefers_the_conservative_ladder() {
        let builds = builds_for(
            "org/model-GGUF",
            &[
                file("model-Q2_K.gguf", 100),
                file("model-Q4_0.gguf", 300),
                file("model-Q8_0.gguf", 900),
            ],
        );
        let pick = select_quant(&builds, 0, None).expect("pick");
        assert_eq!(pick.quant, "Q4_0");
    }

    #[test]
    fn known_budget_prefers_q4_k_m_and_refuses_when_nothing_fits() {
        let builds = builds_for(
            "org/model-GGUF",
            &[
                file("model-Q4_K_M.gguf", 400),
                file("model-Q8_0.gguf", 900),
                file("model-F16.gguf", 1800),
            ],
        );
        let pick = select_quant(&builds, 1000, None).expect("pick");
        assert_eq!(pick.quant, "Q4_K_M");

        // A 500-byte budget leaves Q4_K_M at 80% (Fit) — still acceptable.
        assert!(select_quant(&builds, 500, None).is_some());
        // A 200-byte budget is NoWay for every build.
        assert!(select_quant(&builds, 200, None).is_none());
    }

    #[test]
    fn explicit_quant_must_match_exactly() {
        let builds = builds_for(
            "org/model-GGUF",
            &[
                file("model-UD-Q4_K_M.gguf", 400),
                file("model-Q8_0.gguf", 900),
            ],
        );
        let pick = select_quant(&builds, 0, Some("UD-Q4_K_M")).expect("explicit");
        assert_eq!(pick.quant, "UD-Q4_K_M");
        // A plain tag may fall back to the prefixed build when no plain one exists.
        let compatible = select_quant(&builds, 0, Some("Q4_K_M")).expect("compatible");
        assert_eq!(compatible.quant, "UD-Q4_K_M");
        // An unknown explicit label is a hard miss, never a substitution.
        assert!(select_quant(&builds, 0, Some("Q2_K")).is_none());
    }

    #[test]
    fn fit_bands_match_the_windows_heuristic() {
        assert_eq!(classify_fit(0, 100), HardwareFitLevel::Might);
        assert_eq!(classify_fit(100, 0), HardwareFitLevel::Might);
        assert_eq!(classify_fit(90, 100), HardwareFitLevel::Fit);
        assert_eq!(classify_fit(91, 100), HardwareFitLevel::Might);
        assert_eq!(classify_fit(125, 100), HardwareFitLevel::Might);
        assert_eq!(classify_fit(126, 100), HardwareFitLevel::NoWay);
    }
}
