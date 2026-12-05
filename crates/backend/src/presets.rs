//! Rendering of the `--models-preset` INI the managed server reads.
//!
//! The file carries per-model overrides the app owns: context length,
//! speculative-decoding type, and enrolled local model paths.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use llama_common::paths;

/// One enrolled model discovered in a user folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolledModel {
    /// Server model id (the GGUF file stem).
    pub name: String,
    /// Absolute path to the GGUF.
    pub model_path: PathBuf,
    /// Optional multimodal projector next to the model.
    pub mmproj_path: Option<PathBuf>,
    /// Optional draft model for speculative decoding.
    pub draft_path: Option<PathBuf>,
}

/// The preset data rendered into the INI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetConfig {
    /// Per-model context length, keyed by server model id.
    pub context_lengths: BTreeMap<String, i64>,
    /// Per-model speculative-decoding type, keyed by server model id.
    pub speculative_types: BTreeMap<String, String>,
    /// Enrolled local models, keyed by server model id.
    pub enrolled_models: BTreeMap<String, EnrolledModel>,
}

/// The preset file path under the app state directory.
pub fn preset_path() -> PathBuf {
    paths::state_dir().join("models.ini")
}

/// Whether an id can head a preset section: non-empty, no brackets (either
/// would end the section early and misapply the preset), and no control
/// characters (CR/LF would inject whole lines).
pub fn is_safe_section_id(id: &str) -> bool {
    !id.trim().is_empty()
        && !id
            .chars()
            .any(|character| matches!(character, '[' | ']') || character.is_control())
}

/// Whether a value can follow a preset key: non-empty, no control characters
/// (CR/LF would inject whole lines).
pub fn is_safe_ini_value(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

/// Renders the preset INI. Sections appear once per model id, in a stable
/// order (context lengths, then speculative types, then enrolled models);
/// invalid ids and values are dropped rather than escaped.
pub fn render(preset: &PresetConfig) -> String {
    let mut ids: Vec<&String> = Vec::new();
    for id in preset
        .context_lengths
        .keys()
        .chain(preset.speculative_types.keys())
        .chain(preset.enrolled_models.keys())
    {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.sort();

    let mut output = String::new();
    for id in ids {
        if !is_safe_section_id(id) {
            continue;
        }
        let context = preset.context_lengths.get(id).filter(|value| **value > 0);
        let kind = preset
            .speculative_types
            .get(id)
            .filter(|value| is_safe_ini_value(value));
        let enrolled = preset.enrolled_models.get(id);
        if context.is_none() && kind.is_none() && enrolled.is_none() {
            continue;
        }
        output.push('[');
        output.push_str(id);
        output.push_str("]\n");
        if let Some(context) = context {
            output.push_str(&format!("ctx-size = {context}\n"));
        }
        if let Some(kind) = kind {
            output.push_str(&format!("spec-type = {kind}\n"));
        }
        if let Some(model) = enrolled {
            output.push_str(&format!("model = {}\n", model.model_path.display()));
            if let Some(mmproj) = &model.mmproj_path {
                output.push_str(&format!("mmproj = {}\n", mmproj.display()));
            }
            if let Some(draft) = &model.draft_path {
                output.push_str(&format!("spec-draft-model = {}\n", draft.display()));
            }
        }
        output.push('\n');
    }
    output
}

/// Writes the rendered preset INI, returning its path. The file is written
/// even when empty: the server is launched with `--models-preset`
/// unconditionally, so a mid-session reload always has a file to read.
pub fn write(preset: &PresetConfig, path: &Path) -> std::io::Result<PathBuf> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, render(preset))?;
    Ok(path.to_path_buf())
}

/// Merges user-owned overrides (`models.user.ini`) into the rendered preset:
/// the user file wins per key, section headers are preserved, and the user
/// file itself is never modified.
pub fn merge_user_overrides(rendered: &str, overrides: &str) -> String {
    let overrides = overrides.trim();
    if overrides.is_empty() {
        return rendered.to_string();
    }
    format!("{}\n# user overrides\n{}\n", rendered.trim_end(), overrides)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_context_spec_and_enrolled_sections() {
        let mut preset = PresetConfig::default();
        preset
            .context_lengths
            .insert("org/a-GGUF:Q4_K_M".into(), 8192);
        preset
            .speculative_types
            .insert("org/a-GGUF:Q4_K_M".into(), "draft-simple".into());
        preset.enrolled_models.insert(
            "local-model".into(),
            EnrolledModel {
                name: "local-model".into(),
                model_path: PathBuf::from("/models/local.gguf"),
                mmproj_path: Some(PathBuf::from("/models/mmproj.gguf")),
                draft_path: None,
            },
        );
        let ini = render(&preset);
        assert!(ini
            .contains("[local-model]\nmodel = /models/local.gguf\nmmproj = /models/mmproj.gguf\n"));
        assert!(ini.contains("[org/a-GGUF:Q4_K_M]\nctx-size = 8192\nspec-type = draft-simple\n"));
    }

    #[test]
    fn drops_invalid_section_ids_and_values() {
        let mut preset = PresetConfig::default();
        preset.context_lengths.insert("bad]id".into(), 4096);
        preset.context_lengths.insert("".into(), 4096);
        preset.context_lengths.insert("zero".into(), 0);
        preset
            .speculative_types
            .insert("ok".into(), "line\ninjection".into());
        let ini = render(&preset);
        assert!(!ini.contains("bad]id"));
        assert!(!ini.contains("zero"));
        assert!(!ini.contains("[ok]"));
        assert!(!ini.contains("injection"));
    }

    #[test]
    fn writes_even_an_empty_preset_file() {
        let root = PathBuf::from("/tmp/opencode/llama-presets-test");
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("models.ini");
        let written = write(&PresetConfig::default(), &path).expect("write");
        assert_eq!(written, path);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn user_overrides_win_and_are_appended() {
        let merged = merge_user_overrides("[a]\nctx-size = 4096\n", "[a]\nctx-size = 8192\n");
        assert!(merged.contains("# user overrides"));
        assert!(merged.ends_with("[a]\nctx-size = 8192\n"));
        assert_eq!(merge_user_overrides("[a]\n", "  "), "[a]\n");
    }
}
