//! Keyset-paginated global Memory Workspace catalog queries, summary counts,
//! and provenance/revision-chain detail loading.

use crate::memory_ledger::{
    memory_shared_space_sql, MEMORY_CURRENT_FILTER_SQL, MEMORY_EFFECTIVE_SCOPE_SQL,
};
use lattice_core::domain::conversation::memory::compute_digest;
use lattice_core::domain::memory_catalog::{
    MemoryCatalogCursor, MemoryCatalogQuery, MemoryLifecycleFilter, MemoryOriginKind,
    MemoryScopeFilter, MAX_MEMORY_CATALOG_PAGE_SIZE,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::stored_references::text_without_references;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};
use std::collections::{HashMap, HashSet, VecDeque};

/// Stream batch size when scanning for non-ASCII Unicode text matches.
const UNICODE_SCAN_BATCH_SIZE: usize = 250;
/// Whether a memory was pulled from a Hub. The same table also links memories
/// learned here to the copies a Hub accepted of them, which are not pulled.
const IS_PULLED_SQL: &str = "EXISTS(SELECT 1 FROM hub_pulled_memories pm \
     WHERE pm.local_memory_id = i.id AND pm.origin = 'hub')";
/// Anchor conversations of the memories typed on the Memory page.
const IS_MANUAL_SQL: &str = r"i.conversation_id LIKE 'manual\_memory:%' ESCAPE '\'";
/// Anchor conversations of the memories accepted from Hub clients.
const IS_HUB_INBOX_SQL: &str = r"i.conversation_id LIKE 'hub\_inbox:%' ESCAPE '\'";
/// Window in days for the "Expiring soon" lifecycle facet.
const EXPIRING_SOON_DAYS: i64 = 14;

