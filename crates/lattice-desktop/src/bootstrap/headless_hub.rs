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
use crate::infrastructure::storage::content_addressed_storage::{
    ContentAddressedStorage, STALE_CAS_TMP_AGE,
};
use crate::interfaces::di::Container;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::InstanceId;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// File storing the stable identity of this Lattice instance inside `data_dir`.
pub const INSTANCE_ID_FILE_NAME: &str = ".lattice-instance-id";

/// Default application data directory name under `dirs::data_local_dir()`.
pub const APP_DATA_DIR_NAME: &str = "tech.lattice.app";

/// Returns whether `data_dir` matches the platform default desktop app data
/// directory (`dirs::data_local_dir()/tech.lattice.app`).
pub fn is_default_data_dir(data_dir: &Path) -> bool {
    let Some(default_dir) = dirs::data_local_dir().map(|base| base.join(APP_DATA_DIR_NAME)) else {
        return false;
    };
    if data_dir == default_dir {
        return true;
    }
    match (
        std::fs::canonicalize(data_dir),
        std::fs::canonicalize(&default_dir),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Derives the Content-Addressed Storage (CAS) library root for `data_dir`.
///
/// - Default desktop `data_dir` (`dirs::data_local_dir()/tech.lattice.app`):
///   uses the process's default library root (`$LATTICE_HOME/files` when set,
///   else `~/.lattice/files` for processes that claimed the user's home) so
///   headless hub and desktop share the same library for backwards compatibility.
/// - Custom `--data-dir`: derives `<data_dir>/files` so isolated headless/CLI
///   runs never read or write `~/.lattice/files/`.
pub fn resolve_cas_library_root(data_dir: &Path) -> Result<PathBuf, String> {
    if is_default_data_dir(data_dir) {
        lattice_core::shared::fs::roots::library_root().map_err(|err| err.to_string())
    } else {
        Ok(data_dir.join("files"))
    }
}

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
        data_dir.clone(),
        Arc::default(),
    )
    .await
    .map_err(|err| format!("failed to build headless container: {err}"))?;

    if let Err(err) =
        crate::features::hub::repository::manifest_repo::sync_default_vault_sensitivity(
            container.database(),
            config.default_vault_sensitivity,
        )
        .await
    {
        tracing::warn!(error = %err, "Failed to sync default_vault_sensitivity state");
    }
    let instance_id = config.instance_id.clone();
    let handle = mount_hub(&container, config);
    register_hub_uplink_job(&container, instance_id, handle.shutdown_token.clone()).await;

    // Reclaim orphaned `.tmp-*` CAS staging debris at startup and periodically
    // while headless hub runs (supervised via `container.core.background()` and
    // cancelled by `handle.shutdown_token` or background shutdown), using the
    // exact CAS root derived from `data_dir` so it matches `Container`'s CAS.
    match resolve_cas_library_root(&data_dir) {
        Ok(cas_root) => {
            let cas = Arc::new(ContentAddressedStorage::with_root(cas_root));
            let background = Arc::clone(container.core.background());
            let bg_token = background.token();
            let shutdown = handle.shutdown_token.clone();
            background.spawn(async move {
                sweep_cas_tmp_once(&cas).await;
                let mut interval = tokio::time::interval_at(
                    tokio::time::Instant::now() + STALE_CAS_TMP_AGE,
                    STALE_CAS_TMP_AGE,
                );
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        () = shutdown.cancelled() => break,
                        () = bg_token.cancelled() => break,
                        _ = interval.tick() => sweep_cas_tmp_once(&cas).await,
                    }
                }
            });
        }
        Err(error) => {
            tracing::warn!(%error, "Skipped headless CAS staging temp sweep");
        }
    }

    Ok(handle)
}

async fn sweep_cas_tmp_once(cas: &ContentAddressedStorage) {
    match cas.sweep_stale_tmp_files(STALE_CAS_TMP_AGE).await {
        Ok(0) => {}
        Ok(count) => tracing::info!(count, "Swept stale CAS staging temp files"),
        Err(error) => tracing::warn!(%error, "Failed to sweep stale CAS staging temp files"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_cas_library_root_isolates_custom_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let custom = tmp.path().join("custom-hub");
        let cas_root = resolve_cas_library_root(&custom).unwrap();
        assert_eq!(cas_root, custom.join("files"));
        if let Some(home) = dirs::home_dir() {
            assert!(!cas_root.starts_with(home.join(".lattice").join("files")));
        }
    }

    #[test]
    fn resolve_cas_library_root_preserves_default_root_for_default_data_dir() {
        let Some(default_dir) = dirs::data_local_dir().map(|base| base.join(APP_DATA_DIR_NAME))
        else {
            return;
        };
        let resolved = resolve_cas_library_root(&default_dir).unwrap();
        let expected = lattice_core::shared::fs::roots::library_root().unwrap();
        assert_eq!(resolved, expected);
    }
}
