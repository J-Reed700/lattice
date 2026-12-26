use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::db::Database;
use crate::error::{AppError, AppResult};
use crate::sync::repository::{
    AckResult, DeviceRecord, PullBatch, PushBatchResult, SyncRepository,
};
use crate::sync::types::{
    ChangeSummary, ConflictInfo, ConflictResolution, ConflictStatus, PushChange, SyncAction,
    SyncStatusResponse,
};

/// Per-pull HTTP payload guard: `pull` is polled repeatedly and returns the
/// oldest pending conflicts first without a separate conflict cursor. Capping
/// each pull response at 200 conflicts prevents unbounded JSON responses on
/// every poll while surfacing remaining conflicts automatically as earlier ones
/// are resolved.
const PENDING_CONFLICTS_SQL: &str = r#"
SELECT
  id,
  path,
  server_version,
  incoming_base_version,
  status::text AS status,
  created_at,
  resolved_at
FROM conflicts
WHERE user_id = $1
  AND status = 'pending'
ORDER BY created_at ASC, id ASC
LIMIT 200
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
  created_at
FROM document_ops
WHERE user_id = $1
  AND seq > $2
  AND device_id <> $3
  AND seq <= $5
  AND applied_version IS NOT NULL
ORDER BY seq ASC
LIMIT $4
"#;

/// Locks the target conflict row for exclusive status transition and
/// propagation to `document_heads`, `document_ops`, and `outbox`.
const LOCK_CONFLICT_FOR_RESOLVE_SQL: &str = r#"
SELECT
  path,
  server_version,
  server_op_seq,
  incoming_device_id,
  incoming_client_op_id,
  status::text AS status
FROM conflicts
WHERE user_id = $1 AND id = $2
FOR UPDATE
"#;

/// Marks a pending conflict as resolved. Enforces `AND status = 'pending'` so
/// a conflict cannot be resolved twice or overwritten after resolution.
const RESOLVE_CONFLICT_UPDATE_SQL: &str = r#"
UPDATE conflicts
SET
  status = $1::conflict_status,
  resolution_content = $2,
  resolved_at = now()
WHERE user_id = $3 AND id = $4 AND status = 'pending'
"#;

/// Appends a new applied operation row into `document_ops` when a conflict
/// resolution (`resolved_local` or `resolved_merge`) updates `document_heads`.
/// Preserves the original rejected `document_ops` row (`applied_version IS NULL`)
/// so idempotent replay still finds the original conflict while every other
/// device pulls the resolving change in monotonic `seq` order.
const INSERT_RESOLVED_OP_SQL: &str = r#"
INSERT INTO document_ops (
  user_id,
  device_id,
  client_op_id,
  action,
  path,
  title,
  content,
  content_hash,
  base_version,
  applied_version
)
VALUES ($1, $2, $3, $4::sync_action, $5, $6, $7, $8, $9, $10)
RETURNING seq
"#;

/// Tombstones a document head on `SyncAction::Delete`, clearing `title`,
/// `content`, and `content_hash` on both `INSERT` and `ON CONFLICT DO UPDATE`
/// so deleted rows never retain stale content.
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
  deleted_by_device_id
)
VALUES ($1, $2, NULL, NULL, NULL, 1, $3, now(), now(), $3)
ON CONFLICT (user_id, path)
DO UPDATE SET
  title = NULL,
  content = NULL,
  content_hash = NULL,
  version = document_heads.version + 1,
  last_modified_device_id = EXCLUDED.last_modified_device_id,
  updated_at = now(),
  deleted_at = now(),
  deleted_by_device_id = EXCLUDED.deleted_by_device_id
RETURNING version
"#;

/// Resolves the optimistic-concurrency base version required for `action`.
///
/// `Create` treats `None` as version `0` (expecting no existing head), while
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

