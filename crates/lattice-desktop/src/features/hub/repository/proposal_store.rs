//! SQLite persistence for `hub_proposals` and atomic proposal -> ledger commit.
//!
//! Accepting a proposal runs strictly inside **one** SQLite write transaction:
//! 1. Conditional state transition `UPDATE hub_proposals SET state = 'accepted',
//!    decided_at = ? WHERE id = ? AND state = 'pending'`. If `0` rows are
//!    affected, concurrent or repeated accept calls return idempotently without
//!    touching `conversation_memory_items`.
//! 2. Shared typed [`apply_knowledge_command_tx`] applies the remember/revise
//!    operation inside the exact same transaction.

use super::ledger_apply::{
    apply_knowledge_command_tx, load_applied_memory_by_operation_on, record_memory_origin_tx,
};
use crate::features::hub::dto::{HubProposalDecisionDto, HubProposalDto, HubProposalPageDto};
use crate::features::hub::scope::{
    decode_recall_cursor, encode_recall_cursor, now_utc_millis, parse_trust,
};
use chrono::{SecondsFormat, Utc};
use lattice_core::domain::knowledge_command::{KnowledgeCommand, KnowledgeKind, KnowledgeScope};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    AcceptedChange, ClientId, EvidenceRef, FactKind, FactScope, HubError, HubResult, InstanceId,
    MemoryFact, MemoryId, OperationId, Proposal, ProposalId, ProposalPayload, ProposalState,
    Provenance, QueueReceipt, RevisionAction, WithdrawReceipt,
};
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};
use std::collections::HashMap;
use std::str::FromStr;

/// Default number of proposals returned per IPC/CLI page when omitted.
pub const DEFAULT_PROPOSAL_LIST_LIMIT: u32 = 50;

/// Maximum number of proposals returned per IPC/CLI page.
///
/// Bound dictated by the Tauri IPC JSON payload budget
/// (`200 × ~12 KiB ≈ 2.4 MiB` max response size for proposals carrying up to
/// 8,000-byte statements plus evidence quotes); callers paginate
/// deterministically over the full queue using the returned `next_cursor`.
pub const MAX_PROPOSAL_LIST_LIMIT: u32 = 200;

fn fact_kind_to_knowledge_kind(kind: FactKind) -> HubResult<KnowledgeKind> {
    KnowledgeKind::from_str(kind.as_str()).map_err(|_| {
        HubError::InvalidQuery(format!(
            "fact kind '{}' cannot be written via remember",
            kind.as_str()
        ))
    })
}

fn fact_scope_to_knowledge_scope(scope: &FactScope) -> KnowledgeScope {
    match scope {
        FactScope::Personal => KnowledgeScope::Personal,
        FactScope::Space(vault) => KnowledgeScope::Space(vault.as_str().to_owned()),
    }
}

/// Length-prefixes `client_id` so pairs like `("a", "b:c")` and `("a:b", "c")`
/// can never collide on `conversation_memory_events(conversation_id, operation_id)`.
fn format_hub_event_op_id(client_id: &str, operation_id: &str) -> String {
    format!("hub:{}:{client_id}:{operation_id}", client_id.len())
}

/// Looks up an existing proposal by `(client_id, operation_id)` for cross-path
/// idempotency verification before auto-applying or enqueueing.
pub async fn lookup_proposal_by_operation(
    db: &Database,
    client_id: &ClientId,
    operation_id: &OperationId,
) -> HubResult<Option<(QueueReceipt, ProposalPayload)>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let row = sqlx::query(
        "SELECT id, state, payload_json \
         FROM hub_proposals \
         WHERE client_id = ? AND operation_id = ?",
    )
    .bind(client_id.as_str())
    .bind(operation_id.as_str())
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| HubError::Internal(format!("failed to lookup proposal by operation: {err}")))?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let Some(row) = row else {
        return Ok(None);
    };
    let id_raw: String = row.get("id");
    let state_raw: String = row.get("state");
    let payload_json: String = row.get("payload_json");
    let proposal_id = ProposalId::new(id_raw)
        .map_err(|err| HubError::Internal(format!("invalid proposal id in db: {err}")))?;
    let state = ProposalState::from_str(&state_raw)
        .map_err(|err| HubError::Internal(format!("invalid proposal state in db: {err}")))?;
    let payload: ProposalPayload = serde_json::from_str(&payload_json).map_err(|err| {
        HubError::Internal(format!("corrupt proposal payload in database: {err}"))
    })?;
    Ok(Some((
        QueueReceipt {
            proposal_id,
            state,
            already_existed: true,
        },
        payload,
    )))
}

