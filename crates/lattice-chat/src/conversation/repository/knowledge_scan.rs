//! Keyset-paginated scanning and lazy-digest hydration for shared knowledge.

use super::{ConversationRepository, Row};
use crate::conversation::knowledge_dto::KnowledgeItemDto;
use crate::conversation::memory_dto::MemoryEvidenceDto;
use lattice_core::domain::conversation::memory::compute_digest;
use lattice_core::shared::error::Result;
use lattice_core::shared::stored_references::text_without_references;
use lattice_store::memory_ledger::{MEMORY_POOL_SHARED_KINDS_SQL, MEMORY_STATE_READY_FILTER_SQL};
use sqlx::SqliteConnection;
use std::collections::{HashMap, HashSet};

#[derive(sqlx::FromRow)]
struct EvidenceRow {
    item_id: String,
    message_id: String,
    sequence: i64,
    role: String,
    purpose: String,
    start_byte: i64,
    end_byte: i64,
    content_digest: String,
}

/// Cached stripped message text and lazily computed SHA-256 digest within a
/// single read transaction, avoiding redundant DB fetches and re-hashing across
/// pages or non-matching search candidates.
pub(super) struct CachedMessage {
    text: String,
    digest: Option<String>,
}

impl CachedMessage {
    fn digest(&mut self) -> &str {
        self.digest
            .get_or_insert_with(|| compute_digest(&self.text))
            .as_str()
    }
}

/// Keyset cursor `(created_at, id)` for `ORDER BY i.created_at DESC, i.id ASC`.
pub(super) type KnowledgeCursor = (String, String);

pub(super) struct ScanOptions<'a> {
    pub page_size: usize,
    pub require_active_and_valid: bool,
    pub require_ready_not_forgotten: bool,
    pub exclude_own_conversation: bool,
    /// Optional lowercased search terms: when `Some`, skip SHA-256 digest
    /// verification for items whose label, title, and raw candidate evidence
    /// spans contain none of the terms.
    pub match_any_term: Option<&'a [String]>,
}

pub(super) async fn hydrate_knowledge_rows(
    conn: &mut SqliteConnection,
    conversation: &str,
    chat_pool: &crate::conversation::repository::memory_pool::ChatPool,
    rows: Vec<Row>,
    require_verified_evidence: bool,
    match_any_term: Option<&[String]>,
    message_cache: &mut HashMap<String, CachedMessage>,
) -> Result<Vec<KnowledgeItemDto>> {
    let item_ids: Vec<_> = rows.iter().map(|row| &row.id).collect();
    let evidence: Vec<EvidenceRow> = if item_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as::<_, EvidenceRow>(
            "SELECT e.item_id,e.message_id,e.sequence,e.role,e.purpose,e.start_byte,e.end_byte,e.content_digest
             FROM conversation_memory_evidence e
             JOIN conversation_memory_items i ON i.id=e.item_id
             JOIN conversation_messages m ON m.id=e.message_id AND m.conversation_id=i.conversation_id
             WHERE e.item_id IN (SELECT value FROM json_each(?)) ORDER BY e.item_id,e.ordinal",
        )
        .bind(serde_json::to_string(&item_ids)?)
        .fetch_all(&mut *conn)
        .await?
    };
    // Read each uncached source message once per read transaction.
    let missing_ids: HashSet<&str> = evidence
        .iter()
        .map(|e| e.message_id.as_str())
        .filter(|id| !message_cache.contains_key(*id))
        .collect();
    if !missing_ids.is_empty() {
        let fetched: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT id,content,metadata FROM conversation_messages WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(&missing_ids)?)
        .fetch_all(&mut *conn)
        .await?;
        for (id, content, metadata) in fetched {
            let text = text_without_references(&content, metadata.as_deref()).into_owned();
            message_cache.insert(id, CachedMessage { text, digest: None });
        }
    }
    let mut evidence_by_item: HashMap<String, Vec<EvidenceRow>> = HashMap::new();
    for e in evidence {
        evidence_by_item
            .entry(e.item_id.clone())
            .or_default()
            .push(e);
    }
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let raw_evidence = evidence_by_item.remove(&row.id).unwrap_or_default();
        if require_verified_evidence && raw_evidence.is_empty() {
            continue;
        }
        // When searching by terms, pre-check whether any term can match label,
        // conversation_title, or raw evidence spans before paying for SHA-256.
        if let Some(terms) = match_any_term {
            let label_lower = row.label.to_lowercase();
            let title_lower = row.conversation_title.to_lowercase();
            let meta_hit = terms
                .iter()
                .any(|t| label_lower.contains(t.as_str()) || title_lower.contains(t.as_str()));
            if !meta_hit {
                let span_hit = raw_evidence.iter().any(|e| {
                    message_cache
                        .get(&e.message_id)
                        .and_then(|msg| msg.text.get(e.start_byte as usize..e.end_byte as usize))
                        .is_some_and(|span| {
                            let lower = span.to_lowercase();
                            terms.iter().any(|t| lower.contains(t.as_str()))
                        })
                });
                if !span_hit {
                    continue;
                }
            }
        }
        let mut hydrated_evidence = Vec::with_capacity(raw_evidence.len());
        let mut any_missing_text = false;
        for e in raw_evidence {
            let text = if let Some(msg) = message_cache.get_mut(&e.message_id) {
                if msg.digest() == e.content_digest {
                    let range = e.start_byte as usize..e.end_byte as usize;
                    msg.text.get(range).map(str::to_owned)
                } else {
                    None
                }
            } else {
                None
            };
            if text.is_none() {
                any_missing_text = true;
            }
            hydrated_evidence.push(MemoryEvidenceDto {
                message_id: e.message_id,
                sequence: e.sequence,
                role: e.role,
                purpose: e.purpose,
                start_byte: e.start_byte as u32,
                end_byte: e.end_byte as u32,
                text,
            });
        }
        if require_verified_evidence && (hydrated_evidence.is_empty() || any_missing_text) {
            continue;
        }
        let reason: String = if row.conversation_id == conversation {
            "Saved in this conversation".into()
        } else if row.scope == "personal" {
            "Explicitly shared with all conversations".into()
        } else {
            format!("Shared with this {}", chat_pool.kind.name())
        };
        items.push(KnowledgeItemDto {
            id: row.id,
            conversation_id: row.conversation_id,
            conversation_title: row.conversation_title,
            label: row.label,
            kind: row.kind,
            state: row.state,
            scope: row.scope,
            learned_at: row.learned_at,
            valid_from: row.valid_from,
            valid_until: row.valid_until,
            verified_at: row.verified_at,
            forgotten: row.forgotten,
            superseded_by: row.superseded_by,
            evidence: hydrated_evidence,
            availability_reason: reason,
        });
    }
    Ok(items)
}

