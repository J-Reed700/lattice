//! Relational memory reconciliation for Hub → local pull sync over the
//! tombstone-capable `GET /v1/sync/memories` feed.
//!
//! Enforces five critical invariants:
//! 1. **Immutable `conversation_messages`**: never runs `UPDATE conversation_messages`
//!    (which would fire `trg_conversation_memory_invalidate_au`). Statement edits
//!    append a fresh `memoryNote` message via [`memory_ledger::reactivate_memory_tx`].
//! 2. **Exact round-trip correlation**: correlates forwarded local memories
//!    strictly via `hub_forwarded_memories(operation_id)` matched against
//!    `entry.origin_operation_id` — NEVER by fuzzy or exact statement text.
//! 3. **Explicit tombstones only**: applies `forgotten`/`superseded` strictly
//!    when emitted by the hub feed via [`memory_ledger::forget_memory_tx`]; never
//!    infers deletion from absence.
//! 4. **Clean reactivation**: when a previously forgotten/resolved item comes
//!    back as `active`, restores it via [`memory_ledger::reactivate_memory_tx`]
//!    (lifting assertion suppressions and preserving local `verified_at` when
//!    applicable).
//! 5. **Atomic checkpointing**: [`reconcile_memory_page`] updates the ledger
//!    and advances `hub_pull_sync_state.memory_cursor` inside one `WriteTx`.

use super::ledger_apply::{
    apply_knowledge_command_tx, load_item_sync_snapshot_tx, normalize_validity_bounds,
};
use super::pull_sync_store::{
    resolve_unique_space_name_tx, MemoryPageCounts, RemoteMemorySyncEntry,
};
use crate::infrastructure::persistence::memory_ledger::{self, ReactivateParams};
use chrono::{DateTime, SecondsFormat, Utc};
use lattice_core::domain::knowledge_command::{KnowledgeCommand, KnowledgeKind, KnowledgeScope};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_hub::domain::{HubError, HubResult, Sensitivity};
use std::str::FromStr;

