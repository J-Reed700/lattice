//! The `web_page_snapshots` rows (§7).

use std::collections::HashSet;

use chrono::Utc;
use sqlx::SqliteConnection;

use super::dto::WebPageSnapshotStatus;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};

/// The conversation frozen copies belong to when no chat cited the page.
pub const LIBRARY_CONVERSATION: &str = "__library_snapshots__";

const COLUMNS: &str = "id, conversation_id, normalized_url, requested_url, final_url, title, \
    status, method, captured_at, byte_size, sha256, resource_count, missing_resource_count, \
    partial, partial_reasons, error_code, error_message, favicon_data_url, job_id, created_at";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SnapshotRow {
    pub id: String,
    pub conversation_id: String,
    pub normalized_url: String,
    pub requested_url: String,
    pub final_url: Option<String>,
    pub title: Option<String>,
    pub status: String,
    pub method: Option<String>,
    pub captured_at: Option<String>,
    pub byte_size: Option<i64>,
    pub sha256: Option<String>,
    pub resource_count: i64,
    pub missing_resource_count: i64,
    pub partial: bool,
    pub partial_reasons: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub favicon_data_url: Option<String>,
    pub job_id: Option<String>,
    pub created_at: String,
}

impl SnapshotRow {
    pub fn status(&self) -> WebPageSnapshotStatus {
        WebPageSnapshotStatus::parse(&self.status)
    }
}

/// Result of attempting to unlink a snapshot file under the DB write lock.
#[derive(Debug)]
pub enum RemoveUnownedOutcome {
    /// Row is still unowned (`failed`, or absent for a released intent) and the file was removed.
    Removed,
    /// Row is now live (`pending` or `ready`) or unexplained; the file was left untouched.
    Retained,
    /// File was already absent on disk when unlinking.
    Missing,
    /// OS error removing the file.
    IoError(std::io::Error),
}

/// What a finished capture records, in the transaction that flips the row to
/// `ready`.
#[derive(Debug, Clone)]
pub struct ReadyCapture {
    pub final_url: String,
    pub title: Option<String>,
    pub method: &'static str,
    pub captured_at: String,
    pub byte_size: u64,
    pub sha256: String,
    pub resource_count: u32,
    pub missing_resource_count: u32,
    pub partial: bool,
    pub partial_reasons: Vec<String>,
    pub favicon_data_url: Option<String>,
}

async fn snapshot_for_url(
    connection: &mut SqliteConnection,
    conversation_id: &str,
    normalized_url: &str,
) -> Result<Option<SnapshotRow>> {
    sqlx::query_as::<_, SnapshotRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM web_page_snapshots \
         WHERE conversation_id = ? AND normalized_url = ?"
    )))
    .bind(conversation_id)
    .bind(normalized_url)
    .fetch_optional(connection)
    .await
    .map_err(AppError::from)
}

async fn viewer_in(
    conn: &mut SqliteConnection,
    conversation_id: &str,
    normalized_url: &str,
) -> Result<Option<SnapshotRow>> {
    let trimmed = conversation_id.trim();
    if !trimmed.is_empty() {
        if let Some(row) = snapshot_for_url(&mut *conn, trimmed, normalized_url).await? {
            return Ok(Some(row));
        }
    }
    sqlx::query_as::<_, SnapshotRow>(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM web_page_snapshots \
         WHERE normalized_url = ? \
            OR LOWER(TRIM(requested_url)) = LOWER(TRIM(?)) \
            OR LOWER(TRIM(COALESCE(final_url, ''))) = LOWER(TRIM(?)) \
         ORDER BY CASE WHEN normalized_url = ? THEN 0 ELSE 1 END, \
                  CASE status WHEN 'ready' THEN 0 WHEN 'pending' THEN 1 ELSE 2 END, \
                  captured_at DESC, \
                  created_at DESC, \
                  id DESC \
         LIMIT 1"
    )))
    .bind(normalized_url)
    .bind(normalized_url)
    .bind(normalized_url)
    .bind(normalized_url)
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::from)
}

