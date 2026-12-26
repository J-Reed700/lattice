//! SQLite persistence for staged blob uploads (`hub_staged_blobs`).
//!
//! Rows are keyed by `(client_id, sha256)` so concurrent clients uploading the
//! same digest never overwrite or unlink each other's staged file.
//!
//! Enforces the §8 threat model on `HEAD /v1/blobs/{sha256}`: presence is
//! reported only when the blob was staged by this client (and still exists on
//! disk) or is already referenced by a non-chat document inside the client's
//! `write_vaults`.

use crate::features::hub::scope::vault_ids_json;
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{ClientId, HubError, HubResult, VaultSelector};
use lattice_hub::policy::WriteScope;
use sha2::{Digest, Sha256};
use sqlx::{QueryBuilder, Row, Sqlite};
use std::collections::HashSet;

/// Returns a deterministic, path-safe subdirectory name for `client_id`.
///
/// Hashing with SHA-256 ensures arbitrary `ClientId` strings can never escape
/// `hub_staging/` via path traversal or invalid filesystem characters.
pub fn client_staging_key(client_id: &str) -> String {
    hex::encode(Sha256::digest(client_id.as_bytes()))
}

/// Returns the total byte count recorded in `hub_staged_blobs` excluding
/// `(client_id, sha256)` so an idempotent re-upload by the same client does not
/// double-count the bytes it is replacing (matching [`upsert_staged_blob`]).
pub async fn total_staged_bytes_excluding(
    db: &Database,
    client_id: &ClientId,
    sha256: &str,
) -> HubResult<u64> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let total: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size_bytes), 0) FROM hub_staged_blobs \
         WHERE NOT (client_id = ? AND sha256 = ?)",
    )
    .bind(client_id.as_str())
    .bind(sha256)
    .fetch_one(&mut *read)
    .await
    .map_err(|err| HubError::Internal(format!("failed to sum staged bytes: {err}")))?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;
    Ok(u64::try_from(total).unwrap_or(0))
}

/// Atomically verifies `staging_quota_bytes` and records or refreshes a
/// verified staged blob for `(client_id, sha256)` inside one write transaction.
///
/// Returns `true` when this exact `(client_id, sha256)` row already existed
/// (idempotent re-upload by the same client).
pub async fn upsert_staged_blob(
    db: &Database,
    sha256: &str,
    size_bytes: u64,
    client_id: &ClientId,
    staging_quota_bytes: u64,
) -> HubResult<bool> {
    let size_i64 = i64::try_from(size_bytes)
        .map_err(|_| HubError::Internal("staged blob size overflows i64".into()))?;
    let now = Utc::now().to_rfc3339();

    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let existing_size: Option<i64> = sqlx::query_scalar(
        "SELECT size_bytes FROM hub_staged_blobs WHERE client_id = ? AND sha256 = ?",
    )
    .bind(client_id.as_str())
    .bind(sha256)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to check staged blob: {err}")))?;

    // Re-check the authoritative committed total inside the write transaction
    // so overlapping uploads cannot collectively bypass `staging_quota_bytes`.
    let other_bytes_i64: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size_bytes), 0) FROM hub_staged_blobs \
         WHERE NOT (client_id = ? AND sha256 = ?)",
    )
    .bind(client_id.as_str())
    .bind(sha256)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to check staging quota: {err}")))?;
    let other_bytes = u64::try_from(other_bytes_i64).unwrap_or(0);
    if other_bytes.saturating_add(size_bytes) > staging_quota_bytes {
        return Err(HubError::QuotaExceeded);
    }

    sqlx::query(
        "INSERT INTO hub_staged_blobs (client_id, sha256, size_bytes, uploaded_at) \
         VALUES (?, ?, ?, ?) \
         ON CONFLICT(client_id, sha256) DO UPDATE SET \
            size_bytes = excluded.size_bytes, \
            uploaded_at = excluded.uploaded_at",
    )
    .bind(client_id.as_str())
    .bind(sha256)
    .bind(size_i64)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to record staged blob: {err}")))?;

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit write tx: {err}")))?;

    Ok(existing_size.is_some())
}