impl ConversationRepository {
    pub(super) async fn scan_knowledge_page_on(
        conn: &mut SqliteConnection,
        conversation: &str,
        chat_pool: &crate::conversation::repository::memory_pool::ChatPool,
        cursor: Option<&KnowledgeCursor>,
        opts: &ScanOptions<'_>,
        message_cache: &mut HashMap<String, CachedMessage>,
    ) -> Result<(Vec<KnowledgeItemDto>, Option<KnowledgeCursor>)> {
        let sql = format!(
            "SELECT i.id,i.conversation_id,c.title AS conversation_title,i.label,i.kind,i.state,COALESCE(a.scope_kind,CASE WHEN i.kind IN ({MEMORY_POOL_SHARED_KINDS_SQL}) THEN ? ELSE 'conversation' END) AS scope,i.created_at AS learned_at,a.valid_from,a.valid_until,a.verified_at,COALESCE(a.forgotten,0) AS forgotten,i.superseded_by FROM conversation_memory_items i JOIN conversations c ON c.id=i.conversation_id LEFT JOIN conversation_memory_attributes a ON a.item_id=i.id LEFT JOIN conversation_memory_state s ON s.conversation_id=i.conversation_id WHERE {} AND (?=0 OR (COALESCE(a.forgotten,0)=0 AND {MEMORY_STATE_READY_FILTER_SQL})) AND (?=0 OR (i.state='active' AND (a.valid_from IS NULL OR julianday(a.valid_from)<=julianday('now')) AND (a.valid_until IS NULL OR julianday(a.valid_until)>julianday('now')))) AND (?=0 OR i.conversation_id!=?) AND (? IS NULL OR i.created_at < ? OR (i.created_at = ? AND i.id > ?)) ORDER BY i.created_at DESC,i.id ASC LIMIT ?",
            chat_pool.readable_by_sql(),
        );
        let mut query = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(chat_pool.default_scope());
        for value in chat_pool.bind_values(conversation)? {
            query = query.bind(value);
        }
        let cursor_ts = cursor.map(|(ts, _)| ts.as_str());
        let cursor_id = cursor.map(|(_, id)| id.as_str());
        let mut rows = query
            .bind(opts.require_ready_not_forgotten)
            .bind(opts.require_active_and_valid)
            .bind(opts.exclude_own_conversation)
            .bind(conversation)
            .bind(cursor_ts)
            .bind(cursor_ts)
            .bind(cursor_ts)
            .bind(cursor_id)
            .bind(opts.page_size as i64 + 1)
            .fetch_all(&mut *conn)
            .await?;
        let has_more = rows.len() > opts.page_size;
        rows.truncate(opts.page_size);
        let next_cursor = if has_more {
            rows.last().map(|r| (r.learned_at.clone(), r.id.clone()))
        } else {
            None
        };
        let items = hydrate_knowledge_rows(
            conn,
            conversation,
            chat_pool,
            rows,
            opts.require_ready_not_forgotten,
            opts.match_any_term,
            message_cache,
        )
        .await?;
        Ok((items, next_cursor))
    }
}
