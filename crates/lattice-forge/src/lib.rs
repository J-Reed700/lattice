#![deny(unsafe_code)]
// Production code denies these lints in the workspace manifest. Tests may use
// panics and unwraps as assertion failure signals.
#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::string_slice))]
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
use parking_lot::Mutex;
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
    ///
    /// A registry built again later should come from one
    /// [`ForgeRegistryBuilder`] instead, which keeps what must outlive it.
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
        ForgeRegistryBuilder::with_pacing(tokens, cache_dir, pacing).build(hosts)
    }
}

/// What a host's client is made from: a client is kept for a host as long as
/// none of these change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ClientSpec {
    kind: ForgeKind,
    api_base: String,
    read_only: bool,
}

impl ClientSpec {
    fn of(config: &ForgeHostConfig) -> Self {
        Self {
            kind: config.kind,
            api_base: config.api_base.trim().to_owned(),
            read_only: config.read_only,
        }
    }
}

/// Builds the registry again each time a host is saved or removed, keeping
/// what has to outlive any one registry:
///
/// - the content cache, one for the directory: two caches over it would each
///   count its bytes against the limit, and a new one's first use would sweep
///   what the old one's writes were still putting there;
/// - the client of every host that did not change, which holds the host's
///   `Retry-After` backoff and the one-write-at-a-time gate: a host the person
///   was told to wait for stays waited for when another host is added.
pub struct ForgeRegistryBuilder {
    tokens: Arc<dyn TokenSource>,
    pacing: Pacing,
    cache: Arc<ContentCache>,
    clients: Mutex<HashMap<String, (ClientSpec, Arc<ApiClient>)>>,
    pictures_here: bool,
}

impl ForgeRegistryBuilder {
    /// A builder reading tokens from `tokens` and keeping the content cache
    /// in `cache_dir`.
    pub fn new(tokens: Arc<dyn TokenSource>, cache_dir: PathBuf) -> Self {
        Self::with_pacing(tokens, cache_dir, Pacing::default())
    }

    /// [`Self::new`], pacing requests as `pacing` says.
    pub fn with_pacing(tokens: Arc<dyn TokenSource>, cache_dir: PathBuf, pacing: Pacing) -> Self {
        Self {
            tokens,
            pacing,
            cache: Arc::new(ContentCache::new(cache_dir, CACHE_LIMIT_BYTES)),
            clients: Mutex::new(HashMap::new()),
            pictures_here: cfg!(test),
        }
    }

    /// Lets a picture be served from this machine when a host's API is on it.
    /// For tests, which serve pictures from a mock forge here; gated behind
    /// `test` / `test-support` so release builds never expose a loopback SSRF
    /// relaxation hook.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn serving_pictures_from_this_machine(mut self) -> Self {
        self.pictures_here = true;
        self
    }

    /// A registry over `hosts`, as [`ForgeRegistry::new`] makes one.
    pub fn build(&self, hosts: Vec<ForgeHostConfig>) -> ForgeRegistry {
        let mut kept = self.clients.lock();
        let mut now: HashMap<String, (ClientSpec, Arc<ApiClient>)> = HashMap::new();
        let mut rules = Vec::new();
        let mut forges: HashMap<String, Arc<dyn ForgePort>> = HashMap::new();
        for config in hosts {
            let spec = ClientSpec::of(&config);
            // Every config is checked, reused client or not: its website
            // address may be what changed.
            let client = config
                .validate()
                .and_then(|()| match kept.get(config.host.as_str()) {
                    Some((was, client)) if *was == spec => Ok(Arc::clone(client)),
                    _ => make_client(&config, &self.tokens, self.pacing, self.pictures_here),
                });
            match client {
                Ok(client) => {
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
                    forges.insert(
                        config.host.as_str().to_owned(),
                        build_forge(&config, Arc::clone(&client), &self.cache),
                    );
                    now.insert(config.host.as_str().to_owned(), (spec, client));
                }
                Err(error) => {
                    tracing::warn!(host = %config.host, %error, "a forge host was left out");
                }
            }
        }
        // A host that was removed, or can no longer be used, forgets its state.
        *kept = now;
        ForgeRegistry { rules, forges }
    }

    /// The client now kept for `host`.
    #[cfg(test)]
    fn client_of(&self, host: &str) -> Option<Arc<ApiClient>> {
        self.clients
            .lock()
            .get(host)
            .map(|(_, client)| Arc::clone(client))
    }
}

fn make_client(
    config: &ForgeHostConfig,
    tokens: &Arc<dyn TokenSource>,
    pacing: Pacing,
    pictures_here: bool,
) -> Result<Arc<ApiClient>> {
    Ok(Arc::new(ApiClient::with_pictures_here(
        config.host.clone(),
        config.kind,
        &config.api_base,
        config.read_only,
        Arc::clone(tokens),
        pacing,
        pictures_here,
    )?))
}

fn build_forge(
    config: &ForgeHostConfig,
    client: Arc<ApiClient>,
    cache: &Arc<ContentCache>,
) -> Arc<dyn ForgePort> {
    let web_base = config.web_base.trim().trim_end_matches('/').to_owned();
    match config.kind {
        ForgeKind::GitHub => Arc::new(github::GithubForge::new(client, Arc::clone(cache))),
        ForgeKind::GitLab => Arc::new(gitlab::GitlabForge::new(
            client,
            Arc::clone(cache),
            web_base,
        )),
    }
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
