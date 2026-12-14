//! Every read and write of `batch_import_items`.
use super::items::{BatchItem, ItemCounts, ItemState};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::bind_limit::rows_per_statement;
use lattice_core::shared::persistence::{Database, WriteTx};
use sqlx::{sqlite::SqliteRow, QueryBuilder, Row, Sqlite, SqliteConnection};
use std::collections::HashMap;

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn parse(row: &SqliteRow) -> Result<BatchItem> {
    Ok(BatchItem {
        id: row.get("id"),
        position: u32::try_from(row.get::<i64, _>("position")).unwrap_or(u32::MAX),
        target: row.get("target"),
        document_id: row.get("document_id"),
        state: ItemState::parse(row.get::<String, _>("status").as_str())?,
        error_message: row.get("error_message"),
    })
}

fn count(row: &SqliteRow, column: &str) -> u32 {
    u32::try_from(row.get::<i64, _>(column)).unwrap_or(u32::MAX)
}

#[derive(Clone)]
pub struct BatchItems {
    db: Database,
}

impl BatchItems {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Saves a new import's items, pending, in the order given.
    ///
    /// Multi-row `INSERT` statements are chunked via `rows_per_statement(5, 0)`
    /// (5 bound columns per item) so batches of 10,000+ files or URLs stay
    /// within SQLite's 32,766 host-parameter limit in a single transaction.
    pub async fn insert_in(tx: &mut WriteTx, job_id: &str, targets: &[String]) -> Result<()> {
        if targets.is_empty() {
            return Ok(());
        }
        const ROWS_PER_STATEMENT: usize = rows_per_statement(5, 0);
        for (chunk_idx, chunk) in targets.chunks(ROWS_PER_STATEMENT).enumerate() {
            let base_position = chunk_idx * ROWS_PER_STATEMENT;
            let mut query_builder: QueryBuilder<Sqlite> = QueryBuilder::new(
                "INSERT INTO batch_import_items(id, job_id, position, target, status) ",
            );
            query_builder.push_values(chunk.iter().enumerate(), |mut b, (offset, target)| {
                let position = i64::try_from(base_position + offset).unwrap_or(i64::MAX);
                b.push_bind(uuid::Uuid::new_v4().to_string())
                    .push_bind(job_id)
                    .push_bind(position)
                    .push_bind(target)
                    .push_bind("pending");
            });
            query_builder.build().execute(&mut **tx).await?;
        }
        Ok(())
    }

    /// A job's items in batch order.
    pub async fn list_in(
        connection: &mut SqliteConnection,
        job_id: &str,
    ) -> Result<Vec<BatchItem>> {
        sqlx::query("SELECT * FROM batch_import_items WHERE job_id=? ORDER BY position")
            .bind(job_id)
            .fetch_all(connection)
            .await?
            .iter()
            .map(parse)
            .collect()
    }

    pub async fn list(&self, job_id: &str) -> Result<Vec<BatchItem>> {
        let mut read = self.db.begin_read().await?;
        let items = Self::list_in(&mut read, job_id).await?;
        read.commit().await?;
        Ok(items)
    }

    /// How many items each job has, and how many finished each way.
    pub async fn counts(&self, job_ids: &[String]) -> Result<HashMap<String, ItemCounts>> {
        let ids = serde_json::to_string(job_ids)?;
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query("SELECT job_id, count(*) AS total, sum(status='completed') AS completed, sum(status='failed') AS failed FROM batch_import_items WHERE job_id IN (SELECT value FROM json_each(?)) GROUP BY job_id")
            .bind(ids)
            .fetch_all(&mut *read)
            .await
            ?;
        read.commit().await?;
        Ok(rows
            .iter()
            .map(|row| {
                (
                    row.get("job_id"),
                    ItemCounts {
                        total: count(row, "total"),
                        completed: count(row, "completed"),
                        failed: count(row, "failed"),
                    },
                )
            })
            .collect())
    }

