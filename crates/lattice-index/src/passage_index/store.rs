//! The passage store: one `passages.db` per index directory.
//!
//! A document is whatever its owner keys it by (a path relative to a folder,
//! a source version), with a stamp the owner compares to decide whether to
//! read it again, the hash of what was chunked, and whether all its passages
//! are in the saved vectors file. A passage is a span of its document in the
//! owner's units and the text that is indexed. The full-text index follows
//! the passages through triggers, and a vocabulary table over it gives each
//! term's passage count.
//!
//! The schema version is recorded in `meta`. A store made in a directory
//! that has none, or one recorded under another version, starts from an
//! empty directory: passage ids restart with a new store, and a vectors file
//! left beside it would put old vectors behind new passages.

use super::chunking::NewPassage;
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};
use sqlx::pool::PoolConnection;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow};
use sqlx::{Row, Sqlite, SqliteConnection, SqlitePool};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

mod browse;
mod layout;

use layout::{
    clear_directory, file_identity, under, FileIdentity, META_VERSION, SCHEMA, SCHEMA_VERSION,
};

pub(super) use layout::db_error;
#[cfg(test)]
pub(super) use layout::remove_index_file;

pub use browse::{
    DirectoryChildRow, DirectoryPage, DocumentPage, FtsPassageHit, FtsPassagePage,
    IndexedDocumentRow,
};
pub use layout::{Counts, Document, Passage, DB_FILE, META_IDENTITY};

/// Documents and passages under `prefix`. Every passage has its document's
/// row (both are written in one transaction), so the join drops nothing.
async fn read_counts(
    connection: &mut SqliteConnection,
    prefix: &str,
) -> std::result::Result<Counts, sqlx::Error> {
    let documents = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) AS total, COALESCE(SUM(embedded), 0) AS embedded FROM index_documents
         WHERE {}",
        under("key")
    )))
    .bind(prefix)
    .fetch_one(&mut *connection)
    .await?;
    let passages = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) AS total, COALESCE(SUM(d.embedded), 0) AS embedded
         FROM passages p JOIN index_documents d ON d.key = p.document WHERE {}",
        under("p.document")
    )))
    .bind(prefix)
    .fetch_one(&mut *connection)
    .await?;
    let as_u32 = |value: i64| u32::try_from(value).unwrap_or(u32::MAX);
    Ok(Counts {
        documents_total: as_u32(documents.get("total")),
        documents_embedded: as_u32(documents.get("embedded")),
        passages_total: as_u32(passages.get("total")),
        passages_embedded: as_u32(passages.get("embedded")),
    })
}

async fn read_meta(
    connection: &mut SqliteConnection,
) -> std::result::Result<HashMap<String, String>, sqlx::Error> {
    let rows = sqlx::query("SELECT key, value FROM meta")
        .fetch_all(&mut *connection)
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.get("key"), row.get("value")))
        .collect())
}

async fn read_document_keys(
    connection: &mut SqliteConnection,
) -> std::result::Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar::<_, String>("SELECT key FROM index_documents")
        .fetch_all(connection)
        .await
}

/// Maximum cached read-only pools kept open concurrently to stay well within
/// OS file-descriptor (`RLIMIT_NOFILE`) limits.
const MAX_CACHED_RO_POOLS: usize = 32;

struct CachedRoPool {
    pool: SqlitePool,
    identity: FileIdentity,
    last_used: Instant,
}

