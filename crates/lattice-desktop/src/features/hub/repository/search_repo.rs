//! Hub-scoped SQLite FTS5 `TextSearchPort` and post-fusion passage hydration.

use super::scope_sql::{
    load_document_provenance_on, load_document_spaces_on, push_document_scope, PageProvenance,
};
use crate::features::hub::scope::sound_row;
use async_trait::async_trait;
use lattice_core::application::contracts::search::SearchResultRecord;
use lattice_core::application::ports::TextSearchPort;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::text::fts_query::{strict_tokenize, FtsIndex, HEADER_BM25_WEIGHT};
use lattice_hub::domain::{
    DocumentRef, HubError, HubResult, InstanceId, Locator, Passage, PassageId, Sensitivity, VaultId,
};
use lattice_hub::policy::EffectiveScope;
use sqlx::{QueryBuilder, Row, Sqlite};
use std::collections::{HashMap, HashSet};

/// Implements [`TextSearchPort`] directly against `chunks_fts` / `chunks_trigram`
/// with `EffectiveScope` pushed down into SQL before `ORDER BY ... LIMIT`.
///
/// Only the handful of granted vault IDs (never a document ID list) are bound.
pub struct HubScopedTextSearch {
    database: Database,
    scope: EffectiveScope,
    default_sensitivity: Sensitivity,
}

impl HubScopedTextSearch {
    pub fn new(
        database: Database,
        scope: EffectiveScope,
        default_sensitivity: Sensitivity,
    ) -> Self {
        Self {
            database,
            scope,
            default_sensitivity,
        }
    }
}

#[async_trait]
impl TextSearchPort for HubScopedTextSearch {
    async fn search(&self, query: &str, top_k: usize) -> Result<Vec<SearchResultRecord>> {
        self.search_scoped(query, top_k, None, None).await
    }

