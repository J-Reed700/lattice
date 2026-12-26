use lattice_core::shared::error::{AppError, Result, ResultExt};
use lattice_core::shared::persistence::{Database, PersistenceError};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a statement waits for a lock held outside the write queue: another program on the
/// file, the rollback of a unit dropped mid-run, the optimize a connection runs when it opens.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a unit waits for a connection, which units hold only while they run.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

/// Readers run side by side in WAL mode and each connection keeps its own page cache, so this
/// bounds memory.
const READER_MAX_CONNECTIONS: u32 = 8;

/// Writers serialize through a dedicated single-connection pool so reading spikes
/// never starve write transactions.
const WRITER_MAX_CONNECTIONS: u32 = 1;

/// One connection stays open so the first unit after a quiet spell does not pay for opening it.
const MIN_CONNECTIONS: u32 = 1;

/// An idle connection closes and gives back its cache.
const IDLE_TIMEOUT: Duration = Duration::from_secs(600);

/// A connection is replaced so the optimize at open runs again in a long session.
const MAX_LIFETIME: Duration = Duration::from_secs(1800);

/// The rows ANALYZE reads per index when optimize refreshes statistics, SQLite's recommended
/// bound, which keeps it short on a large library.
const ANALYSIS_LIMIT: u32 = 400;

pub struct DatabaseConnection {
    database: Database,
    /// Where a corrupt database was moved before a fresh one was created, when
    /// that happened on this open. The user otherwise sees only an empty
    /// library; this is what lets the app say why.
    recovered_from: Option<PathBuf>,
}

/// Tracing target of the corruption-recovery event, stable so the log viewer
/// and support can find it.
pub const DB_RECOVERY_TARGET: &str = "lattice::db_recovery";

/// Rename `db_path` to `backup_path`, moving its `-wal`, `-shm`, and `-journal`
/// sidecars FIRST (and rolling back any already-moved files on error).
///
/// Moving sidecars before `db_path` guarantees that a locked `-wal` (e.g. a
/// Windows lock timeout or mid-recovery crash) can never leave `db_path`
/// absent next to an orphaned corrupt WAL that SQLite would replay into a
/// freshly created database on the next launch.
async fn move_database_aside(db_path: &Path, backup_path: &Path) -> std::io::Result<()> {
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for suffix in ["-wal", "-shm", "-journal"] {
        let from = sidecar_path(db_path, suffix);
        let to = sidecar_path(backup_path, suffix);
        match rename_after_sqlite_close(&from, &to).await {
            Ok(()) => moved.push((from, to)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                rollback_renamed_files(&moved).await;
                return Err(e);
            }
        }
    }
    if let Err(e) = rename_after_sqlite_close(db_path, backup_path).await {
        rollback_renamed_files(&moved).await;
        return Err(e);
    }
    Ok(())
}

async fn rollback_renamed_files(moved: &[(PathBuf, PathBuf)]) {
    for (original, backup) in moved.iter().rev() {
        if let Err(err) = rename_after_sqlite_close(backup, original).await {
            tracing::warn!(
                from = %backup.display(),
                to = %original.display(),
                error = %err,
                "Failed to roll back moved database sidecar after recovery failure"
            );
        }
    }
}

async fn rename_after_sqlite_close(from: &Path, to: &Path) -> std::io::Result<()> {
    // SQLx drops a connection whose initialization PRAGMAs fail, but SQLite's
    // worker closes its file handle asynchronously. Windows cannot rename the
    // file until that handle is closed. Retry only sharing/lock violations;
    // permission and other filesystem errors must still be reported.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut delay = Duration::from_millis(20);
    loop {
        match std::fs::rename(from, to) {
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(32 | 33))
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep_until((tokio::time::Instant::now() + delay).min(deadline)).await;
                delay = (delay * 2).min(Duration::from_millis(250));
            }
            result => return result,
        }
    }
}

/// `lattice.db` + `-wal` → `lattice.db-wal`, SQLite's own naming.
fn sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut name = db_path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

impl DatabaseConnection {
    pub async fn new(db_path: PathBuf) -> Result<Self> {
        // Connect with corruption detection and automatic recovery.
        let (reader_pool, writer_pool, recovered_from) =
            Self::create_pools_with_corruption_recovery(&db_path).await?;
        let database = Database::with_writer_pool(reader_pool, writer_pool);

        let mut read = database
            .begin_read()
            .await
            .context("Failed to check foreign key status")?;
        let fk_enabled: (i32,) = sqlx::query_as("PRAGMA foreign_keys")
            .fetch_one(&mut *read)
            .await
            .context("Failed to check foreign key status")?;
        read.commit()
            .await
            .context("Failed to check foreign key status")?;

        if fk_enabled.0 != 1 {
            return Err(AppError::Database(
                "Failed to enable foreign key constraints".to_string(),
            ));
        }

        Ok(Self {
            database,
            recovered_from,
        })
    }

