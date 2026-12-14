//! Read-only keyset-paginated browsing and closed-store FTS queries over a
//! passage store connection.
//!
//! Every query here executes strictly read-only `SELECT` statements on a
//! caller-provided `&mut SqliteConnection` opened by [`super`] so live write
//! pools remain untouched and `passages.db` is never mutated or migrated.

use super::{passage, Passage};
use crate::passage_index::text_search::match_expression;
use lattice_core::shared::{AppError, Result};
use sqlx::{Row, SqliteConnection};

/// Upper bound on a single read-only page query to guard against OOM/DoS from
/// unbounded `page_size` arguments (e.g. `u32::MAX`). Callers still traverse
/// arbitrarily large indexes by following `next_cursor` or `offset`.
const MAX_PAGE_SIZE: u32 = 1_000;

/// One document row read from `index_documents`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedDocumentRow {
    pub key: String,
    pub stamp: String,
    pub embedded: bool,
}

/// One immediate child directory under a prefix, with its recursive indexed
/// file count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryChildRow {
    pub name: String,
    pub entry_count: u64,
}

/// One keyset-paginated page of documents from `index_documents`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocumentPage {
    pub items: Vec<IndexedDocumentRow>,
    pub next_cursor: Option<String>,
}

/// One 2-phase keyset-paginated page of immediate child directories and files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DirectoryPage {
    pub dirs: Vec<DirectoryChildRow>,
    pub files: Vec<IndexedDocumentRow>,
    pub next_cursor: Option<String>,
}

/// One passage matched by closed-store FTS5 search with its raw `bm25` score
/// (lower is better).
#[derive(Debug, Clone, PartialEq)]
pub struct FtsPassageHit {
    pub passage: Passage,
    pub bm25: f64,
}

/// One page of closed-store FTS5 hits.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FtsPassagePage {
    pub hits: Vec<FtsPassageHit>,
    pub has_more: bool,
}

/// Half-open B-tree range `[lo, hi)` for all `/`-separated keys strictly under
/// `prefix`, plus the 1-based UTF-8 character offset where the remainder after
/// `prefix/` starts.
///
/// Uses `'/'` (`0x2F`)..`'0'` (`0x30`) bounds identical to
/// `SqliteFileLibrary::folder_scope` so SQLite uses `index_documents`'s
/// `PRIMARY KEY` index without `LIKE` wildcard ambiguity.
fn prefix_range(prefix: &str) -> (Option<String>, Option<String>, i64) {
    let clean = prefix.trim_matches('/');
    if clean.is_empty() {
        return (None, None, 1);
    }
    let lo = format!("{clean}/");
    let hi = format!("{clean}0");
    let offset = i64::try_from(clean.chars().count())
        .unwrap_or(i64::MAX - 2)
        .saturating_add(2);
    (Some(lo), Some(hi), offset)
}

fn document_row(row: sqlx::sqlite::SqliteRow) -> IndexedDocumentRow {
    IndexedDocumentRow {
        key: row.get("key"),
        stamp: row.get("stamp"),
        embedded: row.get::<i64, _>("embedded") != 0,
    }
}

pub(super) async fn query_documents_page(
    connection: &mut SqliteConnection,
    prefix: &str,
    query_substring: Option<&str>,
    extension: Option<&str>,
    cursor: Option<&str>,
    page_size: u32,
) -> std::result::Result<DocumentPage, sqlx::Error> {
    query_documents_page_inner(
        connection,
        prefix,
        query_substring,
        extension,
        None,
        cursor,
        page_size,
    )
    .await
}

/// Keyset-paginated filename/path matches under `prefix`, excluding any
/// document that already has a full-text passage match for `query` so 2-phase
/// content -> path search never duplicates a file across or within pages.
pub(super) async fn query_path_matches_excluding_fts(
    connection: &mut SqliteConnection,
    prefix: &str,
    query: &str,
    cursor: Option<&str>,
    page_size: u32,
) -> std::result::Result<DocumentPage, sqlx::Error> {
    let exclude_fts_expr = match_expression(query);
    query_documents_page_inner(
        connection,
        prefix,
        Some(query),
        None,
        exclude_fts_expr.as_deref(),
        cursor,
        page_size,
    )
    .await
}

