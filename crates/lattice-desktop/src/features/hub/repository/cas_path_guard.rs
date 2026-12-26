//! Non-colliding CAS sibling-path guard shared by Hub pull sync and ingest.
//!
//! When a private chat attachment (`owner_conversation_id IS NOT NULL`) already
//! occupies a deterministic CAS path and no Library row exists for the content
//! hash yet, this guard materializes a hardlinked/copied sibling inside the
//! same `{library_root}/{sha256}/` directory and tracks whether it newly
//! created that file so callers can unlink it on dedup or rollback.

use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{HubError, HubResult};
use std::path::{Path, PathBuf};

/// Returns `(effective_path, newly_created_alias)` for a Library/Hub write at
/// `library_path`.
///
/// Skips alias materialization when a Library row (`owner_conversation_id IS NULL`)
/// already exists for `sha256` or `library_path` (avoiding orphan files on
/// dedup/retry), or when `library_path` is not occupied by a private chat
/// attachment (`owner_conversation_id IS NOT NULL`).
pub async fn resolve_non_colliding_library_path(
    db: &Database,
    sha256: &str,
    library_path: &str,
    discriminator: &str,
    filename: &str,
) -> HubResult<(String, Option<PathBuf>)> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let existing_library: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM documents \
         WHERE owner_conversation_id IS NULL AND (checksum = ? OR file_path = ?) \
         LIMIT 1",
    )
    .bind(sha256)
    .bind(library_path)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| HubError::Internal(format!("failed to check existing library doc: {err}")))?;
    if existing_library.is_some() {
        read.commit()
            .await
            .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;
        return Ok((library_path.to_owned(), None));
    }

    let occupied_by_attachment: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM documents WHERE file_path = ? AND owner_conversation_id IS NOT NULL LIMIT 1",
    )
    .bind(library_path)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| {
        HubError::Internal(format!(
            "failed to check private attachment path collision: {err}"
        ))
    })?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    if occupied_by_attachment.is_none() {
        return Ok((library_path.to_owned(), None));
    }

    materialize_retry_alias(library_path, discriminator, filename).await
}

/// Materializes a sibling CAS alias file for `library_path` and returns
/// `(alias_path_string, Some(alias_path))` when newly created on disk.
pub async fn materialize_retry_alias(
    library_path: &str,
    discriminator: &str,
    filename: &str,
) -> HubResult<(String, Option<PathBuf>)> {
    let source_path = Path::new(library_path);
    let alias_path =
        lattice_core::shared::fs::sibling_cas_path(source_path, discriminator, filename);
    let created = lattice_core::shared::fs::materialize_cas_alias(source_path, &alias_path)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to materialize CAS alias path: {err}"))
        })?;
    Ok((
        alias_path.to_string_lossy().into_owned(),
        created.then_some(alias_path),
    ))
}

/// Best-effort removal of a freshly materialized sibling alias on dedup or
/// rollback.
pub async fn cleanup_created_alias(created_alias: &mut Option<PathBuf>) {
    if let Some(path) = created_alias.take() {
        let _ = tokio::fs::remove_file(&path).await;
    }
}
