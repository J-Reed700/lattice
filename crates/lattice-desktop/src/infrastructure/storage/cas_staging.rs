//! RAII staging cleanup and permission helpers for content-addressed blob imports.

use std::path::{Path, PathBuf};
use tokio::fs;

/// Clears a copied read-only bit for the owner only; group and world access
/// stay exactly as the source had them.
pub(super) async fn make_owner_writable(path: &Path) -> std::io::Result<()> {
    let mut permissions = fs::metadata(path).await?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(permissions.mode() | 0o200);
    }
    // The lint warns of world-writable files, which only Unix modes can give.
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions).await
}

/// Removes a CAS `.tmp-*` staging file (and its newly-created empty hash
/// directory, if any) on drop unless disarmed after commit.
///
/// Ensures that cancelling an import future mid-copy/fsync/rename never
/// strands `.tmp-*` files or empty hash directories in the library root.
pub(super) struct StagingGuard {
    tmp_path: Option<PathBuf>,
    created_hash_dir: Option<PathBuf>,
}

impl StagingGuard {
    pub(super) fn new(tmp_path: PathBuf, created_hash_dir: Option<PathBuf>) -> Self {
        Self {
            tmp_path: Some(tmp_path),
            created_hash_dir,
        }
    }

    /// Disarm the guard once `fs::rename` has committed the staged file.
    pub(super) fn disarm(&mut self) {
        self.tmp_path = None;
        self.created_hash_dir = None;
    }

    /// Best-effort async cleanup for normal error returns; if cancelled
    /// mid-cleanup, `Drop` still runs synchronously for anything remaining.
    pub(super) async fn cleanup_async(mut self) {
        if let Some(tmp_path) = self.tmp_path.as_deref() {
            let _ = fs::remove_file(tmp_path).await;
        }
        if let Some(hash_dir) = self.created_hash_dir.as_deref() {
            let _ = fs::remove_dir(hash_dir).await;
        }
        self.disarm();
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if let Some(tmp_path) = self.tmp_path.take() {
            let _ = std::fs::remove_file(&tmp_path);
        }
        if let Some(hash_dir) = self.created_hash_dir.take() {
            // Only removes `hash_dir` if empty; never deletes committed blobs.
            let _ = std::fs::remove_dir(&hash_dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn drop_removes_tmp_file_and_empty_hash_dir() {
        let temp = TempDir::new().unwrap();
        let hash_dir = temp.path().join("a".repeat(64));
        std::fs::create_dir_all(&hash_dir).unwrap();
        let tmp_path = temp.path().join(".tmp-test-staging");
        std::fs::write(&tmp_path, b"partial bytes").unwrap();

        let guard = StagingGuard::new(tmp_path.clone(), Some(hash_dir.clone()));
        drop(guard);

        assert!(
            !tmp_path.exists(),
            "tmp staging file must be removed on drop"
        );
        assert!(
            !hash_dir.exists(),
            "empty created hash directory must be removed on drop"
        );
    }

    #[test]
    fn drop_keeps_non_empty_hash_dir() {
        let temp = TempDir::new().unwrap();
        let hash_dir = temp.path().join("b".repeat(64));
        std::fs::create_dir_all(&hash_dir).unwrap();
        let existing = hash_dir.join("committed.bin");
        std::fs::write(&existing, b"committed").unwrap();
        let tmp_path = temp.path().join(".tmp-test-staging");
        std::fs::write(&tmp_path, b"partial bytes").unwrap();

        let guard = StagingGuard::new(tmp_path.clone(), Some(hash_dir.clone()));
        drop(guard);

        assert!(
            !tmp_path.exists(),
            "tmp staging file must be removed on drop"
        );
        assert!(
            existing.exists(),
            "non-empty hash directory must be preserved"
        );
    }

    #[test]
    fn disarm_preserves_tmp_file_and_hash_dir() {
        let temp = TempDir::new().unwrap();
        let hash_dir = temp.path().join("c".repeat(64));
        std::fs::create_dir_all(&hash_dir).unwrap();
        let tmp_path = temp.path().join(".tmp-test-staging");
        std::fs::write(&tmp_path, b"staged bytes").unwrap();

        let mut guard = StagingGuard::new(tmp_path.clone(), Some(hash_dir.clone()));
        guard.disarm();
        drop(guard);

        assert!(tmp_path.exists(), "disarmed guard must not delete tmp file");
        assert!(hash_dir.exists(), "disarmed guard must not delete hash dir");
    }
}