    /// Opens an existing SQLite database without creating it, without running
    /// corruption move-aside recovery, and without executing migrations.
    /// Used by live CLI admin commands so they never race schema migrations
    /// against a running `lattice-hub serve` or desktop instance.
    pub async fn open_existing_no_migrate(db_path: PathBuf) -> Result<Self> {
        if !db_path.is_file() {
            return Err(AppError::NotFound(format!(
                "Database file not found at {}. Start `lattice-hub serve` or Lattice once first.",
                db_path.display()
            )));
        }
        let connect_options = SqliteConnectOptions::new()
            .filename(&db_path)
            .create_if_missing(false)
            .busy_timeout(BUSY_TIMEOUT)
            .pragma("foreign_keys", "ON")
            .pragma("journal_mode", "WAL")
            .pragma("synchronous", "NORMAL")
            .pragma("cache_size", "-20000")
            .pragma("temp_store", "MEMORY")
            .pragma("mmap_size", "268435456")
            .analysis_limit(ANALYSIS_LIMIT)
            .optimize_on_close(false, None);

        let (reader_pool, writer_pool) =
            Self::open_pools_once(&connect_options).await.map_err(|e| {
                AppError::Database(format!(
                    "Failed to open existing database at {}: {e}",
                    db_path.display()
                ))
            })?;
        let database = Database::with_writer_pool(reader_pool, writer_pool);
        Ok(Self {
            database,
            recovered_from: None,
        })
    }

    /// The corrupt database moved aside on this open, if any.
    pub fn recovered_from(&self) -> Option<&Path> {
        self.recovered_from.as_deref()
    }

    /// Create SQLite pool with automatic corruption recovery
    ///
    /// Recovery Strategy:
    /// 1. Attempt to connect to database
    /// 2. If connection fails due to corruption:
    ///    - Rename lattice.db to lattice.db.corrupted-{timestamp}.bak
    ///    - Retry connection (creates fresh DB via create_if_missing)
    /// 3. If corruption detected during pragma check:
    ///    - Same recovery procedure
    ///
    /// This prevents the "hundreds of errors" scenario where a corrupted
    /// database causes infinite boot loops.
    async fn create_pools_with_corruption_recovery(
        db_path: &PathBuf,
    ) -> Result<(SqlitePool, SqlitePool, Option<PathBuf>)> {
        let connect_options = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .busy_timeout(BUSY_TIMEOUT)
            .pragma("foreign_keys", "ON") // Enable foreign keys
            .pragma("journal_mode", "WAL") // Write-ahead logging for better concurrency
            .pragma("synchronous", "NORMAL") // Balance between safety and speed
            .pragma("cache_size", "-20000") // 20MB cache
            .pragma("temp_store", "MEMORY") // Use memory for temp tables
            .pragma("mmap_size", "268435456") // 256MB mapped database cache
            .analysis_limit(ANALYSIS_LIMIT)
            .optimize_on_close(false, None);

        match Self::open_pools_once(&connect_options).await {
            Ok((reader_pool, writer_pool)) => Ok((reader_pool, writer_pool, None)),
            Err(e) => {
                let error_msg = e.to_string();

                // Detect corruption errors
                let is_corrupt = error_msg.contains("corrupt")
                    || error_msg.contains("database disk image is malformed")
                    || error_msg.contains("SQLITE_CORRUPT")
                    || error_msg.contains("file is not a database");

                if is_corrupt && db_path.exists() {
                    tracing::error!("Database corruption detected: {}", error_msg);
                    tracing::warn!("Attempting automatic recovery...");

                    let timestamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
                    let backup_path =
                        db_path.with_extension(format!("corrupted-{}.bak", timestamp));

                    // Move corrupted database to backup
                    match move_database_aside(db_path, &backup_path).await {
                        Ok(()) => {
                            tracing::warn!(
                                target: DB_RECOVERY_TARGET,
                                moved_to = %backup_path.display(),
                                error = %error_msg,
                                "Corrupt database moved aside; starting with an empty one"
                            );
                            tracing::info!("Creating fresh database at: {}", db_path.display());

                            let (fresh_reader, fresh_writer) =
                                Self::open_pools_once(&connect_options).await.context(
                                    "Failed to create fresh database after corruption recovery",
                                )?;
                            Ok((fresh_reader, fresh_writer, Some(backup_path)))
                        }
                        Err(rename_err) => {
                            tracing::error!("Failed to move corrupted database: {}", rename_err);
                            Err(AppError::Database(format!(
                                "Database is corrupted and its files could not be moved aside. \
                                 Close other applications using {} and retry. \
                                 Recovery error: {}. \
                                 Original error: {}",
                                db_path.display(),
                                rename_err,
                                error_msg
                            )))
                        }
                    }
                } else {
                    // Not a corruption error, propagate original error
                    Err(AppError::Database(error_msg))
                }
            }
        }
    }

