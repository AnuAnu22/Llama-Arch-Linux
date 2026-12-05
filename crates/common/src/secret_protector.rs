//! One-way helper around at-rest encryption for secrets persisted in
//! `settings.json` (currently the Hugging Face access token).
//!
//! The Windows app uses DPAPI (`CurrentUser` scope). The Linux equivalent
//! implemented here is AES-256-GCM with a per-user key kept in a mode-0600
//! file under the app's config directory: a copied/stolen `settings.json`
//! alone no longer carries a working credential, because the key file is
//! separate (and can itself be protected by the OS account permissions).
//!
//! Best-effort by design: anything unprotectable (a file from another
//! machine/user, corruption, or a missing key) reads back as empty and the UI
//! simply treats the token as unset.

use std::path::PathBuf;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const PREFIX: &str = "v1:";

fn key_path() -> PathBuf {
    crate::paths::config_dir().join(".secret.key")
}

/// Encrypts `plain` for the current user and returns it as `v1:<base64>`.
/// Empty input yields the empty string — an unset secret stays unset on disk.
pub fn protect(plain: &str) -> String {
    if plain.is_empty() {
        return String::new();
    }
    let Some(key) = load_or_create_key() else {
        return String::new();
    };
    match encrypt(&key, plain.as_bytes()) {
        Some(blob) => format!(
            "{PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(blob)
        ),
        None => String::new(),
    }
}

/// Decrypts a [`protect`] blob. Empty input yields the empty string; any
/// failure also yields the empty string rather than panicking — the caller
/// treats the secret as unset.
pub fn unprotect(protected_base64: Option<&str>) -> String {
    let Some(value) = protected_base64 else {
        return String::new();
    };
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    let Some(encoded) = value.strip_prefix(PREFIX) else {
        return String::new();
    };
    let Ok(blob) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return String::new();
    };
    let Some(key) = load_key() else {
        return String::new();
    };
    decrypt(&key, &blob)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default()
}

fn encrypt(key: &[u8; KEY_LEN], plaintext: &[u8]) -> Option<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::getrandom(&mut nonce_bytes).ok()?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .ok()?;

    let mut blob = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);
    Some(blob)
}

fn decrypt(key: &[u8; KEY_LEN], blob: &[u8]) -> Option<Vec<u8>> {
    if blob.len() <= NONCE_LEN {
        return None;
    }
    let (nonce_bytes, ciphertext) = blob.split_at(NONCE_LEN);
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .ok()
}

fn load_key() -> Option<[u8; KEY_LEN]> {
    let bytes = std::fs::read(key_path()).ok()?;
    bytes.try_into().ok()
}

fn load_or_create_key() -> Option<[u8; KEY_LEN]> {
    if let Some(key) = load_key() {
        return Some(key);
    }

    let path = key_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }

    let mut key = [0u8; KEY_LEN];
    getrandom::getrandom(&mut key).ok()?;

    // Create with 0600 from the start; a chmod afterwards would briefly expose
    // the key to other local users.
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .ok()?;
    file.write_all(&key).ok()?;
    file.sync_all().ok()?;
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip_with_key(key: &[u8; KEY_LEN], secret: &str) -> String {
        let blob = encrypt(key, secret.as_bytes()).expect("encrypt");
        String::from_utf8(decrypt(key, &blob).expect("decrypt")).expect("utf8")
    }

    #[test]
    fn empty_input_stays_empty() {
        assert_eq!(protect(""), "");
        assert_eq!(unprotect(None), "");
        assert_eq!(unprotect(Some("")), "");
        assert_eq!(unprotect(Some("   ")), "");
    }

    #[test]
    fn round_trip_preserves_unicode() {
        let key = [7u8; KEY_LEN];
        let secret = "hf_🤖-token-Ünïcode";
        assert_eq!(round_trip_with_key(&key, secret), secret);
    }

    #[test]
    fn ciphertext_is_not_the_plaintext() {
        let key = [9u8; KEY_LEN];
        let blob = encrypt(&key, b"hunter2").expect("encrypt");
        assert!(!blob.windows(7).any(|window| window == b"hunter2"));
    }

    #[test]
    fn encrypting_twice_uses_fresh_nonces() {
        let key = [1u8; KEY_LEN];
        let a = encrypt(&key, b"same-secret").expect("a");
        let b = encrypt(&key, b"same-secret").expect("b");
        assert_ne!(a, b);
    }

    #[test]
    fn a_wrong_key_cannot_decrypt() {
        let blob = encrypt(&[1u8; KEY_LEN], b"secret").expect("encrypt");
        assert!(decrypt(&[2u8; KEY_LEN], &blob).is_none());
    }

    #[test]
    fn corrupt_or_foreign_blobs_read_back_empty() {
        assert_eq!(unprotect(Some("v1:not-base64!!")), "");
        assert_eq!(unprotect(Some("v1:AAAA")), "");
        assert_eq!(unprotect(Some("plaintext-without-prefix")), "");
    }
}
