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

            if let Some(base_version) = change.base_version
                && base_version != server_version
            {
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
                .bind(base_version)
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
                        VALUES ($1, $2, NULL, NULL, NULL, 1, $3, now(), now(), $3)
                        ON CONFLICT (user_id, path)
                        DO UPDATE SET
                          version = document_heads.version + 1,
                          last_modified_device_id = EXCLUDED.last_modified_device_id,
                          updated_at = now(),
                          deleted_at = now(),
                          deleted_by_device_id = EXCLUDED.deleted_by_device_id
                        RETURNING version
                        "#,
                    )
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
        conflict_id: i64,
        resolution: ConflictResolution,
        merged_content: Option<String>,
    ) -> AppResult<()> {
        let result = sqlx::query(
            r#"
            UPDATE conflicts
            SET
              status = $1::conflict_status,
              resolution_content = $2,
              resolved_at = now()
            WHERE user_id = $3 AND id = $4
            "#,
        )
        .bind(resolution.as_db_str())
        .bind(merged_content)
        .bind(user_id)
        .bind(conflict_id)
        .execute(&self.pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "conflict {conflict_id} not found for user {user_id}"
            )));
        }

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
    use super::{PENDING_CONFLICTS_SQL, PULL_CHANGES_SQL};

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
}