#[derive(Debug, Clone)]
pub struct MemoryEvidenceRecord {
    pub message_id: String,
    pub sequence: i64,
    pub role: String,
    pub purpose: String,
    pub start_byte: u32,
    pub end_byte: u32,
    pub text: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MemoryCatalogItemRecord {
    pub id: String,
    pub conversation_id: String,
    pub conversation_title: String,
    pub is_system_ledger: bool,
    pub label: String,
    pub kind: String,
    pub state: String,
    /// Who can read it, with an inherited scope already resolved.
    pub scope: String,
    /// The space it is shared with; `None` unless `scope` is `space`.
    pub space_id: Option<String>,
    pub space_name: Option<String>,
    /// Sensitivity of the space it is shared with, or of its source chat's.
    pub space_sensitivity: String,
    pub origin: MemoryOriginKind,
    pub learned_at: String,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub verified_at: Option<String>,
    pub forgotten: bool,
    pub superseded_by: Option<String>,
    pub evidence: Vec<MemoryEvidenceRecord>,
}

#[derive(Debug, Clone)]
pub struct MemoryCatalogPage {
    pub items: Vec<MemoryCatalogItemRecord>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MemoryRevisionRecord {
    pub id: String,
    pub label: String,
    pub state: String,
    pub learned_at: String,
    pub superseded_by: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MemoryDetailRecord {
    pub item: MemoryCatalogItemRecord,
    pub revisions: Vec<MemoryRevisionRecord>,
}

#[derive(Debug, Clone)]
pub struct MemorySpaceCountRecord {
    pub space_id: String,
    pub space_name: String,
    pub sensitivity: String,
    pub active_count: u32,
}

#[derive(Debug, Clone)]
pub struct MemorySummaryCountsRecord {
    pub active: u32,
    pub personal: u32,
    pub needs_verification: u32,
    pub expiring_soon: u32,
    pub archived: u32,
    pub by_space: Vec<MemorySpaceCountRecord>,
}

#[derive(sqlx::FromRow)]
struct CatalogRow {
    id: String,
    conversation_id: String,
    conversation_title: String,
    is_system_ledger: bool,
    label: String,
    kind: String,
    state: String,
    scope: String,
    space_id: Option<String>,
    space_name: Option<String>,
    space_sensitivity: Option<String>,
    learned_at: String,
    valid_from: Option<String>,
    valid_until: Option<String>,
    verified_at: Option<String>,
    forgotten: bool,
    superseded_by: Option<String>,
    is_pulled: bool,
}

fn classify_origin(conversation_id: &str, is_pulled: bool) -> MemoryOriginKind {
    if is_pulled {
        MemoryOriginKind::HubPulled
    } else if conversation_id.starts_with("manual_memory:") {
        MemoryOriginKind::Manual
    } else if conversation_id.starts_with("hub_inbox:") {
        MemoryOriginKind::HubProposed
    } else {
        MemoryOriginKind::ChatExtracted
    }
}

/// The columns of [`CatalogRow`], ending before any `WHERE`.
fn select_catalog_rows() -> QueryBuilder<Sqlite> {
    QueryBuilder::new(format!(
        "SELECT i.id, i.conversation_id, c.title AS conversation_title, c.is_system_ledger, \
                i.label, i.kind, i.state, {MEMORY_EFFECTIVE_SCOPE_SQL} AS scope, \
                cs_shared.id AS space_id, cs_shared.name AS space_name, \
                COALESCE(cs_shared.sensitivity, cs.sensitivity) AS space_sensitivity, \
                i.created_at AS learned_at, a.valid_from, a.valid_until, a.verified_at, \
                COALESCE(a.forgotten, 0) AS forgotten, i.superseded_by, \
                {IS_PULLED_SQL} AS is_pulled \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         LEFT JOIN conversation_spaces cs ON cs.id = c.space_id \
         LEFT JOIN conversation_spaces cs_shared ON cs_shared.id = {}",
        memory_shared_space_sql()
    ))
}

/// Lists global memory items using deterministic `(created_at DESC, id DESC)` keyset
/// pagination. Uses SQLite pushdown for ASCII text queries and cooperatively yielded
/// Rust Unicode case-insensitive streaming for non-ASCII queries.
pub async fn list_catalog(db: &Database, query: &MemoryCatalogQuery) -> Result<MemoryCatalogPage> {
    let page_size = query.page_size.clamp(1, MAX_MEMORY_CATALOG_PAGE_SIZE) as usize;
    let needle = query
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut read = db.begin_read().await?;
    let mut rows = if let Some(non_ascii) = needle.filter(|s| !s.is_ascii()) {
        scan_unicode_rows_on(&mut read, query, non_ascii, page_size).await?
    } else {
        fetch_catalog_rows_on(
            &mut read,
            query,
            needle,
            query.cursor.as_ref(),
            page_size + 1,
        )
        .await?
    };

    let has_more = rows.len() > page_size;
    rows.truncate(page_size);
    let next_cursor = if has_more {
        rows.last().map(|r| {
            MemoryCatalogCursor {
                created_at: r.learned_at.clone(),
                id: r.id.clone(),
            }
            .encode()
        })
    } else {
        None
    };

    let items = hydrate_rows_on(&mut read, rows).await?;
    read.commit().await?;
    Ok(MemoryCatalogPage { items, next_cursor })
}

async fn scan_unicode_rows_on(
    conn: &mut SqliteConnection,
    query: &MemoryCatalogQuery,
    needle: &str,
    page_size: usize,
) -> Result<Vec<CatalogRow>> {
    let needle_lower = needle.to_lowercase();
    let mut scan_cursor = query.cursor.clone();
    let mut matched: Vec<CatalogRow> = Vec::with_capacity(page_size + 1);

    loop {
        let batch = fetch_catalog_rows_on(
            conn,
            query,
            None,
            scan_cursor.as_ref(),
            UNICODE_SCAN_BATCH_SIZE,
        )
        .await?;
        let batch_len = batch.len();
        if let Some(last) = batch.last() {
            scan_cursor = Some(MemoryCatalogCursor {
                created_at: last.learned_at.clone(),
                id: last.id.clone(),
            });
        }
        for row in batch {
            if row.label.to_lowercase().contains(&needle_lower)
                || row
                    .conversation_title
                    .to_lowercase()
                    .contains(&needle_lower)
            {
                matched.push(row);
                if matched.len() > page_size {
                    break;
                }
            }
        }
        if matched.len() > page_size || batch_len < UNICODE_SCAN_BATCH_SIZE {
            break;
        }
        tokio::task::yield_now().await;
    }

    Ok(matched)
}

/// Loads live sidebar facet counts in a single read transaction.
pub async fn get_summary_counts(db: &Database) -> Result<MemorySummaryCountsRecord> {
    let mut read = db.begin_read().await?;
    let totals_sql = format!(
        "SELECT \
            COALESCE(SUM(is_current), 0) AS active_cnt, \
            COALESCE(SUM(is_current AND scope = 'personal'), 0) AS personal_cnt, \
            COALESCE(SUM(is_current AND verified_at IS NULL), 0) AS unverified_cnt, \
            COALESCE(SUM(is_current AND valid_until IS NOT NULL \
                AND julianday(valid_until) <= julianday('now', ?)), 0) AS expiring_cnt, \
            COALESCE(SUM(NOT is_current), 0) AS archived_cnt \
         FROM (SELECT COALESCE(({MEMORY_CURRENT_FILTER_SQL}), 0) AS is_current, \
                      {MEMORY_EFFECTIVE_SCOPE_SQL} AS scope, a.verified_at, a.valid_until \
               FROM conversation_memory_items i \
               JOIN conversations c ON c.id = i.conversation_id \
               LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id)"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(totals_sql))
        .bind(format!("+{EXPIRING_SOON_DAYS} days"))
        .fetch_one(&mut *read)
        .await?;

    let spaces_sql = format!(
        "SELECT cs.id, cs.name, cs.sensitivity, COUNT(m.space_id) AS active_count \
         FROM conversation_spaces cs \
         LEFT JOIN ( \
             SELECT {} AS space_id \
             FROM conversation_memory_items i \
             JOIN conversations c ON c.id = i.conversation_id \
             LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
             WHERE {MEMORY_CURRENT_FILTER_SQL} \
         ) m ON m.space_id = cs.id \
         WHERE cs.is_archived = 0 \
         GROUP BY cs.id, cs.name, cs.sensitivity \
         ORDER BY cs.sort_order ASC, cs.name ASC",
        memory_shared_space_sql()
    );
    let space_rows = sqlx::query(sqlx::AssertSqlSafe(spaces_sql))
        .fetch_all(&mut *read)
        .await?;
    read.commit().await?;

    let to_u32 = |v: i64| u32::try_from(v.max(0)).unwrap_or(u32::MAX);
    let by_space = space_rows
        .into_iter()
        .map(|r| MemorySpaceCountRecord {
            space_id: r.get("id"),
            space_name: r.get("name"),
            sensitivity: r.get("sensitivity"),
            active_count: to_u32(r.get::<i64, _>("active_count")),
        })
        .collect();

    Ok(MemorySummaryCountsRecord {
        active: to_u32(row.get::<i64, _>("active_cnt")),
        personal: to_u32(row.get::<i64, _>("personal_cnt")),
        needs_verification: to_u32(row.get::<i64, _>("unverified_cnt")),
        expiring_soon: to_u32(row.get::<i64, _>("expiring_cnt")),
        archived: to_u32(row.get::<i64, _>("archived_cnt")),
        by_space,
    })
}

/// Loads full detail for one memory item, including resolved evidence spans and
/// its complete supersession revision chain (newest first).
pub async fn get_detail(db: &Database, memory_id: &str) -> Result<MemoryDetailRecord> {
    let mut read = db.begin_read().await?;
    let mut qb = select_catalog_rows();
    qb.push(" WHERE i.id = ").push_bind(memory_id.to_owned());
    let row = qb
        .build_query_as::<CatalogRow>()
        .fetch_optional(&mut *read)
        .await?;

    let Some(row) = row else {
        read.commit().await?;
        return Err(AppError::NotFound("Memory item not found".into()));
    };

    let revisions = load_revision_chain_on(&mut read, memory_id).await?;
    let mut hydrated = hydrate_rows_on(&mut read, vec![row]).await?;
    read.commit().await?;
    let item = hydrated
        .pop()
        .ok_or_else(|| AppError::NotFound("Memory item not found".into()))?;
    Ok(MemoryDetailRecord { item, revisions })
}

async fn load_revision_chain_on(
    conn: &mut SqliteConnection,
    memory_id: &str,
) -> Result<Vec<MemoryRevisionRecord>> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut chain: Vec<MemoryRevisionRecord> = Vec::new();

