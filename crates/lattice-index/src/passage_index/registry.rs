//! The index directories under one base, read without opening them.
//!
//! Each directory's `passages.db` is read through a short-lived connection
//! of its own, so a store some build or search holds open is untouched. What
//! the meta keys mean is the owner's: the registry hands them over as they
//! are stored.

use super::store::{
    read_counts_and_meta_of, read_directory_page_of, read_document_keys_of, read_documents_page_of,
    read_meta_of, read_path_matches_excluding_fts_of, search_passages_fts_of, Counts, DB_FILE,
};
pub use super::store::{
    DirectoryChildRow, DirectoryPage, DocumentPage, FtsPassageHit, FtsPassagePage,
    IndexedDocumentRow,
};
use lattice_core::shared::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One index directory as the registry sees it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub dir: PathBuf,
    /// Its store's meta; empty for a directory whose `passages.db` is
    /// missing or unreadable.
    pub meta: HashMap<String, String>,
}

/// What one index directory holds under a prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspected {
    pub counts: Counts,
    pub meta: HashMap<String, String>,
}

/// Every index directory under `base`.
pub async fn list(base: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(base) else {
        return Vec::new();
    };
    let mut indexes = Vec::new();
    for entry in entries.filter_map(|entry| entry.ok()) {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let meta = read_meta_of(&dir).await;
        indexes.push(Entry { dir, meta });
    }
    indexes
}

/// Reads `dir`'s index under `prefix` without opening it for writing.
/// `Ok(None)` when the directory has no `passages.db`.
pub async fn inspect(dir: &Path, prefix: &str) -> Result<Option<Inspected>> {
    if !dir.join(DB_FILE).exists() {
        return Ok(None);
    }
    let (counts, meta) = read_counts_and_meta_of(dir, prefix).await?;
    Ok(Some(Inspected { counts, meta }))
}

/// The document keys `dir`'s index holds, read without opening it for
/// writing. `Ok(None)` when the directory has no `passages.db`.
pub async fn document_keys(dir: &Path) -> Result<Option<Vec<String>>> {
    if !dir.join(DB_FILE).exists() {
        return Ok(None);
    }
    read_document_keys_of(dir).await.map(Some)
}

/// Keyset-paginated indexed documents under `prefix`, read without opening the
/// store for writing. `Ok(None)` when the directory has no `passages.db`.
pub async fn list_documents_page(
    dir: &Path,
    prefix: &str,
    query_substring: Option<&str>,
    extension: Option<&str>,
    cursor: Option<&str>,
    page_size: u32,
) -> Result<Option<DocumentPage>> {
    if !dir.join(DB_FILE).exists() {
        return Ok(None);
    }
    read_documents_page_of(dir, prefix, query_substring, extension, cursor, page_size)
        .await
        .map(Some)
}

/// Keyset-paginated filename/path matches under `prefix`, excluding documents
/// that already match `query` in `passages_fts`. `Ok(None)` when the directory
/// has no `passages.db`.
pub async fn list_path_matches_excluding_fts(
    dir: &Path,
    prefix: &str,
    query: &str,
    cursor: Option<&str>,
    page_size: u32,
) -> Result<Option<DocumentPage>> {
    if !dir.join(DB_FILE).exists() {
        return Ok(None);
    }
    read_path_matches_excluding_fts_of(dir, prefix, query, cursor, page_size)
        .await
        .map(Some)
}

/// Keyset-paginated immediate child directories (with recursive file counts)
/// and immediate child files under `prefix`, read without opening the store for
/// writing. `Ok(None)` when the directory has no `passages.db`.
pub async fn list_directory_page(
    dir: &Path,
    prefix: &str,
    cursor: Option<&str>,
    page_size: u32,
) -> Result<Option<DirectoryPage>> {
    if !dir.join(DB_FILE).exists() {
        return Ok(None);
    }
    read_directory_page_of(dir, prefix, cursor, page_size)
        .await
        .map(Some)
}

/// BM25 full-text passage search over a closed store under `prefix`.
/// `Ok(None)` when the directory has no `passages.db`.
pub async fn search_passages_fts(
    dir: &Path,
    prefix: &str,
    query: &str,
    offset: u32,
    page_size: u32,
) -> Result<Option<FtsPassagePage>> {
    if !dir.join(DB_FILE).exists() {
        return Ok(None);
    }
    search_passages_fts_of(dir, prefix, query, offset, page_size)
        .await
        .map(Some)
}

/// Bytes on disk of the files directly in `dir`: `passages.db` with its
/// journal, and the vectors files. 0 when it does not exist.
pub fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(|entry| entry.ok()?.metadata().ok())
        .filter(|metadata| metadata.is_file())
        .map(|metadata| metadata.len())
        .sum()
}
