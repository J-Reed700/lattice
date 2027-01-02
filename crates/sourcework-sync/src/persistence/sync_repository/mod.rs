mod chunks;
mod devices;
mod push;
mod resolve;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::db::Database;
use crate::error::{AppError, AppResult};
use crate::sync::events::{PG_NOTIFY_CHANNEL, PgNotifyEnvelope, SyncHubEvent};
use crate::sync::repository::{
    AckResult, ChunkPutOutcome, DeviceCredentialRegistration, DeviceRecord, PendingConflictsPage,
    PullBatch, PullChangesParams, PushBatchResult, ResolveConflictParams, StoredChunk,
    SyncDeviceAuthRecord, SyncRepository,
};
use crate::sync::types::{
    ChangeSummary, ConflictCursor, ConflictInfo, ConflictStatus, E2eeEnvelope, PushChange,
    SyncAction, SyncStatusResponse,
};

/// Per-user transaction-scoped advisory lock serializing pushes and conflict
/// resolutions so absent heads and `document_ops.seq` commit order stay linear.
pub(super) const PUSH_ADVISORY_LOCK_SQL: &str =
    "SELECT pg_advisory_xact_lock(hashtextextended('sourcework-sync-push:' || $1::text, 0))";

/// First page of pending conflicts ordered oldest-first by `(created_at, id)`.
/// Served directly in index order by `idx_conflicts_user_status`; callers page
/// beyond the first page via `PENDING_CONFLICTS_AFTER_CURSOR_SQL`.
const PENDING_CONFLICTS_FIRST_PAGE_SQL: &str = r#"
SELECT
  id,
  path,
  server_version,
  incoming_base_version,
  status::text AS status,
  created_at,
  resolved_at,
  ciphertext,
  nonce,
  key_epoch,
  aad_version,
  chunk_refs
FROM conflicts
WHERE user_id = $1
  AND status = 'pending'
ORDER BY created_at ASC, id ASC
LIMIT $2
"#;

/// Subsequent pages of pending conflicts using keyset pagination
/// `(created_at, id) > ($2, $3)` over `idx_conflicts_user_status`.
const PENDING_CONFLICTS_AFTER_CURSOR_SQL: &str = r#"
SELECT
  id,
  path,
  server_version,
  incoming_base_version,
  status::text AS status,
  created_at,
  resolved_at,
  ciphertext,
  nonce,
  key_epoch,
  aad_version,
  chunk_refs
FROM conflicts
WHERE user_id = $1
  AND status = 'pending'
  AND (created_at, id) > ($2, $3)
ORDER BY created_at ASC, id ASC
LIMIT $4
"#;

/// Selects committed document operations for other devices to pull.
/// Conflicting operations remain in `document_ops` with `applied_version IS NULL`
/// for idempotent replay and must not be returned as applied changes.
const PULL_CHANGES_SQL: &str = r#"
SELECT
  seq,
  client_op_id,
  action::text AS action,
  path,
  title,
  content,
  content_hash,
  base_version,
  applied_version,
  created_at,
  ciphertext,
  nonce,
  key_epoch,
  aad_version,
  chunk_refs
FROM document_ops
WHERE user_id = $1
  AND seq > $2
  AND device_id <> $3
  AND seq <= $5
  AND applied_version IS NOT NULL
ORDER BY seq ASC
LIMIT $4
"#;

/// Tombstones a document head on `SyncAction::Delete`, clearing both plaintext
/// and E2EE envelope columns on `INSERT` and `ON CONFLICT DO UPDATE` so deleted
/// rows never retain stale content or ciphertext.
const DELETE_HEAD_SQL: &str = r#"
INSERT INTO document_heads (
  user_id,
  path,
  title,
  content,
  content_hash,
  version,
  last_modified_device_id,
  updated_at,
  deleted_at,
  deleted_by_device_id,
  ciphertext,
  nonce,
  key_epoch,
  aad_version,
  chunk_refs
)
VALUES ($1, $2, NULL, NULL, NULL, 1, $3, now(), now(), $3, NULL, NULL, NULL, NULL, NULL)
ON CONFLICT (user_id, path)
DO UPDATE SET
  title = NULL,
  content = NULL,
  content_hash = NULL,
  ciphertext = NULL,
  nonce = NULL,
  key_epoch = NULL,
  aad_version = NULL,
  chunk_refs = NULL,
  version = document_heads.version + 1,
  last_modified_device_id = EXCLUDED.last_modified_device_id,
  updated_at = now(),
  deleted_at = now(),
  deleted_by_device_id = EXCLUDED.deleted_by_device_id