// global-state: bounded process-wide cache of read-only passage store pools keyed by path + file identity to avoid per-page SQLx worker-thread churn
static RO_POOLS: LazyLock<Mutex<HashMap<PathBuf, CachedRoPool>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Returns a pooled read-only pool matching `(db, identity)` along with any
/// evicted/replaced pools that the async caller must `.close().await`.
fn get_or_create_ro_pool(db: &Path, identity: FileIdentity) -> (SqlitePool, Vec<SqlitePool>) {
    let now = Instant::now();
    let mut evicted = Vec::new();
    let mut pools = RO_POOLS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    if let Some(entry) = pools.get_mut(db) {
        if !entry.pool.is_closed() && entry.identity == identity {
            entry.last_used = now;
            return (entry.pool.clone(), evicted);
        }
        if let Some(stale) = pools.remove(db) {
            evicted.push(stale.pool);
        }
    }

    if pools.len() >= MAX_CACHED_RO_POOLS {
        if let Some(lru_key) = pools
            .iter()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(path, _)| path.clone())
        {
            if let Some(old) = pools.remove(&lru_key) {
                evicted.push(old.pool);
            }
        }
    }

    let options = SqliteConnectOptions::new()
        .filename(db)
        .read_only(true)
        .busy_timeout(Duration::from_secs(2));
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .min_connections(0)
        .idle_timeout(Some(Duration::from_secs(15)))
        .acquire_timeout(Duration::from_secs(5))
        .connect_lazy_with(options);

    pools.insert(
        db.to_path_buf(),
        CachedRoPool {
            pool: pool.clone(),
            identity,
            last_used: now,
        },
    );
    (pool, evicted)
}

/// Evicts and closes any cached read-only pool for `dir`'s `passages.db`.
/// Must be called before rebuilding, deleting, or closing a store directory so
/// no stale handles linger (especially on Windows).
pub async fn evict_read_only_pool(dir: &Path) {
    let db = dir.join(DB_FILE);
    let evicted = {
        let mut pools = RO_POOLS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        pools.remove(&db)
    };
    if let Some(entry) = evicted {
        entry.pool.close().await;
    }
}

/// Acquires a pooled strictly read-only connection to `dir`'s `passages.db`
/// without touching any open write pool or mutating/migrating the database.
async fn acquire_read_only(dir: &Path) -> Result<PoolConnection<Sqlite>> {
    let db = dir.join(DB_FILE);
    let Ok(meta) = tokio::fs::metadata(&db).await else {
        evict_read_only_pool(dir).await;
        return Err(AppError::Database(format!(
            "Passage index: could not open {}",
            db.display()
        )));
    };
    let identity = file_identity(&meta);
    let (pool, evicted) = get_or_create_ro_pool(&db, identity);
    for old in evicted {
        old.close().await;
    }
    match pool.acquire().await {
        Ok(conn) => Ok(conn),
        Err(error) => {
            evict_read_only_pool(dir).await;
            Err(db_error("open passages.db read-only")(error))
        }
    }
}

/// Best-effort read-only acquire for metadata inspection: returns `Ok(None)`
/// when `passages.db` does not exist, `Err(())` when it exists but could not be
/// opened.
async fn try_acquire_read_only(
    dir: &Path,
) -> std::result::Result<Option<PoolConnection<Sqlite>>, ()> {
    let db = dir.join(DB_FILE);
    let meta = match tokio::fs::metadata(&db).await {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            evict_read_only_pool(dir).await;
            return Ok(None);
        }
        Err(_) => {
            evict_read_only_pool(dir).await;
            return Err(());
        }
    };
    let identity = file_identity(&meta);
    let (pool, evicted) = get_or_create_ro_pool(&db, identity);
    for old in evicted {
        old.close().await;
    }
    match pool.acquire().await {
        Ok(conn) => Ok(Some(conn)),
        Err(_) => {
            evict_read_only_pool(dir).await;
            Err(())
        }
    }
}

/// The meta of `dir`'s store, read through a pooled read-only connection; empty
/// when it has none or it is unreadable.
pub(super) async fn read_meta_of(dir: &Path) -> HashMap<String, String> {
    let db_path = dir.join(DB_FILE);
    match try_acquire_read_only(dir).await {
        Ok(Some(mut connection)) => match read_meta(&mut connection).await {
            Ok(map) => map,
            Err(error) => {
                tracing::warn!(
                    path = %db_path.display(),
                    %error,
                    "Passage index: failed to read store metadata"
                );
                HashMap::new()
            }
        },
        Ok(None) => HashMap::new(),
        Err(()) => {
            tracing::warn!(
                path = %db_path.display(),
                "Passage index: existing store could not be opened to read metadata"
            );
            HashMap::new()
        }
    }
}

