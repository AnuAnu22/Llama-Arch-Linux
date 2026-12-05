//! Access control for the local llama server.
//!
//! The server has no authentication by default, so binding it to anything
//! other than loopback publishes a control API (model download/load/delete
//! and chat) to the network. When the user chooses a non-loopback address the
//! app generates a key, hands it to the server via a per-user key file
//! (`--api-key-file` — never an argv flag, which any local user could read via
//! the process list), and sends it as a Bearer token on every request.

use std::net::Ipv4Addr;

/// True when `listen_address` reaches beyond this machine, so the server needs
/// an API key: any parseable IPv4 that is not loopback (this includes
/// `0.0.0.0` and every specific interface address). Unparseable/blank values
/// behave like the loopback default.
pub fn requires_api_key(listen_address: Option<&str>) -> bool {
    let Some(value) = listen_address else {
        return false;
    };
    if value.trim().is_empty() {
        return false;
    }
    let Ok(ip) = value.trim().parse::<Ipv4Addr>() else {
        return false;
    };
    !ip.is_loopback()
}

/// Effective key requirement: the user's opt-in (the Settings checkbox —
/// defense in depth on loopback, so other local processes can't drive the
/// server) OR a bind that reaches beyond this machine, where the key is
/// mandatory.
pub fn is_api_key_required(user_enabled: bool, listen_address: Option<&str>) -> bool {
    user_enabled || requires_api_key(listen_address)
}

/// A fresh 256-bit key as 64 lower-case hex characters. Hex avoids shell and
/// URL quoting surprises when the key is pasted into a request or a query
/// string.
pub fn generate_api_key() -> String {
    let mut bytes = [0u8; 32];
    // getrandom is a dependency of aes-gcm/rand; use the OS RNG directly so a
    // key never depends on a userspace PRNG being seeded.
    getrandom::getrandom(&mut bytes).expect("the OS random source must be available");
    let mut key = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(key, "{byte:02x}");
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_does_not_require_a_key() {
        for address in [
            None,
            Some(""),
            Some("   "),
            Some("127.0.0.1"),
            Some("127.0.0.5"),
        ] {
            assert!(!requires_api_key(address), "{address:?}");
        }
    }

    #[test]
    fn bind_all_and_specific_interfaces_require_a_key() {
        for address in ["0.0.0.0", "192.168.1.42", "10.0.0.5"] {
            assert!(requires_api_key(Some(address)), "{address}");
        }
    }

    #[test]
    fn invalid_or_ipv6_addresses_do_not_require_a_key() {
        for address in ["::1", "localhost", "not-an-ip", "999.1.1.1"] {
            assert!(!requires_api_key(Some(address)), "{address}");
        }
    }

    #[test]
    fn user_opt_in_requires_a_key_even_on_loopback() {
        assert!(is_api_key_required(true, Some("127.0.0.1")));
        assert!(!is_api_key_required(false, Some("127.0.0.1")));
        assert!(is_api_key_required(false, Some("0.0.0.0")));
    }

    #[test]
    fn generated_keys_are_64_lowercase_hex_chars() {
        let key = generate_api_key();
        assert_eq!(key.len(), 64);
        assert!(key
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn generated_keys_are_unique() {
        let a = generate_api_key();
        let b = generate_api_key();
        assert_ne!(a, b);
    }
}