    async fn search_scoped(
        &self,
        query: &str,
        top_k: usize,
        _space_id: Option<&str>,
        _allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<Vec<SearchResultRecord>> {
        let Some(fts_query) = strict_tokenize(query) else {
            return Ok(Vec::new());
        };
        if top_k == 0 || self.scope.read_ceiling().is_none() {
            return Ok(Vec::new());
        }

        let mut qb = match fts_query.index {
            FtsIndex::Words => QueryBuilder::<Sqlite>::new(
                "SELECT c.id as chunk_id, c.document_id, c.content, \
                 bm25(chunks_fts, 0.0, 1.0, ",
            ),
            FtsIndex::Trigram => QueryBuilder::<Sqlite>::new(
                "SELECT c.id as chunk_id, c.document_id, c.content, \
                 bm25(chunks_trigram, 0.0, 1.0, ",
            ),
        };
        qb.push_bind(HEADER_BM25_WEIGHT);
        qb.push(match fts_query.index {
            FtsIndex::Words => {
                ") as score FROM chunks_fts \
                 JOIN text_chunks c ON chunks_fts.chunk_id = c.id \
                 JOIN documents d ON d.id = c.document_id \
                 WHERE chunks_fts MATCH "
            }
            FtsIndex::Trigram => {
                ") as score FROM chunks_trigram \
                 JOIN text_chunks c ON chunks_trigram.chunk_id = c.id \
                 JOIN documents d ON d.id = c.document_id \
                 WHERE chunks_trigram MATCH "
            }
        });
        qb.push_bind(fts_query.match_expression);
        push_document_scope(&mut qb, "d", &self.scope, self.default_sensitivity)
            .map_err(|err| AppError::InternalError(err.to_string()))?;
        qb.push(" ORDER BY score, c.id LIMIT ");
        qb.push_bind(top_k as i64);

        let mut read = self.database.begin_read().await?;
        let rows = qb
            .build()
            .fetch_all(&mut *read)
            .await
            .map_err(|err| AppError::Database(format!("Hub FTS search failed: {err}")))?;
        read.commit().await?;

        Ok(rows_to_records(rows))
    }

    async fn index_document(&self, _id: &str, _content: &str) -> Result<()> {
        Ok(())
    }

    async fn index_batch(&self, _documents: &[(&str, &str)]) -> Result<()> {
        Ok(())
    }

    async fn remove_document(&self, _id: &str) -> Result<()> {
        Ok(())
    }

    async fn clear(&self) -> Result<()> {
        Err(AppError::InternalError(
            "HubScopedTextSearch is read-only".into(),
        ))
    }

    async fn count(&self) -> Result<usize> {
        let mut read = self.database.begin_read().await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks_fts")
            .fetch_one(&mut *read)
            .await
            .map_err(|err| AppError::Database(format!("Failed to count chunks_fts: {err}")))?;
        read.commit().await?;
        Ok(usize::try_from(count).unwrap_or(0))
    }
}

fn rows_to_records(rows: Vec<sqlx::sqlite::SqliteRow>) -> Vec<SearchResultRecord> {
    let mut raw = Vec::with_capacity(rows.len());
    let mut max_score = 0.0_f32;
    for row in rows {
        let chunk_id: String = row.get("chunk_id");
        let document_id: String = row.get("document_id");
        let content: String = row.get("content");
        let score: f64 = row.get("score");
        let positive = if score.is_finite() {
            (-score as f32).max(0.0)
        } else {
            0.0
        };
        if positive.is_finite() {
            max_score = max_score.max(positive);
        }
        raw.push((chunk_id, document_id, content, positive));
    }

    raw.into_iter()
        .map(
            |(chunk_id, document_id, content, positive)| SearchResultRecord {
                doc_id: document_id,
                chunk_id,
                content,
                score: if positive.is_finite() && max_score > 0.0 && max_score.is_finite() {
                    (positive / max_score).clamp(0.0, 1.0)
                } else {
                    0.0
                },
            },
        )
        .collect()
}

/// Fused chunk identifier paired with its ranking score.
#[derive(Debug, Clone)]
pub struct RankedChunk {
    pub chunk_id: String,
    pub score: f32,
}

struct HydratedRow {
    chunk_id: String,
    document_id: String,
    content: String,
    section: Option<String>,
    page_number: Option<i64>,
    start_char: Option<i64>,
    end_char: Option<i64>,
    file_name: String,
    file_path: String,
    canonical_url: Option<String>,
    created_at: String,
}

/// Hydrates ranked chunk IDs into [`Passage`] values, re-enforcing
/// `EffectiveScope` in SQL as defense in depth and stripping ungranted vault
/// IDs from [`Passage::vaults`].
pub async fn hydrate_passages(
    db: &Database,
    ranked: &[RankedChunk],
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
    instance_id: &InstanceId,
) -> HubResult<Vec<Passage>> {
    if ranked.is_empty() {
        return Ok(Vec::new());
    }
    let chunk_ids: Vec<&str> = ranked.iter().map(|hit| hit.chunk_id.as_str()).collect();
    let ids_json = serde_json::to_string(&chunk_ids)
        .map_err(|err| HubError::Internal(format!("failed to serialize chunk ids: {err}")))?;

    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT c.id as chunk_id, c.document_id, c.content, c.section, \
                c.page_number, c.start_char, c.end_char, \
                d.file_name, d.file_path, d.canonical_url, d.created_at \
         FROM text_chunks c \
         JOIN documents d ON d.id = c.document_id \
         WHERE c.id IN (SELECT value FROM json_each(",
    );
    qb.push_bind(ids_json);
    qb.push("))");
    push_document_scope(&mut qb, "d", scope, default_sensitivity)?;

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let rows = qb
        .build()
        .fetch_all(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to hydrate passages: {err}")))?;

    let mut by_chunk: HashMap<String, HydratedRow> = HashMap::with_capacity(rows.len());
    let mut doc_ids_set: HashSet<String> = HashSet::new();
    for row in rows {
        let hydrated = HydratedRow {
            chunk_id: row.get("chunk_id"),
            document_id: row.get("document_id"),
            content: row.get("content"),
            section: row.get("section"),
            page_number: row.get("page_number"),
            start_char: row.get("start_char"),
            end_char: row.get("end_char"),
            file_name: row.get("file_name"),
            file_path: row.get("file_path"),
            canonical_url: row.get("canonical_url"),
            created_at: row.get("created_at"),
        };
        doc_ids_set.insert(hydrated.document_id.clone());
        by_chunk.insert(hydrated.chunk_id.clone(), hydrated);
    }

    let doc_ids: Vec<String> = doc_ids_set.into_iter().collect();
    let spaces_by_doc = load_document_spaces_on(&mut read, &doc_ids).await?;
    let provenance = load_document_provenance_on(&mut read, &doc_ids).await?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let mut passages = Vec::with_capacity(by_chunk.len());
    for hit in ranked {
        let Some(row) = by_chunk.remove(&hit.chunk_id) else {
            continue;
        };
        let doc_spaces = spaces_by_doc
            .get(&row.document_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let vaults = scope.visible_vaults(doc_spaces);
        passages.extend(sound_row(
            "passage",
            &hit.chunk_id,
            row_to_passage(row, hit.score, vaults, &provenance, instance_id),
        ));
    }

    Ok(passages)
}

fn row_to_passage(
    row: HydratedRow,
    score: f32,
    vaults: Vec<VaultId>,
    provenance: &PageProvenance,
    instance_id: &InstanceId,
) -> HubResult<Passage> {
    let provenance = provenance.of(&row.document_id, instance_id, &row.created_at)?;
    let path_or_url = row
        .canonical_url
        .filter(|url| !url.trim().is_empty())
        .or_else(|| (!row.file_path.trim().is_empty()).then_some(row.file_path));
    Ok(Passage {
        id: PassageId::new(row.chunk_id)
            .map_err(|err| HubError::Internal(format!("invalid chunk id: {err}")))?,
        document: DocumentRef {
            id: row.document_id,
            title: row.file_name,
            path_or_url,
        },
        locator: Locator {
            page: row.page_number.and_then(|p| u32::try_from(p).ok()),
            section: row.section,
            char_start: row.start_char.and_then(|c| u64::try_from(c).ok()),
            char_end: row.end_char.and_then(|c| u64::try_from(c).ok()),
        },
        text: row.content,
        score,
        vaults,
        provenance,
    })
}
