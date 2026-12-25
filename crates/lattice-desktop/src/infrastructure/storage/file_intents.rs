//! Desktop-only file-path wrapper around [`lattice_store::file_intents`].

use std::path::Path;

use lattice_core::shared::error::Result;

use crate::infrastructure::persistence::database::open_to_change;

pub use lattice_store::file_intents::*;

/// Drop every record in the database file at `path`, which a restore is about
/// to put in place: they describe what another process meant to do to files
/// that the database being replaced may since have claimed again. A database
/// from before the table existed has none.
pub async fn forget_all_in(path: &Path) -> Result<()> {
    let db = open_to_change(path).await?;
    let outcome = forget_all(&db).await;
    db.close().await;
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::shared::persistence::Database;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    #[tokio::test]
    async fn a_database_file_loses_its_records_and_one_without_the_table_is_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("restored.db");
        lattice_core::shared::testing::sqlite::write_migrated(&path)
            .await
            .unwrap();
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .connect_with(options)
            .await
            .unwrap();
        FileIntents::new(Database::new(pool.clone()))
            .record(FileStore::ChatImage, IntentKind::Release, "x.png")
            .await
            .unwrap();
        pool.close().await;

        forget_all_in(&path).await.unwrap();

        let pool = SqlitePoolOptions::new()
            .connect_with(SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap();
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM file_intents")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
        pool.close().await;

        let bare = dir.path().join("older.db");
        let pool = SqlitePoolOptions::new()
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&bare)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
        sqlx::query("CREATE TABLE documents (id TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        forget_all_in(&bare).await.unwrap();
    }
}
