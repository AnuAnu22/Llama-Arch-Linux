//! Derives a model-family brand from a model's NAME when no catalog entry
//! exists for it (an imported `.gguf`, a folder-enrolled model, a Hub repo
//! outside the catalog) — so those models still get their family's logo
//! instead of an empty tile.
//!
//! Known family keywords match inside the name (`gemma-3-1b-it-qat-Q4_0` →
//! `gemma`, `Qwen3.8-27B` → `qwen`); the brands are the ones the bundled logos
//! cover. Pure — no I/O — so the mapping rules are unit-testable.

/// Family keywords → brand, in the order the app's brand→logo table uses.
/// `gpt` specifically rejects GPTQ (the quantization format, not the family).
const PATTERNS: &[(&str, &str)] = &[
    ("qwen", "qwen"),
    ("gemma", "gemma"),
    ("openai", "gpt"),
    ("gpt", "gpt"),
    ("ministral", "mistral"),
    ("devstral", "mistral"),
    ("magistral", "mistral"),
    ("mistral", "mistral"),
    ("glm", "z"),
    ("nemotron", "nvidia"),
    ("nvidia", "nvidia"),
];

/// The brand whose logo fits `name`, or `None` when the name matches no known
/// family (the caller falls back to the author avatar / generic model icon).
pub fn brand_from_name(name: Option<&str>) -> Option<&'static str> {
    let name = name?;
    if name.trim().is_empty() {
        return None;
    }

    let lowered = name.to_ascii_lowercase();
    for (keyword, brand) in PATTERNS {
        if *keyword == "gpt" {
            // Match the GPT family but not GPTQ (a quantization format).
            if let Some(index) = find_word(&lowered, "gpt") {
                let after = &lowered[index + 3..];
                if !after.starts_with('q') {
                    return Some(brand);
                }
            }
            continue;
        }
        if find_word(&lowered, keyword).is_some() {
            return Some(brand);
        }
    }
    None
}

/// Finds `keyword` at a word boundary (the character before it is not a
/// letter or digit).
fn find_word(haystack: &str, keyword: &str) -> Option<usize> {
    let mut search = 0;
    while let Some(relative) = haystack[search..].find(keyword) {
        let index = search + relative;
        let boundary = index == 0
            || !haystack[..index]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        if boundary {
            return Some(index);
        }
        search = index + keyword.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_families_map_to_brands() {
        let cases = [
            ("gemma-3-1b-it-qat-Q4_0", Some("gemma")),
            ("Qwen3.8-27B", Some("qwen")),
            ("Qwen2.5-Coder-7B", Some("qwen")),
            ("Llama-3.1-8B", None),
            ("Mixtral-8x7B", None),
            ("Mistral-Small", Some("mistral")),
            ("Ministral-8B", Some("mistral")),
            ("Devstral-Small", Some("mistral")),
            ("Magistral-Small", Some("mistral")),
            ("GLM-4.5", Some("z")),
            ("Nemotron-4", Some("nvidia")),
            ("NVIDIA-Nemotron", Some("nvidia")),
            ("OpenAI-GPT-OSS", Some("gpt")),
            ("gpt-oss-120b", Some("gpt")),
        ];
        for (name, expected) in cases {
            assert_eq!(brand_from_name(Some(name)), expected, "{name}");
        }
    }

    #[test]
    fn gptq_is_not_the_gpt_family() {
        assert_eq!(brand_from_name(Some("some-model-GPTQ")), None);
        assert_eq!(brand_from_name(Some("model.gptq")), None);
    }

    #[test]
    fn blank_names_have_no_brand() {
        assert_eq!(brand_from_name(None), None);
        assert_eq!(brand_from_name(Some("")), None);
        assert_eq!(brand_from_name(Some("   ")), None);
    }

    #[test]
    fn matching_is_case_insensitive() {
        assert_eq!(brand_from_name(Some("GEMMA-2B")), Some("gemma"));
        assert_eq!(brand_from_name(Some("QWEN-7B")), Some("qwen"));
    }

    #[test]
    fn keyword_must_start_a_word() {
        assert_eq!(brand_from_name(Some("notqwenmodel")), None);
    }
}