RETURNING version
"#;

/// Borrowed E2EE envelope columns ready for `sqlx` parameter binding.
pub(super) struct EnvelopeColumns<'a> {
    pub ciphertext: Option<&'a [u8]>,
    pub nonce: Option<&'a [u8]>,
    pub key_epoch: Option<i32>,
    pub aad_version: Option<i16>,
    pub chunk_refs: Option<sqlx::types::Json<&'a [String]>>,
}

impl<'a> EnvelopeColumns<'a> {
    pub fn from_option(envelope: Option<&'a E2eeEnvelope>) -> Self {
        match envelope {
            Some(env) => Self {
                ciphertext: Some(env.ciphertext.as_slice()),
                nonce: Some(env.nonce.as_slice()),
                key_epoch: Some(env.key_epoch),
                aad_version: Some(env.aad_version),
                chunk_refs: env.chunk_refs.as_deref().map(sqlx::types::Json),
            },
            None => Self {
                ciphertext: None,
                nonce: None,
                key_epoch: None,
                aad_version: None,
                chunk_refs: None,
            },
        }
    }
}

pub(super) fn envelope_from_columns(
    ciphertext: Option<Vec<u8>>,
    nonce: Option<Vec<u8>>,
    key_epoch: Option<i32>,
    aad_version: Option<i16>,
    chunk_refs: Option<sqlx::types::Json<Vec<String>>>,
) -> AppResult<Option<E2eeEnvelope>> {
    match (ciphertext, nonce, key_epoch, aad_version) {
        (None, None, None, None) => Ok(None),
        (Some(ciphertext), Some(nonce), Some(key_epoch), Some(aad_version)) => {
            Ok(Some(E2eeEnvelope {
                ciphertext,
                nonce,
                key_epoch,
                aad_version,
                chunk_refs: chunk_refs.map(|value| value.0),
            }))
        }
        _ => Err(AppError::Internal(
            "corrupted partial E2EE envelope columns in database".to_string(),
        )),
    }
}

/// Resolves the optimistic-concurrency base version required for `action`.
///
/// `Create` treats `None` as version `0` (expecting no document there), while
/// `Update` and `Delete` require an explicit `base_version` so clients cannot
/// bypass conflict detection and clobber live documents.
fn resolve_effective_base_version(
    action: &SyncAction,
    base_version: Option<i64>,
) -> AppResult<i64> {
    match (action, base_version) {
        (SyncAction::Create, None) => Ok(0),
        (SyncAction::Update | SyncAction::Delete, None) => Err(AppError::Validation(
            "base_version is required for update and delete changes".to_string(),
        )),
        (_, Some(version)) => Ok(version),
    }
}

/// Returns `true` when `action` is a fresh `Create` targeting a tombstoned path.
///
/// A deleted document still counts its versions, but its path is free:
/// creating a document there overwrites nothing anybody can lose. Both
/// `base_version: None` and `base_version: Some(0)` resolve to
/// `effective_base_version == 0`, so both qualify.
fn creates_at_free_path(
    action: &SyncAction,
    effective_base_version: i64,
    head: Option<&HeadVersionRow>,
) -> bool {
    matches!(action, SyncAction::Create)
        && effective_base_version == 0
        && head.is_some_and(|item| item.deleted)
}

/// Returns `true` when an incoming change conflicts with the current server head.
fn has_version_conflict(
    action: &SyncAction,
    effective_base_version: i64,
    head: Option<&HeadVersionRow>,
) -> bool {
    let server_version = head.map_or(0, |item| item.version);
    effective_base_version != server_version
        && !creates_at_free_path(action, effective_base_version, head)
}

