//! Scoped deterministic source reading with chunk-index keyset pagination.

use super::scope_sql::{
    default_owner_provenance, load_document_provenance_on, load_document_spaces_on,
    push_document_scope,
};
use crate::features::hub::scope::{decode_read_cursor, encode_read_cursor};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    Cursor, DocumentRef, HubError, HubResult, InstanceId, ListPage, Locator, PassageId,
    Sensitivity, SourceRef, SourceText,
};
use lattice_hub::policy::EffectiveScope;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

/// Number of chunks returned per `read` page.
///
/// Bound dictated by client protocol and LLM context budgets (design §10);
/// larger documents are read deterministically via [`Cursor`] pagination.
pub const DEFAULT_READ_PAGE_CHUNKS: usize = 20;

struct ScopedDocumentRow {
    id: String,
    file_name: String,
    file_path: String,
    canonical_url: Option<String>,
    created_at: String,
}

/// Reads chunks of a passage's owning document or a document ID under `scope`.
///
/// Always returns [`HubError::NotFound`] — never [`HubError::Denied`] — when
/// the referenced passage or document does not exist or falls outside `scope`,
/// eliminating ID-existence oracles.
pub async fn read_source_page(
    db: &Database,
    at: &SourceRef,
    cursor: Option<&Cursor>,
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
    instance_id: &InstanceId,
) -> HubResult<ListPage<SourceText>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;

    let (doc_id, min_chunk_index, strict_gt) = match (at, cursor) {
        (SourceRef::Passage(passage_id), None) => {
            let (doc_id, chunk_index) = resolve_passage_in_scope_on(
                &mut read,
                passage_id.as_str(),
                scope,
                default_sensitivity,
            )
            .await?;
            (doc_id, chunk_index, false)
        }
        (SourceRef::Passage(passage_id), Some(cur)) => {
            let (cursor_doc, after_idx) = decode_read_cursor(cur)?;
            let (doc_id, _) = resolve_passage_in_scope_on(
                &mut read,
                passage_id.as_str(),
                scope,
                default_sensitivity,
            )
            .await?;
            if cursor_doc != doc_id {
                return Err(HubError::InvalidCursor);
            }
            (doc_id, after_idx, true)
        }
        (SourceRef::Document { id }, None) => {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                return Err(HubError::NotFound);
            }
            (trimmed.to_owned(), 0, false)
        }
        (SourceRef::Document { id }, Some(cur)) => {
            let (cursor_doc, after_idx) = decode_read_cursor(cur)?;
            if cursor_doc != id.trim() {
                return Err(HubError::InvalidCursor);
            }
            (cursor_doc, after_idx, true)
        }
    };

    let Some(doc) =
        load_document_in_scope_on(&mut read, &doc_id, scope, default_sensitivity).await?
    else {
        return Err(HubError::NotFound);
    };

    let fetch = DEFAULT_READ_PAGE_CHUNKS.saturating_add(1) as i64;
    let cmp_op = if strict_gt { " > " } else { " >= " };
    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT c.id as chunk_id, c.chunk_index, c.content, c.section, \
                c.page_number, c.start_char, c.end_char \
         FROM text_chunks c \
         JOIN documents d ON d.id = c.document_id \
         WHERE c.document_id = ",
    );
    qb.push_bind(&doc.id);
    qb.push(" AND c.chunk_index");
    qb.push(cmp_op);
    qb.push_bind(min_chunk_index);
    push_document_scope(&mut qb, "d", scope, default_sensitivity)?;
    qb.push(" ORDER BY c.chunk_index ASC LIMIT ");
    qb.push_bind(fetch);

    let mut rows = qb
        .build()
        .fetch_all(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to read source chunks: {err}")))?;

    let has_more = rows.len() > DEFAULT_READ_PAGE_CHUNKS;
    if has_more {
        rows.truncate(DEFAULT_READ_PAGE_CHUNKS);
    }

    let doc_ids = [doc.id.clone()];
    let spaces_by_doc = load_document_spaces_on(&mut read, &doc_ids).await?;
    let provenance_by_doc = load_document_provenance_on(&mut read, &doc_ids).await?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;
    let vaults = scope.visible_vaults(spaces_by_doc.get(&doc.id).map(Vec::as_slice).unwrap_or(&[]));
    let provenance = match provenance_by_doc.get(&doc.id) {
        Some(prov) => prov.clone(),
        None => default_owner_provenance(instance_id, &doc.created_at)?,
    };
    let path_or_url = doc
        .canonical_url
        .filter(|url| !url.trim().is_empty())
        .or_else(|| (!doc.file_path.trim().is_empty()).then_some(doc.file_path));
    let doc_ref = DocumentRef {
        id: doc.id.clone(),
        title: doc.file_name,
        path_or_url,
    };

    let mut last_chunk_index: Option<i64> = None;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let chunk_id: String = row.get("chunk_id");
        let chunk_index: i64 = row.get("chunk_index");
        let content: String = row.get("content");
        let section: Option<String> = row.get("section");
        let page_number: Option<i64> = row.get("page_number");
        let start_char: Option<i64> = row.get("start_char");
        let end_char: Option<i64> = row.get("end_char");
        last_chunk_index = Some(chunk_index);

        items.push(SourceText {
            id: PassageId::new(chunk_id)
                .map_err(|err| HubError::Internal(format!("invalid chunk id: {err}")))?,
            document: doc_ref.clone(),
            locator: Locator {
                page: page_number.and_then(|p| u32::try_from(p).ok()),
                section,
                char_start: start_char.and_then(|c| u64::try_from(c).ok()),
                char_end: end_char.and_then(|c| u64::try_from(c).ok()),
            },
            text: content,
            vaults: vaults.clone(),
            provenance: provenance.clone(),
        });
    }

    let next = match (has_more, last_chunk_index) {
        (true, Some(idx)) => Some(encode_read_cursor(&doc.id, idx)?),
        _ => None,
    };

    Ok(ListPage::new(items, next))
}

async fn resolve_passage_in_scope_on(
    conn: &mut SqliteConnection,
    passage_id: &str,
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
) -> HubResult<(String, i64)> {
    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT c.document_id, c.chunk_index \
         FROM text_chunks c \
         JOIN documents d ON d.id = c.document_id \
         WHERE c.id = ",
    );
    qb.push_bind(passage_id);
    push_document_scope(&mut qb, "d", scope, default_sensitivity)?;

    let row = qb
        .build()
        .fetch_optional(&mut *conn)
        .await
        .map_err(|err| HubError::Internal(format!("failed to resolve passage: {err}")))?;

    match row {
        Some(row) => Ok((row.get("document_id"), row.get("chunk_index"))),
        None => Err(HubError::NotFound),
    }
}

async fn load_document_in_scope_on(
    conn: &mut SqliteConnection,
    document_id: &str,
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
) -> HubResult<Option<ScopedDocumentRow>> {
    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT d.id, d.file_name, d.file_path, d.canonical_url, d.created_at \
         FROM documents d \
         WHERE d.id = ",
    );
    qb.push_bind(document_id);
    push_document_scope(&mut qb, "d", scope, default_sensitivity)?;

    let row = qb
        .build()
        .fetch_optional(&mut *conn)
        .await
        .map_err(|err| HubError::Internal(format!("failed to load document: {err}")))?;

    Ok(row.map(|row| ScopedDocumentRow {
        id: row.get("id"),
        file_name: row.get("file_name"),
        file_path: row.get("file_path"),
        canonical_url: row.get("canonical_url"),
        created_at: row.get("created_at"),
    }))
}