    async fn open_pools_once(
        connect_options: &SqliteConnectOptions,
    ) -> std::result::Result<(SqlitePool, SqlitePool), sqlx::Error> {
        // Open the single-connection writer pool first so `journal_mode = WAL`
        // is established without racing concurrent reader connections. Only the
        // writer runs `PRAGMA optimize` on open/close; reader connections have
        // `query_only = ON`, where `PRAGMA optimize` fails with SQLITE_READONLY
        // and would abort `SqliteConnection::close()` before worker shutdown.
        let writer_options = connect_options
            .clone()
            .pragma("optimize", "0x10002")
            .optimize_on_close(true, Some(ANALYSIS_LIMIT));
        let writer_pool = writer_pool_options().connect_with(writer_options).await?;
        let reader_options = connect_options
            .clone()
            .pragma("query_only", "ON")
            .optimize_on_close(false, None);
        let reader_pool = reader_pool_options().connect_lazy_with(reader_options);
        if let Err(error) = reader_pool.acquire().await {
            reader_pool.close().await;
            writer_pool.close().await;
            return Err(error);
        }
        Ok((reader_pool, writer_pool))
    }

    pub fn database(&self) -> &Database {
        &self.database
    }

    pub async fn close(self) -> Result<()> {
        self.database.close().await;
        Ok(())
    }
}

fn reader_pool_options() -> SqlitePoolOptions {
    SqlitePoolOptions::new()
        .max_connections(READER_MAX_CONNECTIONS)
        .min_connections(MIN_CONNECTIONS)
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .idle_timeout(IDLE_TIMEOUT)
        .max_lifetime(MAX_LIFETIME)
}

fn writer_pool_options() -> SqlitePoolOptions {
    SqlitePoolOptions::new()
        .max_connections(WRITER_MAX_CONNECTIONS)
        .min_connections(MIN_CONNECTIONS)
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .idle_timeout(IDLE_TIMEOUT)
        .max_lifetime(MAX_LIFETIME)
}

/// Opens a database file other than the live one only to read it: read-only, with a rollback
/// journal so no -wal/-shm appears beside a file that may sit on read-only or synced storage.
pub async fn open_to_read(path: &Path) -> Result<Database, PersistenceError> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .create_if_missing(false)
        .journal_mode(SqliteJournalMode::Delete)
        .foreign_keys(false);
    open_single_connection(options).await
}

/// Opens an existing database file other than the live one to change it (a snapshot copy, a
/// restore candidate): rollback journal, foreign keys off.
pub async fn open_to_change(path: &Path) -> Result<Database, PersistenceError> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .journal_mode(SqliteJournalMode::Delete)
        .foreign_keys(false);
    open_single_connection(options).await
}