async fn reader_text_in(
    conn: &mut SqliteConnection,
    conversation_id: &str,
    normalized_url: &str,
    requested_url: &str,
) -> Result<Option<String>> {
    let from_web_sources: Option<String> = sqlx::query_scalar(
        "SELECT content FROM conversation_web_sources \
         WHERE normalized_url = ? AND content IS NOT NULL AND TRIM(content) != '' \
         ORDER BY CASE WHEN conversation_id = ? THEN 0 ELSE 1 END, \
                  content_fetched_at DESC, \
                  added_at DESC \
         LIMIT 1",
    )
    .bind(normalized_url)
    .bind(conversation_id)
    .fetch_optional(&mut *conn)
    .await?;

    if from_web_sources.is_some() {
        return Ok(from_web_sources);
    }

    let from_learning_versions = sqlx::query_scalar::<_, String>(
        "SELECT v.full_text FROM learning_source_versions v \
         INNER JOIN learning_source_library s ON s.id = v.source_id \
         WHERE ( \
             LOWER(TRIM(s.origin)) IN (LOWER(TRIM(?)), LOWER(TRIM(?))) \
             OR LOWER(TRIM(s.requested_url)) IN (LOWER(TRIM(?)), LOWER(TRIM(?))) \
             OR LOWER(TRIM(COALESCE(v.resolved_url, ''))) IN (LOWER(TRIM(?)), LOWER(TRIM(?))) \
         ) \
           AND TRIM(v.full_text) != '' \
         ORDER BY v.acquired_at DESC \
         LIMIT 1",
    )
    .bind(requested_url)
    .bind(normalized_url)
    .bind(requested_url)
    .bind(normalized_url)
    .bind(requested_url)
    .bind(normalized_url)
    .fetch_optional(&mut *conn)
    .await
    .ok()
    .flatten();

    Ok(from_learning_versions)
}

#[derive(Clone)]
pub struct SnapshotRepository {
    db: Database,
}

