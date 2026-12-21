//! Relational memory reconciliation helpers for Hub -> local pull sync.
//!
//! Enforces three critical invariants:
//! 1. **Immutable `conversation_messages`**: never runs `UPDATE conversation_messages`
//!    (which would fire `trg_conversation_memory_invalidate_au` and wipe the
//!    entire inbox conversation even when content is unchanged). Statement edits
//!    append a fresh `memoryNote` message and repoint the evidence span.
//! 2. **Fail-closed missing spaces**: when a space-scoped memory arrives for a
//!    space absent from the local DB (no `VaultSummary` seen during Phase 1),
//!    the new local space is created as `sensitive` rather than `personal`.
//! 3. **Atomic checkpointing**: [`reconcile_memory_page`] updates the ledger
//!    and advances `hub_pull_sync_state.memory_cursor` inside one `WriteTx`.

use super::ledger_apply::{
    apply_knowledge_command_tx, insert_memory_note_tx, normalize_validity_bounds,
};
use super::pull_sync_store::{resolve_unique_space_name_tx, MemoryPageCounts, RemoteMemoryFact};
use chrono::{DateTime, SecondsFormat, Utc};
use lattice_core::domain::conversation::memory::compute_digest;
use lattice_core::domain::knowledge_command::{KnowledgeCommand, KnowledgeKind, KnowledgeScope};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_hub::domain::{HubError, HubResult, Sensitivity};
use sqlx::Row;
use std::collections::HashSet;
use std::str::FromStr;

/// Reconciles one page of remote memory facts AND advances `memory_cursor` /
/// `memories_complete` atomically inside **one** SQLite write transaction.
///
/// When `seen_all_remote_ids` is `Some(seen)` (passed on EOF after a full
/// Phase 2 pass that started from `memory_cursor = None`), previously pulled
/// rows absent from `seen` are resolved/forgotten locally and removed from
/// `hub_pulled_memories` inside the same transaction.
pub async fn reconcile_memory_page(
    db: &Database,
    hub_instance_id: &str,
    facts: &[RemoteMemoryFact],
    next_cursor: Option<&str>,
    memories_complete: bool,
    seen_all_remote_ids: Option<&HashSet<String>>,
) -> HubResult<MemoryPageCounts> {
    let now = Utc::now().to_rfc3339();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let counts = reconcile_memory_page_tx(&mut tx, hub_instance_id, facts, &now).await?;

    if memories_complete {
        if let Some(seen) = seen_all_remote_ids {
            prune_missing_pulled_memories_tx(&mut tx, hub_instance_id, seen, &now).await?;
        }
    }

    let synced_i64 = i64::try_from(counts.synced).unwrap_or(i64::MAX);
    let deduped_i64 = i64::try_from(counts.deduped).unwrap_or(i64::MAX);
    sqlx::query(
        "UPDATE hub_pull_sync_state \
         SET memory_cursor = ?, memories_complete = ?, \
             memories_synced = memories_synced + ?, memories_deduped = memories_deduped + ?, \
             updated_at = ? \
         WHERE id = 1",
    )
    .bind(next_cursor)
    .bind(i64::from(memories_complete))
    .bind(synced_i64)
    .bind(deduped_i64)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to advance memory cursor: {err}")))?;

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit memory sync page: {err}")))?;
    Ok(counts)
}

