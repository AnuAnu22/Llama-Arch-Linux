//! A speculative-decoding draft head a model repo can ship: a small extra
//! network that drafts the next few tokens cheaply, which llama-server then
//! verifies against the main weights in one pass — generation gets up to
//! ~2x faster with identical output.
//!
//! Repos ship heads as **sidecar** GGUFs named by their kind's prefix
//! (`mtp-….gguf`, `dflash-….gguf`, `dspark-….gguf`), matching the prefixes
//! llama.cpp itself keys on when it resolves siblings. An MTP head can also be
//! **embedded** in the main weights, which those builds tag into the main
//! file's name (`…-Q4_K_M-mtp.gguf`).
//!
//! Pure string classification — no I/O.

/// A draft head kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftHeadKind {
    /// Block-diffusion drafting: the head fills a whole block of tokens at
    /// once.
    Dflash,
    /// Block-diffusion drafting plus a Markov head, which llama.cpp ranks
    /// above plain DFlash.
    Dspark,
    /// Multi-token prediction: the head predicts a few tokens ahead.
    Mtp,
}

impl DraftHeadKind {
    /// The `--spec-type` value engaging this head.
    pub fn spec_type(self) -> &'static str {
        match self {
            DraftHeadKind::Dspark => "draft-dspark",
            DraftHeadKind::Dflash => "draft-dflash",
            DraftHeadKind::Mtp => "draft-mtp",
        }
    }
}

/// Sidecar filename prefixes, in llama.cpp's spelling, in preference order.
const SIDECAR_PREFIXES: &[(DraftHeadKind, &str)] = &[
    (DraftHeadKind::Dspark, "dspark-"),
    (DraftHeadKind::Dflash, "dflash-"),
    (DraftHeadKind::Mtp, "mtp-"),
];

/// The best draft head a repo file listing ships, or `None` when it ships
/// none. Preference: DSpark > DFlash > MTP. A sidecar is any `.gguf` whose
/// (lowercased) name starts with a kind's prefix.
pub fn detect_sidecar<I, S>(repo_files: I) -> Option<DraftHeadKind>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let files: Vec<String> = repo_files
        .into_iter()
        .map(|file| file.as_ref().to_ascii_lowercase())
        .collect();

    for (kind, prefix) in SIDECAR_PREFIXES {
        if files
            .iter()
            .any(|file| file.ends_with(".gguf") && file.starts_with(prefix))
        {
            return Some(*kind);
        }
    }
    None
}

/// True when a main model file's name tags an **embedded** MTP head — builds
/// with the head baked into the main weights name themselves with an `mtp`
/// token (`…-Q4_K_M-mtp.gguf`, `…-MTP-Q8_0.gguf`). The `mtp-` sidecar prefix
/// (file starts with it) is a separate file and does not tag the main weights.
pub fn has_embedded_mtp(file_name: &str) -> bool {
    let name = file_name.to_ascii_lowercase();
    name.ends_with(".gguf") && name.contains("-mtp")
}

/// The repo part of a server model id: `owner/repo:quant` → `owner/repo`. The
/// quant tag follows the last ':', which must come after the owner/repo '/'.
/// A bare id (a models-dir import name) has neither and is returned unchanged.
pub fn repo_from_model_id(model_id: &str) -> &str {
    match model_id.rfind(':') {
        Some(colon) if model_id.find('/').is_some_and(|slash| colon > slash) => &model_id[..colon],
        _ => model_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_types_match_llama_cpp() {
        assert_eq!(DraftHeadKind::Dspark.spec_type(), "draft-dspark");
        assert_eq!(DraftHeadKind::Dflash.spec_type(), "draft-dflash");
        assert_eq!(DraftHeadKind::Mtp.spec_type(), "draft-mtp");
    }

    #[test]
    fn detects_each_sidecar_kind() {
        assert_eq!(
            detect_sidecar(["model-Q4_K_M.gguf", "dspark-1b.gguf"]),
            Some(DraftHeadKind::Dspark)
        );
        assert_eq!(
            detect_sidecar(["model-Q4_K_M.gguf", "dflash-1b.gguf"]),
            Some(DraftHeadKind::Dflash)
        );
        assert_eq!(
            detect_sidecar(["model-Q4_K_M.gguf", "mtp-1b.gguf"]),
            Some(DraftHeadKind::Mtp)
        );
    }

    #[test]
    fn dspark_wins_over_dflash_wins_over_mtp() {
        assert_eq!(
            detect_sidecar(["mtp-a.gguf", "dflash-b.gguf", "dspark-c.gguf"]),
            Some(DraftHeadKind::Dspark)
        );
        assert_eq!(
            detect_sidecar(["mtp-a.gguf", "dflash-b.gguf"]),
            Some(DraftHeadKind::Dflash)
        );
    }

    #[test]
    fn detection_is_case_insensitive_and_requires_gguf() {
        assert_eq!(
            detect_sidecar(["DFLASH-1B.GGUF"]),
            Some(DraftHeadKind::Dflash)
        );
        assert_eq!(detect_sidecar(["dflash-1b.bin"]), None);
        assert_eq!(detect_sidecar(Vec::<String>::new()), None);
    }

    #[test]
    fn embedded_mtp_detection() {
        assert!(has_embedded_mtp("Qwen3.8-27B-Q4_K_M-mtp.gguf"));
        assert!(has_embedded_mtp("model-MTP-Q8_0.GGUF"));
        assert!(!has_embedded_mtp("model-Q4_K_M.gguf"));
        assert!(!has_embedded_mtp("mtp-sidecar.gguf"));
    }

    #[test]
    fn repo_is_extracted_from_a_quant_tagged_id() {
        assert_eq!(
            repo_from_model_id("ggml-org/gemma-4-E4B-it-GGUF:Q4_0"),
            "ggml-org/gemma-4-E4B-it-GGUF"
        );
        assert_eq!(repo_from_model_id("owner/repo:UD-Q4_K_XL"), "owner/repo");
        assert_eq!(repo_from_model_id("model.gguf"), "model.gguf");
        assert_eq!(repo_from_model_id("owner/repo"), "owner/repo");
    }
}