    pub async fn counts_of(&self, job_id: &str) -> Result<ItemCounts> {
        Ok(self
            .counts(&[job_id.to_string()])
            .await?
            .remove(job_id)
            .unwrap_or_default())
    }

    /// Returns the items an attempt left in flight to the queue: the process
    /// ended before it recorded how they went.
    pub async fn reset_processing(&self, job_id: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE batch_import_items SET status='pending' WHERE job_id=? AND status='processing'",
        )
        .bind(job_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Takes the job's next pending item, in batch order. An item the user
    /// cancelled in the meantime is never taken.
    pub async fn claim_next(&self, job_id: &str) -> Result<Option<BatchItem>> {
        let mut tx = self.db.begin_write().await?;
        let next = sqlx::query("SELECT * FROM batch_import_items WHERE job_id=? AND status='pending' ORDER BY position LIMIT 1")
            .bind(job_id)
            .fetch_optional(&mut *tx)
            .await
            ?
            .as_ref()
            .map(parse)
            .transpose()?;
        let Some(mut item) = next else {
            tx.commit().await?;
            return Ok(None);
        };
        sqlx::query(
            "UPDATE batch_import_items SET status='processing' WHERE id=? AND status='pending'",
        )
        .bind(&item.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        item.state = ItemState::Processing;
        Ok(Some(item))
    }

    /// Records how an item went.
    pub async fn finish(
        &self,
        item_id: &str,
        state: ItemState,
        document_id: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE batch_import_items SET status=?, document_id=coalesce(?,document_id), error_message=?, processed_at=? WHERE id=?")
            .bind(state.as_str())
            .bind(document_id)
            .bind(error_message)
            .bind(now())
            .bind(item_id)
            .execute(&mut *tx)
            .await
            ?;
        tx.commit().await?;
        Ok(())
    }

    /// Puts back an item whose work stopped part-way: pending when the job
    /// resumes later, cancelled when the user cancelled it.
    pub async fn release(&self, item_id: &str, state: ItemState) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE batch_import_items SET status=? WHERE id=? AND status='processing'")
            .bind(state.as_str())
            .bind(item_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Cancels every item that has not finished, including the one in flight:
    /// a worker that still finishes it records how it actually went.
    pub async fn cancel_unfinished_in(tx: &mut WriteTx, job_id: &str) -> Result<usize> {
        let cancelled = sqlx::query("UPDATE batch_import_items SET status='cancelled', processed_at=? WHERE job_id=? AND status IN ('pending','processing')")
            .bind(now())
            .bind(job_id)
            .execute(&mut **tx)
            .await
            ?
            .rows_affected();
        Ok(usize::try_from(cancelled).unwrap_or(usize::MAX))
    }

    /// Hands a job's items to its retry.
    pub async fn move_to_in(tx: &mut WriteTx, from_job: &str, to_job: &str) -> Result<()> {
        sqlx::query("UPDATE batch_import_items SET job_id=? WHERE job_id=?")
            .bind(to_job)
            .bind(from_job)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// Queues failed items again: all of them, or the one `item_id` names,
    /// optionally pointed at a replacement target. Returns how many.
    pub async fn requeue_failed_in(
        tx: &mut WriteTx,
        job_id: &str,
        item_id: Option<&str>,
        replacement: Option<&str>,
    ) -> Result<usize> {
        let requeued = sqlx::query("UPDATE batch_import_items SET status='pending', target=coalesce(?,target), error_message=NULL, processed_at=NULL WHERE job_id=? AND status='failed' AND (? IS NULL OR id=?)")
            .bind(replacement)
            .bind(job_id)
            .bind(item_id)
            .bind(item_id)
            .execute(&mut **tx)
            .await
            ?
            .rows_affected();
        Ok(usize::try_from(requeued).unwrap_or(usize::MAX))
    }
}