#[derive(Debug, Clone)]
pub struct PgSyncRepository {
    pool: PgPool,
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
        }
    }

    /// Locks the head a resolution is about to replace, and refuses if it is not
    /// the one the resolver saw: a document edited since would otherwise lose
    /// that edit without anybody having read it.
    ///
    /// The resolver saw `head_version` when it says so, and otherwise the
    /// version recorded with the conflict. A document without a head is at
    /// version 0, as it is for pushes.
    async fn lock_reviewed_head(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        conflict: &LockedConflictRow,
        head_version: Option<i64>,
    ) -> AppResult<Option<HeadSnapshotRow>> {
        let head = sqlx::query_as::<_, HeadSnapshotRow>(
            r#"
            SELECT version, title
            FROM document_heads
            WHERE user_id = $1 AND path = $2
            FOR UPDATE
            "#,
        )
        .bind(user_id)
        .bind(&conflict.path)
        .fetch_optional(tx.as_mut())
        .await?;
        let current = head.as_ref().map_or(0, |head| head.version);
        let reviewed = head_version.or(conflict.server_version).unwrap_or(0);
        if current != reviewed {
            return Err(AppError::Conflict(format!(
                "{} is now at version {current}, not {reviewed}; pull it and resolve again with head_version {current}",
                conflict.path
            )));
        }
        Ok(head)
    }

    /// Marks the given outbox rows as published so downstream retention sweeps
    /// can reclaim them without dropping undelivered events.
    pub async fn mark_outbox_published(&self, ids: &[i64]) -> AppResult<u64> {
        if ids.is_empty() {
            return Ok(0);
        }
        let result = sqlx::query(
            r#"
            UPDATE outbox
            SET published_at = COALESCE(published_at, now())
            WHERE id = ANY($1)
            "#,
        )
        .bind(ids)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Prunes aged rows from `outbox` to prevent unbounded table growth.
    ///
    /// When `include_unpublished` is `false`, only rows already marked
    /// `published_at < older_than` are removed; when `true`, any row with
    /// `created_at < older_than` is removed (for deployments without an
    /// external outbox consumer).
    pub async fn prune_outbox(
        &self,
        older_than: DateTime<Utc>,
        include_unpublished: bool,
    ) -> AppResult<u64> {
        let mut tx = self.pool.begin().await?;
        let result = if include_unpublished {
            sqlx::query(
                r#"
                DELETE FROM outbox
                WHERE created_at < $1
                "#,
            )
            .bind(older_than)
            .execute(tx.as_mut())
            .await?
        } else {
            sqlx::query(
                r#"
                DELETE FROM outbox
                WHERE published_at IS NOT NULL
                  AND published_at < $1
                "#,
            )
            .bind(older_than)
            .execute(tx.as_mut())
            .await?
        };
        tx.commit().await?;
        Ok(result.rows_affected())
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

    async fn high_watermark_tx(tx: &mut Transaction<'_, Postgres>, user_id: i64) -> AppResult<i64> {
        let max_seq = sqlx::query_scalar::<_, Option<i64>>(
            r#"
            SELECT MAX(seq)
            FROM document_ops
            WHERE user_id = $1
            "#,
        )
        .bind(user_id)
        .fetch_one(tx.as_mut())
        .await?
        .unwrap_or(0);
        Ok(max_seq)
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
}

#[derive(sqlx::FromRow)]
struct ConflictRow {
    id: i64,
    path: String,
    server_version: Option<i64>,
    incoming_base_version: Option<i64>,
    status: String,
    created_at: DateTime<Utc>,
    resolved_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct HeadVersionRow {
    version: i64,
}

#[derive(sqlx::FromRow)]
struct HeadSnapshotRow {
    version: i64,
    title: Option<String>,
}

#[derive(sqlx::FromRow)]
struct LockedConflictRow {
    path: String,
    server_version: Option<i64>,
    server_op_seq: Option<i64>,
    incoming_device_id: Option<i64>,
    incoming_client_op_id: Option<Uuid>,
    status: String,
}

#[derive(sqlx::FromRow)]
struct ConflictingOpPayloadRow {
    action: String,
    title: Option<String>,
    content: Option<String>,
    content_hash: Option<String>,
}

#[async_trait]
impl SyncRepository for PgSyncRepository {
    async fn upsert_device(
        &self,
        user_id: i64,
        device_id: Uuid,
        device_name: String,
    ) -> AppResult<DeviceRecord> {
        let record = sqlx::query_as::<_, DeviceRecord>(
            r#"
            INSERT INTO devices (user_id, device_uuid, device_name, last_seen_at)
            VALUES ($1, $2, $3, now())
            ON CONFLICT (user_id, device_uuid)
            DO UPDATE SET
              device_name = EXCLUDED.device_name,
              last_seen_at = now()
            RETURNING
              id,
              user_id,
              device_uuid,
              device_name,
              last_seen_at,
              created_at
            "#,
        )
        .bind(user_id)
        .bind(device_id)
        .bind(device_name)
        .fetch_one(&self.pool)
        .await?;

        Ok(record)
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

    async fn pull_changes(
        &self,
        user_id: i64,
        device_id: Uuid,
        since_seq: i64,
        limit: i64,
    ) -> AppResult<PullBatch> {
        let mut tx = self.pool.begin().await?;
        let device = Self::get_device_tx(&mut tx, user_id, device_id).await?;

        // Bound this page to a committed watermark. Pushes commit in sequence
        // order per user, so an exhausted page can safely advance past this
        // device's own operations instead of scanning them again on every poll.
        let high_watermark = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MAX(seq) FROM document_ops WHERE user_id=$1",
        )
        .bind(user_id)
        .fetch_one(tx.as_mut())
        .await?
        .unwrap_or(0);

        let rows = sqlx::query_as::<_, ChangeRow>(PULL_CHANGES_SQL)
            .bind(user_id)
            .bind(since_seq)
            .bind(device.id)
            .bind(limit)
            .bind(high_watermark)
            .fetch_all(tx.as_mut())
            .await?;

        let changes = rows
            .into_iter()
            .map(|row| {
                let action = SyncAction::from_db(&row.action).ok_or_else(|| {
                    AppError::Internal(format!("unknown sync action {}", row.action))
                })?;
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
                })
            })
            .collect::<AppResult<Vec<_>>>()?;

        let conflicts = sqlx::query_as::<_, ConflictRow>(PENDING_CONFLICTS_SQL)
            .bind(user_id)
            .fetch_all(tx.as_mut())
            .await?
            .into_iter()
            .map(|row| {
                let status = ConflictStatus::from_db(&row.status).ok_or_else(|| {
                    AppError::Internal(format!("unknown conflict status {}", row.status))
                })?;
                Ok(ConflictInfo {
                    id: row.id,
                    path: row.path,
                    server_version: row.server_version,
                    incoming_base_version: row.incoming_base_version,
                    status,
                    created_at: row.created_at,
                    resolved_at: row.resolved_at,
                })
            })
            .collect::<AppResult<Vec<_>>>()?;

        let next_seq = if changes.len() < usize::try_from(limit).unwrap_or(0) {
            since_seq.max(high_watermark)
        } else {
            changes.last().map(|item| item.seq).unwrap_or(since_seq)
        };

        let _ = sqlx::query(
            r#"
            UPDATE devices
            SET last_seen_at = now()
            WHERE user_id = $1 AND id = $2
            "#,
        )
        .bind(user_id)
        .bind(device.id)
        .execute(tx.as_mut())
        .await?;

        tx.commit().await?;

        Ok(PullBatch {
            changes,
            conflicts,
            next_seq,
        })
    }

    async fn push_changes(
        &self,
        user_id: i64,
        device_id: Uuid,
        changes: Vec<PushChange>,
    ) -> AppResult<PushBatchResult> {
        let mut tx = self.pool.begin().await?;
        // Serialize a user's pushes before reading heads or allocating operation
        // sequences. FOR UPDATE cannot lock absent heads; this also prevents a
        // later sequence committing before an earlier push from the same user.
        // Different users remain independent. The transaction owns lock release.
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('lattice-sync-push:' || $1::text, 0))",
        )
        .bind(user_id.to_string())
        .execute(tx.as_mut())
        .await?;
        let device = Self::get_device_tx(&mut tx, user_id, device_id).await?;

        let mut accepted_paths = Vec::new();
        let mut conflicts = Vec::new();
        let mut max_seq = Self::high_watermark_tx(&mut tx, user_id).await?;

        for change in changes {
            let effective_base_version =
                resolve_effective_base_version(&change.action, change.base_version)?;

            let inserted_seq = sqlx::query_scalar::<_, i64>(
                r#"
                INSERT INTO document_ops (
                  user_id,
                  device_id,
                  client_op_id,
                  action,
                  path,
                  title,
                  content,
                  content_hash,
                  base_version,
                  applied_version
                )
                VALUES ($1, $2, $3, $4::sync_action, $5, $6, $7, $8, $9, NULL)
                ON CONFLICT (user_id, device_id, client_op_id)
                DO NOTHING
                RETURNING seq
                "#,
            )
            .bind(user_id)
            .bind(device.id)
            .bind(change.client_op_id)
            .bind(change.action.as_db_str())
            .bind(&change.path)
            .bind(&change.title)
            .bind(&change.content)
            .bind(&change.content_hash)
            .bind(change.base_version)
            .fetch_optional(tx.as_mut())
            .await?;

            let Some(op_seq) = inserted_seq else {
                let original = sqlx::query_as::<_, ChangeRow>(
                    "SELECT seq, client_op_id, action::text AS action, path, title, content,
                            content_hash, base_version, applied_version, created_at
                     FROM document_ops WHERE user_id=$1 AND device_id=$2 AND client_op_id=$3",
                )
                .bind(user_id)
                .bind(device.id)
                .bind(change.client_op_id)
                .fetch_one(tx.as_mut())
                .await?;
                if original.action != change.action.as_db_str()
                    || original.path != change.path
                    || original.title != change.title
                    || original.content != change.content
                    || original.content_hash != change.content_hash
                    || original.base_version != change.base_version
                {
                    return Err(AppError::Conflict(
                        "client_op_id was already used with a different payload".into(),
                    ));
                }
                max_seq = max_seq.max(original.seq);
                if original.applied_version.is_some() {
                    accepted_paths.push(original.path);
                } else {
                    // A rejected operation is durable too. Replaying it must
                    // return its conflict, even if the document head has moved.
                    let row = sqlx::query_as::<_, ConflictRow>(
                        "SELECT id, path, server_version, incoming_base_version,
                                status::text AS status, created_at, resolved_at
                         FROM conflicts WHERE user_id=$1 AND server_op_seq=$2
                           AND incoming_device_id=$3 AND incoming_client_op_id=$4",
                    )
                    .bind(user_id)
                    .bind(original.seq)
                    .bind(device.id)
                    .bind(change.client_op_id)
                    .fetch_one(tx.as_mut())
                    .await?;
                    conflicts.push(ConflictInfo {
                        id: row.id,
                        path: row.path,
                        server_version: row.server_version,
                        incoming_base_version: row.incoming_base_version,
                        status: ConflictStatus::from_db(&row.status).ok_or_else(|| {
                            AppError::Internal("invalid conflict status in database".into())
                        })?,
                        created_at: row.created_at,
                        resolved_at: row.resolved_at,
                    });
                }
                continue;
            };
            max_seq = max_seq.max(op_seq);

            let head = sqlx::query_as::<_, HeadVersionRow>(
                r#"
                SELECT version
                FROM document_heads
                WHERE user_id = $1 AND path = $2
                FOR UPDATE
                "#,
            )
            .bind(user_id)
            .bind(&change.path)
            .fetch_optional(tx.as_mut())
            .await?;

            let server_version = head.map(|item| item.version).unwrap_or(0);

            if effective_base_version != server_version {
                let conflict_row = sqlx::query_as::<_, ConflictRow>(
                    r#"
                        INSERT INTO conflicts (
                          user_id,
                          path,
                          server_op_seq,
                          incoming_device_id,
                          incoming_client_op_id,
                          server_version,
                          incoming_base_version,
                          status
                        )
                        VALUES ($1, $2, $3, $4, $5, $6, $7, 'pending')
                        RETURNING
                          id,
                          path,
                          server_version,
                          incoming_base_version,
                          status::text AS status,
                          created_at,
                          resolved_at
                        "#,
                )
                .bind(user_id)
                .bind(&change.path)
                .bind(op_seq)
                .bind(device.id)
                .bind(change.client_op_id)
                .bind(server_version)
                .bind(effective_base_version)
                .fetch_one(tx.as_mut())
                .await?;

                conflicts.push(ConflictInfo {
                    id: conflict_row.id,
                    path: conflict_row.path,
                    server_version: conflict_row.server_version,
                    incoming_base_version: conflict_row.incoming_base_version,
                    status: ConflictStatus::from_db(&conflict_row.status).ok_or_else(|| {
                        AppError::Internal("invalid conflict status in database".to_string())
                    })?,
                    created_at: conflict_row.created_at,
                    resolved_at: conflict_row.resolved_at,
                });

                continue;
            }

            let applied_version = match change.action {
                SyncAction::Delete => {
                    sqlx::query_scalar::<_, i64>(DELETE_HEAD_SQL)
                        .bind(user_id)
                        .bind(&change.path)
                        .bind(device.id)
                        .fetch_one(tx.as_mut())
                        .await?
                }
                SyncAction::Create | SyncAction::Update => {
                    sqlx::query_scalar::<_, i64>(
                        r#"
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
                          deleted_by_device_id
                        )
                        VALUES ($1, $2, $3, $4, $5, 1, $6, now(), NULL, NULL)
                        ON CONFLICT (user_id, path)
                        DO UPDATE SET
                          title = EXCLUDED.title,
                          content = EXCLUDED.content,
                          content_hash = EXCLUDED.content_hash,
                          version = document_heads.version + 1,
                          last_modified_device_id = EXCLUDED.last_modified_device_id,
                          updated_at = now(),
                          deleted_at = NULL,
                          deleted_by_device_id = NULL
                        RETURNING version
                        "#,
                    )
                    .bind(user_id)
                    .bind(&change.path)
                    .bind(&change.title)
                    .bind(&change.content)
                    .bind(&change.content_hash)
                    .bind(device.id)
                    .fetch_one(tx.as_mut())
                    .await?
                }
            };

            let _ = sqlx::query(
                r#"
                UPDATE document_ops
                SET applied_version = $1
                WHERE seq = $2
                "#,
            )
            .bind(applied_version)
            .bind(op_seq)
            .execute(tx.as_mut())
            .await?;

            let _ = sqlx::query(
                r#"
                INSERT INTO outbox (topic, key, payload)
                VALUES ($1, $2, $3)
                "#,
            )
            .bind("sync.document.changed")
            .bind(format!("{user_id}:{}", change.path))
            .bind(serde_json::json!({
                "user_id": user_id,
                "device_id": device.device_uuid,
                "path": change.path,
                "seq": op_seq,
                "action": change.action.as_db_str(),
                "applied_version": applied_version
            }))
            .execute(tx.as_mut())
            .await?;

            accepted_paths.push(change.path);
        }

        let _ = sqlx::query(
            r#"
            UPDATE devices
            SET last_seen_at = now()
            WHERE user_id = $1 AND id = $2
            "#,
        )
        .bind(user_id)
        .bind(device.id)
        .execute(tx.as_mut())
        .await?;

        let high_watermark_seq = Self::high_watermark_tx(&mut tx, user_id)
            .await?
            .max(max_seq);

        tx.commit().await?;

        Ok(PushBatchResult {
            accepted_paths,
            conflicts,
            high_watermark_seq,
        })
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

    async fn resolve_conflict(
        &self,
        user_id: i64,
        device_id: Uuid,
        conflict_id: i64,
        resolution: ConflictResolution,
        merged_content: Option<String>,
        head_version: Option<i64>,
    ) -> AppResult<()> {
        let validated_merged = match resolution {
            ConflictResolution::ResolvedMerge => {
                let content = merged_content
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| {
                        AppError::Validation(
                            "merged_content is required for resolved_merge".to_string(),
                        )
                    })?;
                Some(content)
            }
            ConflictResolution::ResolvedLocal | ConflictResolution::ResolvedRemote => None,
        };

        let mut tx = self.pool.begin().await?;
        // Serialize conflict resolution with pushes for the same user so head
        // versions and `document_ops.seq` remain strictly ordered.
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('lattice-sync-push:' || $1::text, 0))",
        )
        .bind(user_id.to_string())
        .execute(tx.as_mut())
        .await?;

        let device = Self::get_device_tx(&mut tx, user_id, device_id).await?;

        let conflict = sqlx::query_as::<_, LockedConflictRow>(LOCK_CONFLICT_FOR_RESOLVE_SQL)
            .bind(user_id)
            .bind(conflict_id)
            .fetch_optional(tx.as_mut())
            .await?
            .ok_or_else(|| {
                AppError::NotFound(format!(
                    "conflict {conflict_id} not found for user {user_id}"
                ))
            })?;

        if conflict.status != "pending" {
            return Err(AppError::Conflict(format!(
                "conflict {conflict_id} is already resolved ({})",
                conflict.status
            )));
        }

        let updated = sqlx::query(RESOLVE_CONFLICT_UPDATE_SQL)
            .bind(resolution.as_db_str())
            .bind(validated_merged.as_deref())
            .bind(user_id)
            .bind(conflict_id)
            .execute(tx.as_mut())
            .await?;

        if updated.rows_affected() == 0 {
            return Err(AppError::Conflict(format!(
                "conflict {conflict_id} is no longer pending"
            )));
        }

        match resolution {
            ConflictResolution::ResolvedRemote => {
                // Server head already holds the authoritative remote version;
                // no head mutation, new op, or outbox event is needed.
            }
            ConflictResolution::ResolvedLocal => {
                let incoming_op = if let Some(op_seq) = conflict.server_op_seq {
                    sqlx::query_as::<_, ConflictingOpPayloadRow>(
                        r#"
                        SELECT action::text AS action, title, content, content_hash
                        FROM document_ops
                        WHERE user_id = $1 AND seq = $2
                        "#,
                    )
                    .bind(user_id)
                    .bind(op_seq)
                    .fetch_optional(tx.as_mut())
                    .await?
                } else if let (Some(incoming_device_id), Some(incoming_client_op_id)) =
                    (conflict.incoming_device_id, conflict.incoming_client_op_id)
                {
                    sqlx::query_as::<_, ConflictingOpPayloadRow>(
                        r#"
                        SELECT action::text AS action, title, content, content_hash
                        FROM document_ops
                        WHERE user_id = $1 AND device_id = $2 AND client_op_id = $3
                        "#,
                    )
                    .bind(user_id)
                    .bind(incoming_device_id)
                    .bind(incoming_client_op_id)
                    .fetch_optional(tx.as_mut())
                    .await?
                } else {
                    None
                }
                .ok_or_else(|| {
                    AppError::Conflict(format!(
                        "conflicting operation for conflict {conflict_id} is no longer available"
                    ))
                })?;

                let incoming_action =
                    SyncAction::from_db(&incoming_op.action).ok_or_else(|| {
                        AppError::Internal(format!("unknown sync action {}", incoming_op.action))
                    })?;

                let head =
                    Self::lock_reviewed_head(&mut tx, user_id, &conflict, head_version).await?;
                let prev_version = head.as_ref().map(|item| item.version).unwrap_or(0);

                let (applied_version, op_action, op_title, op_content, op_hash) =
                    match incoming_action {
                        SyncAction::Delete => {
                            let version = sqlx::query_scalar::<_, i64>(DELETE_HEAD_SQL)
                                .bind(user_id)
                                .bind(&conflict.path)
                                .bind(device.id)
                                .fetch_one(tx.as_mut())
                                .await?;
                            (version, SyncAction::Delete, None, None, None)
                        }
                        SyncAction::Create | SyncAction::Update => {
                            let version = sqlx::query_scalar::<_, i64>(
                                r#"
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
                                  deleted_by_device_id
                                )
                                VALUES ($1, $2, $3, $4, $5, 1, $6, now(), NULL, NULL)
                                ON CONFLICT (user_id, path)
                                DO UPDATE SET
                                  title = EXCLUDED.title,
                                  content = EXCLUDED.content,
                                  content_hash = EXCLUDED.content_hash,
                                  version = document_heads.version + 1,
                                  last_modified_device_id = EXCLUDED.last_modified_device_id,
                                  updated_at = now(),
                                  deleted_at = NULL,
                                  deleted_by_device_id = NULL
                                RETURNING version
                                "#,
                            )
                            .bind(user_id)
                            .bind(&conflict.path)
                            .bind(&incoming_op.title)
                            .bind(&incoming_op.content)
                            .bind(&incoming_op.content_hash)
                            .bind(device.id)
                            .fetch_one(tx.as_mut())
                            .await?;
                            let action = if prev_version > 0 {
                                SyncAction::Update
                            } else {
                                SyncAction::Create
                            };
                            (
                                version,
                                action,
                                incoming_op.title,
                                incoming_op.content,
                                incoming_op.content_hash,
                            )
                        }
                    };

                let op_seq = sqlx::query_scalar::<_, i64>(INSERT_RESOLVED_OP_SQL)
                    .bind(user_id)
                    .bind(device.id)
                    .bind(Uuid::new_v4())
                    .bind(op_action.as_db_str())
                    .bind(&conflict.path)
                    .bind(&op_title)
                    .bind(&op_content)
                    .bind(&op_hash)
                    .bind(prev_version)
                    .bind(applied_version)
                    .fetch_one(tx.as_mut())
                    .await?;

                let _ = sqlx::query(
                    r#"
                    INSERT INTO outbox (topic, key, payload)
                    VALUES ($1, $2, $3)
                    "#,
                )
                .bind("sync.document.changed")
                .bind(format!("{user_id}:{}", conflict.path))
                .bind(serde_json::json!({
                    "user_id": user_id,
                    "device_id": device.device_uuid,
                    "path": conflict.path,
                    "seq": op_seq,
                    "action": op_action.as_db_str(),
                    "applied_version": applied_version,
                    "conflict_id": conflict_id
                }))
                .execute(tx.as_mut())
                .await?;
            }
            ConflictResolution::ResolvedMerge => {
                let merged_text = validated_merged.ok_or_else(|| {
                    AppError::Validation(
                        "merged_content is required for resolved_merge".to_string(),
                    )
                })?;

                let head =
                    Self::lock_reviewed_head(&mut tx, user_id, &conflict, head_version).await?;
                let prev_version = head.as_ref().map(|item| item.version).unwrap_or(0);
                let mut effective_title = head.and_then(|item| item.title);
                if effective_title.is_none()
                    && let Some(op_seq) = conflict.server_op_seq
                {
                    effective_title = sqlx::query_scalar::<_, Option<String>>(
                        "SELECT title FROM document_ops WHERE user_id = $1 AND seq = $2",
                    )
                    .bind(user_id)
                    .bind(op_seq)
                    .fetch_optional(tx.as_mut())
                    .await?
                    .flatten();
                }

                let merged_hash = sqlx::query_scalar::<_, String>(
                    "SELECT encode(digest(convert_to($1, 'UTF8'), 'sha256'), 'hex')",
                )
                .bind(&merged_text)
                .fetch_one(tx.as_mut())
                .await?;

                let applied_version = sqlx::query_scalar::<_, i64>(
                    r#"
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
                      deleted_by_device_id
                    )
                    VALUES ($1, $2, $3, $4, $5, 1, $6, now(), NULL, NULL)
                    ON CONFLICT (user_id, path)
                    DO UPDATE SET
                      title = COALESCE(EXCLUDED.title, document_heads.title),
                      content = EXCLUDED.content,
                      content_hash = EXCLUDED.content_hash,
                      version = document_heads.version + 1,
                      last_modified_device_id = EXCLUDED.last_modified_device_id,
                      updated_at = now(),
                      deleted_at = NULL,
                      deleted_by_device_id = NULL
                    RETURNING version
                    "#,
                )
                .bind(user_id)
                .bind(&conflict.path)
                .bind(&effective_title)
                .bind(&merged_text)
                .bind(&merged_hash)
                .bind(device.id)
                .fetch_one(tx.as_mut())
                .await?;

                let op_action = if prev_version > 0 {
                    SyncAction::Update
                } else {
                    SyncAction::Create
                };

                let op_seq = sqlx::query_scalar::<_, i64>(INSERT_RESOLVED_OP_SQL)
                    .bind(user_id)
                    .bind(device.id)
                    .bind(Uuid::new_v4())
                    .bind(op_action.as_db_str())
                    .bind(&conflict.path)
                    .bind(&effective_title)
                    .bind(&merged_text)
                    .bind(&merged_hash)
                    .bind(prev_version)
                    .bind(applied_version)
                    .fetch_one(tx.as_mut())
                    .await?;

                let _ = sqlx::query(
                    r#"
                    INSERT INTO outbox (topic, key, payload)
                    VALUES ($1, $2, $3)
                    "#,
                )
                .bind("sync.document.changed")
                .bind(format!("{user_id}:{}", conflict.path))
                .bind(serde_json::json!({
                    "user_id": user_id,
                    "device_id": device.device_uuid,
                    "path": conflict.path,
                    "seq": op_seq,
                    "action": op_action.as_db_str(),
                    "applied_version": applied_version,
                    "conflict_id": conflict_id
                }))
                .execute(tx.as_mut())
                .await?;
            }
        }

        let _ = sqlx::query(
            r#"
            UPDATE devices
            SET last_seen_at = now()
            WHERE user_id = $1 AND id = $2
            "#,
        )
        .bind(user_id)
        .bind(device.id)
        .execute(tx.as_mut())
        .await?;

        tx.commit().await?;

        Ok(())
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

        let server_high_watermark_seq = sqlx::query_scalar::<_, Option<i64>>(
            r#"
            SELECT MAX(seq)
            FROM document_ops
            WHERE user_id = $1
            "#,
        )
        .bind(user_id)
        .fetch_one(tx.as_mut())
        .await?
        .unwrap_or(0);
        tx.commit().await?;

        Ok(SyncStatusResponse {
            device_id: device.device_uuid,
            last_acked_seq,
            pending_conflicts,
            synced_documents,
            server_high_watermark_seq,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DELETE_HEAD_SQL, INSERT_RESOLVED_OP_SQL, LOCK_CONFLICT_FOR_RESOLVE_SQL,
        PENDING_CONFLICTS_SQL, PULL_CHANGES_SQL, RESOLVE_CONFLICT_UPDATE_SQL,
        resolve_effective_base_version,
    };
    use crate::error::AppError;
    use crate::sync::types::SyncAction;

    #[test]
    fn pending_conflicts_query_bounds_per_pull_payload_and_orders_oldest_first() {
        let upper = PENDING_CONFLICTS_SQL.to_ascii_uppercase();
        assert!(upper.contains("LIMIT 200"));
        assert!(upper.contains("ORDER BY CREATED_AT ASC, ID ASC"));
    }

    #[test]
    fn pull_changes_sql_excludes_unapplied_conflicting_ops() {
        assert!(
            PULL_CHANGES_SQL.contains("AND applied_version IS NOT NULL"),
            "pull_changes must exclude rejected/conflicting document_ops with NULL applied_version"
        );
    }

    #[test]
    fn resolve_conflict_sql_locks_and_enforces_pending_status() {
        let lock_upper = LOCK_CONFLICT_FOR_RESOLVE_SQL.to_ascii_uppercase();
        assert!(lock_upper.contains("FOR UPDATE"));
        assert!(lock_upper.contains("USER_ID = $1 AND ID = $2"));

        let update_upper = RESOLVE_CONFLICT_UPDATE_SQL.to_ascii_uppercase();
        assert!(
            update_upper.contains("AND STATUS = 'PENDING'"),
            "resolve_conflict must enforce pending status to prevent re-resolving"
        );

        let op_upper = INSERT_RESOLVED_OP_SQL.to_ascii_uppercase();
        assert!(op_upper.contains("INSERT INTO DOCUMENT_OPS"));
        assert!(op_upper.contains("APPLIED_VERSION"));
        assert!(op_upper.contains("RETURNING SEQ"));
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
    fn delete_head_sql_clears_content_fields_on_conflict_update() {
        let update_part = DELETE_HEAD_SQL
            .split("DO UPDATE SET")
            .nth(1)
            .unwrap_or_default();
        assert!(update_part.contains("title = NULL"));
        assert!(update_part.contains("content = NULL"));
        assert!(update_part.contains("content_hash = NULL"));
    }
}