    // Walk forward to the newest head first (cycle-guarded via `visited`).
    let mut head_id = memory_id.to_owned();
    loop {
        let next: Option<String> =
            sqlx::query_scalar("SELECT superseded_by FROM conversation_memory_items WHERE id = ?")
                .bind(&head_id)
                .fetch_optional(&mut *conn)
                .await?
                .flatten();
        match next {
            Some(next_id) if !visited.contains(&next_id) && next_id != head_id => {
                visited.insert(head_id);
                head_id = next_id;
            }
            _ => break,
        }
    }

    // Walk backwards from newest head via predecessor links (`superseded_by = current`).
    // Memories that were merged share one successor, so a version can have several.
    visited.clear();
    let mut to_visit = VecDeque::from([head_id]);
    while let Some(id) = to_visit.pop_front() {
        if !visited.insert(id.clone()) {
            continue;
        }
        let row = sqlx::query(
            "SELECT id, label, state, created_at, superseded_by \
             FROM conversation_memory_items WHERE id = ?",
        )
        .bind(&id)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(row) = row else { continue };
        chain.push(MemoryRevisionRecord {
            id: row.get("id"),
            label: row.get("label"),
            state: row.get("state"),
            learned_at: row.get("created_at"),
            superseded_by: row.get("superseded_by"),
        });
        let earlier: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM conversation_memory_items WHERE superseded_by = ? \
             ORDER BY created_at DESC, id DESC",
        )
        .bind(&id)
        .fetch_all(&mut *conn)
        .await?;
        to_visit.extend(earlier);
    }