/// Returns the recorded byte size of a non-chat library document with
/// `checksum == sha256` strictly inside the caller's `write_vaults`.
///
/// Filesystem presence checks for staged uploads live outside `repository/`
/// (in `FsBlobStaging`) so the SQLite repository barrier stays intact.
pub async fn find_doc_blob_in_write_vaults(
    db: &Database,
    sha256: &str,
    scope: &WriteScope,
) -> HubResult<Option<u64>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;

    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT d.size_bytes FROM documents d \
         WHERE d.checksum = ",
    );
    qb.push_bind(sha256);
    qb.push(
        " AND d.owner_conversation_id IS NULL \
          AND NOT EXISTS ( \
              SELECT 1 FROM document_space_memberships m_deny \
              JOIN conversation_spaces s_deny ON s_deny.id = m_deny.space_id \
              WHERE m_deny.document_id = d.id \
                AND s_deny.sensitivity NOT IN ('public', 'personal', 'sensitive') \
          ) \
          AND ( \
              EXISTS (SELECT 1 FROM document_space_memberships m_any WHERE m_any.document_id = d.id) \
              OR COALESCE( \
                  (SELECT default_sensitivity FROM hub_scope_state WHERE id = 1), \
                  'personal' \
              ) IN ('public', 'personal', 'sensitive') \
          )",
    );

    match scope.vaults() {
        VaultSelector::All => {}
        VaultSelector::Only(allowed) => {
            if allowed.is_empty() {
                read.commit().await.map_err(|err| {
                    HubError::Internal(format!("failed to commit read tx: {err}"))
                })?;
                return Ok(None);
            }
            let vaults_json = vault_ids_json(allowed)?;
            qb.push(
                " AND EXISTS (SELECT 1 FROM document_space_memberships m \
                  WHERE m.document_id = d.id AND m.space_id IN (SELECT value FROM json_each(",
            );
            qb.push_bind(vaults_json);
            qb.push(")))");
        }
    }
    qb.push(" LIMIT 1");

    let doc_row =
        qb.build().fetch_optional(&mut *read).await.map_err(|err| {
            HubError::Internal(format!("failed to check existing document: {err}"))
        })?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    Ok(doc_row.map(|row| u64::try_from(row.get::<i64, _>(0)).unwrap_or(0)))
}

/// Removes `hub_staged_blobs` rows strictly older than `cutoff_rfc3339` and
/// returns `(client_id, sha256)` pairs so the caller can unlink the backing files.
pub async fn delete_expired_staged_blobs(
    db: &Database,
    cutoff_rfc3339: &str,
) -> HubResult<Vec<(String, String)>> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let rows = sqlx::query("SELECT client_id, sha256 FROM hub_staged_blobs WHERE uploaded_at < ?")
        .bind(cutoff_rfc3339)
        .fetch_all(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to list expired blobs: {err}")))?;

    let expired: Vec<(String, String)> = rows
        .into_iter()
        .map(|row| (row.get::<String, _>(0), row.get::<String, _>(1)))
        .collect();

    if !expired.is_empty() {
        sqlx::query("DELETE FROM hub_staged_blobs WHERE uploaded_at < ?")
            .bind(cutoff_rfc3339)
            .execute(&mut *tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to delete expired blobs: {err}")))?;
    }

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit write tx: {err}")))?;

    Ok(expired)
}

/// Returns the set of `(client_staging_key(client_id), sha256)` pairs currently
/// tracked in `hub_staged_blobs` so sweeps can remove orphan files on disk.
pub async fn live_staged_keys(db: &Database) -> HubResult<HashSet<(String, String)>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;

    let rows = sqlx::query("SELECT client_id, sha256 FROM hub_staged_blobs")
        .fetch_all(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to list live staged blobs: {err}")))?;

    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let client_id: String = row.get(0);
            let sha256: String = row.get(1);
            (client_staging_key(&client_id), sha256)
        })
        .collect())
}

/// Checks if a staged blob row exists for `(client_id, sha256)`.
pub async fn staged_blob_size(
    db: &Database,
    sha256: &str,
    client_id: &ClientId,
) -> HubResult<Option<u64>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let size: Option<i64> = sqlx::query_scalar(
        "SELECT size_bytes FROM hub_staged_blobs WHERE client_id = ? AND sha256 = ?",
    )
    .bind(client_id.as_str())
    .bind(sha256)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| HubError::Internal(format!("failed to read staged blob row: {err}")))?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;
    Ok(size.map(|n| u64::try_from(n).unwrap_or(0)))
}
