// Production code denies these lints in the workspace manifest. Tests may use
// panics and unwraps as assertion failure signals.
#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::panic))]

//! # lattice-forge
//!
//! Talks to GitHub and GitLab for Review (docs/design/2026-12-11-review.md §11).
//!
//! `lattice-core` defines what a review needs from a code host
//! (`ForgeRegistryPort`, `ForgePort`); this crate is the only code that makes
//! those calls over the network. [`ForgeRegistry`] is built from the hosts
//! the user configured and a [`TokenSource`], and hands out one adapter per
//! host. Each adapter reads and writes through one HTTP client (`client`)
//! that owns authentication, pagination, conditional requests, rate limits
//! and error messages, so what differs between the forges is only what they
//! ask for and how they answer.
//!
//! - `github/`: REST and the GraphQL queries GitHub keeps review threads in.
//! - `gitlab/`: REST v4, with `diff_refs`, discussions and draft notes.
//! - `positions`: a forge-neutral `DiffPosition` in each forge's own
//!   request fields, and a suggestion in each forge's own fence.
//! - `remotes`: remote and web URLs, with host aliases.
//! - `cache` and `content`: files read through the API, kept on disk by
//!   git blob id and decoded as a repository read would be.
//! - `images`: a picture a description points at, fetched with no token and
//!   shown only if its bytes are a PNG, JPEG, GIF or WebP.
//!
//! No token is ever stored here, logged, put in a URL or shown: the adapter
//! asks the [`TokenSource`] for it on each request and puts it in one
//! sensitive header.

mod bare;
mod cache;
mod client;
mod common;
mod content;
mod failures;
mod github;
mod gitlab;
mod images;
mod markers;
mod positions;
mod remotes;
mod timestamps;

#[cfg(test)]
mod test_support;

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use lattice_core::application::ports::forge::{ForgeLocation, ForgePort, ForgeRegistryPort};
use lattice_core::domain::git_review::{ForgeHost, ForgeKind};
use lattice_core::shared::error::Result;

pub use client::Pacing;

use cache::ContentCache;
use client::{parse_api_base, ApiClient};
use remotes::HostRule;

/// What the content cache may hold on disk (design §11.4).
const CACHE_LIMIT_BYTES: u64 = 256 * 1024 * 1024;

/// Where a host's access token is kept. The desktop app implements it over
/// its credential store, under the service name `git-review:forge:<host>`.
/// Asked on every request, so a token saved or removed takes effect at once.
#[async_trait]
pub trait TokenSource: Send + Sync {
    /// The token saved for `host`, or `None` when there isn't one.
    async fn token(&self, host: &ForgeHost) -> Result<Option<String>>;
}

/// One configured code host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeHostConfig {
    pub host: ForgeHost,
    pub kind: ForgeKind,
    /// The API's address: `https://api.github.com`, a GitHub Enterprise
    /// server's `https://HOST/api/v3`, or GitLab's `https://HOST/api/v4`.
    pub api_base: String,
    /// The website's address, for links: `https://github.com`.
    pub web_base: String,
    /// Other names the host goes by, such as SSH config aliases.
    pub aliases: Vec<String>,
    /// Nothing is ever published to a read-only host.
    pub read_only: bool,
}

impl ForgeHostConfig {
    /// Whether the host can be used: its API address must be an https
    /// address (http only to this machine) with no user name or password,
    /// and its website address must be a web address too.
    pub fn validate(&self) -> Result<()> {
        parse_api_base(&self.host, &self.api_base)?;
        parse_api_base(&self.host, &self.web_base).map(|_| ())
    }
}

/// The forges Lattice has a host for. Built from the configured hosts, and
/// built again when one is saved or removed.
pub struct ForgeRegistry {
    rules: Vec<HostRule>,
    forges: HashMap<String, Arc<dyn ForgePort>>,
}

impl ForgeRegistry {
    /// A registry over `hosts`, reading tokens from `tokens` and keeping the
    /// content cache in `cache_dir` (`<data_dir>/git-review/forge-cache/`).
    /// A host whose addresses can't be used is left out and logged, so one
    /// bad row never takes the others down; [`ForgeHostConfig::validate`]
    /// says why when it is saved.
    pub fn new(
        hosts: Vec<ForgeHostConfig>,
        tokens: Arc<dyn TokenSource>,
        cache_dir: PathBuf,
    ) -> Self {
        Self::with_pacing(hosts, tokens, cache_dir, Pacing::default())
    }

    /// [`Self::new`], pacing requests as `pacing` says.
    pub fn with_pacing(
        hosts: Vec<ForgeHostConfig>,
        tokens: Arc<dyn TokenSource>,
        cache_dir: PathBuf,
        pacing: Pacing,
    ) -> Self {
        let cache = Arc::new(ContentCache::new(cache_dir, CACHE_LIMIT_BYTES));
        let mut rules = Vec::new();
        let mut forges: HashMap<String, Arc<dyn ForgePort>> = HashMap::new();
        for config in hosts {
            let built = build_forge(&config, &tokens, &cache, pacing);
            match built {
                Ok(forge) => {
                    rules.push(HostRule {
                        host: config.host.clone(),
                        kind: config.kind,
                        aliases: config
                            .aliases
                            .iter()
                            .map(|alias| alias.trim().to_ascii_lowercase())
                            .filter(|alias| !alias.is_empty())
                            .collect(),
                    });
                    forges.insert(config.host.as_str().to_owned(), forge);
                }
                Err(error) => {
                    tracing::warn!(host = %config.host, %error, "a forge host was left out");
                }
            }
        }
        Self { rules, forges }
    }
}

fn build_forge(
    config: &ForgeHostConfig,
    tokens: &Arc<dyn TokenSource>,
    cache: &Arc<ContentCache>,
    pacing: Pacing,
) -> Result<Arc<dyn ForgePort>> {
    config.validate()?;
    let client = Arc::new(ApiClient::new(
        config.host.clone(),
        config.kind,
        &config.api_base,
        config.read_only,
        Arc::clone(tokens),
        pacing,
    )?);
    let web_base = config.web_base.trim().trim_end_matches('/').to_owned();
    Ok(match config.kind {
        ForgeKind::GitHub => Arc::new(github::GithubForge::new(client, Arc::clone(cache))),
        ForgeKind::GitLab => Arc::new(gitlab::GitlabForge::new(
            client,
            Arc::clone(cache),
            web_base,
        )),
    })
}

impl ForgeRegistryPort for ForgeRegistry {
    fn resolve_url(&self, url: &str) -> Option<ForgeLocation> {
        remotes::locate(url, &self.rules)
    }

    fn forge(&self, host: &str) -> Option<Arc<dyn ForgePort>> {
        self.forges.get(&host.trim().to_ascii_lowercase()).cloned()
    }
}

impl fmt::Debug for ForgeRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut hosts: Vec<&str> = self.forges.keys().map(String::as_str).collect();
        hosts.sort_unstable();
        f.debug_struct("ForgeRegistry")
            .field("hosts", &hosts)
            .finish()
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