    Ok(chain)
}

async fn fetch_catalog_rows_on(
    conn: &mut SqliteConnection,
    query: &MemoryCatalogQuery,
    ascii_needle: Option<&str>,
    cursor: Option<&MemoryCatalogCursor>,
    limit: usize,
) -> Result<Vec<CatalogRow>> {
    let mut qb = select_catalog_rows();
    qb.push(" WHERE 1 = 1");

    match query.lifecycle {
        MemoryLifecycleFilter::Active => {
            qb.push(format!(" AND {MEMORY_CURRENT_FILTER_SQL}"));
        }
        MemoryLifecycleFilter::NeedsVerification => {
            qb.push(format!(
                " AND {MEMORY_CURRENT_FILTER_SQL} AND a.verified_at IS NULL"
            ));
        }
        MemoryLifecycleFilter::ExpiringSoon => {
            qb.push(format!(
                " AND {MEMORY_CURRENT_FILTER_SQL} AND a.valid_until IS NOT NULL \
                  AND julianday(a.valid_until) <= julianday('now', "
            ))
            .push_bind(format!("+{EXPIRING_SOON_DAYS} days"))
            .push(")");
        }
        MemoryLifecycleFilter::Scheduled => {
            qb.push(
                " AND i.state = 'active' AND COALESCE(a.forgotten, 0) = 0 \
                  AND a.valid_from IS NOT NULL AND julianday(a.valid_from) > julianday('now')",
            );
        }
        MemoryLifecycleFilter::Expired => {
            qb.push(
                " AND i.state = 'active' AND COALESCE(a.forgotten, 0) = 0 \
                  AND a.valid_until IS NOT NULL AND julianday(a.valid_until) <= julianday('now')",
            );
        }
        MemoryLifecycleFilter::Forgotten => {
            qb.push(" AND COALESCE(a.forgotten, 0) = 1");
        }
        MemoryLifecycleFilter::Superseded => {
            qb.push(" AND i.state = 'superseded'");
        }
        MemoryLifecycleFilter::Archived => {
            // A row with an unreadable date is archived, as in the summary counts.
            qb.push(format!(
                " AND NOT COALESCE(({MEMORY_CURRENT_FILTER_SQL}), 0)"
            ));
        }
        MemoryLifecycleFilter::All => {}
    }

    if query.scope != MemoryScopeFilter::All {
        qb.push(format!(" AND {MEMORY_EFFECTIVE_SCOPE_SQL} = "))
            .push_bind(query.scope.as_str());
    }
    if let Some(space_id) = query.space_id.as_deref().filter(|s| !s.is_empty()) {
        qb.push(" AND cs_shared.id = ")
            .push_bind(space_id.to_owned());
    }

    if !query.kinds.is_empty() {
        let kind_strs: Vec<&str> = query.kinds.iter().map(|k| k.as_str()).collect();
        let kinds_json = serde_json::to_string(&kind_strs)?;
        qb.push(" AND i.kind IN (SELECT value FROM json_each(")
            .push_bind(kinds_json)
            .push("))");
    }

    if !query.origins.is_empty() {
        qb.push(" AND (");
        for (idx, origin) in query.origins.iter().enumerate() {
            if idx > 0 {
                qb.push(" OR ");
            }
            qb.push(match origin {
                MemoryOriginKind::HubPulled => IS_PULLED_SQL.to_owned(),
                MemoryOriginKind::Manual => format!("({IS_MANUAL_SQL} AND NOT {IS_PULLED_SQL})"),
                MemoryOriginKind::HubProposed => {
                    format!("({IS_HUB_INBOX_SQL} AND NOT {IS_PULLED_SQL})")
                }
                MemoryOriginKind::ChatExtracted => format!(
                    "(NOT {IS_MANUAL_SQL} AND NOT {IS_HUB_INBOX_SQL} AND NOT {IS_PULLED_SQL})"
                ),
            });
        }
        qb.push(")");
    }

    if let Some(needle) = ascii_needle {
        let lower = needle.to_ascii_lowercase();
        qb.push(" AND (instr(lower(i.label), ")
            .push_bind(lower.clone())
            .push(") > 0 OR instr(lower(c.title), ")
            .push_bind(lower)
            .push(") > 0)");
    }

    if let Some(c) = cursor {
        qb.push(" AND (i.created_at < ")
            .push_bind(c.created_at.clone())
            .push(" OR (i.created_at = ")
            .push_bind(c.created_at.clone())
            .push(" AND i.id < ")
            .push_bind(c.id.clone())
            .push("))");
    }

    qb.push(" ORDER BY i.created_at DESC, i.id DESC LIMIT ")
        .push_bind(limit as i64);

    let rows = qb
        .build_query_as::<CatalogRow>()
        .fetch_all(&mut *conn)
        .await?;
    Ok(rows)
}

