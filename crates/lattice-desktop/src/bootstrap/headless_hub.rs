//! Headless composition helper for `bin/lattice-hub`.
//!
//! Keeps `interfaces::di::Container` inside the composition root (`bootstrap/`)
//! so `bin/lattice-hub` satisfies the `container-import` architecture rule.

use crate::features::hub::{mount_hub, HubConfig, HubHandle};
use crate::interfaces::di::Container;
use lattice_core::shared::persistence::Database;
use std::path::PathBuf;
use std::sync::Arc;

/// Builds a headless [`Container`] (no Tauri window) and mounts the Memory Hub.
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

    Ok(mount_hub(&container, config))
}
