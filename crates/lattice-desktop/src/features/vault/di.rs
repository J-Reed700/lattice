//! Vault feature dependency injection.
//!
//! The write-back worker handle, the suppression registry and the rescan lock
//! are built in `Container::new`; the accessors over them belong to this
//! feature.

use crate::features::vault::events::VaultConflictDto;
use crate::features::vault::watcher::RescanSummary;
use crate::features::vault::writeback::VaultWriterHandle;
use crate::interfaces::di::Container;
use lattice_core::shared::error::{AppError, Result};

/// Vault's registrar surface on `Container`.
impl Container {
    pub fn vault_writer(&self) -> &VaultWriterHandle {
        &self.services().vault_writer
    }

    /// A journal note was written outside daily notes: wake the write-back
    /// worker so the markdown mirror picks it up without waiting for its tick.
    pub fn sync_workspace_notes_to_vault(&self) {
        crate::features::vault::writeback::spawn_sync_workspace_note(&self.services().vault_writer);
    }

    /// Belt-and-suspenders safety net for the fs watcher.
    /// No-op when vault is disabled or the watch toggle is off.
    pub async fn rescan_vault(&self) -> Result<RescanSummary> {
        let settings = self
            .system
            .get_settings_use_case()
            .execute()
            .await
            .map_err(|e| AppError::InvalidConfig(format!("Failed to load settings: {}", e)))?;
        if !settings.vault.enabled || !settings.vault.watch_external_changes {
            return Ok(RescanSummary {
                scanned: 0,
                imported: 0,
                deleted: 0,
            });
        }
        let vault_root =
            lattice_core::shared::fs::roots::resolve_vault_root(&settings.vault.vault_path)
                .ok_or_else(|| {
                    AppError::InvalidConfig(
                        "Vault root could not be resolved (no home directory)".to_string(),
                    )
                })?;
        let app_handle = self.runtime().app_handle.clone().ok_or_else(|| {
            AppError::InvalidConfig(
                "AppHandle not installed — Container constructed without with_app_handle"
                    .to_string(),
            )
        })?;
        let app_handle_cell = std::sync::Arc::new(std::sync::RwLock::new(Some(app_handle)));
        let services = self.services();
        crate::features::vault::watcher::rescan_vault(
            self.core.database().clone(),
            vault_root,
            services.vault_write_suppression.clone(),
            &services.vault_rescan_lock,
            app_handle_cell,
            std::sync::Arc::clone(self.core.background()),
            Some(&services.vault_writer),
        )
        .await
    }

    pub async fn list_vault_conflicts(&self) -> Result<Vec<VaultConflictDto>> {
        crate::features::vault::repository::list_vault_conflicts(self.core.database()).await
    }

    pub async fn dismiss_vault_conflicts(&self, ids: Vec<String>) -> Result<()> {
        crate::features::vault::repository::dismiss_vault_conflicts(self.core.database(), &ids)
            .await
    }
}