/// The counts under `prefix` and the meta of `dir`'s store.
pub(super) async fn read_counts_and_meta_of(
    dir: &Path,
    prefix: &str,
) -> Result<(Counts, HashMap<String, String>)> {
    let mut connection = acquire_read_only(dir).await?;
    let meta = read_meta(&mut connection)
        .await
        .map_err(db_error("read the index"))?;
    let counts = read_counts(&mut connection, prefix)
        .await
        .map_err(db_error("read the index"))?;
    Ok((counts, meta))
}

/// The document keys `dir`'s store holds.
pub(super) async fn read_document_keys_of(dir: &Path) -> Result<Vec<String>> {
    let mut connection = acquire_read_only(dir).await?;
    read_document_keys(&mut connection)
        .await
        .map_err(db_error("read the index's documents"))
}

/// Keyset-paginated read of `index_documents` in `dir`'s store under `prefix`.
pub async fn read_documents_page_of(
    dir: &Path,
    prefix: &str,
    query_substring: Option<&str>,
    extension: Option<&str>,
    cursor: Option<&str>,
    page_size: u32,
) -> Result<DocumentPage> {
    let mut connection = acquire_read_only(dir).await?;
    browse::query_documents_page(
        &mut connection,
        prefix,
        query_substring,
        extension,
        cursor,
        page_size,
    )
    .await
    .map_err(db_error("list indexed documents"))
}

#[cfg(test)]
pub(super) async fn read_documents_page_of_with_batch_size(
    dir: &Path,
    prefix: &str,
    query_substring: Option<&str>,
    extension: Option<&str>,
    cursor: Option<&str>,
    page_size: u32,
    batch_size: usize,
) -> Result<DocumentPage> {
    let mut connection = acquire_read_only(dir).await?;
    browse::query_documents_page_with_batch_size(
        &mut connection,
        prefix,
        query_substring,
        extension,
        cursor,
        page_size,
        batch_size,
    )
    .await
    .map_err(db_error("list indexed documents"))
}

/// Two-phase keyset-paginated read of immediate child directories (`"d:<name>"`)
/// and immediate child files (`"f:<key>"`) under `prefix` in `dir`'s store.
pub async fn read_directory_page_of(
    dir: &Path,
    prefix: &str,
    cursor: Option<&str>,
    page_size: u32,
) -> Result<DirectoryPage> {
    let mut connection = acquire_read_only(dir).await?;
    browse::query_directory_page(&mut connection, prefix, cursor, page_size).await
}

/// Read-only BM25 FTS5 passage search over `dir`'s closed store under `prefix`.
pub async fn search_passages_fts_of(
    dir: &Path,
    prefix: &str,
    query: &str,
    offset: u32,
    page_size: u32,
) -> Result<FtsPassagePage> {
    let mut connection = acquire_read_only(dir).await?;
    browse::query_passages_fts(&mut connection, prefix, query, offset, page_size)
        .await
        .map_err(db_error("search indexed passages"))
}

/// Clears `dir` off the runtime, since a held file is waited for.
async fn cleared(dir: &Path) -> Result<()> {
    evict_read_only_pool(dir).await;
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || clear_directory(&dir))
        .await
        .map_err(|error| AppError::FileStorage(format!("Passage index: {error}")))?
}

async fn connect_pool(dir: &Path) -> Result<Database> {
    let options = SqliteConnectOptions::new()
        .filename(dir.join(DB_FILE))
        .create_if_missing(true)
        .busy_timeout(Duration::from_secs(5))
        .pragma("journal_mode", "WAL")
        .pragma("synchronous", "NORMAL");
    // Open the single-connection writer pool first so `journal_mode = WAL` is
    // established without racing concurrent reader connections.
    let writer_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options.clone())
        .await
        .map_err(db_error("open passages.db"))?;
    let reader_options = options.pragma("query_only", "ON");
    let reader_pool = SqlitePoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(5))
        .connect_lazy_with(reader_options);
    if let Err(error) = reader_pool.acquire().await {
        reader_pool.close().await;
        writer_pool.close().await;
        return Err(db_error("open passages.db")(error));
    }
    Ok(Database::with_writer_pool(reader_pool, writer_pool))
}

