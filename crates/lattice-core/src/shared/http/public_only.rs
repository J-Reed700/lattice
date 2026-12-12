//! The private-address guard (CWE-918), for every client that opens an
//! address a stranger chose: a web page, a picture in a code review.
//!
//! [`PublicOnlyResolver`] refuses a name that resolves to this machine or the
//! person's network and hands the connector exactly the addresses it checked,
//! so a second lookup cannot rebind to a private one. An address given as a
//! number never reaches a resolver: the caller refuses one with
//! [`is_blocked_ip`] before asking.

use crate::shared::error::{AppError, Result};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Whether `ip` is loopback, private, link-local, shared, reserved or
/// otherwise not on the public internet.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_blocked_ipv6(v6),
    }
}

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local() // 169.254/16, cloud metadata included
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0 // 0.0.0.0/8: "this network", which reaches localhost on some stacks
        || (a == 100 && (b & 0xc0) == 64) // 100.64/10: carrier-grade NAT, Tailscale
        || (a == 198 && (b & 0xfe) == 18) // 198.18/15: benchmarking, used inside some networks
        || a >= 240 // 240/4: reserved (255.255.255.255 is the broadcast above)
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    // `::ffff:192.168.1.1` is the IPv4 address wearing an IPv6 costume.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(v4);
    }
    let s = ip.segments();
    // `::a.b.c.d` (deprecated IPv4-compatible, and `::` and `::1` with them)
    // is no address a public host has.
    if s[..6] == [0; 6] {
        return true;
    }
    // The NAT64 prefix `64:ff9b::/96` and 6to4's `2002::/16` are translated to
    // the IPv4 address they carry; `64:ff9b:1::/48` is local to a network.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return is_blocked_ipv4(embedded_ipv4(s[6], s[7]));
    }
    if s[0] == 0x2002 {
        return is_blocked_ipv4(embedded_ipv4(s[1], s[2]));
    }
    if s[..3] == [0x64, 0xff9b, 1] {
        return true;
    }
    ip.is_multicast()
        || s[0] & 0xfe00 == 0xfc00 // fc00::/7, unique local (cloud metadata fd00:ec2::254 included)
        || s[0] & 0xffc0 == 0xfe80 // fe80::/10, link-local
        || s[0] & 0xffc0 == 0xfec0 // fec0::/10, site-local (deprecated, still routed on some networks)
}

/// The IPv4 address two IPv6 segments hold.
fn embedded_ipv4(high: u16, low: u16) -> Ipv4Addr {
    let [a, b] = high.to_be_bytes();
    let [c, d] = low.to_be_bytes();
    Ipv4Addr::new(a, b, c, d)
}

pub fn refuse_blocked_addresses(host: &str, resolved: &[SocketAddr]) -> Result<()> {
    if resolved.is_empty() {
        return Err(AppError::InvalidUrl(format!(
            "No IP addresses resolved for hostname: {host}"
        )));
    }
    let blocked: Vec<String> = resolved
        .iter()
        .filter(|addr| is_blocked_ip(addr.ip()))
        .map(|addr| addr.ip().to_string())
        .collect();
    if !blocked.is_empty() {
        return Err(AppError::InvalidUrl(format!(
            "Hostname {host} resolves to blocked IP(s): {}. Access to private networks is not allowed.",
            blocked.join(", ")
        )));
    }
    Ok(())
}

/// Resolve `host` without blocking the runtime and refuse it if any address
/// it resolves to is blocked. Any, not all: a name that answers with one
/// public and one private address can be steered to the private one.
pub async fn resolve_public(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| AppError::InvalidUrl(format!("Failed to resolve hostname {host}: {e}")))?
        .collect();
    refuse_blocked_addresses(host, &resolved)?;
    Ok(resolved)
}

/// A DNS resolver for a client that must stay on the public internet: an address in a blocked range fails the
/// lookup, so neither the first request nor any redirect hop can connect to
/// one, and the connector uses exactly the addresses checked here.
pub struct PublicOnlyResolver;

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().trim_end_matches('.').to_ascii_lowercase();
        Box::pin(async move {
            if host == "localhost" || host.ends_with(".localhost") {
                return Err(format!("Access to localhost blocked: {host}").into());
            }
            // The connector sets the port itself; 0 is a placeholder.
            let addrs: Vec<SocketAddr> =
                resolve_public(&host, 0).await.map_err(|e| e.to_string())?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}
