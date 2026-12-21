//! Read-only SQLite backing store for the tombstone-capable Hub → Spoke memory
//! sync feed (`GET /v1/sync/memories`).
//!
//! Enforces the same vault, sensitivity, `personal`, and
//! `conversation_memory_state` readiness rules as [`super::memory_repo`], while
//! intentionally omitting `valid_from`/`valid_until` cutoffs and returning
//! `active`, `forgotten`, and `superseded` rows so spokes preserve temporal
//! validity and apply explicit tombstones rather than inferring deletions.
//!
//! Forgotten tombstones are matched strictly against `hub_memory_tombstones`
//! (recorded by `memory_ledger::forget_memory_tx` before clearing
//! `scope_kind = 'conversation'`). Private `conversation`/`folder`/`course`
//! items — whether forgotten or resolved — never get a tombstone row and can
//! never leak, and forgotten `personal` items stay gated on
//! `include_personal_memory` across every `VaultSelector` variant.

use super::memory_repo::{push_memory_scope, push_vault_membership};
use super::scope_sql::{sensitivity_rank_sql, SensitivityAlias};
use crate::features::hub::scope::{
    decode_recall_cursor, encode_recall_cursor, parse_timestamp, sensitivity_rank,
};
use chrono::Utc;
use lattice_core::domain::conversation::memory::MEMORY_STATE_READY_FILTER_SQL;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    FactKind, FactScope, GrantableSensitivity, HubError, HubResult, ListPage, MemoryId,
    MemorySyncEntry, MemorySyncQuery, MemorySyncStatus, OperationId, Validity, VaultId,
};
use lattice_hub::policy::EffectiveScope;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};
use std::str::FromStr;

/// Lists in-scope memory sync entries ordered deterministically by
/// `(updated_at ASC, id ASC)`.
pub async fn list_memory_sync_entries(
    db: &Database,
    q: &MemorySyncQuery,
    scope: &EffectiveScope,
) -> HubResult<ListPage<MemorySyncEntry>> {
    let Some(ceiling) = scope.read_ceiling() else {
        return Ok(ListPage::new(Vec::new(), None));
    };

    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT i.id, i.kind, i.label, i.state, i.created_at, i.updated_at, \
                a.scope_kind, a.scope_key, a.valid_from, a.valid_until, a.verified_at, \
                COALESCE(a.forgotten, 0) AS forgotten, \
                c.space_id AS conv_space_id, \
                o.operation_id AS origin_operation_id, \
                ht.scope_kind AS tb_scope_kind, ht.scope_key AS tb_scope_key \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_state s ON s.conversation_id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         LEFT JOIN conversation_spaces cs ON cs.id = c.space_id \
         LEFT JOIN conversation_spaces cs_scope ON a.scope_kind = 'space' AND cs_scope.id = a.scope_key \
         LEFT JOIN hub_memory_origins o ON o.item_id = i.id \
         LEFT JOIN hub_memory_tombstones ht ON ht.item_id = i.id \
         LEFT JOIN conversation_spaces cs_ht ON ht.scope_kind = 'space' AND cs_ht.id = ht.scope_key \
         WHERE 1 = 1",
    );
    qb.push(" AND ");
    qb.push(MEMORY_STATE_READY_FILTER_SQL);
    push_sync_scope(&mut qb, scope, ceiling)?;

    if let Some(ref cursor) = q.cursor {
        let (after_updated_at, after_id) = decode_recall_cursor(cursor)?;
        qb.push(" AND (i.updated_at > ");
        qb.push_bind(after_updated_at.clone());
        qb.push(" OR (i.updated_at = ");
        qb.push_bind(after_updated_at);
        qb.push(" AND i.id > ");
        qb.push_bind(after_id);
        qb.push("))");
    }

    let fetch = q.limit.saturating_add(1) as i64;
    qb.push(" ORDER BY i.updated_at ASC, i.id ASC LIMIT ");
    qb.push_bind(fetch);

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let mut rows =
        qb.build().fetch_all(&mut *read).await.map_err(|err| {
            HubError::Internal(format!("failed to list memory sync entries: {err}"))
        })?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let has_more = rows.len() > q.limit;
    if has_more {
        rows.truncate(q.limit);
    }

    let mut last_key: Option<(String, String)> = None;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let updated_at: String = row.get("updated_at");
        let id_raw: String = row.get("id");
        last_key = Some((updated_at, id_raw));
        items.push(row_to_sync_entry(row)?);
    }

    let next = match (has_more, last_key) {
        (true, Some((updated_at, id))) => Some(encode_recall_cursor(&updated_at, &id)?),
        _ => None,
    };

    Ok(ListPage::new(items, next))
}