/// Whether the store in `db` holds tables of another shape than this one.
async fn other_version(db: &Database) -> Result<bool> {
    let mut tx = db.begin_read().await.map_err(db_error("read the schema"))?;
    let tables: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(db_error("read the schema"))?;
    if tables == 0 {
        return Ok(false);
    }
    let version: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key = ?")
        .bind(META_VERSION)
        .fetch_optional(&mut *tx)
        .await
        .unwrap_or(None);
    Ok(version.as_deref() != Some(SCHEMA_VERSION))
}

/// Creates the tables and records the version in one transaction, so a store
/// never has tables without the version that vouches for them.
async fn install_schema(db: &Database) -> Result<()> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("create the schema"))?;
    // Not raw_sql(..).execute(&mut *tx): that future is not Send on a connection.
    sqlx::Executor::execute(&mut *tx, sqlx::raw_sql(SCHEMA))
        .await
        .map_err(db_error("create the schema"))?;
    put_meta(&mut tx, META_VERSION, SCHEMA_VERSION)
        .await
        .map_err(db_error("write meta"))?;
    tx.commit().await.map_err(db_error("create the schema"))
}

async fn put_meta(
    tx: &mut WriteTx,
    key: &str,
    value: &str,
) -> std::result::Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

pub struct PassageStore {
    dir: PathBuf,
    db: Database,
}

impl PassageStore {
    /// Opens (creating if needed) the store in `dir`. A directory without a
    /// store, or with one of another version, is emptied first.
    pub async fn open(dir: &Path) -> Result<Self> {
        evict_read_only_pool(dir).await;
        tokio::fs::create_dir_all(dir).await.map_err(|error| {
            AppError::FileStorage(format!(
                "Passage index: could not create {}: {error}",
                dir.display()
            ))
        })?;
        if !tokio::fs::try_exists(dir.join(DB_FILE))
            .await
            .unwrap_or(false)
        {
            cleared(dir).await?;
        }
        let mut db = connect_pool(dir).await?;
        if other_version(&db).await? {
            tracing::info!(dir = %dir.display(), "Passage index: schema changed; rebuilding");
            db.close().await;
            cleared(dir).await?;
            db = connect_pool(dir).await?;
        }
        install_schema(&db).await?;
        Ok(Self {
            dir: dir.to_path_buf(),
            db,
        })
    }

    /// A store that lives in memory for as long as it is open: no directory,
    /// no vectors beside it, nothing on disk to clean up. For passages
    /// searched by text for a moment, such as a collection built from sources
    /// a caller already holds. One connection that never retires, because
    /// each connection to an in-memory database is a database of its own.
    pub async fn memory() -> Result<Self> {
        let options = SqliteConnectOptions::new().in_memory(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options)
            .await
            .map_err(db_error("open an in-memory store"))?;
        let db = Database::new(pool);
        install_schema(&db).await?;
        Ok(Self {
            dir: PathBuf::new(),
            db,
        })
    }

