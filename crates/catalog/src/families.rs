//! The built-in model catalogue (the Windows/macOS app bundles its curated
//! build list as source data).

use llama_huggingface::ModelFamily;

/// The curated built-in families shipped with the app.
pub fn built_in_families() -> Vec<ModelFamily> {
    vec![
        ModelFamily {
            name: "Gemma 3".to_string(),
            brand: "Google".to_string(),
            description: "Small multimodal model family from Google.".to_string(),
            license: "Gemma Terms".to_string(),
            featured: true,
            sizes: vec![],
        },
    ]
}