/// Reconciles one page of tombstone-capable remote memory sync entries AND
/// advances `memory_cursor` / `memories_complete` atomically inside **one**
/// SQLite write transaction.
pub async fn reconcile_memory_page(
    db: &Database,
    hub_instance_id: &str,
    entries: &[RemoteMemorySyncEntry],
    next_cursor: Option<&str>,
    memories_complete: bool,
) -> HubResult<MemoryPageCounts> {
    let now = Utc::now().to_rfc3339();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let counts = reconcile_memory_page_tx(&mut tx, hub_instance_id, entries, &now).await?;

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

/// Transactional memory sync helper operating on an active [`WriteTx`].
pub async fn reconcile_memory_page_tx(
    tx: &mut WriteTx,
    hub_instance_id: &str,
    entries: &[RemoteMemorySyncEntry],
    now: &str,
) -> HubResult<MemoryPageCounts> {
    let mut counts = MemoryPageCounts::default();

    for entry in entries {
        let trimmed = entry.statement.trim();
        let (norm_from, norm_until) =
            normalize_validity_bounds(entry.valid_from.as_deref(), entry.valid_until.as_deref())?;
        let norm_verified =
            normalize_optional_rfc3339(entry.verified_at.as_deref(), "verified_at")?;

        let existing_link: Option<String> = sqlx::query_scalar(
            "SELECT local_memory_id FROM hub_pulled_memories \
             WHERE hub_instance_id = ? AND remote_memory_id = ?",
        )
        .bind(hub_instance_id)
        .bind(&entry.id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to check pulled memory ledger: {err}"))
        })?;

        // Exact origin-operation correlation for memories this spoke forwarded.
        let (linked_local_id, is_forwarded_local) = match existing_link {
            Some(id) => (Some(id), false),
            None => match entry.origin_operation_id.as_deref() {
                Some(op_id) => {
                    let forwarded_id: Option<String> = sqlx::query_scalar(
                        "SELECT local_memory_id FROM hub_forwarded_memories \
                         WHERE operation_id = ?",
                    )
                    .bind(op_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(|err| {
                        HubError::Internal(format!(
                            "failed to check forwarded memory ledger: {err}"
                        ))
                    })?;
                    let is_fwd = forwarded_id.is_some();
                    (forwarded_id, is_fwd)
                }
                None => (None, false),
            },
        };

        let is_tombstone = matches!(entry.status.as_str(), "forgotten" | "superseded");
        if is_tombstone {
            if let Some(local_id) = linked_local_id {
                apply_tombstone_tx(tx, hub_instance_id, &entry.id, &local_id, now).await?;
                counts.deduped = counts.deduped.saturating_add(1);
            }
            continue;
        }

        if entry.status != "active" {
            return Err(HubError::InvalidQuery(format!(
                "unsupported remote memory sync status '{}'",
                entry.status
            )));
        }
        if trimmed.is_empty() {
            continue;
        }

        let scope = match entry.scope_kind.as_str() {
            "personal" => KnowledgeScope::Personal,
            "space" => {
                let vault_id = entry.vault_id.as_deref().ok_or_else(|| {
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
        let (scope_kind_str, scope_key_opt) = match &scope {
            KnowledgeScope::Personal => ("personal", None),
            KnowledgeScope::Space(v) => ("space", Some(v.as_str())),
            other => {
                return Err(HubError::InvalidQuery(format!(
                    "unsupported remote memory scope '{other:?}'"
                )));
            }
        };

        if let Some(local_id) = linked_local_id {
            let Some((conv_id, state_raw, forgotten, current_label, existing_verified)) =
                load_item_sync_snapshot_tx(tx, &local_id).await?
            else {
                return Err(HubError::Internal(
                    "pulled memory mapping references missing local item".into(),
                ));
            };

            let was_inactive = state_raw != "active" || forgotten != 0;
            if was_inactive || current_label != trimmed {
                let preserve_verified =
                    is_forwarded_local || (norm_verified.is_none() && existing_verified.is_some());
                memory_ledger::reactivate_memory_tx(
                    tx,
                    ReactivateParams {
                        item_id: &local_id,
                        conv_id: &conv_id,
                        new_statement: Some(trimmed),
                        scope_kind: Some(scope_kind_str),
                        scope_key: scope_key_opt,
                        valid_from: norm_from.as_deref(),
                        valid_until: norm_until.as_deref(),
                        verified_at: norm_verified.as_deref(),
                        preserve_existing_verified_at: preserve_verified,
                        now,
                        operation: if was_inactive {
                            "hub_pull_reactivate"
                        } else {
                            "hub_pull_update"
                        },
                        event_operation_id: None,
                    },
                )
                .await
                .map_err(|err| HubError::Internal(err.to_string()))?;
            } else {
                // Preserve local `verified_at` when updating a forwarded memory
                // whose remote entry carries `verified_at = NULL`.
                let effective_verified = if is_forwarded_local && norm_verified.is_none() {
                    existing_verified.as_deref()
                } else {
                    norm_verified.as_deref()
                };
                sqlx::query(
                    "UPDATE conversation_memory_attributes \
                     SET scope_kind = ?, scope_key = ?, valid_from = ?, valid_until = ?, verified_at = ? \
                     WHERE item_id = ?",
                )
                .bind(scope_kind_str)
                .bind(scope_key_opt)
                .bind(norm_from.as_deref())
                .bind(norm_until.as_deref())
                .bind(effective_verified)
                .bind(&local_id)
                .execute(&mut **tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to update pulled memory attributes: {err}"))
                })?;
            }

            sqlx::query(
                "INSERT INTO hub_pulled_memories \
                    (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at) \
                 VALUES (?, ?, ?, ?) \
                 ON CONFLICT(hub_instance_id, remote_memory_id) DO UPDATE SET \
                    last_synced_at = excluded.last_synced_at",
            )
            .bind(hub_instance_id)
            .bind(&entry.id)
            .bind(&local_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to upsert pulled memory mapping: {err}"))
            })?;

            counts.deduped = counts.deduped.saturating_add(1);
            continue;
        }

        let kind = KnowledgeKind::from_str(&entry.kind)
            .map_err(|err| HubError::InvalidQuery(format!("invalid remote memory kind: {err}")))?;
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
            entry.id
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
        .bind(&entry.id)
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

async fn apply_tombstone_tx(
    tx: &mut WriteTx,
    hub_instance_id: &str,
    remote_memory_id: &str,
    local_id: &str,
    now: &str,
) -> HubResult<()> {
    if let Some((conv_id, state_raw, forgotten, _, _)) =
        load_item_sync_snapshot_tx(tx, local_id).await?
    {
        if state_raw == "active" && forgotten == 0 {
            memory_ledger::forget_memory_tx(
                tx,
                local_id,
                &[&conv_id],
                now,
                "hub_pull_forget",
                None,
            )
            .await
            .map_err(|err| HubError::Internal(err.to_string()))?;
        }
    }

    // Keep the mapping row so a subsequent `active` entry (un-forget /
    // reactivation on the hub) can locate and restore the same local item.
    sqlx::query(
        "INSERT INTO hub_pulled_memories \
            (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at) \
         VALUES (?, ?, ?, ?) \
         ON CONFLICT(hub_instance_id, remote_memory_id) DO UPDATE SET \
            last_synced_at = excluded.last_synced_at",
    )
    .bind(hub_instance_id)
    .bind(remote_memory_id)
    .bind(local_id)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(|err| {
        HubError::Internal(format!("failed to refresh tombstone memory mapping: {err}"))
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