/// Inserts a proposal idempotently keyed on `UNIQUE(client_id, operation_id)`.
pub async fn enqueue_proposal(db: &Database, proposal: &Proposal) -> HubResult<QueueReceipt> {
    let payload_json = serde_json::to_string(&proposal.payload).map_err(|err| {
        HubError::Internal(format!("failed to serialize proposal payload: {err}"))
    })?;
    let provenance_json = serde_json::to_string(&proposal.provenance).map_err(|err| {
        HubError::Internal(format!("failed to serialize proposal provenance: {err}"))
    })?;
    let created_at = proposal
        .created_at
        .to_rfc3339_opts(SecondsFormat::Millis, true);

    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    // Check `hub_proposals` first so replaying an already-accepted proposal
    // (which also exists in `hub_memory_origins`) returns its idempotent
    // `QueueReceipt { state: Accepted, already_existed: true }` instead of
    // tripping the cross-path `hub_memory_origins` guard.
    let existing = sqlx::query(
        "SELECT id, state, payload_json FROM hub_proposals WHERE client_id = ? AND operation_id = ?",
    )
    .bind(proposal.client_id.as_str())
    .bind(proposal.operation_id.as_str())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to check existing proposal: {err}")))?;

    let receipt = if let Some(row) = existing {
        let id_raw: String = row.get("id");
        let state_raw: String = row.get("state");
        let existing_payload_json: String = row.get("payload_json");
        let existing_payload: ProposalPayload = serde_json::from_str(&existing_payload_json)
            .map_err(|err| {
                HubError::Internal(format!("corrupt proposal payload in database: {err}"))
            })?;
        if existing_payload != proposal.payload {
            return Err(HubError::InvalidQuery(
                "operation_id was already used with a different payload".into(),
            ));
        }
        let proposal_id = ProposalId::new(id_raw)
            .map_err(|err| HubError::Internal(format!("invalid proposal id in db: {err}")))?;
        let state = ProposalState::from_str(&state_raw)
            .map_err(|err| HubError::Internal(format!("invalid proposal state in db: {err}")))?;
        QueueReceipt {
            proposal_id,
            state,
            already_existed: true,
        }
    } else {
        let applied_exists: Option<String> = sqlx::query_scalar(
            "SELECT item_id FROM hub_memory_origins WHERE client_id = ? AND operation_id = ?",
        )
        .bind(proposal.client_id.as_str())
        .bind(proposal.operation_id.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to check memory origins: {err}")))?;
        if applied_exists.is_some() {
            return Err(HubError::InvalidQuery(
                "operation_id was already applied to the memory ledger".into(),
            ));
        }

        sqlx::query(
            "INSERT INTO hub_proposals \
                (id, client_id, operation_id, payload_json, provenance_json, \
                 evidence_trust, state, created_at, decided_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL)",
        )
        .bind(proposal.id.as_str())
        .bind(proposal.client_id.as_str())
        .bind(proposal.operation_id.as_str())
        .bind(&payload_json)
        .bind(&provenance_json)
        .bind(proposal.evidence_trust.as_str())
        .bind(proposal.state.as_str())
        .bind(&created_at)
        .execute(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to insert hub proposal: {err}")))?;

        QueueReceipt {
            proposal_id: proposal.id.clone(),
            state: proposal.state,
            already_existed: false,
        }
    };

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit proposal tx: {err}")))?;

    Ok(receipt)
}

/// Applies an auto-accepted space-scoped memory addition in one write tx.
pub async fn apply_accepted_change(
    db: &Database,
    change: &AcceptedChange,
    fallback_instance: &InstanceId,
) -> HubResult<MemoryFact> {
    let kind = fact_kind_to_knowledge_kind(change.kind)?;
    let cmd = KnowledgeCommand::Remember {
        text: change.statement.clone(),
        kind,
        scope: fact_scope_to_knowledge_scope(&change.scope),
        valid_from: change.validity.valid_from.map(|d| d.to_rfc3339()),
        valid_until: change.validity.valid_until.map(|d| d.to_rfc3339()),
    };

    let event_op_id =
        format_hub_event_op_id(change.client_id.as_str(), change.operation_id.as_str());
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let queued_exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM hub_proposals WHERE client_id = ? AND operation_id = ?")
            .bind(change.client_id.as_str())
            .bind(change.operation_id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to check hub proposals: {err}")))?;
    if queued_exists.is_some() {
        return Err(HubError::InvalidQuery(
            "operation_id is already recorded in hub_proposals".into(),
        ));
    }

    if let Some(existing) = load_applied_memory_by_operation_on(
        &mut tx,
        &change.client_id,
        &change.operation_id,
        fallback_instance,
    )
    .await?
    {
        if existing.statement.trim() != change.statement.trim()
            || existing.kind != change.kind
            || existing.scope != change.scope
            || existing.validity.valid_from != change.validity.valid_from
            || existing.validity.valid_until != change.validity.valid_until
        {
            return Err(HubError::InvalidQuery(
                "operation_id was already used with a different payload".into(),
            ));
        }
        tx.commit()
            .await
            .map_err(|err| HubError::Internal(format!("failed to commit replay tx: {err}")))?;
        return Ok(existing);
    }

    // Capture timestamp AFTER acquiring SQLite's write lock so committed rows
    // never carry an `updated_at` earlier than a concurrent spoke sync cursor.
    let now = Utc::now();
    let now_str = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    let memory_id = apply_knowledge_command_tx(&mut tx, &cmd, &now_str, Some(&event_op_id)).await?;
    record_memory_origin_tx(
        &mut tx,
        &memory_id,
        change.client_id.as_str(),
        change.operation_id.as_str(),
        &now_str,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit memory write tx: {err}")))?;

    Ok(MemoryFact {
        id: MemoryId::new(memory_id)
            .map_err(|err| HubError::Internal(format!("invalid created memory id: {err}")))?,
        statement: change.statement.trim().to_owned(),
        kind: change.kind,
        scope: change.scope.clone(),
        validity: change.validity.clone(),
        evidence: change.evidence.clone(),
        provenance: Provenance {
            instance: if change.provenance.instance.as_str().is_empty() {
                fallback_instance.clone()
            } else {
                change.provenance.instance.clone()
            },
            client: Some(change.client_id.clone()),
            trust: change.provenance.trust,
            observed_at: now,
        },
    })
}

/// Atomically accepts a pending proposal and commits its ledger mutation in
/// **one** SQLite write transaction (§7.1).
pub async fn accept_proposal(
    db: &Database,
    proposal_id: &str,
) -> HubResult<HubProposalDecisionDto> {
    let trimmed = proposal_id.trim();
    if trimmed.is_empty() {
        return Err(HubError::InvalidQuery("proposal_id cannot be empty".into()));
    }

    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    // Capture timestamp AFTER acquiring SQLite's write lock so committed rows
    // never carry an `updated_at` earlier than a concurrent spoke sync cursor.
    let now = now_utc_millis();

    let updated = sqlx::query(
        "UPDATE hub_proposals SET state = 'accepted', decided_at = ? \
         WHERE id = ? AND state = 'pending'",
    )
    .bind(&now)
    .bind(trimmed)
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to transition proposal state: {err}")))?;

    if updated.rows_affected() == 0 {
        let existing_state: Option<String> =
            sqlx::query_scalar("SELECT state FROM hub_proposals WHERE id = ?")
                .bind(trimmed)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to check proposal state: {err}"))
                })?;
        let Some(state) = existing_state else {
            return Err(HubError::NotFound);
        };
        tx.commit()
            .await
            .map_err(|err| HubError::Internal(format!("failed to commit read check tx: {err}")))?;
        return Ok(HubProposalDecisionDto {
            proposal_id: trimmed.to_owned(),
            state,
            already_decided: true,
            memory_id: None,
        });
    }

    let row =
        sqlx::query("SELECT client_id, operation_id, payload_json FROM hub_proposals WHERE id = ?")
            .bind(trimmed)
            .fetch_one(&mut *tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to load proposal payload: {err}")))?;
    let client_id: String = row.get("client_id");
    let operation_id: String = row.get("operation_id");
    let payload_json: String = row.get("payload_json");
    let payload: ProposalPayload = serde_json::from_str(&payload_json).map_err(|err| {
        HubError::Internal(format!("corrupt proposal payload in database: {err}"))
    })?;
    let records_origin = matches!(
        payload,
        ProposalPayload::Remember { .. }
            | ProposalPayload::Revise {
                action: RevisionAction::Correct { .. },
                ..
            }
    );

    let cmd = payload_to_knowledge_command(payload)?;
    let event_op_id = format_hub_event_op_id(&client_id, &operation_id);
    let memory_id = apply_knowledge_command_tx(&mut tx, &cmd, &now, Some(&event_op_id)).await?;
    if records_origin {
        record_memory_origin_tx(&mut tx, &memory_id, &client_id, &operation_id, &now).await?;
    }

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit accepted proposal: {err}")))?;

    Ok(HubProposalDecisionDto {
        proposal_id: trimmed.to_owned(),
        state: ProposalState::Accepted.as_str().to_owned(),
        already_decided: false,
        memory_id: Some(memory_id),
    })
}

/// Atomically rejects a pending proposal (idempotent if already decided).
pub async fn reject_proposal(
    db: &Database,
    proposal_id: &str,
) -> HubResult<HubProposalDecisionDto> {
    let trimmed = proposal_id.trim();
    if trimmed.is_empty() {
        return Err(HubError::InvalidQuery("proposal_id cannot be empty".into()));
    }

    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    // Capture timestamp AFTER acquiring SQLite's write lock so committed rows
    // never carry an `updated_at` earlier than a concurrent spoke sync cursor.
    let now = now_utc_millis();

    let updated = sqlx::query(
        "UPDATE hub_proposals SET state = 'rejected', decided_at = ? \
         WHERE id = ? AND state = 'pending'",
    )
    .bind(&now)
    .bind(trimmed)
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to reject proposal: {err}")))?;

    let (state, already_decided) = if updated.rows_affected() > 0 {
        (ProposalState::Rejected.as_str().to_owned(), false)
    } else {
        let existing_state: Option<String> =
            sqlx::query_scalar("SELECT state FROM hub_proposals WHERE id = ?")
                .bind(trimmed)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to check proposal state: {err}"))
                })?;
        let Some(state) = existing_state else {
            return Err(HubError::NotFound);
        };
        (state, true)
    };

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit reject tx: {err}")))?;

    Ok(HubProposalDecisionDto {
        proposal_id: trimmed.to_owned(),
        state,
        already_decided,
        memory_id: None,
    })
}

/// Atomically withdraws a caller-owned pending proposal (`WHERE id = ? AND
/// client_id = ?`).
///
/// Returns `HubError::NotFound` identically for missing proposals and proposals
/// owned by other clients. When the proposal was already accepted before the
/// withdrawal arrived, returns `state = Accepted` along with the resulting
/// `memory_id` (if still present in `hub_memory_origins`) so the spoke can
/// immediately follow up with `revise`.
pub async fn withdraw_proposal(
    db: &Database,
    client_id: &ClientId,
    proposal_id: &ProposalId,
) -> HubResult<WithdrawReceipt> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    let now = now_utc_millis();

    let updated = sqlx::query(
        "UPDATE hub_proposals SET state = 'rejected', decided_at = ? \
         WHERE id = ? AND client_id = ? AND state = 'pending'",
    )
    .bind(&now)
    .bind(proposal_id.as_str())
    .bind(client_id.as_str())
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to withdraw proposal: {err}")))?;

    if updated.rows_affected() > 0 {
        tx.commit().await.map_err(|err| {
            HubError::Internal(format!("failed to commit proposal withdraw tx: {err}"))
        })?;
        return Ok(WithdrawReceipt {
            proposal_id: proposal_id.clone(),
            state: ProposalState::Rejected,
            withdrawn: true,
            memory_id: None,
        });
    }

    let existing =
        sqlx::query("SELECT state, operation_id FROM hub_proposals WHERE id = ? AND client_id = ?")
            .bind(proposal_id.as_str())
            .bind(client_id.as_str())
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to check proposal ownership: {err}"))
            })?;

    let Some(row) = existing else {
        return Err(HubError::NotFound);
    };
    let state_raw: String = row.get("state");
    let operation_id: String = row.get("operation_id");
    let state = ProposalState::from_str(&state_raw)
        .map_err(|err| HubError::Internal(format!("invalid proposal state in db: {err}")))?;

    let memory_id = if state == ProposalState::Accepted {
        let item_id: Option<String> = sqlx::query_scalar(
            "SELECT item_id FROM hub_memory_origins \
             WHERE client_id = ? AND operation_id = ? \
             LIMIT 1",
        )
        .bind(client_id.as_str())
        .bind(&operation_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!(
                "failed to resolve accepted proposal memory id: {err}"
            ))
        })?;
        item_id.and_then(|id| MemoryId::new(id).ok())
    } else {
        None
    };

    tx.commit().await.map_err(|err| {
        HubError::Internal(format!(
            "failed to commit proposal withdraw check tx: {err}"
        ))
    })?;

    Ok(WithdrawReceipt {
        proposal_id: proposal_id.clone(),
        state,
        withdrawn: false,
        memory_id,
    })
}