#[derive(Debug, Clone)]
pub struct PgSyncRepository {
    pool: PgPool,
    instance_id: Uuid,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for DeviceRecord {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row;
        Ok(Self {
            id: row.try_get("id")?,
            user_id: row.try_get("user_id")?,
            device_uuid: row.try_get("device_uuid")?,
            device_name: row.try_get("device_name")?,
            last_seen_at: row.try_get("last_seen_at")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

impl PgSyncRepository {
    pub fn new(database: Database) -> Self {
        Self {
            pool: database.sqlx_pool().clone(),
            instance_id: Uuid::now_v7(),
        }
    }

    pub fn with_instance_id(mut self, instance_id: Uuid) -> Self {
        self.instance_id = instance_id;
        self
    }

    async fn get_device_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        device_id: Uuid,
    ) -> AppResult<DeviceRecord> {
        sqlx::query_as::<_, DeviceRecord>(
            r#"
            SELECT
              id,
              user_id,
              device_uuid,
              device_name,
              last_seen_at,
              created_at
            FROM devices
            WHERE user_id = $1 AND device_uuid = $2
            "#,
        )
        .bind(user_id)
        .bind(device_id)
        .fetch_optional(tx.as_mut())
        .await?
        .ok_or_else(|| AppError::NotFound(format!("device not registered: {device_id}")))
    }

    /// O(1) primary-key lookup of a user's monotonic high-watermark sequence
    /// from `user_sync_sequences`, eliminating `SELECT MAX(seq)` scans.
    pub(super) async fn high_watermark_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
    ) -> AppResult<i64> {
        let next_seq = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT next_seq
            FROM user_sync_sequences
            WHERE user_id = $1
            "#,
        )
        .bind(user_id)
        .fetch_optional(tx.as_mut())
        .await?
        .unwrap_or(0);
        Ok(next_seq)
    }

    /// Atomically advances a user's monotonic high-watermark sequence inside
    /// the write transaction whenever new `document_ops` rows are inserted.
    pub(super) async fn advance_high_watermark_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        seq: i64,
    ) -> AppResult<()> {
        let _ = sqlx::query(
            r#"
            INSERT INTO user_sync_sequences (user_id, next_seq, updated_at)
            VALUES ($1, $2, now())
            ON CONFLICT (user_id)
            DO UPDATE SET
              next_seq = GREATEST(user_sync_sequences.next_seq, EXCLUDED.next_seq),
              updated_at = now()
            "#,
        )
        .bind(user_id)
        .bind(seq)
        .execute(tx.as_mut())
        .await?;
        Ok(())
    }

    /// Emits a transaction-scoped `pg_notify('sourcework_sync_events', ...)`
    /// delivered by PostgreSQL if and only if the enclosing transaction commits.
    pub(super) async fn notify_sync_event_tx(
        tx: &mut Transaction<'_, Postgres>,
        origin_instance_id: Uuid,
        event: SyncHubEvent,
    ) -> AppResult<()> {
        let envelope = PgNotifyEnvelope {
            origin_instance_id,
            event,
        };
        let payload = serde_json::to_string(&envelope).map_err(|error| {
            AppError::Internal(format!("failed to serialize sync notify event: {error}"))
        })?;
        let _ = sqlx::query("SELECT pg_notify($1, $2)")
            .bind(PG_NOTIFY_CHANNEL)
            .bind(payload)
            .execute(tx.as_mut())
            .await?;
        Ok(())
    }

