//! Scoped deterministic recall over `conversation_memory_items`.
//!
//! Enforces every `conversation_memory_attributes.scope_kind` invariant from
//! design §5.4:
//! - `'space'`: governed by that space's sensitivity and grant.
//! - `NULL`: inherits the source conversation's space sensitivity and grant.
//! - `'personal'`: visible only when `scope.include_personal_memory()` is true
//!   (which also requires `read_ceiling >= Personal`) **and** the source
//!   conversation's space is neither `restricted` nor above `read_ceiling`.
//! - `'conversation'`, `'folder'`, `'course'`: never exposed over the hub.

use super::scope_sql::{sensitivity_rank_sql, SensitivityAlias};
use crate::features::hub::scope::{
    decode_recall_cursor, encode_recall_cursor, parse_timestamp, required_timestamp,
    sensitivity_rank, sound_row, vault_ids_json,
};
use crate::infrastructure::persistence::memory_ledger::{
    MEMORY_POOL_SHARED_KINDS_SQL, MEMORY_POOL_SPACE_CHAT_FILTER_SQL, MEMORY_STATE_READY_FILTER_SQL,
};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ClientId, FactKind, FactScope, GrantableSensitivity, HubError, HubResult, InstanceId, ListPage,
    MemoryFact, MemoryId, Provenance, RecallQuery, Trust, Validity, VaultId, VaultSelector,
};
use lattice_hub::policy::EffectiveScope;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};
use std::str::FromStr;

fn push_memory_select_base(qb: &mut QueryBuilder<Sqlite>, active_only: bool) {
    qb.push(
        "SELECT i.id, i.kind, i.label, i.created_at, i.updated_at, i.state, \
                a.scope_kind, a.scope_key, a.valid_from, a.valid_until, a.verified_at, \
                COALESCE(a.forgotten, 0) AS forgotten, \
                c.space_id AS conv_space_id, \
                o.client_id AS origin_client_id \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_state s ON s.conversation_id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         LEFT JOIN conversation_spaces cs ON cs.id = c.space_id \
         LEFT JOIN conversation_spaces cs_scope ON a.scope_kind = 'space' AND cs_scope.id = a.scope_key \
         LEFT JOIN hub_memory_origins o ON o.item_id = i.id \
         WHERE 1 = 1",
    );
    qb.push(" AND ");
    qb.push(MEMORY_STATE_READY_FILTER_SQL);
    if active_only {
        qb.push(
            " AND i.state = 'active' \
              AND COALESCE(a.forgotten, 0) = 0 \
              AND (a.valid_from IS NULL OR julianday(a.valid_from) <= julianday('now')) \
              AND (a.valid_until IS NULL OR julianday(a.valid_until) > julianday('now'))",
        );
    }
}

/// Recalls permitted memory facts ordered deterministically by `(created_at, id)`.
pub async fn recall_memories(
    db: &Database,
    q: &RecallQuery,
    scope: &EffectiveScope,
    instance_id: &InstanceId,
) -> HubResult<ListPage<MemoryFact>> {
    let Some(ceiling) = scope.read_ceiling() else {
        return Ok(ListPage::new(Vec::new(), None));
    };

    let mut qb = QueryBuilder::<Sqlite>::new("");
    push_memory_select_base(&mut qb, true);
    push_memory_scope(&mut qb, scope, ceiling)?;

    if !q.kinds.is_empty() {
        let kind_names: Vec<&str> = q.kinds.iter().copied().map(FactKind::as_str).collect();
        let kinds_json = serde_json::to_string(&kind_names)
            .map_err(|err| HubError::Internal(format!("failed to serialize fact kinds: {err}")))?;
        qb.push(" AND i.kind IN (SELECT value FROM json_each(");
        qb.push_bind(kinds_json);
        qb.push("))");
    }

    if let Some(ref text) = q.text {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            qb.push(" AND instr(lower(i.label), lower(");
            qb.push_bind(trimmed.to_owned());
            qb.push(")) > 0");
        }
    }

    if let Some(ref cursor) = q.cursor {
        let (after_created_at, after_id) = decode_recall_cursor(cursor)?;
        qb.push(" AND (i.created_at > ");
        qb.push_bind(after_created_at.clone());
        qb.push(" OR (i.created_at = ");
        qb.push_bind(after_created_at);
        qb.push(" AND i.id > ");
        qb.push_bind(after_id);
        qb.push("))");
    }

    let fetch = q.limit.saturating_add(1) as i64;
    qb.push(" ORDER BY i.created_at ASC, i.id ASC LIMIT ");
    qb.push_bind(fetch);

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let mut rows = qb
        .build()
        .fetch_all(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to recall memories: {err}")))?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let has_more = rows.len() > q.limit;
    if has_more {
        rows.truncate(q.limit);
    }

    let mut omitted = 0;
    let mut last_key: Option<(String, String)> = None;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let created_at: String = row.get("created_at");
        let id_raw: String = row.get("id");
        match sound_row("memory", &id_raw, row_to_memory_fact(row, instance_id)) {
            Some(fact) => items.push(fact),
            None => omitted += 1,
        }
        last_key = Some((created_at, id_raw));
    }

    let next = match (has_more, last_key) {
        (true, Some((created_at, id))) => Some(encode_recall_cursor(&created_at, &id)?),
        _ => None,
    };

    Ok(ListPage::new(items, next).with_omitted(omitted))
}

