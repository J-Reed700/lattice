//! What the crate's own tests share: a client, and an adapter built over it,
//! pointed at a mock server on this machine.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lattice_core::domain::git_review::{ForgeHost, ForgeKind};
use lattice_core::shared::error::Result;
use wiremock::MockServer;

use crate::cache::ContentCache;
use crate::client::{ApiClient, Pacing};
use crate::github::GithubForge;
use crate::gitlab::GitlabForge;
use crate::TokenSource;

pub(crate) const TOKEN: &str = "test-token-123";

/// A token source that holds one token.
pub(crate) struct Fixed(pub Option<&'static str>);

#[async_trait]
impl TokenSource for Fixed {
    async fn token(&self, _host: &ForgeHost) -> Result<Option<String>> {
        Ok(self.0.map(str::to_owned))
    }
}

/// Requests with no gap between writes and a wait limit a test can sit out.
pub(crate) fn quick() -> Pacing {
    Pacing {
        write_gap: Duration::ZERO,
        max_wait: Duration::from_secs(5),
    }
}

pub(crate) fn client_for(server: &MockServer, kind: ForgeKind, host: &str) -> Arc<ApiClient> {
    let base = match kind {
        ForgeKind::GitHub => server.uri(),
        ForgeKind::GitLab => format!("{}/api/v4", server.uri()),
    };
    Arc::new(
        ApiClient::new(
            ForgeHost::parse(host).unwrap(),
            kind,
            &base,
            false,
            Arc::new(Fixed(Some(TOKEN))),
            quick(),
        )
        .unwrap(),
    )
}

/// A cache in a temporary directory, which lives as long as the returned
/// guard.
pub(crate) fn cache() -> (Arc<ContentCache>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (
        Arc::new(ContentCache::new(dir.path().to_path_buf(), 1 << 20)),
        dir,
    )
}

pub(crate) fn github_for(server: &MockServer) -> (GithubForge, tempfile::TempDir) {
    let (cache, dir) = cache();
    (
        GithubForge::new(client_for(server, ForgeKind::GitHub, "github.test"), cache),
        dir,
    )
}

pub(crate) fn gitlab_for(server: &MockServer) -> (GitlabForge, tempfile::TempDir) {
    let (cache, dir) = cache();
    (
        GitlabForge::new(
            client_for(server, ForgeKind::GitLab, "gitlab.test"),
            cache,
            "https://gitlab.test".to_owned(),
        ),
        dir,
    )
}
