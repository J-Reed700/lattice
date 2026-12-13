//! Concrete `SyncStateStore` backed by SQLite (`sync_config`, `sync_documents`,
//! `sync_outbox`, `sync_conflicts`, plus workspace note bridging against
//! `daily_notes_workspace`).
//!
//! Every method runs inside a single `Database::begin_read()` or
//! `Database::begin_write()` unit of work. No secrets are ever persisted here.

use async_trait::async_trait;
use sqlx::Row;
use uuid::Uuid;

use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;

use super::types::{
    ConflictStatus, NewOutboxOp, OutboxOpRecord, SyncAction, SyncConfigRecord, SyncConflictRecord,
    SyncDocumentRecord, SyncStateStore,
};

mod workspace_bridge;
pub use workspace_bridge::workspace_note_digest;

/// SQLite implementation of `SyncStateStore`.
#[derive(Debug, Clone)]
pub struct SqliteSyncStateStore {
    db: Database,
}

impl SqliteSyncStateStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }
}

pub(super) fn db_err(context: &str, err: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("{context}: {err}"))
}

#[async_trait]
impl SyncStateStore for SqliteSyncStateStore {
    async fn load_config(&self) -> Result<Option<SyncConfigRecord>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| db_err("Failed to begin read for sync_config", e))?;

        let row = sqlx::query(
            r#"
            SELECT
                server_url,
                device_id,
                device_name,
                key_salt_b64,
                registered_at,
                last_acked_seq,
                server_high_watermark_seq,
                last_synced_at,
                last_error
            FROM sync_config
            WHERE id = 1
            "#,
        )
        .fetch_optional(&mut *read)
        .await
        .map_err(|e| db_err("Failed to load sync_config", e))?;

        read.commit()
            .await
            .map_err(|e| db_err("Failed to commit read for sync_config", e))?;

        let Some(row) = row else {
            return Ok(None);
        };

        let device_id_str: String = row
            .try_get("device_id")
            .map_err(|e| db_err("Failed to read sync_config.device_id", e))?;
        let device_id = Uuid::parse_str(&device_id_str)
            .map_err(|e| AppError::InvalidData(format!("Invalid device_id in sync_config: {e}")))?;

        Ok(Some(SyncConfigRecord {
            server_url: row
                .try_get("server_url")
                .map_err(|e| db_err("Failed to read sync_config.server_url", e))?,
            device_id,
            device_name: row
                .try_get("device_name")
                .map_err(|e| db_err("Failed to read sync_config.device_name", e))?,
            key_salt_b64: row
                .try_get("key_salt_b64")
                .map_err(|e| db_err("Failed to read sync_config.key_salt_b64", e))?,
            registered_at: row
                .try_get("registered_at")
                .map_err(|e| db_err("Failed to read sync_config.registered_at", e))?,
            last_acked_seq: row
                .try_get("last_acked_seq")
                .map_err(|e| db_err("Failed to read sync_config.last_acked_seq", e))?,
            server_high_watermark_seq: row
                .try_get("server_high_watermark_seq")
                .map_err(|e| db_err("Failed to read sync_config.server_high_watermark_seq", e))?,
            last_synced_at: row
                .try_get("last_synced_at")
                .map_err(|e| db_err("Failed to read sync_config.last_synced_at", e))?,
            last_error: row
                .try_get("last_error")
                .map_err(|e| db_err("Failed to read sync_config.last_error", e))?,
        }))
    }

    async fn save_config(&self, config: &SyncConfigRecord) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for sync_config", e))?;

        sqlx::query(
            r#"
            INSERT INTO sync_config (
                id,
                server_url,
                device_id,
                device_name,
                key_salt_b64,
                registered_at,
                last_acked_seq,
                server_high_watermark_seq,
                last_synced_at,
                last_error,
                updated_at
            )
            VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)
            ON CONFLICT(id) DO UPDATE SET
                server_url = excluded.server_url,
                device_id = excluded.device_id,
                device_name = excluded.device_name,
                key_salt_b64 = excluded.key_salt_b64,
                registered_at = excluded.registered_at,
                last_acked_seq = excluded.last_acked_seq,
                server_high_watermark_seq = excluded.server_high_watermark_seq,
                last_synced_at = excluded.last_synced_at,
                last_error = excluded.last_error,
                updated_at = CURRENT_TIMESTAMP
            "#,
        )
        .bind(&config.server_url)
        .bind(config.device_id.to_string())
        .bind(&config.device_name)
        .bind(&config.key_salt_b64)
        .bind(&config.registered_at)
        .bind(config.last_acked_seq)
        .bind(config.server_high_watermark_seq)
        .bind(&config.last_synced_at)
        .bind(&config.last_error)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to save sync_config", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit sync_config", e))?;
        Ok(())
    }

    async fn mark_registered(&self, registered_at: &str) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for mark_registered", e))?;

        sqlx::query(
            r#"
            UPDATE sync_config
            SET registered_at = ?, last_error = NULL, updated_at = CURRENT_TIMESTAMP
            WHERE id = 1
            "#,
        )
        .bind(registered_at)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to update sync_config.registered_at", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit mark_registered", e))?;
        Ok(())
    }

    async fn update_sync_progress(
        &self,
        last_acked_seq: i64,
        server_high_watermark_seq: i64,
        last_synced_at: Option<&str>,
        last_error: Option<&str>,
    ) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for sync progress", e))?;

        sqlx::query(
            r#"
            UPDATE sync_config
            SET
                last_acked_seq = MAX(last_acked_seq, ?),
                server_high_watermark_seq = MAX(server_high_watermark_seq, ?),
                last_synced_at = COALESCE(?, last_synced_at),
                last_error = ?,
                updated_at = CURRENT_TIMESTAMP
            WHERE id = 1
            "#,
        )
        .bind(last_acked_seq)
        .bind(server_high_watermark_seq)
        .bind(last_synced_at)
        .bind(last_error)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to update sync progress", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit sync progress", e))?;
        Ok(())
    }

    async fn record_error(&self, message: &str) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for sync error", e))?;

        sqlx::query(
            r#"
            UPDATE sync_config
            SET last_error = ?, updated_at = CURRENT_TIMESTAMP
            WHERE id = 1
            "#,
        )
        .bind(message)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to record sync error", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit sync error", e))?;
        Ok(())
    }

    async fn enqueue_outbox(&self, op: &NewOutboxOp) -> Result<OutboxOpRecord> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for sync_outbox", e))?;

        let result = sqlx::query(
            r#"
            INSERT INTO sync_outbox (
                client_op_id,
                action,
                path,
                title,
                content,
                base_version
            )
            VALUES (?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(op.client_op_id.to_string())
        .bind(op.action.as_db_str())
        .bind(&op.path)
        .bind(&op.title)
        .bind(&op.content)
        .bind(op.base_version)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to enqueue sync_outbox op", e))?;

        let inserted_id = result.last_insert_rowid();
        let created_at: String = sqlx::query_scalar(
            r#"
            SELECT created_at
            FROM sync_outbox
            WHERE id = ?
            "#,
        )
        .bind(inserted_id)
        .fetch_one(&mut *write)
        .await
        .map_err(|e| db_err("Failed to read sync_outbox.created_at", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit sync_outbox enqueue", e))?;

        Ok(OutboxOpRecord {
            id: inserted_id,
            client_op_id: op.client_op_id,
            action: op.action,
            path: op.path.clone(),
            title: op.title.clone(),
            content: op.content.clone(),
            base_version: op.base_version,
            created_at,
        })
    }

    async fn list_outbox(&self, limit: usize) -> Result<Vec<OutboxOpRecord>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| db_err("Failed to begin read for sync_outbox", e))?;

        let rows = sqlx::query(
            r#"
            SELECT id, client_op_id, action, path, title, content, base_version, created_at
            FROM sync_outbox
            ORDER BY id ASC
            LIMIT ?
            "#,
        )
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&mut *read)
        .await
        .map_err(|e| db_err("Failed to list sync_outbox", e))?;

        read.commit()
            .await
            .map_err(|e| db_err("Failed to commit read for sync_outbox", e))?;

        rows.into_iter()
            .map(|row| {
                let op_id_str: String = row
                    .try_get("client_op_id")
                    .map_err(|e| db_err("Failed to read client_op_id", e))?;
                let client_op_id = Uuid::parse_str(&op_id_str)
                    .map_err(|e| AppError::InvalidData(format!("Invalid client_op_id: {e}")))?;
                let action_str: String = row
                    .try_get("action")
                    .map_err(|e| db_err("Failed to read outbox action", e))?;
                let action = SyncAction::from_db(&action_str).ok_or_else(|| {
                    AppError::InvalidData(format!("Invalid sync action in outbox: {action_str}"))
                })?;

                Ok(OutboxOpRecord {
                    id: row
                        .try_get("id")
                        .map_err(|e| db_err("Failed to read outbox id", e))?,
                    client_op_id,
                    action,
                    path: row
                        .try_get("path")
                        .map_err(|e| db_err("Failed to read outbox path", e))?,
                    title: row
                        .try_get("title")
                        .map_err(|e| db_err("Failed to read outbox title", e))?,
                    content: row
                        .try_get("content")
                        .map_err(|e| db_err("Failed to read outbox content", e))?,
                    base_version: row
                        .try_get("base_version")
                        .map_err(|e| db_err("Failed to read outbox base_version", e))?,
                    created_at: row
                        .try_get("created_at")
                        .map_err(|e| db_err("Failed to read outbox created_at", e))?,
                })
            })
            .collect()
    }

    async fn count_outbox(&self) -> Result<i64> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| db_err("Failed to begin read for sync_outbox count", e))?;

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sync_outbox")
            .fetch_one(&mut *read)
            .await
            .map_err(|e| db_err("Failed to count sync_outbox", e))?;

        read.commit()
            .await
            .map_err(|e| db_err("Failed to commit read for sync_outbox count", e))?;

        Ok(count)
    }

    async fn delete_outbox_ids(&self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for delete_outbox_ids", e))?;

        for id in ids {
            sqlx::query("DELETE FROM sync_outbox WHERE id = ?")
                .bind(id)
                .execute(&mut *write)
                .await
                .map_err(|e| db_err("Failed to delete sync_outbox row", e))?;
        }

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit delete_outbox_ids", e))?;
        Ok(())
    }

    async fn delete_outbox_for_path(&self, path: &str) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for delete_outbox_for_path", e))?;

        sqlx::query("DELETE FROM sync_outbox WHERE path = ?")
            .bind(path)
            .execute(&mut *write)
            .await
            .map_err(|e| db_err("Failed to delete sync_outbox rows by path", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit delete_outbox_for_path", e))?;
        Ok(())
    }

    async fn get_document(&self, path: &str) -> Result<Option<SyncDocumentRecord>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| db_err("Failed to begin read for sync_documents", e))?;

        let row = sqlx::query(
            r#"
            SELECT path, title, content, content_hash, version, deleted, updated_at
            FROM sync_documents
            WHERE path = ?
            "#,
        )
        .bind(path)
        .fetch_optional(&mut *read)
        .await
        .map_err(|e| db_err("Failed to get sync_document", e))?;

        read.commit()
            .await
            .map_err(|e| db_err("Failed to commit read for sync_documents", e))?;

        let Some(row) = row else {
            return Ok(None);
        };

        let deleted_int: i64 = row
            .try_get("deleted")
            .map_err(|e| db_err("Failed to read sync_documents.deleted", e))?;

        Ok(Some(SyncDocumentRecord {
            path: row
                .try_get("path")
                .map_err(|e| db_err("Failed to read sync_documents.path", e))?,
            title: row
                .try_get("title")
                .map_err(|e| db_err("Failed to read sync_documents.title", e))?,
            content: row
                .try_get("content")
                .map_err(|e| db_err("Failed to read sync_documents.content", e))?,
            content_hash: row
                .try_get("content_hash")
                .map_err(|e| db_err("Failed to read sync_documents.content_hash", e))?,
            version: row
                .try_get("version")
                .map_err(|e| db_err("Failed to read sync_documents.version", e))?,
            deleted: deleted_int != 0,
            updated_at: row
                .try_get("updated_at")
                .map_err(|e| db_err("Failed to read sync_documents.updated_at", e))?,
        }))
    }

    async fn upsert_document(&self, doc: &SyncDocumentRecord) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for sync_documents", e))?;

        sqlx::query(
            r#"
            INSERT INTO sync_documents (
                path,
                title,
                content,
                content_hash,
                version,
                deleted,
                updated_at
            )
            VALUES (?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(path) DO UPDATE SET
                title = excluded.title,
                content = excluded.content,
                content_hash = excluded.content_hash,
                version = excluded.version,
                deleted = excluded.deleted,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&doc.path)
        .bind(&doc.title)
        .bind(&doc.content)
        .bind(&doc.content_hash)
        .bind(doc.version)
        .bind(i64::from(doc.deleted))
        .bind(&doc.updated_at)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to upsert sync_document", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit sync_document upsert", e))?;
        Ok(())
    }

    async fn count_synced_documents(&self) -> Result<i64> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| db_err("Failed to begin read for synced document count", e))?;

        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sync_documents WHERE deleted = 0")
                .fetch_one(&mut *read)
                .await
                .map_err(|e| db_err("Failed to count sync_documents", e))?;

        read.commit()
            .await
            .map_err(|e| db_err("Failed to commit read for synced document count", e))?;

        Ok(count)
    }

    async fn capture_workspace_note_changes(&self) -> Result<usize> {
        workspace_bridge::capture_workspace_note_changes(&self.db).await
    }

    async fn apply_workspace_note_change(
        &self,
        path: &str,
        action: SyncAction,
        title: Option<&str>,
        content: Option<&str>,
    ) -> Result<()> {
        workspace_bridge::apply_workspace_note_change(&self.db, path, action, title, content).await
    }

    async fn upsert_conflict(&self, conflict: &SyncConflictRecord) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for sync_conflicts", e))?;

        sqlx::query(
            r#"
            INSERT INTO sync_conflicts (
                id,
                path,
                server_version,
                incoming_base_version,
                status,
                local_title,
                local_content,
                remote_title,
                remote_content,
                created_at,
                resolved_at
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                path = excluded.path,
                server_version = COALESCE(excluded.server_version, sync_conflicts.server_version),
                incoming_base_version = COALESCE(excluded.incoming_base_version, sync_conflicts.incoming_base_version),
                status = excluded.status,
                local_title = COALESCE(excluded.local_title, sync_conflicts.local_title),
                local_content = COALESCE(excluded.local_content, sync_conflicts.local_content),
                remote_title = COALESCE(excluded.remote_title, sync_conflicts.remote_title),
                remote_content = COALESCE(excluded.remote_content, sync_conflicts.remote_content),
                resolved_at = COALESCE(excluded.resolved_at, sync_conflicts.resolved_at)
            "#,
        )
        .bind(conflict.id)
        .bind(&conflict.path)
        .bind(conflict.server_version)
        .bind(conflict.incoming_base_version)
        .bind(conflict.status.as_db_str())
        .bind(&conflict.local_title)
        .bind(&conflict.local_content)
        .bind(&conflict.remote_title)
        .bind(&conflict.remote_content)
        .bind(&conflict.created_at)
        .bind(&conflict.resolved_at)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to upsert sync_conflict", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit sync_conflict upsert", e))?;
        Ok(())
    }

    async fn get_conflict(&self, conflict_id: i64) -> Result<Option<SyncConflictRecord>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| db_err("Failed to begin read for get_conflict", e))?;

        let row = sqlx::query(
            r#"
            SELECT
                id,
                path,
                server_version,
                incoming_base_version,
                status,
                local_title,
                local_content,
                remote_title,
                remote_content,
                created_at,
                resolved_at
            FROM sync_conflicts
            WHERE id = ?
            "#,
        )
        .bind(conflict_id)
        .fetch_optional(&mut *read)
        .await
        .map_err(|e| db_err("Failed to get sync_conflict", e))?;

        read.commit()
            .await
            .map_err(|e| db_err("Failed to commit read for get_conflict", e))?;

        row.map(row_to_conflict).transpose()
    }

    async fn list_conflicts(&self, include_resolved: bool) -> Result<Vec<SyncConflictRecord>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| db_err("Failed to begin read for list_conflicts", e))?;

        let rows = if include_resolved {
            sqlx::query(
                r#"
                SELECT
                    id,
                    path,
                    server_version,
                    incoming_base_version,
                    status,
                    local_title,
                    local_content,
                    remote_title,
                    remote_content,
                    created_at,
                    resolved_at
                FROM sync_conflicts
                ORDER BY created_at ASC, id ASC
                "#,
            )
            .fetch_all(&mut *read)
            .await
            .map_err(|e| db_err("Failed to list sync_conflicts", e))?
        } else {
            sqlx::query(
                r#"
                SELECT
                    id,
                    path,
                    server_version,
                    incoming_base_version,
                    status,
                    local_title,
                    local_content,
                    remote_title,
                    remote_content,
                    created_at,
                    resolved_at
                FROM sync_conflicts
                WHERE status = 'pending'
                ORDER BY created_at ASC, id ASC
                "#,
            )
            .fetch_all(&mut *read)
            .await
            .map_err(|e| db_err("Failed to list pending sync_conflicts", e))?
        };

        read.commit()
            .await
            .map_err(|e| db_err("Failed to commit read for list_conflicts", e))?;

        rows.into_iter().map(row_to_conflict).collect()
    }

    async fn count_pending_conflicts(&self) -> Result<i64> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| db_err("Failed to begin read for conflict count", e))?;

        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sync_conflicts WHERE status = 'pending'")
                .fetch_one(&mut *read)
                .await
                .map_err(|e| db_err("Failed to count pending sync_conflicts", e))?;

        read.commit()
            .await
            .map_err(|e| db_err("Failed to commit read for conflict count", e))?;

        Ok(count)
    }

    async fn mark_conflict_resolved(
        &self,
        conflict_id: i64,
        status: ConflictStatus,
        resolved_at: &str,
    ) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for mark_conflict_resolved", e))?;

        sqlx::query(
            r#"
            UPDATE sync_conflicts
            SET status = ?, resolved_at = ?
            WHERE id = ?
            "#,
        )
        .bind(status.as_db_str())
        .bind(resolved_at)
        .bind(conflict_id)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to mark sync_conflict resolved", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit mark_conflict_resolved", e))?;
        Ok(())
    }

    async fn clear_all(&self) -> Result<()> {
        let mut write = self
            .db
            .begin_write()
            .await
            .map_err(|e| db_err("Failed to begin write for clear_all sync state", e))?;

        sqlx::query("DELETE FROM sync_outbox")
            .execute(&mut *write)
            .await
            .map_err(|e| db_err("Failed to clear sync_outbox", e))?;
        sqlx::query("DELETE FROM sync_conflicts")
            .execute(&mut *write)
            .await
            .map_err(|e| db_err("Failed to clear sync_conflicts", e))?;
        sqlx::query("DELETE FROM sync_documents")
            .execute(&mut *write)
            .await
            .map_err(|e| db_err("Failed to clear sync_documents", e))?;
        sqlx::query("DELETE FROM sync_config")
            .execute(&mut *write)
            .await
            .map_err(|e| db_err("Failed to clear sync_config", e))?;

        write
            .commit()
            .await
            .map_err(|e| db_err("Failed to commit clear_all sync state", e))?;
        Ok(())
    }
}

