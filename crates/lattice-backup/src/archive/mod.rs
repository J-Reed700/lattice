//! Encrypted off-device backup archives (`.lattice-backup`).
//!
//! Design: `docs/design/2026-09-16-encrypted-backup-archive.md`.
//!
//! - [`format`] — on-disk layout, header, manifest, error type (the contract)
//! - [`crypto`] — key envelope (passphrase + recovery code) and streaming AEAD
//! - [`snapshot`] — SQLite snapshot with derivable tables cleared, the set of
//!   blobs that snapshot references, and the tar+zstd payload built from it
//! - [`placeholder`] — cloud placeholder (dataless file) and cloud-folder detection

use std::path::{Path, PathBuf};

pub mod config;
pub mod crypto;
pub mod format;
pub mod key_store;
pub mod placeholder;
pub mod restore;
pub mod service;
pub mod snapshot;
pub mod writer;

/// Removes a backup/restore scratch directory on drop so async cancellation
/// or early error returns never leave a plaintext copy of the user's database
/// behind on disk.
///
/// On normal exit, callers should call [`Self::cleanup_async`] (or remove
/// asynchronously and call [`Self::disarm`]) so teardown stays non-blocking;
/// `Drop` is the synchronous fallback for cancellation and panics.
pub struct ScratchDirGuard {
    path: Option<PathBuf>,
}

impl ScratchDirGuard {
    pub fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    /// Prevent `Drop` from removing the directory (used after async cleanup
    /// has already handled it).
    pub fn disarm(&mut self) {
        self.path = None;
    }

    /// Remove the scratch directory asynchronously and disarm the guard once
    /// removal completes, so normal teardown stays non-blocking while
    /// cancellation at the `.await` point still falls back to `Drop`.
    pub async fn cleanup_async(mut self, context: &str) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        match tokio::fs::remove_dir_all(path).await {
            Ok(()) => self.disarm(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.disarm(),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    scratch = %path.display(),
                    context,
                    "could not remove archive scratch directory"
                );
                self.disarm();
            }
        }
    }
}

impl Drop for ScratchDirGuard {
    fn drop(&mut self) {
        let Some(path) = self.path.take() else {
            return;
        };
        if let Err(e) = std::fs::remove_dir_all(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    error = %e,
                    scratch = %path.display(),
                    "could not remove archive scratch directory on drop"
                );
            }
        }
    }
}

/// Remove any stale plaintext backup/restore scratch directories under
/// `<app_data_dir>/backup/scratch` left behind by a previous hard crash or
/// power loss.
///
/// Must be called during startup before any backup or restore job starts.
/// Returns the number of stale entries removed.
pub async fn sweep_backup_scratch(app_data_dir: &Path) -> std::io::Result<usize> {
    let scratch_root = config::ArchiveConfig::state_dir(app_data_dir).join("scratch");
    let mut entries = match tokio::fs::read_dir(&scratch_root).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };

    let mut removed = 0usize;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let file_type = match entry.file_type().await {
            Ok(ft) => ft,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    path = %path.display(),
                    "could not inspect stale backup scratch entry"
                );
                continue;
            }
        };
        let result = if file_type.is_dir() {
            tokio::fs::remove_dir_all(&path).await
        } else {
            tokio::fs::remove_file(&path).await
        };
        match result {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    path = %path.display(),
                    "could not remove stale backup scratch entry"
                );
            }
        }
    }

    // Best-effort removal of the now-empty `scratch` container directory.
    let _ = tokio::fs::remove_dir(&scratch_root).await;

    Ok(removed)
}