/// Lists one keyset-paginated page of proposals ordered deterministically by
/// `(created_at DESC, id DESC)`, along with `total_pending` for badge display.
pub async fn list_proposals_page(
    db: &Database,
    state_filter: Option<&str>,
    limit: Option<u32>,
    cursor: Option<&str>,
) -> HubResult<HubProposalPageDto> {
    let filter = match state_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(
            ProposalState::from_str(raw).map_err(|err| HubError::InvalidQuery(err.to_string()))?,
        ),
        None => Some(ProposalState::Pending),
    };
    let page_limit = limit
        .unwrap_or(DEFAULT_PROPOSAL_LIST_LIMIT)
        .clamp(1, MAX_PROPOSAL_LIST_LIMIT);
    let fetch_limit = i64::from(page_limit).saturating_add(1);

    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT p.id, p.client_id, COALESCE(c.name, p.client_id) AS client_name, \
                p.operation_id, p.payload_json, p.provenance_json, p.evidence_trust, \
                p.state, p.created_at, p.decided_at \
         FROM hub_proposals p \
         LEFT JOIN hub_clients c ON c.id = p.client_id",
    );
    let mut has_where = false;
    if let Some(state) = filter {
        qb.push(" WHERE p.state = ");
        qb.push_bind(state.as_str().to_owned());
        has_where = true;
    }
    if let Some(raw_cursor) = cursor.map(str::trim).filter(|s| !s.is_empty()) {
        let parsed_cursor = lattice_hub::domain::Cursor::new(raw_cursor.to_owned())
            .map_err(|err| HubError::InvalidQuery(format!("invalid proposal cursor: {err}")))?;
        let (after_created_at, after_id) = decode_recall_cursor(&parsed_cursor)?;
        qb.push(if has_where { " AND " } else { " WHERE " });
        qb.push("(p.created_at < ");
        qb.push_bind(after_created_at.clone());
        qb.push(" OR (p.created_at = ");
        qb.push_bind(after_created_at);
        qb.push(" AND p.id < ");
        qb.push_bind(after_id);
        qb.push("))");
    }
    qb.push(" ORDER BY p.created_at DESC, p.id DESC LIMIT ");
    qb.push_bind(fetch_limit);

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let mut rows = qb
        .build()
        .fetch_all(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to list hub proposals: {err}")))?;

    let total_pending_i64: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM hub_proposals WHERE state = 'pending'")
            .fetch_one(&mut *read)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to count pending hub proposals: {err}"))
            })?;
    let total_pending = u32::try_from(total_pending_i64).unwrap_or(u32::MAX);

    let has_more = rows.len() > page_limit as usize;
    if has_more {
        rows.truncate(page_limit as usize);
    }

    let mut parsed = Vec::with_capacity(rows.len());
    let mut vault_ids = Vec::new();
    let mut target_memory_ids = Vec::new();
    for row in rows {
        let payload_json: String = row.get("payload_json");
        let provenance_json: String = row.get("provenance_json");
        let payload: ProposalPayload = serde_json::from_str(&payload_json).map_err(|err| {
            HubError::Internal(format!("corrupt proposal payload in database: {err}"))
        })?;
        let provenance: Provenance = serde_json::from_str(&provenance_json).map_err(|err| {
            HubError::Internal(format!("corrupt proposal provenance in database: {err}"))
        })?;
        let trust_raw: String = row.get("evidence_trust");
        let _ = parse_trust(&trust_raw)?;

        let vault_id = match &payload {
            ProposalPayload::Remember {
                scope: FactScope::Space(v),
                ..
            }
            | ProposalPayload::Revise {
                target_scope: FactScope::Space(v),
                ..
            } => {
                vault_ids.push(v.as_str().to_owned());
                Some(v.as_str().to_owned())
            }
            _ => None,
        };
        if let ProposalPayload::Revise {
            target_memory_id, ..
        } = &payload
        {
            target_memory_ids.push(target_memory_id.as_str().to_owned());
        }
        parsed.push((row, payload, provenance, trust_raw, vault_id));
    }

    let space_names = load_space_names_on(&mut read, &vault_ids).await?;
    let target_statements = load_memory_statements_on(&mut read, &target_memory_ids).await?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let mut last_key: Option<(String, String)> = None;
    let mut out = Vec::with_capacity(parsed.len());
    for (row, payload, provenance, evidence_trust, vault_id) in parsed {
        let created_at: String = row.get("created_at");
        let id_raw: String = row.get("id");
        last_key = Some((created_at, id_raw));
        let vault_name = vault_id
            .as_deref()
            .and_then(|id| space_names.get(id).cloned());
        let target_memory_statement = match &payload {
            ProposalPayload::Revise {
                target_memory_id, ..
            } => target_statements.get(target_memory_id.as_str()).cloned(),
            ProposalPayload::Remember { .. } => None,
        };
        let provenance_trust = provenance.trust.as_str().to_owned();
        let origin_instance = Some(provenance.instance.as_str().to_owned());
        out.push(build_proposal_dto(
            row,
            payload,
            evidence_trust,
            provenance_trust,
            target_memory_statement,
            vault_id,
            vault_name,
            origin_instance,
        ));
    }

    let next_cursor = match (has_more, last_key) {
        (true, Some((created_at, id))) => {
            Some(encode_recall_cursor(&created_at, &id)?.into_inner())
        }
        _ => None,
    };

    Ok(HubProposalPageDto {
        items: out,
        next_cursor,
        total_pending,
    })
}

