//! Enumerates and validates the local network interfaces the llama server can
//! listen on.
//!
//! The list always leads with the two pseudo-addresses every deployment cares
//! about — `0.0.0.0` (all interfaces) and `127.0.0.1` (localhost) — followed by
//! the machine's real, up, non-loopback IPv4 interfaces, sorted by name. IPv6
//! is deliberately left out: the llama server binds IPv4, and mixing families
//! in one list invites a pick that can never bind.

use std::net::Ipv4Addr;

use nix::ifaddrs::getifaddrs;
use nix::net::if_::InterfaceFlags;

/// One entry in the Settings "listen on" list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenAddress {
    pub name: String,
    pub address: String,
}

/// A configured listen address resolved against the interfaces that are
/// actually present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAddress {
    pub address: String,
    /// True when the stored value could not be used and `address` is the safe
    /// loopback fallback instead.
    pub fell_back: bool,
}

/// Enumerates and validates listen addresses.
pub struct ListenAddresses;

impl ListenAddresses {
    /// Bind-all pseudo-address; the server listens on every IPv4 interface.
    pub const ALL_INTERFACES: &'static str = "0.0.0.0";

    /// Loopback address; the server is reachable only from this machine.
    pub const LOCALHOST: &'static str = "127.0.0.1";

    /// Validates a persisted listen address at startup. `0.0.0.0` and any
    /// loopback address are always valid; a specific interface must appear in
    /// `available`.
    pub fn resolve(configured: Option<&str>, available: &[ListenAddress]) -> ResolvedAddress {
        let Some(configured) = configured.filter(|value| !value.trim().is_empty()) else {
            return fallback();
        };

        let Ok(ip) = configured.parse::<Ipv4Addr>() else {
            return fallback();
        };

        let normalized = ip.to_string();
        if normalized == Self::ALL_INTERFACES || ip.is_loopback() {
            return ResolvedAddress {
                address: normalized,
                fell_back: false,
            };
        }

        if available
            .iter()
            .any(|entry| entry.address.eq_ignore_ascii_case(&normalized))
        {
            ResolvedAddress {
                address: normalized,
                fell_back: false,
            }
        } else {
            fallback()
        }
    }

    /// The addresses to show in Settings, live from the OS. Best-effort: a
    /// failed enumeration still yields the two pseudo-addresses.
    pub fn list() -> Vec<ListenAddress> {
        let mut interfaces = Vec::new();
        if let Ok(addresses) = getifaddrs() {
            for ifaddr in addresses {
                if !ifaddr.flags.contains(InterfaceFlags::IFF_UP) {
                    continue;
                }
                if ifaddr.flags.contains(InterfaceFlags::IFF_LOOPBACK) {
                    continue;
                }
                if let Some(addr) = ifaddr.address {
                    let Some(inet) = addr.as_sockaddr_in() else {
                        continue;
                    };
                    let ip = inet.ip();
                    if ip.is_loopback() {
                        continue;
                    }
                    interfaces.push(ListenAddress {
                        name: ifaddr.interface_name,
                        address: ip.to_string(),
                    });
                }
            }
        }
        Self::build_list(interfaces)
    }

    /// Pure list construction, unit-testable without touching the OS: prepends
    /// the two pseudo-addresses, drops blank entries, sorts by name then
    /// address, and removes duplicate addresses.
    pub fn build_list(interfaces: impl IntoIterator<Item = ListenAddress>) -> Vec<ListenAddress> {
        let mut result = vec![
            ListenAddress {
                name: "All interfaces".to_string(),
                address: Self::ALL_INTERFACES.to_string(),
            },
            ListenAddress {
                name: "Localhost".to_string(),
                address: Self::LOCALHOST.to_string(),
            },
        ];

        let mut entries: Vec<ListenAddress> = interfaces
            .into_iter()
            .filter(|entry| !entry.name.trim().is_empty() && !entry.address.trim().is_empty())
            .collect();
        entries.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.address.to_lowercase().cmp(&b.address.to_lowercase()))
        });

        for entry in entries {
            if result
                .iter()
                .any(|existing| existing.address.eq_ignore_ascii_case(&entry.address))
            {
                continue;
            }
            result.push(entry);
        }

        result
    }
}

