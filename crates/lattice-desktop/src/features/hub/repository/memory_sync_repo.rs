//! Read-only SQLite backing store for the tombstone-capable Hub → Spoke memory
//! sync feed (`GET /v1/sync/memories`).
//!
//! Enforces the same vault, sensitivity, `personal`, and
//! `conversation_memory_state` readiness rules as [`super::memory_repo`], while
//! intentionally omitting `valid_from`/`valid_until` cutoffs and returning
//! `active`, `resolved`, `superseded`, and standalone tombstone rows via
//! `UNION ALL` so spokes preserve temporal validity and apply explicit
//! tombstones even after hard deletions, conversation deletes, or un-sharing.
//!
//! Security & privacy invariants:
//! - Private `conversation`/`folder`/`course`/`review` items never get a
//!   `hub_memory_tombstones` row and can never leak.
//! - `personal` tombstones require `include_personal_memory` across every
//!   `VaultSelector` variant (no `cs.id IS NOT NULL` join required because the
//!   originating conversation may have been deleted).
//! - `origin_operation_id` is exposed **only** when `origin_client_id` equals
//!   the authenticated `caller`, preventing cross-client operation-ID leaks or
//!   collision-based overwrites on spokes.

use super::memory_repo::{push_memory_scope, push_vault_membership};
use super::scope_sql::{sensitivity_rank_sql, SensitivityAlias};
use crate::features::hub::scope::{
    decode_sync_seq_cursor, encode_sync_seq_cursor, parse_timestamp, required_timestamp,
    sensitivity_rank, sound_row,
};
use crate::infrastructure::persistence::memory_ledger::MEMORY_STATE_READY_FILTER_SQL;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ClientId, FactKind, FactScope, GrantableSensitivity, HubError, HubResult, MemoryId,
    MemorySyncEntry, MemorySyncPage, MemorySyncQuery, MemorySyncScopeSummary, MemorySyncStatus,
    OperationId, Validity, VaultId,
};
use lattice_hub::policy::EffectiveScope;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};
use std::str::FromStr;

/// Soft cumulative statement-byte budget per `GET /v1/sync/memories` page.
///
/// Sized well below `SpokeHttpClient`'s 16 MiB JSON response limit to leave
/// headroom for JSON escaping and metadata overhead. At least one entry is
/// always returned so a single large memory never stalls cursor pagination.
const MAX_MEMORY_SYNC_PAGE_STATEMENT_BYTES: usize = 2 * 1024 * 1024;

/// Result of a `hub_memory_tombstones` retention sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrunedTombstones {
    /// Number of tombstone rows deleted.
    pub deleted: u64,
    /// Updated `hub_scope_state.min_retained_sync_seq` floor.
    pub min_retained_sync_seq: i64,
}

/// Prunes `hub_memory_tombstones` rows strictly older than `older_than_rfc3339`
/// and advances `hub_scope_state.min_retained_sync_seq` atomically in one write
/// transaction so any spoke whose incremental cursor predates the retained
/// floor receives [`HubError::InvalidCursor`] and performs a safe full resync.
pub async fn prune_memory_tombstones(
    db: &Database,
    older_than_rfc3339: &str,
) -> HubResult<PrunedTombstones> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin tombstone prune tx: {err}")))?;

    let max_pruned_seq: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(sync_seq) FROM hub_memory_tombstones WHERE tombstoned_at < ?",
    )
    .bind(older_than_rfc3339)
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to scan tombstones for pruning: {err}")))?;

    let deleted = if let Some(max_seq) = max_pruned_seq {
        let deleted = sqlx::query(
            "DELETE FROM hub_memory_tombstones WHERE tombstoned_at < ? AND sync_seq <= ?",
        )
        .bind(older_than_rfc3339)
        .bind(max_seq)
        .execute(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to delete expired tombstones: {err}")))?
        .rows_affected();

        // Advance floor to `max_seq + 1` (the lowest `sync_seq` with zero pruned
        // tombstones at or above it) so a spoke cursor mid-way through a shared
        // `max_seq` batch cannot silently miss a pruned tombstone sharing `max_seq`.
        let next_floor = max_seq.saturating_add(1);
        sqlx::query(
            "UPDATE hub_scope_state \
             SET min_retained_sync_seq = MAX(min_retained_sync_seq, ?) \
             WHERE id = 1",
        )
        .bind(next_floor)
        .execute(&mut *tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to advance min_retained_sync_seq: {err}"))
        })?;
        deleted
    } else {
        0
    };

    let min_retained_sync_seq: i64 =
        sqlx::query_scalar("SELECT min_retained_sync_seq FROM hub_scope_state WHERE id = 1")
            .fetch_one(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to read min_retained_sync_seq: {err}"))
            })?;

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit tombstone prune tx: {err}")))?;

    Ok(PrunedTombstones {
        deleted,
        min_retained_sync_seq,
    })
}