async fn open_single_connection(
    options: SqliteConnectOptions,
) -> Result<Database, PersistenceError> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    Ok(Database::new(pool))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_backed_pool_applies_connection_pragmas_and_closes_with_a_clone() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("settings.db");
        let connection = DatabaseConnection::new(db).await.unwrap();
        let database = connection.database().clone();

        // Holding two connections at once verifies these settings are applied
        // to every SQLite connection, rather than one arbitrary pooled handle.
        let mut first = database.begin_read().await.unwrap();
        let mut second = database.begin_read().await.unwrap();
        for conn in [&mut *first, &mut *second] {
            assert_eq!(
                sqlx::query_scalar::<_, i64>("PRAGMA foreign_keys")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(
                sqlx::query_scalar::<_, String>("PRAGMA journal_mode")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap()
                    .to_lowercase(),
                "wal"
            );
            assert_eq!(
                sqlx::query_scalar::<_, i64>("PRAGMA synchronous")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(
                sqlx::query_scalar::<_, i64>("PRAGMA cache_size")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap(),
                -20_000
            );
            assert_eq!(
                sqlx::query_scalar::<_, i64>("PRAGMA temp_store")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap(),
                2
            );
            assert_eq!(
                sqlx::query_scalar::<_, i64>("PRAGMA mmap_size")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap(),
                268_435_456
            );
            assert_eq!(
                sqlx::query_scalar::<_, i64>("PRAGMA query_only")
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap(),
                1
            );
        }
        drop((first, second));

        let mut writer = database.begin_write().await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("PRAGMA query_only")
                .fetch_one(&mut *writer)
                .await
                .unwrap(),
            0
        );
        writer.commit().await.unwrap();

        connection.close().await.unwrap();
        assert!(database.begin_read().await.is_err());
    }

    #[tokio::test]
    async fn each_connection_bounds_its_analysis() {
        let dir = tempfile::tempdir().unwrap();
        let connection = DatabaseConnection::new(dir.path().join("lattice.db"))
            .await
            .unwrap();

        let mut read = connection.database().begin_read().await.unwrap();
        let limit: i64 = sqlx::query_scalar("PRAGMA analysis_limit")
            .fetch_one(&mut *read)
            .await
            .unwrap();
        drop(read);

        assert_eq!(limit, i64::from(ANALYSIS_LIMIT));
        assert_eq!(limit, 400);
        connection.close().await.unwrap();
    }

    #[tokio::test]
    async fn a_stale_wal_and_shm_move_with_the_corrupt_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("lattice.db");
        let backup = dir.path().join("lattice.corrupted-20260925_000000.bak");
        std::fs::write(&db, b"not a database").unwrap();
        std::fs::write(sidecar_path(&db, "-wal"), b"stale frames").unwrap();
        std::fs::write(sidecar_path(&db, "-shm"), b"stale index").unwrap();

        move_database_aside(&db, &backup).await.unwrap();

        assert!(!db.exists());
        assert!(
            !sidecar_path(&db, "-wal").exists(),
            "stale WAL left beside the new DB"
        );
        assert!(!sidecar_path(&db, "-shm").exists());
        assert_eq!(std::fs::read(&backup).unwrap(), b"not a database");
        assert_eq!(
            std::fs::read(sidecar_path(&backup, "-wal")).unwrap(),
            b"stale frames"
        );
        assert_eq!(
            std::fs::read(sidecar_path(&backup, "-shm")).unwrap(),
            b"stale index"
        );
    }

    #[tokio::test]
    async fn a_database_without_a_wal_moves_alone() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("lattice.db");
        let backup = dir.path().join("lattice.bak");
        std::fs::write(&db, b"x").unwrap();

        move_database_aside(&db, &backup).await.unwrap();
        assert!(backup.exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_locked_wal_waits_for_close_without_moving_the_database_twice() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("lattice.db");
        let backup = dir.path().join("lattice.bak");
        let wal = sidecar_path(&db, "-wal");
        std::fs::write(&db, b"corrupt database").unwrap();
        std::fs::write(&wal, b"stale frames").unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&wal)
            .unwrap();

        let mut moving = Box::pin(move_database_aside(&db, &backup));
        assert!(futures::poll!(moving.as_mut()).is_pending());
        // Sidecars move BEFORE the main DB so a locked WAL never orphans itself
        // beside a missing DB file.
        assert!(db.exists());
        assert!(!backup.exists());
        drop(lock);
        moving.await.unwrap();

        assert_eq!(std::fs::read(&backup).unwrap(), b"corrupt database");
        assert_eq!(
            std::fs::read(sidecar_path(&backup, "-wal")).unwrap(),
            b"stale frames"
        );
        assert!(!wal.exists());
    }

    #[tokio::test]
    async fn rollback_journal_moves_and_sidecar_failure_rolls_back_without_orphaning_wal() {
        // 1. `-journal` moves alongside `-wal` and `-shm`.
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("lattice.db");
        let backup = dir.path().join("lattice.corrupted.bak");
        std::fs::write(&db, b"corrupt").unwrap();
        std::fs::write(sidecar_path(&db, "-journal"), b"rollback journal").unwrap();

        move_database_aside(&db, &backup).await.unwrap();
        assert!(!db.exists());
        assert!(!sidecar_path(&db, "-journal").exists());
        assert_eq!(
            std::fs::read(sidecar_path(&backup, "-journal")).unwrap(),
            b"rollback journal"
        );

        // 2. If moving `-shm` fails (e.g. destination is a non-empty directory),
        //    already-moved `-wal` is rolled back and `db` stays untouched so no
        //    corrupt sidecar can ever be orphaned beside a fresh database.
        let dir2 = tempfile::tempdir().unwrap();
        let db2 = dir2.path().join("lattice.db");
        let backup2 = dir2.path().join("lattice.corrupted.bak");
        std::fs::write(&db2, b"corrupt-db").unwrap();
        std::fs::write(sidecar_path(&db2, "-wal"), b"corrupt-wal").unwrap();
        std::fs::write(sidecar_path(&db2, "-shm"), b"corrupt-shm").unwrap();
        let blocking_dir = sidecar_path(&backup2, "-shm");
        std::fs::create_dir_all(&blocking_dir).unwrap();
        std::fs::write(blocking_dir.join("blocker"), b"x").unwrap();

        assert!(move_database_aside(&db2, &backup2).await.is_err());
        assert!(
            db2.exists(),
            "db_path must remain in place when sidecar rename fails"
        );
        assert!(
            !backup2.exists(),
            "backup_path must not be created when sidecar rename fails"
        );
        assert_eq!(
            std::fs::read(sidecar_path(&db2, "-wal")).unwrap(),
            b"corrupt-wal",
            "already-moved -wal must be rolled back on subsequent sidecar failure"
        );
        assert!(!sidecar_path(&backup2, "-wal").exists());
    }

    #[tokio::test]
    async fn memory_attributes_are_found_by_scope_through_an_index() {
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .unwrap();

        let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
            "EXPLAIN QUERY PLAN SELECT item_id FROM conversation_memory_attributes WHERE scope_kind = 'space' AND scope_key = ?",
        )
        .bind("space-1")
        .fetch_all(&pool)
        .await
        .unwrap();
        let detail: Vec<&str> = plan.iter().map(|row| row.3.as_str()).collect();
        assert!(
            detail
                .iter()
                .any(|d| d.contains("idx_memory_attributes_scope")),
            "{detail:?}"
        );
    }

    #[tokio::test]
    async fn opening_a_corrupt_file_records_where_it_was_moved() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("lattice.db");
        std::fs::write(&db, vec![0x42u8; 8192]).unwrap();
        std::fs::write(sidecar_path(&db, "-wal"), b"stale frames").unwrap();

        let connection = DatabaseConnection::new(db.clone()).await.unwrap();

        let moved = connection
            .recovered_from()
            .expect("recovery recorded")
            .to_path_buf();
        assert!(moved.exists());
        // The move of `-wal`/`-shm` alongside is covered above; SQLite may
        // already have discarded a WAL it could not read when the failed open
        // closed. What matters here is that nothing was replayed into the
        // fresh file.
        let mut read = connection.database().begin_read().await.unwrap();
        let fresh: (i32,) = sqlx::query_as("PRAGMA schema_version")
            .fetch_one(&mut *read)
            .await
            .unwrap();
        drop(read);
        assert_eq!(
            fresh.0, 0,
            "the database at the original path is a new, empty one"
        );
        connection.close().await.unwrap();
    }

    #[tokio::test]
    async fn populated_database_closes_readers_and_releases_file_for_rename() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("populated.db");
        let connection = DatabaseConnection::new(db.clone()).await.unwrap();

        let mut tx = connection.database().begin_write().await.unwrap();
        sqlx::query(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL); \
             CREATE INDEX idx_items_label ON items(label);",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        for i in 0..32 {
            sqlx::query("INSERT INTO items (id, label) VALUES (?, ?)")
                .bind(i)
                .bind(format!("item-{i}"))
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();

        // Exercise indexed reads across reader connections so SQLite records
        // planner-stat candidates that `PRAGMA optimize` on close would try to
        // write into `sqlite_stat1` if readers erroneously enabled optimize_on_close.
        let mut r1 = connection.database().begin_read().await.unwrap();
        let mut r2 = connection.database().begin_read().await.unwrap();
        let c1: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items WHERE label = 'item-1'")
            .fetch_one(&mut *r1)
            .await
            .unwrap();
        let c2: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items WHERE label = 'item-2'")
            .fetch_one(&mut *r2)
            .await
            .unwrap();
        assert_eq!((c1, c2), (1, 1));
        r1.commit().await.unwrap();
        r2.commit().await.unwrap();

        connection.close().await.unwrap();

        let moved = dir.path().join("populated-moved.db");
        rename_after_sqlite_close(&db, &moved).await.unwrap();
        assert!(moved.exists());
    }
}
