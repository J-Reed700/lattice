//! Private-address guard (CWE-918).
//!
//! A page read must never reach this machine or the user's network. Three
//! places enforce it: the URL check before the first request, the redirect
//! policy for every hop (so a public page's 302 to a router is refused before
//! the GET), and the client's resolver, which refuses a name that resolves
//! privately and hands the connector exactly the addresses it checked, so a
//! second lookup cannot rebind to a private one.
use super::parse_fetchable_url;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::http::public_only::{is_blocked_ip, resolve_public};
use std::net::IpAddr;
use tracing::{debug, warn};
use url::{Host, Url};

/// Redirect hops followed before giving up, as reqwest's default does.
pub(super) const MAX_REDIRECTS: usize = 10;

/// Refuse what the URL alone shows to be local: the localhost names and a
/// literal address in a blocked range. Returns the domain still to be
/// resolved, or `None` when the host was a literal and is already cleared.
pub(super) fn check_url_host(url: &Url) -> Result<Option<String>> {
    match url.host() {
        None => Err(AppError::InvalidUrl("URL must have a host".to_string())),
        Some(Host::Ipv4(ip)) => refuse_ip(IpAddr::V4(ip)).map(|()| None),
        Some(Host::Ipv6(ip)) => refuse_ip(IpAddr::V6(ip)).map(|()| None),
        Some(Host::Domain(domain)) => {
            let name = domain.trim_end_matches('.').to_ascii_lowercase();
            if name == "localhost" || name.ends_with(".localhost") {
                return Err(AppError::InvalidUrl(format!(
                    "Access to localhost blocked: {domain}"
                )));
            }
            Ok(Some(name))
        }
    }
}

fn refuse_ip(ip: IpAddr) -> Result<()> {
    if is_blocked_ip(ip) {
        return Err(AppError::InvalidUrl(format!(
            "Access to private/reserved IP blocked: {ip}"
        )));
    }
    Ok(())
}

/// The check for a URL about to go out over the public client, short of
/// resolving it: http(s), and not a host the URL alone shows to be local. The
/// client's resolver refuses a name that resolves to a private address, but an
/// IP-literal host never reaches a resolver, so this is what refuses one.
pub(crate) fn check_public_url(url: &str) -> Result<Url> {
    let parsed = parse_fetchable_url(url)?;
    check_url_host(&parsed)?;
    Ok(parsed)
}

/// The full check for a URL this service is about to request: scheme, host
/// and every address the host resolves to.
pub(crate) async fn validate_url_resolved(url: &str) -> Result<()> {
    let parsed = parse_fetchable_url(url)?;
    if let Some(domain) = check_url_host(&parsed)? {
        let port = parsed.port_or_known_default().unwrap_or(443);
        resolve_public(&domain, port).await?;
    }
    debug!("URL validation passed: {}", url);
    Ok(())
}

/// Follow a redirect only to an http(s) URL whose host is not local. A hop
/// to a name is resolved, and refused if private, by `PublicOnlyResolver`
/// before anything connects.
pub(crate) fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error(format!("too many redirects (over {MAX_REDIRECTS})"));
        }
        let checked =
            parse_fetchable_url(attempt.url().as_str()).and_then(|url| check_url_host(&url));
        match checked {
            Ok(_) => attempt.follow(),
            Err(e) => {
                warn!(target_url = %attempt.url(), error = %e, "Redirect refused");
                attempt.error(e.to_string())
            }
        }
    })
}
