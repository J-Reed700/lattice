//! Review's adapters: the one place that builds the implementations of the git
//! and forge ports and hands them to the feature as ports.

use crate::features::git_review::di::build;
use crate::features::git_review::service::GitReviewService;
use async_trait::async_trait;
use lattice_core::application::ports::credentials_port::CredentialsPort;
use lattice_core::application::ports::forge::{
    token_service, ForgeHostSettings, ForgeRegistryFactory, ForgeRegistryPort,
};
use lattice_core::application::ports::git_repository::GitOpenerPort;
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::ForgeHost;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::Result;
use std::path::Path;
use std::sync::Arc;

/// Review's service, reading repositories with gix and diffing with
/// imara-diff (`lattice-git`), and talking to code hosts through
/// `lattice-forge` with the tokens in the keychain. Files read through a
/// host's API are cached in `<data_dir>/git-review/forge-cache/`, outside
/// `lattice.db` (design §11.4).
pub(crate) fn git_review_service(
    database: Database,
    credentials: Arc<dyn CredentialsPort>,
    data_dir: &Path,
) -> Arc<GitReviewService> {
    let opener: Arc<dyn GitOpenerPort> = Arc::new(lattice_git::GixOpener::new());
    let diff: Arc<dyn TextDiffPort> = Arc::new(lattice_git::ImaraDiff::new());
    let service = build(database, opener, diff);
    let factory = ForgeFactory {
        builder: lattice_forge::ForgeRegistryBuilder::new(
            Arc::new(KeychainTokens {
                credentials: Arc::clone(&credentials),
            }),
            data_dir.join("git-review").join("forge-cache"),
        ),
    };
    service.set_forge(Arc::new(factory), credentials);
    service
}

/// Builds `lattice-forge`'s registry from the hosts the person added. It is
/// built again whenever one is saved or removed, so the builder is kept: the
/// content cache and the rate-limit state of the hosts that did not change
/// carry over from one registry to the next.
struct ForgeFactory {
    builder: lattice_forge::ForgeRegistryBuilder,
}

impl ForgeRegistryFactory for ForgeFactory {
    fn validate(&self, host: &ForgeHostSettings) -> Result<()> {
        config_of(host).validate()
    }

    fn build(&self, hosts: Vec<ForgeHostSettings>) -> Arc<dyn ForgeRegistryPort> {
        Arc::new(self.builder.build(hosts.iter().map(config_of).collect()))
    }
}

fn config_of(settings: &ForgeHostSettings) -> lattice_forge::ForgeHostConfig {
    lattice_forge::ForgeHostConfig {
        host: settings.host.clone(),
        kind: settings.kind,
        api_base: settings.api_base.clone(),
        web_base: settings.web_base.clone(),
        aliases: settings.aliases.clone(),
        read_only: settings.read_only,
    }
}

/// A host's token, read from the keychain on every request, so one saved or
/// removed in Settings takes effect at once and none is held in memory.
struct KeychainTokens {
    credentials: Arc<dyn CredentialsPort>,
}

#[async_trait]
impl lattice_forge::TokenSource for KeychainTokens {
    async fn token(&self, host: &ForgeHost) -> Result<Option<String>> {
        self.credentials.get_api_key(&token_service(host)).await
    }
}