async fn query_documents_page_inner(
    connection: &mut SqliteConnection,
    prefix: &str,
    query_substring: Option<&str>,
    extension: Option<&str>,
    exclude_fts_expr: Option<&str>,
    cursor: Option<&str>,
    page_size: u32,
) -> std::result::Result<DocumentPage, sqlx::Error> {
    let page_size = page_size.clamp(1, MAX_PAGE_SIZE) as usize;
    let limit = i64::try_from(page_size.saturating_add(1)).unwrap_or(i64::MAX);
    let (lo, hi, rest_offset) = prefix_range(prefix);
    // Match SQLite's built-in ASCII-only `lower()` so non-ASCII filenames
    // (e.g. "Übersicht.md") compare consistently with non-ASCII queries.
    let query_lower = query_substring
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let ext_cleaned = extension
        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty());
    if ext_cleaned
        .as_deref()
        .is_some_and(|e| e.contains('/') || e.contains('\\'))
    {
        return Ok(DocumentPage::default());
    }
    let ext_suffix = ext_cleaned.map(|e| format!(".{e}"));

    let rows = sqlx::query(
        "SELECT key, stamp, embedded
         FROM index_documents
         WHERE (?1 IS NULL OR (key >= ?1 AND key < ?2))
           AND (?3 IS NULL OR instr(lower(substr(key, ?7)), ?3) > 0)
           AND (?4 IS NULL OR (
               length(key) > length(?4)
               AND lower(substr(key, -length(?4))) = ?4
               AND substr(key, length(key) - length(?4), 1) != '/'
           ))
           AND (?5 IS NULL OR key > ?5)
           AND (?8 IS NULL OR key NOT IN (
               SELECT p.document
               FROM passages_fts
               JOIN passages p ON p.id = passages_fts.rowid
               WHERE passages_fts MATCH ?8
           ))
         ORDER BY key ASC
         LIMIT ?6",
    )
    .bind(lo)
    .bind(hi)
    .bind(query_lower)
    .bind(ext_suffix)
    .bind(cursor)
    .bind(limit)
    .bind(rest_offset)
    .bind(exclude_fts_expr)
    .fetch_all(&mut *connection)
    .await?;

    let mut items: Vec<IndexedDocumentRow> = rows.into_iter().map(document_row).collect();
    let next_cursor = if items.len() > page_size {
        items.truncate(page_size);
        items.last().map(|row| row.key.clone())
    } else {
        None
    };

    Ok(DocumentPage { items, next_cursor })
}

enum DirectoryCursor<'a> {
    Dirs(Option<&'a str>),
    Files(&'a str),
}

fn parse_directory_cursor(cursor: Option<&str>) -> Result<DirectoryCursor<'_>> {
    match cursor {
        None => Ok(DirectoryCursor::Dirs(None)),
        Some(raw) => {
            if let Some(name) = raw.strip_prefix("d:") {
                Ok(DirectoryCursor::Dirs(Some(name)))
            } else if let Some(key) = raw.strip_prefix("f:") {
                Ok(DirectoryCursor::Files(key))
            } else {
                Err(AppError::InvalidInput(format!(
                    "Invalid directory cursor: {raw}"
                )))
            }
        }
    }
}

async fn query_immediate_files(
    connection: &mut SqliteConnection,
    lo: Option<&str>,
    hi: Option<&str>,
    rest_offset: i64,
    file_cursor: Option<&str>,
    limit: usize,
) -> std::result::Result<Vec<IndexedDocumentRow>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT key, stamp, embedded
         FROM index_documents
         WHERE (?1 IS NULL OR (key >= ?1 AND key < ?2))
           AND instr(substr(key, ?3), '/') = 0
           AND (?4 IS NULL OR key > ?4)
         ORDER BY key ASC
         LIMIT ?5",
    )
    .bind(lo)
    .bind(hi)
    .bind(rest_offset)
    .bind(file_cursor)
    .bind(i64::try_from(limit).unwrap_or(i64::MAX))
    .fetch_all(&mut *connection)
    .await?;

    Ok(rows.into_iter().map(document_row).collect())
}