/// Convenience wrapper returning the first page of proposals.
pub async fn list_proposals(
    db: &Database,
    state_filter: Option<&str>,
    limit: Option<u32>,
) -> HubResult<Vec<HubProposalDto>> {
    Ok(list_proposals_page(db, state_filter, limit, None)
        .await?
        .items)
}

fn build_proposal_dto(
    row: sqlx::sqlite::SqliteRow,
    payload: ProposalPayload,
    evidence_trust: String,
    provenance_trust: String,
    target_memory_statement: Option<String>,
    vault_id: Option<String>,
    vault_name: Option<String>,
    origin_instance: Option<String>,
) -> HubProposalDto {
    let format_evidence = |refs: &[EvidenceRef]| -> Vec<String> {
        refs.iter()
            .map(|r| match &r.passage_id {
                Some(pid) => format!("passage:{} (doc:{})", pid.as_str(), r.document_id),
                None => format!("doc:{}", r.document_id),
            })
            .collect()
    };

    let (
        proposal_kind,
        revise_action,
        target_memory_id,
        statement,
        reason,
        kind,
        scope,
        valid_from,
        valid_until,
        evidence_refs,
    ) = match payload {
        ProposalPayload::Remember {
            statement,
            kind,
            scope,
            validity,
            evidence,
        } => {
            let scope_str = match scope {
                FactScope::Personal => "personal",
                FactScope::Space(_) => "space",
            };
            (
                "remember".to_owned(),
                None,
                None,
                Some(statement),
                None,
                Some(kind.as_str().to_owned()),
                Some(scope_str.to_owned()),
                validity.valid_from.map(|d| d.to_rfc3339()),
                validity.valid_until.map(|d| d.to_rfc3339()),
                format_evidence(&evidence),
            )
        }
        ProposalPayload::Revise {
            target_memory_id,
            target_scope,
            action,
            reason,
            evidence,
        } => {
            let (act, stmt) = match action {
                RevisionAction::Correct { statement } => ("correct", Some(statement)),
                RevisionAction::Forget => ("forget", None),
                RevisionAction::Verify => ("verify", None),
            };
            let scope_str = match target_scope {
                FactScope::Personal => "personal",
                FactScope::Space(_) => "space",
            };
            (
                "revise".to_owned(),
                Some(act.to_owned()),
                Some(target_memory_id.as_str().to_owned()),
                stmt,
                reason,
                None,
                Some(scope_str.to_owned()),
                None,
                None,
                format_evidence(&evidence),
            )
        }
    };

    HubProposalDto {
        id: row.get("id"),
        client_id: row.get("client_id"),
        client_name: row.get("client_name"),
        operation_id: row.get("operation_id"),
        proposal_kind,
        revise_action,
        target_memory_id,
        target_memory_statement,
        statement,
        reason,
        kind,
        scope,
        vault_id,
        vault_name,
        valid_from,
        valid_until,
        evidence_refs,
        evidence_trust,
        provenance_trust,
        state: row.get("state"),
        origin_instance,
        created_at: row.get("created_at"),
        decided_at: row.get("decided_at"),
    }
}