/// Lists in-scope memory sync entries ordered deterministically by
/// `(sync_seq ASC, id ASC)`, along with the caller's current scope summary
/// for spoke-side scope-revocation pruning.
pub async fn list_memory_sync_entries(
    db: &Database,
    q: &MemorySyncQuery,
    scope: &EffectiveScope,
    caller: &ClientId,
) -> HubResult<MemorySyncPage> {
    let Some(ceiling) = scope.read_ceiling() else {
        return Ok(MemorySyncPage {
            items: Vec::new(),
            next_cursor: None,
            watermark: None,
            omitted: 0,
            scope_summary: MemorySyncScopeSummary {
                include_personal_memory: false,
                accessible_vaults: Vec::new(),
            },
        });
    };

    let decoded_cursor = q.cursor.as_ref().map(decode_sync_seq_cursor).transpose()?;

    let include_personal =
        scope.include_personal_memory() && ceiling >= GrantableSensitivity::PERSONAL;
    let ceiling_rank = sensitivity_rank(ceiling.as_sensitivity());

    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT feed.id, feed.kind, feed.label, feed.state, feed.created_at, feed.updated_at, \
                feed.scope_kind, feed.scope_key, feed.valid_from, feed.valid_until, \
                feed.verified_at, feed.is_tombstone, feed.conv_space_id, \
                feed.origin_client_id, feed.origin_operation_id, feed.sync_seq \
         FROM ( \
             SELECT i.id AS id, i.kind AS kind, i.label AS label, i.state AS state, \
                    i.created_at AS created_at, i.updated_at AS updated_at, \
                    a.scope_kind AS scope_kind, a.scope_key AS scope_key, \
                    a.valid_from AS valid_from, a.valid_until AS valid_until, \
                    a.verified_at AS verified_at, 0 AS is_tombstone, \
                    c.space_id AS conv_space_id, \
                    o.client_id AS origin_client_id, o.operation_id AS origin_operation_id, \
                    i.sync_seq AS sync_seq \
             FROM conversation_memory_items i \
             JOIN conversations c ON c.id = i.conversation_id \
             LEFT JOIN conversation_memory_state s ON s.conversation_id = i.conversation_id \
             LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
             LEFT JOIN conversation_spaces cs ON cs.id = c.space_id \
             LEFT JOIN conversation_spaces cs_scope \
                 ON a.scope_kind = 'space' AND cs_scope.id = a.scope_key \
             LEFT JOIN hub_memory_origins o ON o.item_id = i.id \
             WHERE 1 = 1 AND COALESCE(a.forgotten, 0) = 0",
    );
    qb.push(" AND ");
    qb.push(MEMORY_STATE_READY_FILTER_SQL);
    push_memory_scope(&mut qb, scope, ceiling)?;
    if let Some((after_sync_seq, _)) = decoded_cursor {
        qb.push(" AND i.sync_seq >= ");
        qb.push_bind(after_sync_seq);
    }

    // Arm 2: standalone tombstones (forgotten, hard-deleted, conversation-deleted,
    // or un-shared). Deduplicated per `item_id` (most recent visible tombstone)
    // and suppressed whenever the item is currently visible in the live arm for
    // this caller (e.g. moved from one granted space to another).
    qb.push(
        " UNION ALL \
         SELECT ht.item_id AS id, COALESCE(mi.kind, 'user_fact') AS kind, \
                '' AS label, 'forgotten' AS state, \
                COALESCE(mi.created_at, ht.tombstoned_at) AS created_at, \
                ht.tombstoned_at AS updated_at, \
                ht.scope_kind AS scope_kind, NULLIF(ht.scope_key, '') AS scope_key, \
                NULL AS valid_from, NULL AS valid_until, NULL AS verified_at, \
                1 AS is_tombstone, ht.scope_key AS conv_space_id, \
                ht.origin_client_id AS origin_client_id, \
                ht.origin_operation_id AS origin_operation_id, \
                ht.sync_seq AS sync_seq \
         FROM ( \
             SELECT t.item_id, t.scope_kind, t.scope_key, t.origin_client_id, \
                    t.origin_operation_id, t.tombstoned_at, t.sync_seq, \
                    ROW_NUMBER() OVER ( \
                        PARTITION BY t.item_id \
                        ORDER BY t.sync_seq DESC, t.tombstoned_at DESC, t.scope_kind DESC, t.scope_key DESC \
                    ) AS rn \
             FROM hub_memory_tombstones t \
             LEFT JOIN conversation_spaces cs_ht \
                 ON t.scope_kind = 'space' AND cs_ht.id = t.scope_key \
             LEFT JOIN conversation_spaces cs_src \
                 ON t.scope_kind = 'personal' AND cs_src.id = t.source_space_id \
             WHERE 1 = 1",
    );
    // Safe pushdown: `ROW_NUMBER()` selects the maximum `t.sync_seq` per
    // `item_id`. Any `item_id` whose max tombstone `sync_seq` is `< after_sync_seq`
    // is excluded by the outer cursor predicate anyway, while any `item_id` with
    // at least one tombstone `>= after_sync_seq` retains its true maximum row.
    if let Some((after_sync_seq, _)) = decoded_cursor {
        qb.push(" AND t.sync_seq >= ");
        qb.push_bind(after_sync_seq);
    }
    qb.push(" AND ( (t.scope_kind = 'space' AND cs_ht.id IS NOT NULL AND (");
    qb.push(sensitivity_rank_sql(SensitivityAlias::TombstoneSpace));
    qb.push(") <= ");
    qb.push_bind(ceiling_rank);
    push_vault_membership(&mut qb, "t.scope_key", scope.vaults())?;
    qb.push(")");
    if include_personal {
        qb.push(
            " OR (t.scope_kind = 'personal' \
                  AND (t.source_sensitivity IS NOT NULL OR cs_src.id IS NOT NULL) AND (",
        );
        qb.push(sensitivity_rank_sql(SensitivityAlias::TombstoneSourceSpace));
        qb.push(") <= ");
        qb.push_bind(ceiling_rank);
        qb.push(")");
    }
    qb.push(
        ") \
         ) ht \
         LEFT JOIN conversation_memory_items mi ON mi.id = ht.item_id \
         WHERE ht.rn = 1 AND NOT EXISTS ( \
             SELECT 1 \
             FROM conversation_memory_items i \
             JOIN conversations c ON c.id = i.conversation_id \
             LEFT JOIN conversation_memory_state s ON s.conversation_id = i.conversation_id \
             LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
             LEFT JOIN conversation_spaces cs ON cs.id = c.space_id \
             LEFT JOIN conversation_spaces cs_scope \
                 ON a.scope_kind = 'space' AND cs_scope.id = a.scope_key \
             WHERE i.id = ht.item_id AND COALESCE(a.forgotten, 0) = 0",
    );
    qb.push(" AND ");
    qb.push(MEMORY_STATE_READY_FILTER_SQL);
    push_memory_scope(&mut qb, scope, ceiling)?;
    qb.push(") ) AS feed WHERE 1 = 1");

    if let Some((after_sync_seq, ref after_id)) = decoded_cursor {
        qb.push(" AND (feed.sync_seq > ");
        qb.push_bind(after_sync_seq);
        qb.push(" OR (feed.sync_seq = ");
        qb.push_bind(after_sync_seq);
        qb.push(" AND feed.id > ");
        qb.push_bind(after_id);
        qb.push("))");
    }

    let fetch = q.limit.saturating_add(1) as i64;
    qb.push(" ORDER BY feed.sync_seq ASC, feed.id ASC LIMIT ");
    qb.push_bind(fetch);

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    if let Some((after_sync_seq, _)) = decoded_cursor {
        let min_retained_sync_seq: i64 =
            sqlx::query_scalar("SELECT min_retained_sync_seq FROM hub_scope_state WHERE id = 1")
                .fetch_one(&mut *read)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to read min_retained_sync_seq: {err}"))
                })?;
        if min_retained_sync_seq > 0 && after_sync_seq < min_retained_sync_seq {
            return Err(HubError::InvalidCursor);
        }
    }
    let mut rows =
        qb.build().fetch_all(&mut *read).await.map_err(|err| {
            HubError::Internal(format!("failed to list memory sync entries: {err}"))
        })?;
    let accessible_vaults = load_accessible_vaults_on(&mut read, scope, ceiling_rank).await?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let mut has_more = rows.len() > q.limit;
    if has_more {
        rows.truncate(q.limit);
    }

    let mut last_key: Option<(i64, String)> = None;
    let mut items = Vec::with_capacity(rows.len());
    let mut omitted = 0;
    let mut total_statement_bytes: usize = 0;
    for row in rows {
        let sync_seq: i64 = row.get("sync_seq");
        let id_raw: String = row.get("id");
        let Some(entry) = sound_row("memory", &id_raw, row_to_sync_entry(row, caller)) else {
            omitted += 1;
            last_key = Some((sync_seq, id_raw));
            continue;
        };
        let next_bytes = total_statement_bytes.saturating_add(entry.statement.len());
        if !items.is_empty() && next_bytes > MAX_MEMORY_SYNC_PAGE_STATEMENT_BYTES {
            has_more = true;
            break;
        }
        total_statement_bytes = next_bytes;
        last_key = Some((sync_seq, id_raw));
        items.push(entry);
    }

    let watermark = last_key
        .as_ref()
        .map(|(sync_seq, id)| encode_sync_seq_cursor(*sync_seq, id))
        .transpose()?;
    let next_cursor = if has_more { watermark.clone() } else { None };

    Ok(MemorySyncPage {
        items,
        next_cursor,
        watermark,
        omitted,
        scope_summary: MemorySyncScopeSummary {
            include_personal_memory: include_personal,
            accessible_vaults,
        },
    })
}