    async fn fetch_pending_conflicts_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        cursor: Option<ConflictCursor>,
        limit: i64,
    ) -> AppResult<PendingConflictsPage> {
        let bounded_limit = limit.max(1);
        let fetch_limit = bounded_limit.saturating_add(1);
        let limit_usize = usize::try_from(bounded_limit).unwrap_or(1);

        let mut rows = match cursor {
            Some(after) => {
                sqlx::query_as::<_, ConflictRow>(PENDING_CONFLICTS_AFTER_CURSOR_SQL)
                    .bind(user_id)
                    .bind(after.created_at)
                    .bind(after.id)
                    .bind(fetch_limit)
                    .fetch_all(tx.as_mut())
                    .await?
            }
            None => {
                sqlx::query_as::<_, ConflictRow>(PENDING_CONFLICTS_FIRST_PAGE_SQL)
                    .bind(user_id)
                    .bind(fetch_limit)
                    .fetch_all(tx.as_mut())
                    .await?
            }
        };

        let has_more = rows.len() > limit_usize;
        if has_more {
            rows.truncate(limit_usize);
        }

        let next_cursor = if has_more {
            rows.last()
                .map(|last| ConflictCursor::new(last.created_at, last.id).encode())
        } else {
            None
        };

        let conflicts = rows
            .into_iter()
            .map(conflict_row_to_info)
            .collect::<AppResult<Vec<_>>>()?;

        Ok(PendingConflictsPage {
            conflicts,
            next_cursor,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ChangeRow {
    seq: i64,
    client_op_id: Uuid,
    action: String,
    path: String,
    title: Option<String>,
    content: Option<String>,
    content_hash: Option<String>,
    base_version: Option<i64>,
    applied_version: Option<i64>,
    created_at: DateTime<Utc>,
    ciphertext: Option<Vec<u8>>,
    nonce: Option<Vec<u8>>,
    key_epoch: Option<i32>,
    aad_version: Option<i16>,
    chunk_refs: Option<sqlx::types::Json<Vec<String>>>,
}

#[derive(sqlx::FromRow)]
pub(super) struct ConflictRow {
    pub id: i64,
    pub path: String,
    pub server_version: Option<i64>,
    pub incoming_base_version: Option<i64>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub ciphertext: Option<Vec<u8>>,
    pub nonce: Option<Vec<u8>>,
    pub key_epoch: Option<i32>,
    pub aad_version: Option<i16>,
    pub chunk_refs: Option<sqlx::types::Json<Vec<String>>>,
}

pub(super) fn conflict_row_to_info(row: ConflictRow) -> AppResult<ConflictInfo> {
    let status = ConflictStatus::from_db(&row.status)
        .ok_or_else(|| AppError::Internal(format!("unknown conflict status {}", row.status)))?;
    let envelope = envelope_from_columns(
        row.ciphertext,
        row.nonce,
        row.key_epoch,
        row.aad_version,
        row.chunk_refs,
    )?;
    Ok(ConflictInfo {
        id: row.id,
        path: row.path,
        server_version: row.server_version,
        incoming_base_version: row.incoming_base_version,
        status,
        created_at: row.created_at,
        resolved_at: row.resolved_at,
        envelope,
    })
}

#[derive(sqlx::FromRow)]
struct HeadVersionRow {
    version: i64,
    deleted: bool,
}

#[async_trait]
impl SyncRepository for PgSyncRepository {
    async fn upsert_device_with_auth(
        &self,
        user_id: i64,
        device_id: Uuid,
        device_name: String,
        auth: Option<DeviceCredentialRegistration>,
    ) -> AppResult<DeviceRecord> {
        self.upsert_device_record(user_id, device_id, device_name, auth)
            .await
    }

    async fn get_device(&self, user_id: i64, device_id: Uuid) -> AppResult<DeviceRecord> {
        sqlx::query_as::<_, DeviceRecord>(
            r#"
            SELECT
              id,
              user_id,
              device_uuid,
              device_name,
              last_seen_at,
              created_at
            FROM devices
            WHERE user_id = $1 AND device_uuid = $2
            "#,
        )
        .bind(user_id)
        .bind(device_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("device not registered: {device_id}")))
    }

    async fn find_active_device_by_token_hash(
        &self,
        token_hash: &str,
    ) -> AppResult<Option<SyncDeviceAuthRecord>> {
        self.find_active_device_token(token_hash).await
    }

    async fn touch_sync_device_last_seen(&self, device_id: Uuid) -> AppResult<()> {
        self.touch_device_last_seen(device_id).await
    }

    async fn revoke_device(&self, user_id: i64, device_id: Uuid) -> AppResult<DateTime<Utc>> {
        self.revoke_sync_device(user_id, device_id).await
    }

    async fn pull_changes_page(&self, params: PullChangesParams) -> AppResult<PullBatch> {
        let mut tx = self.pool.begin().await?;
        let device = Self::get_device_tx(&mut tx, params.user_id, params.device_id).await?;

        // Bound this page to the user's committed watermark in O(1) via
        // `user_sync_sequences`. Pushes commit in sequence order per user, so
        // an exhausted page can safely advance past this device's own writes.
        let high_watermark = Self::high_watermark_tx(&mut tx, params.user_id).await?;

        let rows = sqlx::query_as::<_, ChangeRow>(PULL_CHANGES_SQL)
            .bind(params.user_id)
            .bind(params.since_seq)
            .bind(device.id)
            .bind(params.limit)
            .bind(high_watermark)
            .fetch_all(tx.as_mut())
            .await?;

        let changes = rows
            .into_iter()
            .map(|row| {
                let action = SyncAction::from_db(&row.action).ok_or_else(|| {
                    AppError::Internal(format!("unknown sync action {}", row.action))
                })?;
                let envelope = envelope_from_columns(
                    row.ciphertext,
                    row.nonce,
                    row.key_epoch,
                    row.aad_version,
                    row.chunk_refs,
                )?;
                Ok(ChangeSummary {
                    seq: row.seq,
                    client_op_id: row.client_op_id,
                    action,
                    path: row.path,
                    title: row.title,
                    content: row.content,
                    content_hash: row.content_hash,
                    base_version: row.base_version,
                    applied_version: row.applied_version,
                    created_at: row.created_at,
                    envelope,
                })
            })
            .collect::<AppResult<Vec<_>>>()?;

        let conflict_page = Self::fetch_pending_conflicts_tx(
            &mut tx,
            params.user_id,
            params.conflict_cursor,
            params.conflict_limit,
        )
        .await?;

        let next_seq = if changes.len() < usize::try_from(params.limit).unwrap_or(0) {
            params.since_seq.max(high_watermark)
        } else {
            changes
                .last()
                .map(|item| item.seq)
                .unwrap_or(params.since_seq)
        };

        let _ = sqlx::query(
            r#"
            UPDATE devices
            SET last_seen_at = now()
            WHERE user_id = $1 AND id = $2
            "#,
        )
        .bind(params.user_id)
        .bind(device.id)
        .execute(tx.as_mut())
        .await?;

        tx.commit().await?;

        Ok(PullBatch {
            changes,
            conflicts: conflict_page.conflicts,
            next_seq,
            next_cursor: conflict_page.next_cursor,
        })
    }

    async fn list_pending_conflicts(
        &self,
        user_id: i64,
        cursor: Option<ConflictCursor>,
        limit: i64,
    ) -> AppResult<PendingConflictsPage> {
        let mut tx = self.pool.begin().await?;
        let page = Self::fetch_pending_conflicts_tx(&mut tx, user_id, cursor, limit).await?;
        tx.commit().await?;
        Ok(page)
    }

    async fn push_changes(
        &self,
        user_id: i64,
        device_id: Uuid,
        changes: Vec<PushChange>,
    ) -> AppResult<PushBatchResult> {
        self.push(user_id, device_id, changes).await
    }

    async fn ack_checkpoint(
        &self,
        user_id: i64,
        device_id: Uuid,
        ack_seq: i64,
    ) -> AppResult<AckResult> {
        let mut tx = self.pool.begin().await?;
        let device = Self::get_device_tx(&mut tx, user_id, device_id).await?;

        let last_acked_seq = sqlx::query_scalar::<_, i64>(
            r#"
            INSERT INTO device_checkpoints (user_id, device_id, last_acked_seq, updated_at)
            VALUES ($1, $2, $3, now())
            ON CONFLICT (user_id, device_id)
            DO UPDATE SET
              last_acked_seq = GREATEST(device_checkpoints.last_acked_seq, EXCLUDED.last_acked_seq),
              updated_at = now()
            RETURNING last_acked_seq
            "#,
        )
        .bind(user_id)
        .bind(device.id)
        .bind(ack_seq)
        .fetch_one(tx.as_mut())
        .await?;
        tx.commit().await?;

        Ok(AckResult { last_acked_seq })
    }

    async fn resolve_conflict_with_params(
        &self,
        params: ResolveConflictParams,
    ) -> AppResult<Option<i64>> {
        self.resolve(params).await
    }

    async fn get_status(&self, user_id: i64, device_id: Uuid) -> AppResult<SyncStatusResponse> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(tx.as_mut())
            .await?;
        let device = Self::get_device_tx(&mut tx, user_id, device_id).await?;

        let last_acked_seq = sqlx::query_scalar::<_, Option<i64>>(
            r#"
            SELECT last_acked_seq
            FROM device_checkpoints
            WHERE user_id = $1 AND device_id = $2
            "#,
        )
        .bind(user_id)
        .bind(device.id)
        .fetch_optional(tx.as_mut())
        .await?
        .flatten()
        .unwrap_or(0);

        let pending_conflicts = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*)::bigint
            FROM conflicts
            WHERE user_id = $1 AND status = 'pending'
            "#,
        )
        .bind(user_id)
        .fetch_one(tx.as_mut())
        .await?;

        let synced_documents = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*)::bigint
            FROM document_heads
            WHERE user_id = $1 AND deleted_at IS NULL
            "#,
        )
        .bind(user_id)
        .fetch_one(tx.as_mut())
        .await?;

        let server_high_watermark_seq = Self::high_watermark_tx(&mut tx, user_id).await?;
        tx.commit().await?;

        Ok(SyncStatusResponse {
            device_id: device.device_uuid,
            last_acked_seq,
            pending_conflicts,
            synced_documents,
            server_high_watermark_seq,
        })
    }

    async fn get_high_watermark(&self, user_id: i64) -> AppResult<i64> {
        let next_seq = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT next_seq
            FROM user_sync_sequences
            WHERE user_id = $1
            "#,
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or(0);
        Ok(next_seq)
    }

    async fn put_encrypted_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
        ciphertext: Vec<u8>,
    ) -> AppResult<ChunkPutOutcome> {
        self.put_chunk(user_id, chunk_hash, ciphertext).await
    }

    async fn get_encrypted_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
    ) -> AppResult<Option<StoredChunk>> {
        self.get_chunk(user_id, chunk_hash).await
    }

    async fn head_encrypted_chunk(
        &self,
        user_id: i64,
        chunk_hash: &str,
    ) -> AppResult<Option<usize>> {
        self.head_chunk(user_id, chunk_hash).await
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DELETE_HEAD_SQL, HeadVersionRow, PENDING_CONFLICTS_AFTER_CURSOR_SQL,
        PENDING_CONFLICTS_FIRST_PAGE_SQL, PULL_CHANGES_SQL, PUSH_ADVISORY_LOCK_SQL,
        creates_at_free_path, has_version_conflict, resolve_effective_base_version,
    };
    use crate::error::AppError;
    use crate::sync::types::SyncAction;

    #[test]
    fn pending_conflicts_queries_use_keyset_pagination_without_hardcoded_cap() {
        let first_upper = PENDING_CONFLICTS_FIRST_PAGE_SQL.to_ascii_uppercase();
        assert!(!first_upper.contains("LIMIT 200"));
        assert!(first_upper.contains("LIMIT $2"));
        assert!(first_upper.contains("ORDER BY CREATED_AT ASC, ID ASC"));

        let after_upper = PENDING_CONFLICTS_AFTER_CURSOR_SQL.to_ascii_uppercase();
        assert!(!after_upper.contains("LIMIT 200"));
        assert!(after_upper.contains("(CREATED_AT, ID) > ($2, $3)"));
        assert!(after_upper.contains("ORDER BY CREATED_AT ASC, ID ASC"));
        assert!(after_upper.contains("LIMIT $4"));
    }

    #[test]
    fn advisory_lock_uses_sourcework_prefix() {
        assert!(PUSH_ADVISORY_LOCK_SQL.contains("sourcework-sync-push:"));
        assert!(!PUSH_ADVISORY_LOCK_SQL.contains("lattice-sync-push:"));
    }

    #[test]
    fn pull_changes_sql_excludes_unapplied_conflicting_ops() {
        assert!(
            PULL_CHANGES_SQL.contains("AND applied_version IS NOT NULL"),
            "pull_changes must exclude rejected/conflicting document_ops with NULL applied_version"
        );
    }

    #[test]
    fn effective_base_version_prevents_conflict_bypass() {
        assert_eq!(
            resolve_effective_base_version(&SyncAction::Create, None).ok(),
            Some(0)
        );
        assert_eq!(
            resolve_effective_base_version(&SyncAction::Create, Some(0)).ok(),
            Some(0)
        );
        assert!(matches!(
            resolve_effective_base_version(&SyncAction::Update, None),
            Err(AppError::Validation(_))
        ));
        assert!(matches!(
            resolve_effective_base_version(&SyncAction::Delete, None),
            Err(AppError::Validation(_))
        ));
        assert_eq!(
            resolve_effective_base_version(&SyncAction::Update, Some(3)).ok(),
            Some(3)
        );
        assert_eq!(
            resolve_effective_base_version(&SyncAction::Delete, Some(3)).ok(),
            Some(3)
        );
    }

    #[test]
    fn delete_head_sql_clears_plaintext_and_e2ee_fields_on_conflict_update() {
        let update_part = DELETE_HEAD_SQL
            .split("DO UPDATE SET")
            .nth(1)
            .unwrap_or_default();
        assert!(update_part.contains("title = NULL"));
        assert!(update_part.contains("content = NULL"));
        assert!(update_part.contains("content_hash = NULL"));
        assert!(update_part.contains("ciphertext = NULL"));
        assert!(update_part.contains("nonce = NULL"));
        assert!(update_part.contains("key_epoch = NULL"));
        assert!(update_part.contains("aad_version = NULL"));
        assert!(update_part.contains("chunk_refs = NULL"));
    }

    #[test]
    fn create_at_tombstoned_path_accepts_none_and_zero_and_rejects_stale_or_update() {
        let tombstoned = HeadVersionRow {
            version: 3,
            deleted: true,
        };
        let live = HeadVersionRow {
            version: 3,
            deleted: false,
        };

        // Create at a tombstoned path with base_version: None -> effective 0 -> allowed.
        let create_none = resolve_effective_base_version(&SyncAction::Create, None).unwrap();
        assert_eq!(create_none, 0);
        assert!(creates_at_free_path(
            &SyncAction::Create,
            create_none,
            Some(&tombstoned)
        ));
        assert!(!has_version_conflict(
            &SyncAction::Create,
            create_none,
            Some(&tombstoned)
        ));

        // Create at a tombstoned path with base_version: Some(0) -> effective 0 -> allowed.
        let create_zero = resolve_effective_base_version(&SyncAction::Create, Some(0)).unwrap();
        assert_eq!(create_zero, 0);
        assert!(creates_at_free_path(
            &SyncAction::Create,
            create_zero,
            Some(&tombstoned)
        ));
        assert!(!has_version_conflict(
            &SyncAction::Create,
            create_zero,
            Some(&tombstoned)
        ));

        // Create with stale base_version > 0 at a tombstoned path still conflicts.
        let create_stale = resolve_effective_base_version(&SyncAction::Create, Some(1)).unwrap();
        assert!(!creates_at_free_path(
            &SyncAction::Create,
            create_stale,
            Some(&tombstoned)
        ));
        assert!(has_version_conflict(
            &SyncAction::Create,
            create_stale,
            Some(&tombstoned)
        ));

        // Update at a tombstoned path with stale base_version (0 or > 0) still conflicts.
        for base in [0, 1] {
            let update_base =
                resolve_effective_base_version(&SyncAction::Update, Some(base)).unwrap();
            assert!(!creates_at_free_path(
                &SyncAction::Update,
                update_base,
                Some(&tombstoned)
            ));
            assert!(has_version_conflict(
                &SyncAction::Update,
                update_base,
                Some(&tombstoned)
            ));
        }

        // Create at a live (non-deleted) path still conflicts for both None and Some(0).
        assert!(!creates_at_free_path(
            &SyncAction::Create,
            create_none,
            Some(&live)
        ));
        assert!(has_version_conflict(
            &SyncAction::Create,
            create_none,
            Some(&live)
        ));
        assert!(!creates_at_free_path(
            &SyncAction::Create,
            create_zero,
            Some(&live)
        ));
        assert!(has_version_conflict(
            &SyncAction::Create,
            create_zero,
            Some(&live)
        ));

        // Create at an absent path succeeds for both None and Some(0), conflicts for stale > 0.
        assert!(!has_version_conflict(
            &SyncAction::Create,
            create_none,
            None
        ));
        assert!(!has_version_conflict(
            &SyncAction::Create,
            create_zero,
            None
        ));
        assert!(has_version_conflict(
            &SyncAction::Create,
            create_stale,
            None
        ));
    }
}