fn push_sync_scope(
    qb: &mut QueryBuilder<Sqlite>,
    scope: &EffectiveScope,
    ceiling: GrantableSensitivity,
) -> HubResult<()> {
    let ceiling_rank = sensitivity_rank(ceiling.as_sensitivity());
    let include_personal =
        scope.include_personal_memory() && ceiling >= GrantableSensitivity::PERSONAL;

    // 1. Live / superseded / non-forgotten resolved items use their current
    //    scope via the exact same `push_memory_scope` predicate as `recall`.
    qb.push(" AND ((1 = 1");
    push_memory_scope(qb, scope, ceiling)?;
    qb.push(")");

    // 2. Forgotten items emit tombstones strictly under the pre-forget scope
    //    captured in `hub_memory_tombstones` (so private `'conversation'` /
    //    `'folder'` / `'course'` items never leak, and `'personal'` tombstones
    //    require `include_personal` across every `VaultSelector` variant).
    qb.push(" OR (COALESCE(a.forgotten, 0) = 1 AND ht.item_id IS NOT NULL AND (");
    qb.push("(ht.scope_kind = 'space' AND cs_ht.id IS NOT NULL AND (");
    qb.push(sensitivity_rank_sql(SensitivityAlias::TombstoneSpace));
    qb.push(") <= ");
    qb.push_bind(ceiling_rank);
    push_vault_membership(qb, "ht.scope_key", scope.vaults())?;
    qb.push(")");
    if include_personal {
        qb.push(" OR (ht.scope_kind = 'personal' AND cs.id IS NOT NULL AND (");
        qb.push(sensitivity_rank_sql(SensitivityAlias::Space));
        qb.push(") <= ");
        qb.push_bind(ceiling_rank);
        qb.push(")");
    }
    qb.push(")))");
    Ok(())
}

fn row_to_sync_entry(row: SqliteRow) -> HubResult<MemorySyncEntry> {
    let id_raw: String = row.get("id");
    let kind_raw: String = row.get("kind");
    let label: String = row.get("label");
    let state_raw: String = row.get("state");
    let forgotten: i64 = row.get("forgotten");
    let created_at_raw: String = row.get("created_at");
    let updated_at_raw: String = row.get("updated_at");
    let scope_kind: Option<String> = row.get("scope_kind");
    let scope_key: Option<String> = row.get("scope_key");
    let tb_scope_kind: Option<String> = row.get("tb_scope_kind");
    let tb_scope_key: Option<String> = row.get("tb_scope_key");
    let valid_from: Option<String> = row.get("valid_from");
    let valid_until: Option<String> = row.get("valid_until");
    let verified_at: Option<String> = row.get("verified_at");
    let conv_space_id: String = row.get("conv_space_id");
    let origin_op_raw: Option<String> = row.get("origin_operation_id");

    let kind = FactKind::from_str(&kind_raw)
        .map_err(|err| HubError::Internal(format!("invalid memory kind in database: {err}")))?;
    let status = if forgotten != 0 || state_raw == "resolved" {
        MemorySyncStatus::Forgotten
    } else if state_raw == "superseded" {
        MemorySyncStatus::Superseded
    } else {
        MemorySyncStatus::Active
    };

    let (eff_kind, eff_key) = if forgotten != 0 {
        (tb_scope_kind.as_deref(), tb_scope_key.as_deref())
    } else {
        (scope_kind.as_deref(), scope_key.as_deref())
    };
    let scope =
        match eff_kind {
            Some("personal") => FactScope::Personal,
            Some("space") => {
                let vault = eff_key.ok_or_else(|| {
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

    let origin_operation_id = origin_op_raw
        .map(OperationId::new)
        .transpose()
        .map_err(|err| HubError::Internal(format!("invalid origin_operation_id in db: {err}")))?;

    let created_at = parse_timestamp(&created_at_raw).unwrap_or_else(Utc::now);
    let updated_at = parse_timestamp(&updated_at_raw).unwrap_or(created_at);

    Ok(MemorySyncEntry {
        id: MemoryId::new(id_raw)
            .map_err(|err| HubError::Internal(format!("invalid memory id: {err}")))?,
        statement: label,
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
