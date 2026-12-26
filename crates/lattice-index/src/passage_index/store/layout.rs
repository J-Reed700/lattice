//! Schema, row types, directory cleanup, and file-identity helpers for the
//! passage store. Contains no SQLite pool or connection openers.

use lattice_core::shared::persistence::{PersistenceError, PersistenceErrorKind};
use lattice_core::shared::{AppError, Result};
use std::path::Path;

pub const DB_FILE: &str = "passages.db";
/// The tables' shape. A store recorded under another version is rebuilt.
pub(super) const SCHEMA_VERSION: &str = "2";
pub(super) const META_VERSION: &str = "version";
/// The embedding identity the vectors file beside the store was made with;
/// `vectors` reads and writes it.
pub const META_IDENTITY: &str = "identity";

/// `AUTOINCREMENT` so a passage id is never handed out twice: the vectors
/// file is saved in batches, and an id reused after a crash would put a new
/// passage behind an old passage's vector. `span_start`/`span_end` are the
/// owner's units; the store never reads them.
pub(super) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS index_documents (
    key TEXT PRIMARY KEY,
    stamp TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    embedded INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS passages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    document TEXT NOT NULL,
    span_start INTEGER NOT NULL,
    span_end INTEGER NOT NULL,
    text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS passages_document ON passages(document);
CREATE VIRTUAL TABLE IF NOT EXISTS passages_fts USING fts5(
    text, document UNINDEXED, content='passages', content_rowid='id',
    tokenize="unicode61 tokenchars '_'"
);
CREATE VIRTUAL TABLE IF NOT EXISTS passages_vocab USING fts5vocab(passages_fts, 'row');
CREATE TRIGGER IF NOT EXISTS passages_ai AFTER INSERT ON passages BEGIN
    INSERT INTO passages_fts(rowid, text, document) VALUES (new.id, new.text, new.document);
END;
CREATE TRIGGER IF NOT EXISTS passages_ad AFTER DELETE ON passages BEGIN
    INSERT INTO passages_fts(passages_fts, rowid, text, document)
    VALUES ('delete', old.id, old.text, old.document);
END;
"#;

/// `column` is `?1` or sits under it as a `/`-separated key; `''` matches
/// everything.
pub(super) fn under(column: &str) -> String {
    format!("(?1 = '' OR {column} = ?1 OR substr({column}, 1, length(?1) + 1) = ?1 || '/')")
}

/// A pool that timed out is a busy store, not a broken one: the index job
/// waits and resumes from its checkpoints instead of ending as failed.
pub(in crate::passage_index) fn db_error<E: Into<PersistenceError>>(
    action: &str,
) -> impl Fn(E) -> AppError + '_ {
    move |error| {
        let error = error.into();
        match error.kind() {
            PersistenceErrorKind::Busy => AppError::DatabaseBusy(format!(
                "Passage index: busy, could not {action}; saved work is retained"
            )),
            _ => AppError::Database(format!("Passage index: failed to {action}: {error}")),
        }
    }
}

/// What the store holds for one document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// The owner's cheap check for "changed since": a folder's `size:mtime`.
    pub stamp: String,
    pub content_hash: String,
    /// Every passage of it is in the saved vectors file.
    pub embedded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    pub id: i64,
    pub document: String,
    pub start: usize,
    pub end: usize,
    /// As indexed.
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub documents_total: u32,
    pub documents_embedded: u32,
    pub passages_total: u32,
    /// Passages of documents marked embedded: in the saved vectors file.
    pub passages_embedded: u32,
}

/// The store file of the index layout before this one, which a rebuild
/// removes with its journal.
const EARLIER_DB_FILE: &str = "chunks.db";

/// Whether a file named `name` belongs to an index: the store or the earlier
/// layout's, their journals, or a vectors file made against either.
fn index_file(name: &str) -> bool {
    name.starts_with(DB_FILE)
        || name.starts_with(EARLIER_DB_FILE)
        || name.starts_with(crate::passage_index::vectors::PREFIX)
}

/// Removes the index's own files directly in `dir`: the store, its journal
/// and any vectors file made against it. Anything else in the directory is
/// left alone, so a wrong directory never loses a file the index did not
/// write.
pub(super) fn clear_directory(dir: &Path) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let owned = entry.file_name().to_str().is_some_and(index_file);
        if owned && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            remove_index_file(&entry.path())?;
        }
    }
    Ok(())
}

/// Removes one of the index's files; one already gone counts as removed.
pub(in crate::passage_index) fn remove_index_file(path: &Path) -> Result<()> {
    match lattice_core::shared::fs::removal::remove_written_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(AppError::FileStorage(format!(
                "Passage index: could not remove {}: {error}",
                path.display()
            )))
        }
        _ => Ok(()),
    }
}

/// File identity used to detect unlinked/recreated `passages.db` files before
/// reusing a cached read-only SQLite pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FileIdentity {
    #[cfg(unix)]
    Unix { dev: u64, ino: u64 },
    #[cfg(not(unix))]
    Meta {
        created: Option<std::time::SystemTime>,
        len: u64,
        modified: Option<std::time::SystemTime>,
    },
}

pub(super) fn file_identity(meta: &std::fs::Metadata) -> FileIdentity {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileIdentity::Unix {
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }
    #[cfg(not(unix))]
    {
        FileIdentity::Meta {
            created: meta.created().ok(),
            len: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}