async fn load_space_names_on(
    conn: &mut SqliteConnection,
    space_ids: &[String],
) -> HubResult<HashMap<String, String>> {
    if space_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let json = serde_json::to_string(space_ids)
        .map_err(|err| HubError::Internal(format!("failed to serialize space ids: {err}")))?;
    let rows = sqlx::query(
        "SELECT id, name FROM conversation_spaces \
         WHERE id IN (SELECT value FROM json_each(?))",
    )
    .bind(json)
    .fetch_all(&mut *conn)
    .await
    .map_err(|err| HubError::Internal(format!("failed to load space names: {err}")))?;
    Ok(rows
        .into_iter()
        .map(|row| (row.get::<String, _>("id"), row.get::<String, _>("name")))
        .collect())
}

async fn load_memory_statements_on(
    conn: &mut SqliteConnection,
    memory_ids: &[String],
) -> HubResult<HashMap<String, String>> {
    if memory_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let json = serde_json::to_string(memory_ids)
        .map_err(|err| HubError::Internal(format!("failed to serialize memory ids: {err}")))?;
    let rows = sqlx::query(
        "SELECT id, label FROM conversation_memory_items \
         WHERE id IN (SELECT value FROM json_each(?))",
    )
    .bind(json)
    .fetch_all(&mut *conn)
    .await
    .map_err(|err| HubError::Internal(format!("failed to load target memory statements: {err}")))?;
    Ok(rows
        .into_iter()
        .map(|row| (row.get::<String, _>("id"), row.get::<String, _>("label")))
        .collect())
}

fn payload_to_knowledge_command(payload: ProposalPayload) -> HubResult<KnowledgeCommand> {
    match payload {
        ProposalPayload::Remember {
            statement,
            kind,
            scope,
            validity,
            ..
        } => Ok(KnowledgeCommand::Remember {
            text: statement,
            kind: fact_kind_to_knowledge_kind(kind)?,
            scope: fact_scope_to_knowledge_scope(&scope),
            valid_from: validity.valid_from.map(|d| d.to_rfc3339()),
            valid_until: validity.valid_until.map(|d| d.to_rfc3339()),
        }),
        ProposalPayload::Revise {
            target_memory_id,
            action,
            ..
        } => match action {
            RevisionAction::Correct { statement } => Ok(KnowledgeCommand::Correct {
                memory_id: target_memory_id.into_inner(),
                text: statement,
                valid_from: None,
                valid_until: None,
            }),
            RevisionAction::Forget => Ok(KnowledgeCommand::Forget {
                memory_id: target_memory_id.into_inner(),
            }),
            RevisionAction::Verify => Ok(KnowledgeCommand::Verify {
                memory_id: target_memory_id.into_inner(),
            }),
        },
    }
}