pub(super) async fn query_directory_page(
    connection: &mut SqliteConnection,
    prefix: &str,
    cursor: Option<&str>,
    page_size: u32,
) -> Result<DirectoryPage> {
    let phase = parse_directory_cursor(cursor)?;
    let page_size = page_size.clamp(1, MAX_PAGE_SIZE) as usize;
    let (lo, hi, rest_offset) = prefix_range(prefix);

    let (dirs, file_cursor, remaining) = match phase {
        DirectoryCursor::Dirs(dir_cursor) => {
            let dir_limit = i64::try_from(page_size.saturating_add(1)).unwrap_or(i64::MAX);
            let rows = sqlx::query(
                "SELECT name, COUNT(*) AS cnt
                 FROM (
                     SELECT substr(rest, 1, instr(rest, '/') - 1) AS name
                     FROM (
                         SELECT substr(key, ?1) AS rest
                         FROM index_documents
                         WHERE (?2 IS NULL OR (key >= ?2 AND key < ?3))
                     )
                     WHERE instr(rest, '/') > 0
                 )
                 WHERE (?4 IS NULL OR name > ?4)
                 GROUP BY name
                 ORDER BY name ASC
                 LIMIT ?5",
            )
            .bind(rest_offset)
            .bind(lo.as_deref())
            .bind(hi.as_deref())
            .bind(dir_cursor)
            .bind(dir_limit)
            .fetch_all(&mut *connection)
            .await
            .map_err(super::db_error("list directory children"))?;

            let mut dirs: Vec<DirectoryChildRow> = rows
                .into_iter()
                .map(|row| DirectoryChildRow {
                    name: row.get("name"),
                    entry_count: u64::try_from(row.get::<i64, _>("cnt")).unwrap_or(0),
                })
                .collect();

            if dirs.len() > page_size {
                dirs.truncate(page_size);
                let next_cursor = dirs.last().map(|dir| format!("d:{}", dir.name));
                return Ok(DirectoryPage {
                    dirs,
                    files: Vec::new(),
                    next_cursor,
                });
            }

            let remaining = page_size.saturating_sub(dirs.len());
            if remaining == 0 {
                let probe = query_immediate_files(
                    connection,
                    lo.as_deref(),
                    hi.as_deref(),
                    rest_offset,
                    None,
                    1,
                )
                .await
                .map_err(super::db_error("list directory files"))?;
                let next_cursor = (!probe.is_empty()).then(|| "f:".to_string());
                return Ok(DirectoryPage {
                    dirs,
                    files: Vec::new(),
                    next_cursor,
                });
            }

            (dirs, None, remaining)
        }
        DirectoryCursor::Files(key) => (Vec::new(), Some(key), page_size),
    };

    let mut files = query_immediate_files(
        connection,
        lo.as_deref(),
        hi.as_deref(),
        rest_offset,
        file_cursor,
        remaining.saturating_add(1),
    )
    .await
    .map_err(super::db_error("list directory files"))?;

    let next_cursor = if files.len() > remaining {
        files.truncate(remaining);
        files.last().map(|row| format!("f:{}", row.key))
    } else {
        None
    };

    Ok(DirectoryPage {
        dirs,
        files,
        next_cursor,
    })
}

pub(super) async fn query_passages_fts(
    connection: &mut SqliteConnection,
    prefix: &str,
    query: &str,
    offset: u32,
    page_size: u32,
) -> std::result::Result<FtsPassagePage, sqlx::Error> {
    let Some(expression) = match_expression(query) else {
        return Ok(FtsPassagePage::default());
    };
    let page_size = page_size.clamp(1, MAX_PAGE_SIZE) as usize;
    let limit = i64::try_from(page_size.saturating_add(1)).unwrap_or(i64::MAX);
    let clean_prefix = prefix.trim_matches('/');

    let rows = sqlx::query(
        "SELECT p.id, p.document, p.span_start, p.span_end, p.text, bm25(passages_fts) AS score
         FROM passages_fts
         JOIN passages p ON p.id = passages_fts.rowid
         WHERE passages_fts MATCH ?1
           AND (?2 = '' OR p.document = ?2 OR substr(p.document, 1, length(?2) + 1) = ?2 || '/')
         ORDER BY score ASC, p.document ASC, p.span_start ASC, p.span_end ASC, p.id ASC
         LIMIT ?3 OFFSET ?4",
    )
    .bind(expression)
    .bind(clean_prefix)
    .bind(limit)
    .bind(i64::from(offset))
    .fetch_all(&mut *connection)
    .await?;

    let mut hits: Vec<FtsPassageHit> = rows
        .into_iter()
        .map(|row| {
            let bm25: f64 = row.get("score");
            FtsPassageHit {
                passage: passage(row),
                bm25,
            }
        })
        .collect();

    let has_more = hits.len() > page_size;
    if has_more {
        hits.truncate(page_size);
    }

    Ok(FtsPassagePage { hits, has_more })
}