async fn hydrate_rows_on(
    conn: &mut SqliteConnection,
    rows: Vec<CatalogRow>,
) -> Result<Vec<MemoryCatalogItemRecord>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let item_ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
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
    let evidence_rows: Vec<EvidenceRow> = sqlx::query_as(
        "SELECT e.item_id, e.message_id, e.sequence, e.role, e.purpose, \
                e.start_byte, e.end_byte, e.content_digest \
         FROM conversation_memory_evidence e \
         JOIN conversation_memory_items i ON i.id = e.item_id \
         JOIN conversation_messages m ON m.id = e.message_id AND m.conversation_id = i.conversation_id \
         WHERE e.item_id IN (SELECT value FROM json_each(?)) \
         ORDER BY e.item_id, e.ordinal",
    )
    .bind(serde_json::to_string(&item_ids)?)
    .fetch_all(&mut *conn)
    .await?;

    let message_ids: HashSet<&str> = evidence_rows
        .iter()
        .map(|e| e.message_id.as_str())
        .collect();
    let messages: Vec<(String, String, Option<String>)> = if message_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT id, content, metadata FROM conversation_messages \
             WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(&message_ids)?)
        .fetch_all(&mut *conn)
        .await?
    };

    let message_map: HashMap<String, (String, String)> = messages
        .into_iter()
        .map(|(id, content, metadata)| {
            let text = text_without_references(&content, metadata.as_deref()).into_owned();
            let digest = compute_digest(&text);
            (id, (text, digest))
        })
        .collect();

    let mut evidence_by_item: HashMap<String, Vec<MemoryEvidenceRecord>> = HashMap::new();
    for e in evidence_rows {
        let start = usize::try_from(e.start_byte).ok();
        let end = usize::try_from(e.end_byte).ok();
        let text = message_map
            .get(&e.message_id)
            .filter(|(_, digest)| *digest == e.content_digest)
            .and_then(|(content, _)| match (start, end) {
                (Some(s), Some(t)) => content.get(s..t).map(str::to_owned),
                _ => None,
            });
        evidence_by_item
            .entry(e.item_id)
            .or_default()
            .push(MemoryEvidenceRecord {
                message_id: e.message_id,
                sequence: e.sequence,
                role: e.role,
                purpose: e.purpose,
                start_byte: u32::try_from(e.start_byte.max(0)).unwrap_or(u32::MAX),
                end_byte: u32::try_from(e.end_byte.max(0)).unwrap_or(u32::MAX),
                text,
            });
    }

    Ok(rows
        .into_iter()
        .map(|r| {
            let origin = classify_origin(&r.conversation_id, r.is_pulled);
            let evidence = evidence_by_item.remove(&r.id).unwrap_or_default();
            MemoryCatalogItemRecord {
                id: r.id,
                conversation_id: r.conversation_id,
                conversation_title: r.conversation_title,
                is_system_ledger: r.is_system_ledger,
                label: r.label,
                kind: r.kind,
                state: r.state,
                scope: r.scope,
                space_id: r.space_id,
                space_name: r.space_name,
                space_sensitivity: r.space_sensitivity.unwrap_or_else(|| "personal".to_owned()),
                origin,
                learned_at: r.learned_at,
                valid_from: r.valid_from,
                valid_until: r.valid_until,
                verified_at: r.verified_at,
                forgotten: r.forgotten,
                superseded_by: r.superseded_by,
                evidence,
            }
        })
        .collect())
}