    /// The index directory; empty for a [`Self::memory`] store.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub async fn close(&self) {
        self.db.close().await;
        if !self.dir.as_os_str().is_empty() {
            evict_read_only_pool(&self.dir).await;
        }
    }

    pub async fn meta(&self, key: &str) -> Result<Option<String>> {
        let mut read = self.db.begin_read().await.map_err(db_error("read meta"))?;
        let value = sqlx::query_scalar::<_, String>("SELECT value FROM meta WHERE key = ?")
            .bind(key)
            .fetch_optional(&mut *read)
            .await
            .map_err(db_error("read meta"))?;
        read.commit().await.map_err(db_error("read meta"))?;
        Ok(value)
    }

    pub async fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(db_error("write meta"))?;
        put_meta(&mut tx, key, value)
            .await
            .map_err(db_error("write meta"))?;
        tx.commit().await.map_err(db_error("write meta"))
    }

    pub async fn delete_meta(&self, key: &str) -> Result<()> {
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(db_error("write meta"))?;
        sqlx::query("DELETE FROM meta WHERE key = ?")
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(db_error("write meta"))?;
        tx.commit().await.map_err(db_error("write meta"))
    }

    /// Every document under `prefix` (`""` for all), keyed by its key.
    pub async fn documents(&self, prefix: &str) -> Result<HashMap<String, Document>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("read documents"))?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT key, stamp, content_hash, embedded FROM index_documents WHERE {}",
            under("key")
        )))
        .bind(prefix)
        .fetch_all(&mut *read)
        .await
        .map_err(db_error("read documents"))?;
        read.commit().await.map_err(db_error("read documents"))?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.get::<String, _>("key"),
                    Document {
                        stamp: row.get("stamp"),
                        content_hash: row.get("content_hash"),
                        embedded: row.get::<i64, _>("embedded") != 0,
                    },
                )
            })
            .collect())
    }

    /// Keys of the documents under `prefix`: a search's scope, or what a
    /// removed folder takes with it.
    pub async fn keys_under(&self, prefix: &str) -> Result<Vec<String>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("read documents"))?;
        let keys = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT key FROM index_documents WHERE {} ORDER BY key",
            under("key")
        )))
        .bind(prefix)
        .fetch_all(&mut *read)
        .await
        .map_err(db_error("read documents"))?;
        read.commit().await.map_err(db_error("read documents"))?;
        Ok(keys)
    }

    /// Same content under a new stamp: nothing to redo.
    pub async fn touch(&self, key: &str, stamp: &str) -> Result<()> {
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(db_error("update a document"))?;
        sqlx::query("UPDATE index_documents SET stamp = ? WHERE key = ?")
            .bind(stamp)
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(db_error("update a document"))?;
        tx.commit().await.map_err(db_error("update a document"))
    }

    /// Replaces a document's passages and marks it for embedding (or done,
    /// when it has none). Returns the ids of the passages it replaced, whose
    /// vectors the caller removes.
    pub async fn replace(
        &self,
        key: &str,
        stamp: &str,
        content_hash: &str,
        passages: &[NewPassage],
    ) -> Result<Vec<i64>> {
        let mut tx = self.db.begin_write().await.map_err(db_error("begin"))?;
        let old: Vec<i64> = sqlx::query_scalar("SELECT id FROM passages WHERE document = ?")
            .bind(key)
            .fetch_all(&mut *tx)
            .await
            .map_err(db_error("read passages"))?;
        sqlx::query("DELETE FROM passages WHERE document = ?")
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(db_error("delete passages"))?;
        for passage in passages {
            sqlx::query(
                "INSERT INTO passages (document, span_start, span_end, text) VALUES (?, ?, ?, ?)",
            )
            .bind(key)
            .bind(i64::try_from(passage.start).unwrap_or(i64::MAX))
            .bind(i64::try_from(passage.end).unwrap_or(i64::MAX))
            .bind(&passage.text)
            .execute(&mut *tx)
            .await
            .map_err(db_error("insert a passage"))?;
        }
        sqlx::query(
            "INSERT INTO index_documents (key, stamp, content_hash, embedded) VALUES (?, ?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET stamp = excluded.stamp,
                 content_hash = excluded.content_hash, embedded = excluded.embedded",
        )
        .bind(key)
        .bind(stamp)
        .bind(content_hash)
        .bind(i64::from(passages.is_empty()))
        .execute(&mut *tx)
        .await
        .map_err(db_error("write a document"))?;
        tx.commit().await.map_err(db_error("commit"))?;
        Ok(old)
    }

    /// Forgets the documents at `keys`. Returns their passage ids.
    pub async fn remove(&self, keys: &[String]) -> Result<Vec<i64>> {
        let mut tx = self.db.begin_write().await.map_err(db_error("begin"))?;
        let mut removed = Vec::new();
        for key in keys {
            let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM passages WHERE document = ?")
                .bind(key)
                .fetch_all(&mut *tx)
                .await
                .map_err(db_error("read passages"))?;
            removed.extend(ids);
            sqlx::query("DELETE FROM passages WHERE document = ?")
                .bind(key)
                .execute(&mut *tx)
                .await
                .map_err(db_error("delete passages"))?;
            sqlx::query("DELETE FROM index_documents WHERE key = ?")
                .bind(key)
                .execute(&mut *tx)
                .await
                .map_err(db_error("delete a document"))?;
        }
        tx.commit().await.map_err(db_error("commit"))?;
        Ok(removed)
    }

    /// Documents under `prefix` whose passages are not all in the vectors
    /// file yet, in key order.
    pub async fn pending(&self, prefix: &str) -> Result<Vec<String>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("read pending documents"))?;
        let keys = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT key FROM index_documents WHERE embedded = 0 AND {} ORDER BY key",
            under("key")
        )))
        .bind(prefix)
        .fetch_all(&mut *read)
        .await
        .map_err(db_error("read pending documents"))?;
        read.commit()
            .await
            .map_err(db_error("read pending documents"))?;
        Ok(keys)
    }

    /// A document's passages in span order.
    pub async fn passages_of(&self, key: &str) -> Result<Vec<Passage>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("read passages"))?;
        let rows = sqlx::query(
            "SELECT id, document, span_start, span_end, text FROM passages
             WHERE document = ? ORDER BY span_start, id",
        )
        .bind(key)
        .fetch_all(&mut *read)
        .await
        .map_err(db_error("read passages"))?;
        read.commit().await.map_err(db_error("read passages"))?;
        Ok(rows.into_iter().map(passage).collect())
    }

    /// Passages for a batch of document keys, grouped by document key in span order.
    pub async fn passages_for_documents(
        &self,
        keys: &[String],
    ) -> Result<HashMap<String, Vec<Passage>>> {
        if keys.is_empty() {
            return Ok(HashMap::new());
        }
        let keys_json = serde_json::to_string(keys)?;
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("read passages"))?;
        let rows = sqlx::query(
            "SELECT id, document, span_start, span_end, text FROM passages
             WHERE document IN (SELECT value FROM json_each(?))
             ORDER BY document, span_start, id",
        )
        .bind(keys_json)
        .fetch_all(&mut *read)
        .await
        .map_err(db_error("read passages"))?;
        read.commit().await.map_err(db_error("read passages"))?;
        let mut by_doc: HashMap<String, Vec<Passage>> = HashMap::with_capacity(keys.len());
        for row in rows {
            let p = passage(row);
            by_doc.entry(p.document.clone()).or_default().push(p);
        }
        Ok(by_doc)
    }

    /// The passages with these ids that still exist, in no particular order.
    pub async fn by_ids(&self, ids: &[i64]) -> Result<Vec<Passage>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids = serde_json::to_string(ids)?;
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("read passages"))?;
        let rows = sqlx::query(
            "SELECT id, document, span_start, span_end, text FROM passages
             WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(ids)
        .fetch_all(&mut *read)
        .await
        .map_err(db_error("read passages"))?;
        read.commit().await.map_err(db_error("read passages"))?;
        Ok(rows.into_iter().map(passage).collect())
    }

    /// Their passages are in the saved vectors file.
    pub async fn mark_embedded(&self, keys: &[String]) -> Result<()> {
        let mut tx = self.db.begin_write().await.map_err(db_error("begin"))?;
        for key in keys {
            sqlx::query("UPDATE index_documents SET embedded = 1 WHERE key = ?")
                .bind(key)
                .execute(&mut *tx)
                .await
                .map_err(db_error("mark a document embedded"))?;
        }
        tx.commit().await.map_err(db_error("commit"))
    }

    /// The vectors are gone (a new embedding model): every document with
    /// passages is embedded again. Passages and hashes stay.
    pub async fn reset_embedded(&self) -> Result<()> {
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(db_error("reset embedded flags"))?;
        sqlx::query(
            "UPDATE index_documents SET embedded = 0
             WHERE key IN (SELECT DISTINCT document FROM passages)",
        )
        .execute(&mut *tx)
        .await
        .map_err(db_error("reset embedded flags"))?;
        tx.commit().await.map_err(db_error("reset embedded flags"))
    }

    /// Passage ids for an FTS5 `MATCH` expression, best `bm25` first, with
    /// their `bm25` (lower is better), confined to the documents in `scope`
    /// when one is given.
    pub async fn full_text(
        &self,
        expression: &str,
        scope: Option<&HashSet<String>>,
        limit: usize,
    ) -> Result<Vec<(i64, f64)>> {
        let scope = scope.map(serde_json::to_string).transpose()?;
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("search the full-text index"))?;
        let rows = sqlx::query(
            "SELECT p.id AS id, bm25(passages_fts) AS score
             FROM passages_fts JOIN passages p ON p.id = passages_fts.rowid
             WHERE passages_fts MATCH ?1
               AND (?2 IS NULL OR p.document IN (SELECT value FROM json_each(?2)))
             ORDER BY score, p.id LIMIT ?3",
        )
        .bind(expression)
        .bind(scope)
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&mut *read)
        .await
        .map_err(db_error("search the full-text index"))?;
        read.commit()
            .await
            .map_err(db_error("search the full-text index"))?;
        Ok(rows
            .into_iter()
            .map(|row| (row.get("id"), row.get("score")))
            .collect())
    }

    pub async fn counts(&self, prefix: &str) -> Result<Counts> {
        let mut tx = self.db.begin_read().await.map_err(db_error("count"))?;
        let counts = read_counts(&mut tx, prefix)
            .await
            .map_err(db_error("count documents and passages"))?;
        tx.commit().await.map_err(db_error("count"))?;
        Ok(counts)
    }

    /// Whether anything under `prefix` has passages.
    pub async fn has_passages(&self, prefix: &str) -> Result<bool> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("read passages"))?;
        let exists = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
            "SELECT EXISTS (SELECT 1 FROM passages WHERE {})",
            under("document")
        )))
        .bind(prefix)
        .fetch_one(&mut *read)
        .await
        .map_err(db_error("read passages"))?;
        read.commit().await.map_err(db_error("read passages"))?;
        Ok(exists != 0)
    }

    /// How many passages hold each of `terms`, from the full-text index's
    /// vocabulary. A term is matched as the index tokenised it (lower case);
    /// one in no passage is absent from the map.
    pub async fn term_counts(&self, terms: &[String]) -> Result<HashMap<String, usize>> {
        if terms.is_empty() {
            return Ok(HashMap::new());
        }
        let terms = serde_json::to_string(terms)?;
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(db_error("read the vocabulary"))?;
        let rows = sqlx::query(
            "SELECT term, doc FROM passages_vocab WHERE term IN (SELECT value FROM json_each(?))",
        )
        .bind(terms)
        .fetch_all(&mut *read)
        .await
        .map_err(db_error("read the vocabulary"))?;
        read.commit()
            .await
            .map_err(db_error("read the vocabulary"))?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let count: i64 = row.get("doc");
                (row.get("term"), usize::try_from(count).unwrap_or(0))
            })
            .collect())
    }
}

fn passage(row: SqliteRow) -> Passage {
    let span = |column: &str| usize::try_from(row.get::<i64, _>(column)).unwrap_or(0);
    Passage {
        id: row.get("id"),
        document: row.get("document"),
        start: span("span_start"),
        end: span("span_end"),
        text: row.get("text"),
    }
}
