//! Native secret protection re-exports for the shell crate (Linux: the
//! AES-256-GCM per-user-key implementation from `llama-common`).

pub fn protect(plain: &str) -> String {
    llama_common::secret_protector::protect(plain)
}

pub fn unprotect(protected_base64: Option<&str>) -> String {
    llama_common::secret_protector::unprotect(protected_base64)
}

pub struct SecretProtector;

impl SecretProtector {
    pub fn protect(&self, plain: &str) -> String {
        protect(plain)
    }

    pub fn unprotect(&self, protected_base64: Option<&str>) -> String {
        unprotect(protected_base64)
    }
}
