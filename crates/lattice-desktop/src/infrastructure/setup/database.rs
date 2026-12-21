use crate::infrastructure::persistence::database as db;
use lattice_core::shared::error::{AppError, Result};
use std::path::PathBuf;

pub async fn setup_database(db_path: PathBuf) -> Result<db::DatabaseConnection> {
    let conn = db::DatabaseConnection::new(db_path.clone())
        .await
        .map_err(|e| {
            AppError::Database(format!(
                "Failed to create database connection at {:?}.\n\n\
                              Possible causes:\n\
                              - Database file is locked by another process\n\
                              - Missing write permissions\n\
                              - Corrupted database file\n\n\
                              Suggested actions:\n\
                              - Close other instances of the application\n\
                              - Check folder permissions\n\
                              - Delete lattice.db if corrupted (WARNING: loses data)\n\n\
                              Error: {}",
                db_path, e
            ))
        })?;

    db::initialize_database(conn.database())
        .await
        .map_err(|e| {
            AppError::Migration(format!(
                "Failed to initialize database schema.\n\n\
                              Possible causes:\n\
                              - Corrupted database file\n\
                              - Insufficient disk space (need ~100MB free)\n\
                              - Database version mismatch\n\n\
                              Suggested actions:\n\
                              - Free up disk space\n\
                              - Delete lattice.db to recreate (WARNING: loses data)\n\
                              - Reinstall the application\n\n\
                              Error: {}",
                e
            ))
        })?;

    Ok(conn)
}

/// Opens an existing migrated database without running `sqlx::migrate!()`.
/// Verifies the file exists, that `_sqlx_migrations` has reached this binary's
/// latest embedded migration version, and that `hub_clients` is present so live
/// admin CLI commands never race migrations against a running `serve` or
/// desktop process.
pub async fn open_existing_database_no_migrate(db_path: PathBuf) -> Result<db::DatabaseConnection> {
    let conn = db::DatabaseConnection::open_existing_no_migrate(db_path.clone()).await?;
    let expected_version = db::migrate::latest_embedded_migration_version();
    let mut read = conn.database().begin_read().await?;
    let has_migrations_table: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations' LIMIT 1",
    )
    .fetch_optional(&mut *read)
    .await
    .map_err(|e| AppError::Database(format!("Failed to inspect migration metadata: {e}")))?;
    let applied_version: Option<i64> = if has_migrations_table.is_some() {
        sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations WHERE success = 1")
            .fetch_one(&mut *read)
            .await
            .map_err(|e| AppError::Database(format!("Failed to read schema version: {e}")))?
    } else {
        None
    };
    let has_hub_clients: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'hub_clients' LIMIT 1",
    )
    .fetch_optional(&mut *read)
    .await
    .map_err(|e| AppError::Database(format!("Failed to verify hub schema: {e}")))?;
    read.commit().await?;
    if let Some(expected) = expected_version {
        match applied_version {
            Some(current) if current >= expected => {}
            Some(current) => {
                return Err(AppError::Migration(format!(
                    "Database schema version {current} in {} is behind binary migration {expected}; \
                     stop the running server or run `lattice-hub serve` to migrate.",
                    db_path.display()
                )));
            }
            None => {
                return Err(AppError::Migration(format!(
                    "Database {} has no applied migrations (expected version {expected}); \
                     stop the running server or run `lattice-hub serve` to migrate.",
                    db_path.display()
                )));
            }
        }
    }
    if has_hub_clients.is_none() {
        return Err(AppError::Migration(format!(
            "Memory Hub schema (`hub_clients`) is missing in {}. Start `lattice-hub serve` or Lattice once to apply migrations.",
            db_path.display()
        )));
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_database_error_messages() {
        let db_path = PathBuf::from("/test/lattice.db");
        let err = format!(
            "Failed to create database connection at {:?}.\n\n\
                          Possible causes:\n\
                          - Database file is locked by another process\n\
                          - Missing write permissions\n\
                          - Corrupted database file\n\n\
                          Suggested actions:\n\
                          - Close other instances of the application\n\
                          - Check folder permissions\n\
                          - Delete lattice.db if corrupted (WARNING: loses data)\n\n\
                          Error: test error",
            db_path
        );

        assert!(err.contains("Database file is locked"));
        assert!(err.contains("Close other instances"));
        assert!(err.contains("/test/lattice.db"));
    }
}