fn fallback() -> ResolvedAddress {
    ResolvedAddress {
        address: ListenAddresses::LOCALHOST.to_string(),
        fell_back: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(name: &str, address: &str) -> ListenAddress {
        ListenAddress {
            name: name.to_string(),
            address: address.to_string(),
        }
    }

    #[test]
    fn build_list_always_starts_with_all_interfaces_and_localhost() {
        let list = ListenAddresses::build_list([addr("Ethernet", "192.168.1.10")]);
        assert_eq!(list[0].name, "All interfaces");
        assert_eq!(list[0].address, ListenAddresses::ALL_INTERFACES);
        assert_eq!(list[1].name, "Localhost");
        assert_eq!(list[1].address, ListenAddresses::LOCALHOST);
    }

    #[test]
    fn build_list_includes_given_interfaces() {
        let list = ListenAddresses::build_list([
            addr("Wi-Fi", "192.168.1.42"),
            addr("Ethernet", "10.0.0.5"),
        ]);
        assert!(list.contains(&addr("Wi-Fi", "192.168.1.42")));
        assert!(list.contains(&addr("Ethernet", "10.0.0.5")));
    }

    #[test]
    fn build_list_sorts_interfaces_by_name_then_address() {
        let list = ListenAddresses::build_list([
            addr("Wi-Fi", "192.168.1.42"),
            addr("Ethernet", "10.0.0.5"),
            addr("Ethernet", "10.0.0.4"),
        ]);
        let names: Vec<_> = list.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "All interfaces",
                "Localhost",
                "Ethernet",
                "Ethernet",
                "Wi-Fi"
            ]
        );
        let ethernet_addresses: Vec<_> = list
            .iter()
            .skip(2)
            .take(2)
            .map(|entry| entry.address.as_str())
            .collect();
        assert_eq!(ethernet_addresses, ["10.0.0.4", "10.0.0.5"]);
    }

    #[test]
    fn build_list_removes_duplicate_addresses() {
        let list = ListenAddresses::build_list([
            addr("Wi-Fi", "192.168.1.42"),
            addr("Ethernet", "192.168.1.42"),
        ]);
        assert_eq!(
            list.iter()
                .filter(|entry| entry.address == "192.168.1.42")
                .count(),
            1
        );
    }

    #[test]
    fn build_list_drops_blank_entries() {
        let list = ListenAddresses::build_list([
            addr("", "1.2.3.4"),
            addr("Wi-Fi", ""),
            addr("   ", "5.6.7.8"),
        ]);
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|entry| !entry.name.trim().is_empty()));
        assert!(list.iter().all(|entry| !entry.address.trim().is_empty()));
    }

    #[test]
    fn list_always_contains_all_interfaces_and_localhost() {
        let list = ListenAddresses::list();
        assert!(list
            .iter()
            .any(|entry| entry.address == ListenAddresses::ALL_INTERFACES));
        assert!(list
            .iter()
            .any(|entry| entry.address == ListenAddresses::LOCALHOST));
    }

    #[test]
    fn list_only_yields_ipv4_addresses() {
        for entry in ListenAddresses::list() {
            assert!(
                entry.address.parse::<Ipv4Addr>().is_ok(),
                "not IPv4: {}",
                entry.address
            );
        }
    }

    #[test]
    fn resolve_blank_falls_back_to_loopback() {
        let resolved = ListenAddresses::resolve(None, &[]);
        assert_eq!(resolved.address, ListenAddresses::LOCALHOST);
        assert!(resolved.fell_back);
    }

    #[test]
    fn resolve_pseudo_and_loopback_are_always_valid() {
        for configured in ["0.0.0.0", "127.0.0.1", "127.0.0.5"] {
            let resolved = ListenAddresses::resolve(Some(configured), &[]);
            assert!(!resolved.fell_back);
            assert_eq!(resolved.address, configured);
        }
    }

    #[test]
    fn resolve_assigned_interface_is_kept() {
        let available = ListenAddresses::build_list([addr("Wi-Fi", "192.168.1.42")]);
        let resolved = ListenAddresses::resolve(Some("192.168.1.42"), &available);
        assert!(!resolved.fell_back);
        assert_eq!(resolved.address, "192.168.1.42");
    }

    #[test]
    fn resolve_unassigned_interface_falls_back_to_loopback() {
        let available = ListenAddresses::build_list([addr("Wi-Fi", "192.168.1.10")]);
        let resolved = ListenAddresses::resolve(Some("192.168.1.42"), &available);
        assert!(resolved.fell_back);
        assert_eq!(resolved.address, ListenAddresses::LOCALHOST);
    }

    #[test]
    fn resolve_invalid_values_fall_back_to_loopback() {
        for configured in [
            "::1",
            "not-an-ip",
            "999.1.1.1",
            "192.168.1.42 ",
            "127.0.0.1:9931",
        ] {
            let resolved = ListenAddresses::resolve(Some(configured), &[]);
            assert!(resolved.fell_back, "{configured}");
            assert_eq!(resolved.address, ListenAddresses::LOCALHOST);
        }
    }
}
