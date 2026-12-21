//! Headless composition helpers for `bin/lattice-hub` and hub/spoke startup.
//!
//! Keeps `interfaces::di::Container` inside the composition root (`bootstrap/`)
//! so `bin/lattice-hub` satisfies the `container-import` architecture rule.

use crate::features::hub::di::ContainerReindexAdapter;
use crate::features::hub::memory_forwarding::HubMemoryForwardJobHandler;
use crate::features::hub::pull_sync::HubPullSyncJobHandler;
use crate::features::hub::spoke_trigger::JobRuntimeSpokeTrigger;
use crate::features::hub::uplink::{
    EnvOrFileTokenProvider, HubUplinkJobHandler, SpokeTokenProvider,
};
use crate::features::hub::{mount_hub, HubConfig, HubHandle};
use crate::interfaces::di::Container;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::InstanceId;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// File storing the stable identity of this Lattice instance inside `data_dir`.
pub const INSTANCE_ID_FILE_NAME: &str = ".lattice-instance-id";

/// Loads or creates the persistent [`InstanceId`] stored in `data_dir/.lattice-instance-id`.
pub fn load_or_create_instance_id(data_dir: &Path) -> Result<InstanceId, String> {
    let path = data_dir.join(INSTANCE_ID_FILE_NAME);
    if path.exists() {
        let raw = std::fs::read_to_string(&path)
            .map_err(|err| format!("failed to read instance id {}: {err}", path.display()))?;
        return InstanceId::new(raw.trim().to_owned())
            .map_err(|err| format!("invalid instance id in {}: {err}", path.display()));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
        }
    }
    let id = lattice_hub::generate_instance_id();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options
        .open(&path)
        .map_err(|err| format!("failed to create instance id {}: {err}", path.display()))?;
    writeln!(file, "{}", id.as_str())
        .and_then(|()| file.flush())
        .map_err(|err| format!("failed to write instance id {}: {err}", path.display()))?;
    Ok(id)
}

/// Registers the durable `hub.uplink`, `hub.memory_forward`, and `hub.pull_sync`
/// job handlers on `container.jobs()` and installs [`JobRuntimeSpokeTrigger`].
pub async fn register_hub_uplink_job(
    container: &Container,
    instance_id: InstanceId,
    shutdown_token: CancellationToken,
) {
    let tokens: Arc<dyn SpokeTokenProvider> = Arc::new(EnvOrFileTokenProvider);
    let uplink_handler = Arc::new(HubUplinkJobHandler::new(
        container.database().clone(),
        instance_id.clone(),
        Arc::clone(&tokens),
    ));
    let memory_handler = Arc::new(HubMemoryForwardJobHandler::new(
        container.database().clone(),
        instance_id,
        Arc::clone(&tokens),
    ));
    let reindex_adapter = Arc::new(ContainerReindexAdapter::new(container, shutdown_token));
    let pull_sync_handler = Arc::new(
        HubPullSyncJobHandler::new(
            container.database().clone(),
            Arc::clone(container.indexing.content_storage()),
            container.core.data_dir().clone(),
            tokens,
        )
        .with_indexer(reindex_adapter),
    );
    let failures = container
        .jobs()
        .register_all(vec![
            uplink_handler.registration(),
            memory_handler.registration(),
            pull_sync_handler.registration(),
        ])
        .await;
    for failure in failures {
        tracing::warn!(
            kind = %failure.kind,
            error = %failure.error,
            "Failed to register Memory Hub job handler"
        );
    }
    container.set_hub_spoke_trigger(Arc::new(JobRuntimeSpokeTrigger::new(
        container.database().clone(),
        Arc::clone(container.jobs()),
    )));
}

/// Builds a headless [`Container`] (no Tauri window), mounts the Memory Hub,
/// and registers the spoke job handlers bound to `HubHandle::shutdown_token`.
pub async fn mount_headless_hub(
    database: Database,
    ollama_url: &str,
    ollama_model: &str,
    data_dir: PathBuf,
    config: HubConfig,
) -> Result<HubHandle, String> {
    let container = Container::new(
        database,
        None,
        ollama_url,
        ollama_model,
        data_dir,
        Arc::default(),
    )
    .await
    .map_err(|err| format!("failed to build headless container: {err}"))?;

    let instance_id = config.instance_id.clone();
    let handle = mount_hub(&container, config);
    register_hub_uplink_job(&container, instance_id, handle.shutdown_token.clone()).await;

    Ok(handle)
}