async fn load_accessible_vaults_on(
    conn: &mut SqliteConnection,
    scope: &EffectiveScope,
    ceiling_rank: i64,
) -> HubResult<Vec<VaultId>> {
    let mut qb = QueryBuilder::<Sqlite>::new("SELECT cs.id FROM conversation_spaces cs WHERE (");
    qb.push(sensitivity_rank_sql(SensitivityAlias::Space));
    qb.push(") <= ");
    qb.push_bind(ceiling_rank);
    push_vault_membership(&mut qb, "cs.id", scope.vaults())?;
    qb.push(" ORDER BY cs.id ASC");

    let rows =
        qb.build().fetch_all(&mut *conn).await.map_err(|err| {
            HubError::Internal(format!("failed to list accessible vaults: {err}"))
        })?;
    let mut vaults = Vec::with_capacity(rows.len());
    for row in rows {
        let id_raw: String = row.get("id");
        vaults.push(
            VaultId::new(id_raw).map_err(|err| {
                HubError::Internal(format!("invalid vault id in database: {err}"))
            })?,
        );
    }
    Ok(vaults)
}

fn row_to_sync_entry(row: SqliteRow, caller: &ClientId) -> HubResult<MemorySyncEntry> {
    let id_raw: String = row.get("id");
    let kind_raw: String = row.get("kind");
    let label: String = row.get("label");
    let state_raw: String = row.get("state");
    let is_tombstone: i64 = row.get("is_tombstone");
    let created_at_raw: String = row.get("created_at");
    let updated_at_raw: String = row.get("updated_at");
    let scope_kind: Option<String> = row.get("scope_kind");
    let scope_key: Option<String> = row.get("scope_key");
    let valid_from: Option<String> = row.get("valid_from");
    let valid_until: Option<String> = row.get("valid_until");
    let verified_at: Option<String> = row.get("verified_at");
    let conv_space_id: String = row.get("conv_space_id");
    let origin_client_raw: Option<String> = row.get("origin_client_id");
    let origin_op_raw: Option<String> = row.get("origin_operation_id");

    let kind = FactKind::from_str(&kind_raw)
        .map_err(|err| HubError::Internal(format!("invalid memory kind in database: {err}")))?;
    let status = if is_tombstone != 0 {
        MemorySyncStatus::Forgotten
    } else if state_raw == "resolved" {
        MemorySyncStatus::Resolved
    } else if state_raw == "superseded" {
        MemorySyncStatus::Superseded
    } else {
        MemorySyncStatus::Active
    };

    let scope =
        match scope_kind.as_deref() {
            Some("personal") => FactScope::Personal,
            Some("space") => {
                let vault = scope_key.ok_or_else(|| {
                    HubError::Internal("space-scoped memory missing scope_key".into())
                })?;
                FactScope::Space(VaultId::new(vault).map_err(|err| {
                    HubError::Internal(format!("invalid memory scope_key: {err}"))
                })?)
            }
            None => FactScope::Space(VaultId::new(conv_space_id).map_err(|err| {
                HubError::Internal(format!("invalid conversation space_id: {err}"))
            })?),
            Some(other) => {
                return Err(HubError::Internal(format!(
                    "unexpected memory scope_kind returned from sync query: {other}"
                )));
            }
        };

    // Only expose `origin_operation_id` back to the exact client that wrote it.
    let origin_operation_id = if origin_client_raw.as_deref() == Some(caller.as_str()) {
        origin_op_raw
            .map(OperationId::new)
            .transpose()
            .map_err(|err| {
                HubError::Internal(format!("invalid origin_operation_id in db: {err}"))
            })?
    } else {
        None
    };

    let created_at = required_timestamp("created_at", &created_at_raw)?;
    let updated_at = required_timestamp("updated_at", &updated_at_raw)?;

    Ok(MemorySyncEntry {
        id: MemoryId::new(id_raw)
            .map_err(|err| HubError::Internal(format!("invalid memory id: {err}")))?,
        statement: if is_tombstone != 0 {
            String::new()
        } else {
            label
        },
        kind,
        scope,
        status,
        validity: Validity {
            valid_from: valid_from.as_deref().and_then(parse_timestamp),
            valid_until: valid_until.as_deref().and_then(parse_timestamp),
            verified_at: verified_at.as_deref().and_then(parse_timestamp),
        },
        origin_operation_id,
        created_at,
        updated_at,
    })
}
