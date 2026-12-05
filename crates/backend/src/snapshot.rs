//! Change detection for polled `/models` snapshots.
//!
//! Mirrors `LlamaManager.SnapshotsEqual`: the supervisor loop publishes a new
//! model list only when an observable field changed, so steady-state ticks
//! cost one HTTP fetch and nothing else. The comparison is order-sensitive —
//! a reorder at worst causes one redundant publish, never a missed change.

use crate::models::ServerModel;

/// Whether two model snapshots carry the same observable state.
///
/// `previous` is `None` on the first tick (or after the server stopped), which
/// always counts as a change so subscribers get a fresh look.
pub fn snapshots_equal(previous: Option<&[ServerModel]>, next: &[ServerModel]) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    if previous.len() != next.len() {
        return false;
    }
    previous.iter().zip(next).all(|(old, new)| {
        old.id == new.id
            && old.status == new.status
            && old.path == new.path
            && old.source == new.source
            && old.can_remove == new.can_remove
            && old.input_modalities == new.input_modalities
            && old.failed == new.failed
            && old.exit_code == new.exit_code
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, status: &str) -> ServerModel {
        ServerModel {
            id: id.to_string(),
            path: Some(format!("/models/{id}.gguf")),
            status: status.to_string(),
            failed: false,
            exit_code: None,
            input_modalities: vec!["text".to_string()],
            source: Some("cache".to_string()),
            can_remove: true,
        }
    }

    #[test]
    fn first_snapshot_is_always_a_change() {
        assert!(!snapshots_equal(None, &[]));
        assert!(!snapshots_equal(None, &[model("a", "loaded")]));
    }

    #[test]
    fn identical_snapshots_compare_equal() {
        let a = vec![model("a", "loaded"), model("b", "unloaded")];
        let b = vec![model("a", "loaded"), model("b", "unloaded")];
        assert!(snapshots_equal(Some(&a), &b));
    }

    #[test]
    fn every_observable_field_participates() {
        let base = model("a", "loaded");

        let mut status = base.clone();
        status.status = "sleeping".to_string();
        assert!(!snapshots_equal(
            Some(std::slice::from_ref(&base)),
            &[status]
        ));

        let mut path = base.clone();
        path.path = None;
        assert!(!snapshots_equal(Some(std::slice::from_ref(&base)), &[path]));

        let mut source = base.clone();
        source.source = None;
        assert!(!snapshots_equal(
            Some(std::slice::from_ref(&base)),
            &[source]
        ));

        let mut can_remove = base.clone();
        can_remove.can_remove = false;
        assert!(!snapshots_equal(
            Some(std::slice::from_ref(&base)),
            &[can_remove]
        ));

        let mut modalities = base.clone();
        modalities.input_modalities.push("image".to_string());
        assert!(!snapshots_equal(
            Some(std::slice::from_ref(&base)),
            &[modalities]
        ));

        let mut failed = base.clone();
        failed.failed = true;
        failed.exit_code = Some(1);
        assert!(!snapshots_equal(
            Some(std::slice::from_ref(&base)),
            &[failed]
        ));
    }

    #[test]
    fn order_and_length_changes_are_changes() {
        let a = vec![model("a", "loaded"), model("b", "unloaded")];
        let reordered = vec![model("b", "unloaded"), model("a", "loaded")];
        assert!(!snapshots_equal(Some(&a), &reordered));
        assert!(!snapshots_equal(Some(&a), &a[..1]));
    }
}
