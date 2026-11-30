//! Live smoke test against the remote catalogue and the local Hub cache.
//!
//! ```sh
//! cargo test -p llama-catalog --test live_catalog -- --ignored --nocapture
//! ```

use llama_catalog::{fetch_families, flatten, format_bytes};

#[test]
#[ignore = "fetches the live remote catalogue"]
fn remote_catalogue_is_parseable_and_has_builds() {
    let families = fetch_families(None).expect("fetch catalogue");
    assert!(families.len() >= 5, "families: {}", families.len());
    let repos = flatten(&families);
    assert!(repos.len() >= families.len(), "repos: {}", repos.len());
    assert!(repos
        .iter()
        .any(|repo| !repo.name.is_empty() && !repo.server_model_id.is_empty()));
    for repo in repos.iter().take(3) {
        println!(
            "{} | {} | {} | {}",
            repo.display_name, repo.quant, repo.size, repo.name
        );
    }
    println!("{} families, {} builds", families.len(), repos.len());
}

#[test]
fn byte_formatter_matches_catalogue_strings() {
    assert_eq!(format_bytes(12_109_566_560), "12.1 GB");
}
