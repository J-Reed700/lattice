//! Pure URL, Link-header, ETag, and capped body helpers for [`super::ApiClient`].

use lattice_core::domain::git_review::ForgeHost;
use lattice_core::shared::error::{AppError, Result};
use reqwest::header::ETAG;
use reqwest::{Response, Url};

/// The API address of a host, checked: https (plain http only to this
/// machine), no user name or password, no query.
pub(crate) fn parse_api_base(host: &ForgeHost, api_base: &str) -> Result<Url> {
    let refuse = |why: &str| AppError::InvalidConfig(format!("The API address for {host} {why}"));
    let mut url = Url::parse(api_base.trim()).map_err(|_| refuse("isn't a web address"))?;
    if url.cannot_be_a_base() || url.host_str().is_none() {
        return Err(refuse("isn't a web address"));
    }
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        _ => return Err(refuse("must start with https://")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refuse("must not hold a user name or password"));
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// An address on this machine, which no proxy reaches.
pub(crate) fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

pub(super) fn etag_of(response: &Response) -> Option<String> {
    response
        .headers()
        .get(ETAG)
        .and_then(|etag| etag.to_str().ok())
        .map(str::to_owned)
}

/// `url` with its `page` query parameter set to `page`.
pub(crate) fn with_page(url: &Url, page: u32) -> Url {
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "page")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let mut next = url.clone();
    next.set_query(None);
    {
        let mut pairs = next.query_pairs_mut();
        pairs.extend_pairs(
            kept.iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        );
        pairs.append_pair("page", &page.to_string());
    }
    next
}

/// The `page` number of the `rel="next"` link in a `Link` header.
pub(crate) fn next_page_from_link(header: &str) -> Option<u32> {
    let mut rest = header;
    while let Some(start) = rest.find('<') {
        let after = rest.get(start + 1..)?;
        let end = after.find('>')?;
        let target = after.get(..end)?;
        let tail = after.get(end + 1..)?;
        let params_end = tail.find('<').unwrap_or(tail.len());
        let params = tail.get(..params_end)?.to_ascii_lowercase();
        if params.contains("rel=\"next\"") || params.contains("rel=next") {
            let target = Url::parse(target).ok()?;
            return target
                .query_pairs()
                .find(|(name, _)| name == "page")
                .and_then(|(_, page)| page.parse().ok());
        }
        rest = tail.get(params_end..)?;
    }
    None
}

/// The body of `response`, at most `limit` bytes of it, and whether it all
/// fit.
pub(crate) async fn read_capped(
    mut response: Response,
    limit: u64,
) -> std::result::Result<(Vec<u8>, bool), reqwest::Error> {
    let mut body: Vec<u8> = Vec::new();
    loop {
        let Some(chunk) = response.chunk().await? else {
            return Ok((body, true));
        };
        let held = u64::try_from(body.len()).unwrap_or(u64::MAX);
        let room = limit.saturating_sub(held);
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        if chunk.len() > room {
            body.extend_from_slice(chunk.get(..room).unwrap_or_default());
            return Ok((body, false));
        }
        body.extend_from_slice(&chunk);
    }
}