/// Fetches a single active, non-forgotten memory fact strictly under `scope`.
///
/// Returns `Ok(None)` when the item does not exist, is forgotten, is restricted,
/// or lies outside `scope`, preventing ID-existence oracles.
pub async fn get_memory_by_id(
    db: &Database,
    id: &MemoryId,
    scope: &EffectiveScope,
    instance_id: &InstanceId,
) -> HubResult<Option<MemoryFact>> {
    let Some(ceiling) = scope.read_ceiling() else {
        return Ok(None);
    };

    let mut qb = QueryBuilder::<Sqlite>::new("");
    push_memory_select_base(&mut qb, true);
    qb.push(" AND i.id = ");
    qb.push_bind(id.as_str().to_owned());
    push_memory_scope(&mut qb, scope, ceiling)?;
    qb.push(" LIMIT 1");

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let row = qb
        .build()
        .fetch_optional(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to read memory by id: {err}")))?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    row.map(|row| row_to_memory_fact(row, instance_id))
        .transpose()
}

pub(super) fn push_memory_scope(
    qb: &mut QueryBuilder<Sqlite>,
    scope: &EffectiveScope,
    ceiling: GrantableSensitivity,
) -> HubResult<()> {
    let ceiling_rank = sensitivity_rank(ceiling.as_sensitivity());
    let include_personal =
        scope.include_personal_memory() && ceiling >= GrantableSensitivity::PERSONAL;

    qb.push(" AND (");
    // Branch 1: explicit 'space' scope
    qb.push("(a.scope_kind = 'space' AND cs_scope.id IS NOT NULL AND (");
    qb.push(sensitivity_rank_sql(SensitivityAlias::ScopedSpace));
    qb.push(") <= ");
    qb.push_bind(ceiling_rank);
    push_vault_membership(qb, "a.scope_key", scope.vaults())?;
    qb.push(")");

    // Branch 2: NULL scope inherits the source conversation's space ONLY for
    // shared kinds in ordinary space chats (canonical SQL from `lattice-core`).
    qb.push(" OR (a.scope_kind IS NULL AND cs.id IS NOT NULL AND i.kind IN (");
    qb.push(MEMORY_POOL_SHARED_KINDS_SQL);
    qb.push(") AND ");
    qb.push(MEMORY_POOL_SPACE_CHAT_FILTER_SQL);
    qb.push(" AND (");
    qb.push(sensitivity_rank_sql(SensitivityAlias::Space));
    qb.push(") <= ");
    qb.push_bind(ceiling_rank);
    push_vault_membership(qb, "c.space_id", scope.vaults())?;
    qb.push(")");

    // Branch 3: 'personal' scope requires include_personal_memory + existing permitted source space
    if include_personal {
        qb.push(" OR (a.scope_kind = 'personal' AND cs.id IS NOT NULL AND (");
        qb.push(sensitivity_rank_sql(SensitivityAlias::Space));
        qb.push(") <= ");
        qb.push_bind(ceiling_rank);
        qb.push(")");
    }

    // Close the scope_kind disjunction. 'conversation', 'folder', and 'course'
    // match none of the branches above and are excluded.
    qb.push(")");
    Ok(())
}

fn row_to_memory_fact(row: SqliteRow, instance_id: &InstanceId) -> HubResult<MemoryFact> {
    let id_raw: String = row.get("id");
    let kind_raw: String = row.get("kind");
    let label: String = row.get("label");
    let created_at: String = row.get("created_at");
    let scope_kind: Option<String> = row.get("scope_kind");
    let scope_key: Option<String> = row.get("scope_key");
    let valid_from: Option<String> = row.get("valid_from");
    let valid_until: Option<String> = row.get("valid_until");
    let verified_at: Option<String> = row.get("verified_at");
    let conv_space_id: String = row.get("conv_space_id");
    let origin_client_raw: Option<String> = row.get("origin_client_id");

    let (client, trust) = match origin_client_raw {
        Some(raw) => {
            let client_id = ClientId::new(raw)
                .map_err(|err| HubError::Internal(format!("invalid origin client_id: {err}")))?;
            (Some(client_id), Trust::Client)
        }
        None => (None, Trust::Owner),
    };

    let kind = FactKind::from_str(&kind_raw)
        .map_err(|err| HubError::Internal(format!("invalid memory kind in database: {err}")))?;
    let fact_scope =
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
                    "unexpected memory scope_kind returned from query: {other}"
                )));
            }
        };

    let observed_at = required_timestamp("created_at", &created_at)?;

    Ok(MemoryFact {
        id: MemoryId::new(id_raw)
            .map_err(|err| HubError::Internal(format!("invalid memory id: {err}")))?,
        statement: label,
        kind,
        scope: fact_scope,
        validity: Validity {
            valid_from: valid_from.as_deref().and_then(parse_timestamp),
            valid_until: valid_until.as_deref().and_then(parse_timestamp),
            verified_at: verified_at.as_deref().and_then(parse_timestamp),
        },
        evidence: Vec::new(),
        provenance: Provenance {
            instance: instance_id.clone(),
            client,
            trust,
            observed_at,
        },
    })
}

pub(super) fn push_vault_membership(
    qb: &mut QueryBuilder<Sqlite>,
    column: &str,
    vaults: &VaultSelector,
) -> HubResult<()> {
    match vaults {
        VaultSelector::All => Ok(()),
        VaultSelector::Only(allowed) => {
            if allowed.is_empty() {
                qb.push(" AND 0 = 1");
                return Ok(());
            }
            let json = vault_ids_json(allowed)?;
            qb.push(" AND ");
            qb.push(column);
            qb.push(" IN (SELECT value FROM json_each(");
            qb.push_bind(json);
            qb.push("))");
            Ok(())
        }
    }
}
