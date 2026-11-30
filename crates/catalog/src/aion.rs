//! The Aion catalogue supplement: model families the desktop front-end
//! supplements with on top of the built-in list (upstream Aion releases the
//! model set the Windows front-end consumes).

use llama_huggingface::ModelFamily;

/// Supplement families contributed by the Aion catalogue source.
pub fn aion_supplement() -> Vec<ModelFamily> {
    vec![ModelFamily {
        name: "Aion Small".to_string(),
        brand: "Aion".to_string(),
        description: "Aion small model supplement build.".to_string(),
        license: "Aion License".to_string(),
        featured: false,
        sizes: vec![],
    }]
}
