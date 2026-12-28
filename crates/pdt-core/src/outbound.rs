//! The limits PDT's outbound HTTP clients share (the forges, workflows' nodes, toolchain installs, updates); each
//! names itself with [`crate::brand::user_agent`].

use std::net::IpAddr;
use std::time::Duration;

/// The longest connecting to a server may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest a download (an update, a toolchain's archive) may take, end to end.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Whether a URL's host is on this machine or its private networks, by its name alone: loopback, unspecified
/// (`0.0.0.0` reaches this machine), private (RFC 1918, IPv6 unique local), link-local, shared (100.64/10, as
/// Tailscale uses), an IPv4-mapped one of these, and `localhost` or a name under it. An outside service redirects a
/// request there only to make PDT call PDT's own API, or another local service, as a trusted local caller (PDT-990).
/// Other names may resolve anywhere; they are not (PDT's API answers only to the names it allows).
pub fn is_internal_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return is_internal_ip(ip);
    }
    let name = bare.trim_end_matches('.').to_ascii_lowercase();
    name == "localhost" || name.ends_with(".localhost")
}

fn is_internal_ip(ip: IpAddr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || crate::local_network::is_local_ip(ip) {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 0 || (a == 100 && (b & 0xc0) == 64)
        }
        IpAddr::V6(v6) => v6.to_ipv4_mapped().is_some_and(|v4| is_internal_ip(IpAddr::V4(v4))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_private_and_localhost_hosts_are_internal() {
        for host in [
            "127.0.0.1",
            "127.1.2.3",
            "0.0.0.0",
            "0.1.2.3",
            "[::1]",
            "::",
            "[::ffff:127.0.0.1]",
            "10.0.0.5",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.100.1.1",
            "[fd00::1]",
            "[fe80::1]",
            "localhost",
            "LOCALHOST.",
            "pdt.localhost",
        ] {
            assert!(is_internal_host(host), "{host}");
        }
    }

    #[test]
    fn public_addresses_and_other_names_are_not_internal() {
        for host in ["8.8.8.8", "100.128.0.1", "[2001:db8::1]", "example.com", "localhost.example.com", "notlocalhost"]
        {
            assert!(!is_internal_host(host), "{host}");
        }
    }
}