/// Transactional memory reconciliation helper operating on an active [`WriteTx`].
pub async fn reconcile_memory_page_tx(
    tx: &mut WriteTx,
    hub_instance_id: &str,
    facts: &[RemoteMemoryFact],
    now: &str,
) -> HubResult<MemoryPageCounts> {
    let mut counts = MemoryPageCounts::default();

    for fact in facts {
        let trimmed = fact.statement.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (norm_from, norm_until) =
            normalize_validity_bounds(fact.valid_from.as_deref(), fact.valid_until.as_deref())?;
        let norm_verified = normalize_optional_rfc3339(fact.verified_at.as_deref(), "verified_at")?;

        let existing_local_id: Option<String> = sqlx::query_scalar(
            "SELECT local_memory_id FROM hub_pulled_memories \
             WHERE hub_instance_id = ? AND remote_memory_id = ?",
        )
        .bind(hub_instance_id)
        .bind(&fact.id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to check pulled memory ledger: {err}"))
        })?;

        if let Some(local_id) = existing_local_id {
            update_pulled_memory_in_place_tx(
                tx,
                hub_instance_id,
                &fact.id,
                &local_id,
                trimmed,
                norm_from.as_deref(),
                norm_until.as_deref(),
                norm_verified.as_deref(),
                now,
            )
            .await?;
            counts.deduped = counts.deduped.saturating_add(1);
            continue;
        }

        let scope = match fact.scope_kind.as_str() {
            "personal" => KnowledgeScope::Personal,
            "space" => {
                let vault_id = fact.vault_id.as_deref().ok_or_else(|| {
                    HubError::InvalidQuery("remote space memory missing vault_id".into())
                })?;
                ensure_memory_space_exists_tx(tx, vault_id, now).await?;
                KnowledgeScope::Space(vault_id.to_owned())
            }
            other => {
                return Err(HubError::InvalidQuery(format!(
                    "unsupported remote memory scope '{other}'"
                )));
            }
        };

        let kind = KnowledgeKind::from_str(&fact.kind)
            .map_err(|err| HubError::InvalidQuery(format!("invalid remote memory kind: {err}")))?;
        let scope_key = match &scope {
            KnowledgeScope::Personal => None,
            KnowledgeScope::Space(v) => Some(v.as_str()),
            _ => None,
        };
        if let Some(matched_local_id) = find_matching_local_memory_tx(
            tx,
            hub_instance_id,
            trimmed,
            kind.as_str(),
            fact.scope_kind.as_str(),
            scope_key,
        )
        .await?
        {
            sqlx::query(
                "INSERT INTO hub_pulled_memories \
                    (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(hub_instance_id)
            .bind(&fact.id)
            .bind(&matched_local_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to link deduplicated memory: {err}"))
            })?;
            counts.deduped = counts.deduped.saturating_add(1);
            continue;
        }

        let cmd = KnowledgeCommand::Remember {
            text: trimmed.to_owned(),
            kind,
            scope,
            valid_from: norm_from,
            valid_until: norm_until,
        };
        // Length-prefix `hub_instance_id` so pairs can never collide on
        // `conversation_memory_events(conversation_id, operation_id)`.
        let event_op_id = format!(
            "hub_pull:{}:{hub_instance_id}:{}",
            hub_instance_id.len(),
            fact.id
        );
        let local_id = apply_knowledge_command_tx(tx, &cmd, now, Some(&event_op_id)).await?;

        if let Some(ref verified) = norm_verified {
            sqlx::query(
                "UPDATE conversation_memory_attributes SET verified_at = ? WHERE item_id = ?",
            )
            .bind(verified)
            .bind(&local_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!(
                    "failed to stamp verified_at on pulled memory: {err}"
                ))
            })?;
        }

        sqlx::query(
            "INSERT INTO hub_pulled_memories \
                (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(hub_instance_id)
        .bind(&fact.id)
        .bind(&local_id)
        .bind(now)
        .execute(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to record pulled memory mapping: {err}"))
        })?;
        counts.synced = counts.synced.saturating_add(1);
    }

    Ok(counts)
}

#[allow(clippy::too_many_arguments)]
async fn update_pulled_memory_in_place_tx(
    tx: &mut WriteTx,
    hub_instance_id: &str,
    remote_memory_id: &str,
    local_id: &str,
    statement: &str,
    valid_from: Option<&str>,
    valid_until: Option<&str>,
    verified_at: Option<&str>,
    now: &str,
) -> HubResult<()> {
    let existing =
        sqlx::query("SELECT conversation_id, label FROM conversation_memory_items WHERE id = ?")
            .bind(local_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to read pulled memory item: {err}"))
            })?;
    let Some(row) = existing else {
        return Err(HubError::Internal(
            "pulled memory mapping references missing local item".into(),
        ));
    };
    let conv_id: String = row.get("conversation_id");
    let existing_label: String = row.get("label");

    if existing_label != statement {
        let (new_msg_id, new_seq) = insert_memory_note_tx(tx, &conv_id, statement, now).await?;
        let digest = compute_digest(statement);
        let byte_len = i64::try_from(statement.len()).unwrap_or(i64::MAX);

        sqlx::query(
            "UPDATE conversation_memory_items \
             SET label = ?, changed_at_sequence = ?, revision = revision + 1, updated_at = ? \
             WHERE id = ?",
        )
        .bind(statement)
        .bind(new_seq)
        .bind(now)
        .bind(local_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to update pulled memory item: {err}")))?;

        let updated_ev = sqlx::query(
            "UPDATE conversation_memory_evidence \
             SET message_id = ?, sequence = ?, start_byte = 0, end_byte = ?, content_digest = ? \
             WHERE item_id = ? AND ordinal = 0 AND purpose = 'assertion'",
        )
        .bind(&new_msg_id)
        .bind(new_seq)
        .bind(byte_len)
        .bind(&digest)
        .bind(local_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to repoint pulled memory evidence: {err}"))
        })?;

        if updated_ev.rows_affected() == 0 {
            sqlx::query(
                "INSERT INTO conversation_memory_evidence \
                    (item_id, ordinal, message_id, sequence, role, \
                     start_byte, end_byte, content_digest, purpose) \
                 VALUES (?, 0, ?, ?, 'user', 0, ?, ?, 'assertion')",
            )
            .bind(local_id)
            .bind(&new_msg_id)
            .bind(new_seq)
            .bind(byte_len)
            .bind(&digest)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to insert pulled memory evidence: {err}"))
            })?;
        }
    }

    sqlx::query(
        "UPDATE conversation_memory_attributes \
         SET valid_from = ?, valid_until = ?, verified_at = ? \
         WHERE item_id = ?",
    )
    .bind(valid_from)
    .bind(valid_until)
    .bind(verified_at)
    .bind(local_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| {
        HubError::Internal(format!("failed to update pulled memory attributes: {err}"))
    })?;

    sqlx::query(
        "UPDATE hub_pulled_memories \
         SET last_synced_at = ? \
         WHERE hub_instance_id = ? AND remote_memory_id = ?",
    )
    .bind(now)
    .bind(hub_instance_id)
    .bind(remote_memory_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| {
        HubError::Internal(format!("failed to update pulled memory timestamp: {err}"))
    })?;

    Ok(())
}

