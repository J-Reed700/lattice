//! Remote URLs and change request web URLs.
//!
//! A repository's remotes arrive as git writes them (`https://host/o/r.git`,
//! `ssh://git@host:2222/o/r.git`, scp-style `git@host:o/r.git`) and a person
//! pastes the address of a pull or merge request. Both name a host, a
//! project and sometimes a change request. The host is matched against the
//! configured ones, by name or through the aliases a user's SSH config gives
//! it (`git@github-work:` for github.com), and the project and number are
//! read by the forge's own path layout.
//!
//! Nothing here reads the network, and nothing keeps what a URL carries
//! besides its host and path: a token pasted into a remote URL
//! (`https://user:token@host/...`) goes nowhere.

use lattice_core::application::ports::forge::ForgeLocation;
use lattice_core::domain::git_review::{ForgeHost, ForgeKind, ProjectPath};
use url::Url;

/// What the registry knows of one configured host, for matching URLs.
#[derive(Debug, Clone)]
pub(crate) struct HostRule {
    pub host: ForgeHost,
    pub kind: ForgeKind,
    /// Lowercase names this host is also reached by.
    pub aliases: Vec<String>,
}

/// The configured host, project and change request a URL names.
pub(crate) fn locate(url: &str, hosts: &[HostRule]) -> Option<ForgeLocation> {
    let raw = split(url)?;
    let rule = hosts.iter().find(|rule| serves(rule, &raw))?;
    let segments: Vec<&str> = raw
        .path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let (project, number) = match rule.kind {
        ForgeKind::GitHub => github_path(&segments)?,
        ForgeKind::GitLab => gitlab_path(&segments)?,
    };
    Some(ForgeLocation {
        host: rule.host.clone(),
        kind: rule.kind,
        project: ProjectPath::parse(&project).ok()?,
        number: number.filter(|number| *number > 0),
    })
}

/// A URL's parts that matter here.
struct RawUrl {
    /// Lowercase.
    host: String,
    /// The port of a web URL when it isn't the scheme's own. An SSH port is
    /// the SSH server's, not the forge's, so it is never kept.
    port: Option<u16>,
    /// Percent-decoded.
    path: String,
    /// `http(s)`, as against `ssh`, `git` and scp-style.
    web: bool,
}

fn split(url: &str) -> Option<RawUrl> {
    let url = url.trim();
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    if url.contains("://") {
        split_url(url)
    } else {
        split_scp(url)
    }
}

fn split_url(url: &str) -> Option<RawUrl> {
    let parsed = Url::parse(url).ok()?;
    let web = match parsed.scheme() {
        "http" | "https" => true,
        "ssh" | "git" | "git+ssh" | "ssh+git" => false,
        _ => return None,
    };
    let host = parsed.host_str()?.to_ascii_lowercase();
    Some(RawUrl {
        host,
        port: if web { parsed.port() } else { None },
        path: urlencoding::decode(parsed.path()).ok()?.into_owned(),
        web,
    })
}

/// `[user@]host:path`. A single letter before the colon is a Windows drive,
/// and anything with a slash before the colon is a path.
fn split_scp(url: &str) -> Option<RawUrl> {
    let (left, path) = url.split_once(':')?;
    if left.contains('/') {
        return None;
    }
    let host = left.rsplit_once('@').map_or(left, |(_, host)| host);
    if host.chars().count() < 2 || host.contains('@') {
        return None;
    }
    Some(RawUrl {
        host: host.to_ascii_lowercase(),
        port: None,
        path: path.to_owned(),
        web: false,
    })
}

/// Whether `rule`'s host, or one of its aliases, is where `raw` points. A web
/// URL must agree on the port too; an SSH one reaches the same machine
/// whatever the web port.
fn serves(rule: &HostRule, raw: &RawUrl) -> bool {
    let configured = rule.host.as_str();
    let (name, configured_port) = match configured.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (configured, None),
    };
    let same_port = !raw.web || raw.port.map(|port| port.to_string()).as_deref() == configured_port;
    if raw.host == name && same_port {
        return true;
    }
    // An alias stands for the whole machine, wherever its web port is.
    rule.aliases.contains(&raw.host)
}

/// `owner/repo`, and the number in `…/pull/12`.
fn github_path(segments: &[&str]) -> Option<(String, Option<u64>)> {
    let owner = segments.first()?;
    let repo = segments.get(1)?;
    let number = match (segments.get(2), segments.get(3)) {
        (Some(&"pull"), Some(number)) => number.parse().ok(),
        _ => None,
    };
    Some((format!("{owner}/{repo}"), number))
}

/// Everything before `/-/` (or before a legacy `/merge_requests/`), and the
/// number after `merge_requests/`. Groups nest, so the project's depth isn't
/// known from the path alone.
fn gitlab_path(segments: &[&str]) -> Option<(String, Option<u64>)> {
    let end = segments
        .iter()
        .position(|segment| *segment == "-")
        .or_else(|| {
            segments
                .iter()
                .position(|segment| *segment == "merge_requests")
        })
        .unwrap_or(segments.len());
    let project = segments.get(..end)?;
    if project.len() < 2 {
        return None;
    }
    let after = segments.get(end..)?;
    let after = match after.first() {
        Some(&"-") => after.get(1..)?,
        _ => after,
    };
    let number = match (after.first(), after.get(1)) {
        (Some(&"merge_requests"), Some(number)) => number.parse().ok(),
        _ => None,
    };
    Some((project.join("/"), number))
}

#[cfg(test)]
#[path = "remotes_tests.rs"]
mod tests;
