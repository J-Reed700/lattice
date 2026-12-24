//! Port over the shared `file_intents` journal so snapshot and chat-image
//! sweeps share the process-wide `run_id` and `file_intents` persistence owned
//! by the host application.

use async_trait::async_trait;
use lattice_core::shared::error::Result;

/// Store name for frozen web snapshots in `file_intents.store`.
pub const WEB_SNAPSHOT_STORE: &str = "web_snapshot";

/// Store name for chat images in `file_intents.store`.
pub const CHAT_IMAGE_STORE: &str = "chat_image";

/// One pending `file_intents` row returned for sweep reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIntentRecord {
    pub id: i64,
    pub name: String,
}

/// SQL recording a release of `name` for every row `from` selects, for a
/// caller's own transaction. Bind `journal.run_id()` first, then `from`'s
/// parameters.
pub fn record_releases_sql(store: &str, name: &str, from: &str) -> String {
    format!(
        "INSERT INTO file_intents (store, kind, name, run_id) \
         SELECT '{store}', 'release', {name}, ? FROM {from}"
    )
}

/// Persisted `file_intents` journal used by web-snapshot and chat-image sweeps.
#[async_trait]
pub trait FileIntentJournal: Send + Sync {
    /// This process's single `file_intents.run_id`.
    fn run_id(&self) -> &str;

    /// Pending intent rows for `store`.
    async fn pending(&self, store: &str) -> Result<Vec<FileIntentRecord>>;

    /// Delete intent rows by primary key.
    async fn forget(&self, ids: &[i64]) -> Result<()>;

    /// Delete `release` intent rows for `store` matching `names`.
    async fn forget_releases(&self, store: &str, names: &[String]) -> Result<()>;
}

#[cfg(any(test, feature = "test-support"))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
pub mod testing {
    use super::*;
    use lattice_core::shared::persistence::Database;

    /// Minimal SQLite-backed [`FileIntentJournal`] for `lattice-web` unit tests.
    #[derive(Debug, Clone)]
    pub struct SqliteFileIntentJournal {
        db: Database,
        run_id: String,
    }

    impl SqliteFileIntentJournal {
        pub fn new(db: Database) -> Self {
            Self {
                db,
                run_id: uuid::Uuid::new_v4().to_string(),
            }
        }
    }

    #[async_trait]
    impl FileIntentJournal for SqliteFileIntentJournal {
        fn run_id(&self) -> &str {
            &self.run_id
        }

        async fn pending(&self, store: &str) -> Result<Vec<FileIntentRecord>> {
            let mut read = self.db.begin_read().await?;
            let rows: Vec<(i64, String)> =
                sqlx::query_as("SELECT id, name FROM file_intents WHERE store = ? ORDER BY id ASC")
                    .bind(store)
                    .fetch_all(&mut *read)
                    .await?;
            read.commit().await?;
            Ok(rows
                .into_iter()
                .map(|(id, name)| FileIntentRecord { id, name })
                .collect())
        }

        async fn forget(&self, ids: &[i64]) -> Result<()> {
            if ids.is_empty() {
                return Ok(());
            }
            let placeholders = vec!["?"; ids.len()].join(", ");
            let sql = format!("DELETE FROM file_intents WHERE id IN ({placeholders})");
            let mut tx = self.db.begin_write().await?;
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()));
            for id in ids {
                query = query.bind(id);
            }
            query.execute(&mut *tx).await?;
            tx.commit().await?;
            Ok(())
        }

        async fn forget_releases(&self, store: &str, names: &[String]) -> Result<()> {
            if names.is_empty() {
                return Ok(());
            }
            let placeholders = vec!["?"; names.len()].join(", ");
            let sql = format!(
                "DELETE FROM file_intents WHERE store = ? AND kind = 'release' AND name IN ({placeholders})"
            );
            let mut tx = self.db.begin_write().await?;
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.as_str())).bind(store);
            for name in names {
                query = query.bind(name);
            }
            query.execute(&mut *tx).await?;
            tx.commit().await?;
            Ok(())
        }
    }
}