fn row_to_conflict(row: sqlx::sqlite::SqliteRow) -> Result<SyncConflictRecord> {
    let status_str: String = row
        .try_get("status")
        .map_err(|e| db_err("Failed to read sync_conflicts.status", e))?;
    let status = ConflictStatus::from_db(&status_str).ok_or_else(|| {
        AppError::InvalidData(format!("Invalid sync conflict status: {status_str}"))
    })?;

    Ok(SyncConflictRecord {
        id: row
            .try_get("id")
            .map_err(|e| db_err("Failed to read sync_conflicts.id", e))?,
        path: row
            .try_get("path")
            .map_err(|e| db_err("Failed to read sync_conflicts.path", e))?,
        server_version: row
            .try_get("server_version")
            .map_err(|e| db_err("Failed to read sync_conflicts.server_version", e))?,
        incoming_base_version: row
            .try_get("incoming_base_version")
            .map_err(|e| db_err("Failed to read sync_conflicts.incoming_base_version", e))?,
        status,
        local_title: row
            .try_get("local_title")
            .map_err(|e| db_err("Failed to read sync_conflicts.local_title", e))?,
        local_content: row
            .try_get("local_content")
            .map_err(|e| db_err("Failed to read sync_conflicts.local_content", e))?,
        remote_title: row
            .try_get("remote_title")
            .map_err(|e| db_err("Failed to read sync_conflicts.remote_title", e))?,
        remote_content: row
            .try_get("remote_content")
            .map_err(|e| db_err("Failed to read sync_conflicts.remote_content", e))?,
        created_at: row
            .try_get("created_at")
            .map_err(|e| db_err("Failed to read sync_conflicts.created_at", e))?,
        resolved_at: row
            .try_get("resolved_at")
            .map_err(|e| db_err("Failed to read sync_conflicts.resolved_at", e))?,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) async fn setup_sync_test_database() -> Database {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite pool");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run desktop migrations");
    Database::new(pool)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
#[path = "repository_tests.rs"]
mod tests;