async fn ensure_memory_space_exists_tx(
    tx: &mut WriteTx,
    vault_id: &str,
    now: &str,
) -> HubResult<()> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM conversation_spaces WHERE id = ?")
        .bind(vault_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to check local space: {err}")))?;
    if exists.is_some() {
        return Ok(());
    }
    let unique_name = resolve_unique_space_name_tx(tx, vault_id, vault_id).await?;
    sqlx::query(
        "INSERT INTO conversation_spaces (id, name, sensitivity, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(vault_id)
    .bind(&unique_name)
    .bind(Sensitivity::Sensitive.as_str())
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to create memory space: {err}")))?;
    Ok(())
}

async fn find_matching_local_memory_tx(
    tx: &mut WriteTx,
    hub_instance_id: &str,
    label: &str,
    kind: &str,
    scope_kind: &str,
    scope_key: Option<&str>,
) -> HubResult<Option<String>> {
    sqlx::query_scalar(
        "SELECT i.id \
         FROM conversation_memory_items i \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.state = 'active' \
           AND COALESCE(a.forgotten, 0) = 0 \
           AND i.label = ? \
           AND i.kind = ? \
           AND a.scope_kind = ? \
           AND a.scope_key IS ? \
           AND NOT EXISTS ( \
               SELECT 1 FROM hub_pulled_memories p \
               WHERE p.hub_instance_id = ? AND p.local_memory_id = i.id \
           ) \
         ORDER BY i.created_at ASC, i.id ASC \
         LIMIT 1",
    )
    .bind(label)
    .bind(kind)
    .bind(scope_kind)
    .bind(scope_key)
    .bind(hub_instance_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to check local memory duplicate: {err}")))
}

async fn prune_missing_pulled_memories_tx(
    tx: &mut WriteTx,
    hub_instance_id: &str,
    seen_remote_ids: &HashSet<String>,
    now: &str,
) -> HubResult<()> {
    let rows = sqlx::query(
        "SELECT remote_memory_id, local_memory_id \
         FROM hub_pulled_memories \
         WHERE hub_instance_id = ?",
    )
    .bind(hub_instance_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to load pulled memory mappings: {err}")))?;

    for row in rows {
        let remote_id: String = row.get("remote_memory_id");
        if seen_remote_ids.contains(&remote_id) {
            continue;
        }
        let local_id: String = row.get("local_memory_id");

        let resolved = sqlx::query(
            "UPDATE conversation_memory_items \
             SET state = 'resolved', revision = revision + 1, updated_at = ? \
             WHERE id = ? AND state = 'active'",
        )
        .bind(now)
        .bind(&local_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to resolve missing remote memory: {err}"))
        })?;

        if resolved.rows_affected() > 0 {
            sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
                .bind(&local_id)
                .execute(&mut **tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!(
                        "failed to ensure attributes for forgot memory: {err}"
                    ))
                })?;

            sqlx::query(
                "UPDATE conversation_memory_attributes \
                 SET forgotten = 1, scope_kind = 'conversation', scope_key = NULL \
                 WHERE item_id = ?",
            )
            .bind(&local_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to forget missing remote memory: {err}"))
            })?;
        }

        sqlx::query(
            "DELETE FROM hub_pulled_memories \
             WHERE hub_instance_id = ? AND remote_memory_id = ?",
        )
        .bind(hub_instance_id)
        .bind(&remote_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to remove stale pulled memory link: {err}"))
        })?;
    }
    Ok(())
}

fn normalize_optional_rfc3339(raw: Option<&str>, label: &str) -> HubResult<Option<String>> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => DateTime::parse_from_rfc3339(s)
            .map(|dt| {
                Some(
                    dt.with_timezone(&Utc)
                        .to_rfc3339_opts(SecondsFormat::Millis, true),
                )
            })
            .map_err(|_| HubError::InvalidQuery(format!("{label} must be an RFC 3339 timestamp"))),
        None => Ok(None),
    }
}
