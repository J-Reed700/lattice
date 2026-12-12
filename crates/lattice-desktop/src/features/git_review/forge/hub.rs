//! The code hosts the person added, and the registry built from them
//! (design §5.3, §11.8).
//!
//! The registry is built from the stored hosts the first time something asks
//! for it, and again whenever a host is saved or removed, so a token pasted
//! into Settings takes effect at once. The feature never names the crate that
//! implements the registry: the composition root hands in a factory.

use super::avatars::Avatars;
use super::publish::Publishing;
use super::refusals::no_host;
use crate::features::git_review::repository::{self, HostRecord};
use lattice_core::application::ports::credentials_port::CredentialsPort;
use lattice_core::application::ports::forge::{
    ForgeHostSettings, ForgePort, ForgeRegistryFactory, ForgeRegistryPort,
};
use lattice_core::domain::git_review::ForgeHost;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::Result;
use std::sync::Arc;
use tokio::sync::Mutex;

pub struct ForgeHub {
    factory: Arc<dyn ForgeRegistryFactory>,
    credentials: Arc<dyn CredentialsPort>,
    registry: Mutex<Option<Arc<dyn ForgeRegistryPort>>>,
    avatars: Avatars,
    /// The reviews being published to a host right now.
    publishing: Publishing,
}

impl ForgeHub {
    pub fn new(
        factory: Arc<dyn ForgeRegistryFactory>,
        credentials: Arc<dyn CredentialsPort>,
    ) -> Self {
        Self {
            factory,
            credentials,
            registry: Mutex::new(None),
            avatars: Avatars::default(),
            publishing: Publishing::default(),
        }
    }

    /// The keychain tokens are kept in. Only the host settings use it: a
    /// request reads its own token through the adapter.
    pub fn credentials(&self) -> &Arc<dyn CredentialsPort> {
        &self.credentials
    }

    pub fn avatars(&self) -> &Avatars {
        &self.avatars
    }

    pub fn publishing(&self) -> &Publishing {
        &self.publishing
    }

    /// Whether `settings` can be used as configured, and why not.
    pub fn validate(&self, settings: &ForgeHostSettings) -> Result<()> {
        self.factory.validate(settings)
    }

    /// The registry of the hosts as stored now.
    pub async fn registry(&self, db: &Database) -> Result<Arc<dyn ForgeRegistryPort>> {
        let mut slot = self.registry.lock().await;
        if let Some(built) = slot.as_ref() {
            return Ok(Arc::clone(built));
        }
        let built = self.build(db).await?;
        *slot = Some(Arc::clone(&built));
        Ok(built)
    }

    /// Builds the registry again from the stored hosts: a host was saved or
    /// removed.
    pub async fn rebuild(&self, db: &Database) -> Result<()> {
        let mut slot = self.registry.lock().await;
        *slot = Some(self.build(db).await?);
        Ok(())
    }

    /// The forge serving `host`, or the refusal that says to add it.
    pub async fn forge(&self, db: &Database, host: &ForgeHost) -> Result<Arc<dyn ForgePort>> {
        self.registry(db)
            .await?
            .forge(host.as_str())
            .ok_or_else(|| no_host(host))
    }

    async fn build(&self, db: &Database) -> Result<Arc<dyn ForgeRegistryPort>> {
        let hosts = repository::list_hosts(db).await?;
        Ok(self.factory.build(hosts.iter().map(settings_of).collect()))
    }
}

/// What the registry needs to know of a stored host.
pub fn settings_of(record: &HostRecord) -> ForgeHostSettings {
    ForgeHostSettings {
        host: record.host.clone(),
        kind: record.kind,
        api_base: record.api_base.clone(),
        web_base: record.web_base.clone(),
        aliases: record.aliases.clone(),
        read_only: record.read_only,
    }
}
