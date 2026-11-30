//! Free-disk-space probes used to preflight multi-GB model downloads before
//! they start. All functions are total: an unreadable path returns "unknown"
//! rather than an error, and callers treat "unknown" as "allow" — a failed
//! probe must never block a download.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Returns the free bytes on the filesystem hosting `for_path`.
///
/// The path need not exist yet: the probe walks up to the nearest existing
/// ancestor (the Linux equivalent of resolving a drive root). `None` means the
/// filesystem could not be determined or queried.
pub fn try_get_available_free_bytes(for_path: Option<&str>) -> Option<u64> {
    let raw = for_path?;
    if raw.trim().is_empty() {
        return None;
    }

    let path = Path::new(raw);
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        if let Some(free) = statvfs_free_bytes(ancestor) {
            return Some(free);
        }
    }
    None
}

/// True when the filesystem hosting `for_path` has at least `needed_bytes`
/// free — or when the free space cannot be determined (a failed probe never
/// blocks). The second tuple element is the probe result for messaging; 0 when
/// unknown.
pub fn has_enough_space(for_path: Option<&str>, needed_bytes: u64) -> (bool, u64) {
    match try_get_available_free_bytes(for_path) {
        None => (true, 0),
        Some(free) => (free >= needed_bytes, free),
    }
}

fn statvfs_free_bytes(path: &Path) -> Option<u64> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stats) };
    if rc != 0 {
        return None;
    }

    let block_size = if stats.f_frsize != 0 {
        stats.f_frsize as u64
    } else {
        stats.f_bsize as u64
    };
    Some(stats.f_bavail as u64 * block_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_of_an_existing_path_succeeds() {
        let free = try_get_available_free_bytes(Some("/tmp")).expect("probe should succeed");
        assert!(free > 0);
    }

    #[test]
    fn probe_of_a_not_yet_existing_path_resolves_an_ancestor() {
        let path = format!("/tmp/llamaapp-test-{}", std::process::id());
        let free = try_get_available_free_bytes(Some(&path)).expect("probe should succeed");
        assert!(free > 0);
    }

    #[test]
    fn probe_of_a_missing_path_is_unknown_not_an_error() {
        assert_eq!(try_get_available_free_bytes(None), None);
        assert_eq!(try_get_available_free_bytes(Some("")), None);
        assert_eq!(try_get_available_free_bytes(Some("   ")), None);
    }

    #[test]
    fn probe_with_nul_byte_is_unknown() {
        assert_eq!(try_get_available_free_bytes(Some("bad\0path")), None);
    }

    #[test]
    fn has_enough_space_allows_a_tiny_download() {
        let (allowed, _) = has_enough_space(Some("/tmp"), 1);
        assert!(allowed);
    }

    #[test]
    fn has_enough_space_blocks_an_impossible_download() {
        let (allowed, free) = has_enough_space(Some("/tmp"), u64::MAX);
        assert!(!allowed);
        assert!(free > 0);
    }

    #[test]
    fn has_enough_space_never_blocks_when_the_probe_fails() {
        let (allowed, free) = has_enough_space(None, u64::MAX);
        assert!(allowed);
        assert_eq!(free, 0);
    }
}