impl SnapshotRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// The row for `(conversation_id, normalized_url)`, creating a pending one
    /// with `new_id` when there is none. The flag says whether this call made it.
    pub async fn insert_or_get(
        &self,
        new_id: &str,
        conversation_id: &str,
        normalized_url: &str,
        requested_url: &str,
    ) -> Result<(SnapshotRow, bool)> {
        let mut tx = self.db.begin_write().await?;
        let found = Self::insert_or_get_in(
            &mut tx,
            new_id,
            conversation_id,
            normalized_url,
            requested_url,
        )
        .await?;
        tx.commit().await?;
        Ok(found)
    }

    /// [`Self::insert_or_get`] inside the caller's unit of work.
    pub async fn insert_or_get_in(
        tx: &mut WriteTx,
        new_id: &str,
        conversation_id: &str,
        normalized_url: &str,
        requested_url: &str,
    ) -> Result<(SnapshotRow, bool)> {
        let inserted = sqlx::query(
            "INSERT INTO web_page_snapshots \
                 (id, conversation_id, normalized_url, requested_url, status, created_at) \
             VALUES (?, ?, ?, ?, 'pending', ?) \
             ON CONFLICT(conversation_id, normalized_url) DO NOTHING",
        )
        .bind(new_id)
        .bind(conversation_id)
        .bind(normalized_url)
        .bind(requested_url)
        .bind(Utc::now().to_rfc3339())
        .execute(&mut **tx)
        .await?
        .rows_affected()
            == 1;
        let row = snapshot_for_url(tx, conversation_id, normalized_url)
            .await?
            .ok_or_else(|| AppError::Database("snapshot row vanished after insert".into()))?;
        Ok((row, inserted))
    }

    pub async fn get(&self, id: &str) -> Result<Option<SnapshotRow>> {
        let mut read = self.db.begin_read().await?;
        let row = sqlx::query_as::<_, SnapshotRow>(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM web_page_snapshots WHERE id = ?"
        )))
        .bind(id)
        .fetch_optional(&mut *read)
        .await?;
        read.commit().await?;
        Ok(row)
    }

    pub async fn find(
        &self,
        conversation_id: &str,
        normalized_url: &str,
    ) -> Result<Option<SnapshotRow>> {
        let mut read = self.db.begin_read().await?;
        let row = snapshot_for_url(&mut read, conversation_id, normalized_url).await?;
        read.commit().await?;
        Ok(row)
    }

    pub async fn find_for_viewer(
        &self,
        conversation_id: &str,
        normalized_url: &str,
    ) -> Result<Option<SnapshotRow>> {
        let mut tx = self.db.begin_read().await?;
        let row = viewer_in(&mut tx, conversation_id, normalized_url).await?;
        tx.commit().await?;
        Ok(row)
    }

    pub async fn resolve_conversation_for_capture(
        &self,
        conversation_id: &str,
        normalized_url: &str,
    ) -> Result<String> {
        let mut tx = self.db.begin_read().await?;
        let trimmed = conversation_id.trim();
        if !trimmed.is_empty() {
            let count: i64 =
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM conversations WHERE id = ?")
                    .bind(trimmed)
                    .fetch_one(&mut *tx)
                    .await?;
            if count > 0 {
                return Ok(trimmed.to_string());
            }
        }

        if let Some(row) = viewer_in(&mut tx, "", normalized_url).await? {
            return Ok(row.conversation_id);
        }

        if let Some(cid) = sqlx::query_scalar::<_, String>(
            "SELECT conversation_id FROM conversation_web_sources WHERE normalized_url = ? ORDER BY added_at DESC LIMIT 1"
        )
        .bind(normalized_url)
        .fetch_optional(&mut *tx)
        .await
        ? {
            return Ok(cid);
        }

        tx.commit().await?;
        self.library_conversation().await
    }

    /// The conversation that holds frozen copies no chat cited: pages saved
    /// from the library or as learning references. Created on first use.
    pub async fn library_conversation(&self) -> Result<String> {
        let mut tx = self.db.begin_write().await?;
        let space_id: Option<String> = sqlx::query_scalar(
            "SELECT id FROM conversation_spaces WHERE id = 'space_general' UNION ALL SELECT id FROM conversation_spaces LIMIT 1"
        )
        .fetch_optional(&mut *tx)
        .await
        ?;

        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT OR IGNORE INTO conversations (id, title, space_id, created_at, updated_at) VALUES (?, 'Saved Web Snapshots', ?, ?, ?)"
        )
        .bind(LIBRARY_CONVERSATION)
        .bind(space_id)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        ?;
        tx.commit().await?;

        Ok(LIBRARY_CONVERSATION.to_string())
    }

    pub async fn find_reader_text(
        &self,
        conversation_id: &str,
        normalized_url: &str,
        requested_url: &str,
    ) -> Result<Option<String>> {
        let mut tx = self.db.begin_read().await?;
        let text = reader_text_in(&mut tx, conversation_id, normalized_url, requested_url).await?;
        tx.commit().await?;
        Ok(text)
    }

    pub async fn find_reader_archive(
        &self,
        conversation_id: &str,
        normalized_url: &str,
        requested_url: &str,
    ) -> Result<Option<(Option<String>, String)>> {
        let mut tx = self.db.begin_read().await?;
        let Some(text) =
            reader_text_in(&mut tx, conversation_id, normalized_url, requested_url).await?
        else {
            return Ok(None);
        };

        let title: Option<String> = sqlx::query_scalar(
            "SELECT title FROM conversation_web_sources \
             WHERE normalized_url = ? AND title IS NOT NULL AND TRIM(title) != '' \
             LIMIT 1",
        )
        .bind(normalized_url)
        .fetch_optional(&mut *tx)
        .await
        .ok()
        .flatten();

        let title = if title.is_some() {
            title
        } else {
            sqlx::query_scalar(
                "SELECT v.title FROM learning_source_library s \
                 JOIN learning_source_versions v \
                   ON v.program_id = s.program_id AND v.source_id = s.id \
                 WHERE TRIM(v.title) != '' \
                   AND (LOWER(TRIM(COALESCE(s.requested_url, ''))) IN (LOWER(TRIM(?)), LOWER(TRIM(?))) \
                    OR LOWER(TRIM(COALESCE(v.resolved_url, ''))) IN (LOWER(TRIM(?)), LOWER(TRIM(?)))) \
                 LIMIT 1",
            )
            .bind(requested_url)
            .bind(normalized_url)
            .bind(requested_url)
            .bind(normalized_url)
            .fetch_optional(&mut *tx)
            .await
            .ok()
            .flatten()
        };

        tx.commit().await?;
        Ok(Some((title, text)))
    }

    pub async fn list(&self, conversation_id: &str) -> Result<Vec<SnapshotRow>> {
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query_as::<_, SnapshotRow>(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM web_page_snapshots WHERE conversation_id = ? \
             ORDER BY created_at, id"
        )))
        .bind(conversation_id)
        .fetch_all(&mut *read)
        .await?;
        read.commit().await?;
        Ok(rows)
    }

    /// Records the job that captures row `id`.
    pub async fn set_job_in(tx: &mut WriteTx, id: &str, job_id: &str) -> Result<()> {
        sqlx::query("UPDATE web_page_snapshots SET job_id = ? WHERE id = ?")
            .bind(job_id)
            .bind(id)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// Resets a row when status IN ('failed', 'ready') back to pending.
    pub async fn reset_for_retry_in(tx: &mut WriteTx, id: &str) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE web_page_snapshots SET status = 'pending', error_code = NULL, \
             error_message = NULL WHERE id = ? AND status IN ('failed', 'ready')",
        )
        .bind(id)
        .execute(&mut **tx)
        .await?
        .rows_affected()
            == 1)
    }

    /// A failed row goes back to pending for a user's retry. False when the
    /// row is not failed (someone else already retried it).
    pub async fn reset_failed(&self, id: &str) -> Result<bool> {
        let mut tx = self.db.begin_write().await?;
        let reset = sqlx::query(
            "UPDATE web_page_snapshots SET status = 'pending', error_code = NULL, \
             error_message = NULL WHERE id = ? AND status = 'failed'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        tx.commit().await?;
        Ok(reset)
    }

    /// Flips a pending row to ready with its hash and size, in one
    /// transaction. False when the row is gone or no longer pending.
    pub async fn mark_ready(&self, id: &str, capture: &ReadyCapture) -> Result<bool> {
        let reasons = if capture.partial_reasons.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&capture.partial_reasons)?)
        };
        let mut tx = self.db.begin_write().await?;
        let updated = sqlx::query(
            "UPDATE web_page_snapshots SET status = 'ready', final_url = ?, title = ?, \
                 method = ?, captured_at = ?, byte_size = ?, sha256 = ?, resource_count = ?, \
                 missing_resource_count = ?, partial = ?, partial_reasons = ?, \
                 favicon_data_url = ?, error_code = NULL, error_message = NULL \
             WHERE id = ? AND status = 'pending'",
        )
        .bind(&capture.final_url)
        .bind(&capture.title)
        .bind(capture.method)
        .bind(&capture.captured_at)
        .bind(capture.byte_size as i64)
        .bind(&capture.sha256)
        .bind(capture.resource_count as i64)
        .bind(capture.missing_resource_count as i64)
        .bind(capture.partial)
        .bind(reasons)
        .bind(&capture.favicon_data_url)
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        tx.commit().await?;
        Ok(updated)
    }

    pub async fn mark_failed(&self, id: &str, code: &str, message: &str) -> Result<bool> {
        let mut tx = self.db.begin_write().await?;
        let failed = sqlx::query(
            "UPDATE web_page_snapshots SET status = 'failed', error_code = ?, \
             error_message = ? WHERE id = ? AND status = 'pending'",
        )
        .bind(code)
        .bind(message)
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        tx.commit().await?;
        Ok(failed)
    }

    /// Ids of rows whose capture failed: a page left under one is an earlier
    /// capture nothing shows.
    pub async fn failed_ids(&self) -> Result<HashSet<String>> {
        let mut read = self.db.begin_read().await?;
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM web_page_snapshots WHERE status = 'failed'")
                .fetch_all(&mut *read)
                .await?;
        read.commit().await?;
        Ok(ids.into_iter().collect())
    }

    /// Ids whose file must stay: pending (may be written any moment) and ready.
    pub async fn live_ids(&self) -> Result<HashSet<String>> {
        let mut read = self.db.begin_read().await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM web_page_snapshots WHERE status IN ('pending', 'ready')",
        )
        .fetch_all(&mut *read)
        .await?;
        read.commit().await?;
        Ok(ids.into_iter().collect())
    }

    /// Reads both live (`pending`/`ready`) and `failed` snapshot ids in a single
    /// consistent read transaction for garbage collection.
    pub async fn gc_snapshot_ids(&self) -> Result<(HashSet<String>, HashSet<String>)> {
        let mut read = self.db.begin_read().await?;
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT id, status FROM web_page_snapshots")
                .fetch_all(&mut *read)
                .await?;
        read.commit().await?;
        let mut live = HashSet::new();
        let mut failed = HashSet::new();
        for (id, status) in rows {
            match status.as_str() {
                "pending" | "ready" => {
                    live.insert(id);
                }
                "failed" => {
                    failed.insert(id);
                }
                _ => {}
            }
        }
        Ok((live, failed))
    }

    /// Acquires the write lock, verifies `id` is still deletable (`status = 'failed'`,
    /// or absent when `is_released` is true), and removes `path` before releasing the lock.
    ///
    /// Serializing the status check and unlink behind SQLite's write lock prevents a
    /// TOCTOU race where a concurrent retry (`reset_for_retry_in` / `reset_failed`)
    /// flips a failed row back to `pending`/`ready` and writes a new `<id>.html`
    /// between GC's initial scan and file removal.
    pub async fn remove_unowned_file(
        &self,
        id: &str,
        path: &std::path::Path,
        is_released: bool,
    ) -> Result<RemoveUnownedOutcome> {
        let mut tx = self.db.begin_write().await?;
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM web_page_snapshots WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        let deletable = match status.as_deref() {
            Some("failed") => true,
            None => is_released,
            Some(_) => false,
        };
        if !deletable {
            tx.commit().await?;
            return Ok(RemoveUnownedOutcome::Retained);
        }
        let outcome = match std::fs::remove_file(path) {
            Ok(()) => RemoveUnownedOutcome::Removed,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                RemoveUnownedOutcome::Missing
            }
            Err(error) => RemoveUnownedOutcome::IoError(error),
        };
        tx.commit().await?;
        Ok(outcome)
    }
}
