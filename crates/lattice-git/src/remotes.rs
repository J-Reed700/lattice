//! The repository's remotes, as the configuration names them.
//!
//! A remote's URL may carry a credential (`https://user:token@host/...`, or a
//! token as the user name). The URL is what a review matches a forge by and
//! shows; the credential is neither, so it never leaves this module.

use lattice_core::application::ports::git_repository::Remote;
use std::collections::BTreeMap;

/// Every remote with a `url`, by name, with its fetch URL. The first `url` of a
/// remote is the fetch URL; a later section doesn't replace it.
pub(crate) fn configured(handle: &gix::Repository) -> Vec<Remote> {
    let snapshot = handle.config_snapshot();
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for section in snapshot
        .plumbing()
        .sections_by_name("remote")
        .into_iter()
        .flatten()
    {
        let Some(name) = section.header().subsection_name() else {
            continue;
        };
        let Some(url) = section.values("url").into_iter().next() else {
            continue;
        };
        found
            .entry(name.to_string())
            .or_insert_with(|| without_credentials(&url.to_string()));
    }
    found
        .into_iter()
        .map(|(name, fetch_url)| Remote { name, fetch_url })
        .collect()
}

/// The URL without what it authenticates with. For `http` and `https` the
/// whole `user[:password]@` is dropped, since a token often stands as the user
/// name; for any other scheme only a password is, so `ssh://git@host/...` keeps
/// the user the host is reached as. A URL with no scheme (`git@host:path`, a
/// local path) can't carry a password and is returned as it is.
pub(crate) fn without_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let Some((userinfo, host)) = authority.rsplit_once('@') else {
        return url.to_string();
    };
    let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    if web {
        return format!("{scheme}://{host}{tail}");
    }
    match userinfo.split_once(':') {
        Some((user, _password)) => format!("{scheme}://{user}@{host}{tail}"),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests;
