//! Relational memory reconciliation for Hub → local pull sync over the
//! tombstone-capable `GET /v1/sync/memories` feed.
//!
//! Enforces eight invariants:
//! 1. **Immutable `conversation_messages`**: never runs `UPDATE conversation_messages`
//!    (which would fire `trg_conversation_memory_invalidate_au`). Statement edits
//!    append a fresh `memoryNote` message via [`memory_ledger::reactivate_memory_tx`].
//! 2. **Exact round-trip correlation**: correlates forwarded local memories
//!    strictly via `hub_forwarded_memories(operation_id)` matched against
//!    `entry.origin_operation_id` — NEVER by fuzzy or exact statement text.
//! 3. **Preserve local forgets & corrections**: an `active` hub entry never
//!    reactivates or overwrites a local item that the user locally forgot
//!    (`forgotten = 1 && tombstoned_by_hub = 0`) or superseded
//!    (`state = 'superseded'`), and unchanged remote revisions are no-ops.
//! 4. **Distinct terminal states**: `forgotten` applies
//!    [`memory_ledger::forget_memory_tx`], `resolved` applies
//!    [`memory_ledger::resolve_memory_tx`], and `superseded` applies
//!    [`memory_ledger::supersede_memory_tx`].
//! 5. **Monotonic `verified_at`**: never clears or downgrades an existing local
//!    `verified_at` timestamp on any sync run.
//! 6. **Reverse vault mapping**: resolves remote vault IDs via
//!    `spoke_store::resolve_local_space_id_tx` (`S -> V`) without recreating `V`,
//!    while storing raw `remote_scope_kind`/`remote_vault_id` for pruning.
//! 7. **Scope-revocation pruning**: after Phase 2 completes,
//!    [`reconcile_scope_revocations`] forgets `origin = 'hub'` copies that fell
//!    out of `scope_summary`, leaving locally authored `spoke_forwarded` items intact.
//! 8. **The user's own forget stays the user's**: when the Hub forgets a memory
//!    because this device asked it to, the local copy is not marked withdrawn, so
//!    it can still be restored, and a copy already restored is left alone.

use super::ledger_apply::{
    apply_knowledge_command_tx, load_item_sync_snapshot_tx, normalize_validity_bounds,
};
use super::pull_sync_store::{
    resolve_unique_space_name_tx, MemoryPageCounts, RemoteMemorySyncEntry,
};
use super::spoke_store;
use crate::features::hub::scope::now_utc_millis;
use crate::features::hub::spoke_client::RemoteMemorySyncScopeSummary;
use crate::infrastructure::persistence::memory_ledger::{self, ReactivateParams};
use chrono::{DateTime, SecondsFormat, Utc};
use lattice_core::domain::knowledge_command::{KnowledgeCommand, KnowledgeKind, KnowledgeScope};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_hub::domain::{HubError, HubResult, Sensitivity};
use sqlx::Row;
use std::collections::HashSet;
use std::str::FromStr;

struct PulledMemoryMeta<'a> {
    hub_instance_id: &'a str,
    remote_memory_id: &'a str,
    local_memory_id: &'a str,
    last_remote_updated_at: &'a str,
    /// The Hub, not the user, forgot the local copy, so the Hub may bring it back.
    tombstoned_by_hub: bool,
    /// The Hub no longer offers this memory, whoever forgot the local copy.
    withdrawn_by_hub: bool,
    origin: &'a str,
    remote_scope_kind: &'a str,
    remote_vault_id: Option<&'a str>,
}

/// Reconciles one page of tombstone-capable remote memory sync entries AND
/// advances `memory_cursor` (preserving the prior cursor when `next_or_watermark`
/// is `None`) / `memories_complete` atomically inside **one** write transaction.
pub async fn reconcile_memory_page(
    db: &Database,
    hub_instance_id: &str,
    entries: &[RemoteMemorySyncEntry],
    next_or_watermark: Option<&str>,
    memories_complete: bool,
) -> HubResult<MemoryPageCounts> {
    let now = now_utc_millis();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let counts = reconcile_memory_page_tx(&mut tx, hub_instance_id, entries, &now).await?;

    let synced_i64 = i64::try_from(counts.synced).unwrap_or(i64::MAX);
    let deduped_i64 = i64::try_from(counts.deduped).unwrap_or(i64::MAX);
    sqlx::query(
        "UPDATE hub_pull_sync_state \
         SET memory_cursor = COALESCE(?, memory_cursor), memories_complete = ?, \
             memories_synced = memories_synced + ?, memories_deduped = memories_deduped + ?, \
             updated_at = ? \
         WHERE id = 1",
    )
    .bind(next_or_watermark)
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

/// Forgets hub-pulled copies (`origin = 'hub' AND tombstoned_by_hub = 0`) that
/// are no longer covered by the caller's latest `scope_summary`, leaving locally
/// authored `origin = 'spoke_forwarded'` memories untouched.
pub async fn reconcile_scope_revocations(
    db: &Database,
    hub_instance_id: &str,
    scope_summary: &RemoteMemorySyncScopeSummary,
) -> HubResult<u64> {
    let now = now_utc_millis();
    let accessible: HashSet<&str> = scope_summary
        .accessible_vaults
        .iter()
        .map(String::as_str)
        .collect();

    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let rows = sqlx::query(
        "SELECT remote_memory_id, local_memory_id, remote_scope_kind, remote_vault_id, \
                withdrawn_by_hub \
         FROM hub_pulled_memories \
         WHERE hub_instance_id = ? AND origin = 'hub' AND tombstoned_by_hub = 0",
    )
    .bind(hub_instance_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to query pulled memory scopes: {err}")))?;

    let mut pruned: u64 = 0;
    for row in rows {
        let remote_memory_id: String = row.get("remote_memory_id");
        let local_memory_id: String = row.get("local_memory_id");
        let remote_scope_kind: String = row.get("remote_scope_kind");
        let remote_vault_id: Option<String> = row.get("remote_vault_id");
        let already_withdrawn = row.get::<i64, _>("withdrawn_by_hub") != 0;

        let revoked = match remote_scope_kind.as_str() {
            "personal" => !scope_summary.include_personal_memory,
            "space" => remote_vault_id
                .as_deref()
                .is_none_or(|vault_id| !accessible.contains(vault_id)),
            _ => true,
        };
        if !revoked {
            continue;
        }

        let mut mark_tombstoned_by_hub = false;
        if let Some((conv_id, state_raw, forgotten, _, _)) =
            load_item_sync_snapshot_tx(&mut tx, &local_memory_id).await?
        {
            // Forget any non-forgotten hub copy (including `resolved` and
            // `superseded` copies) when its scope is revoked so revoked facts
            // never remain readable on disk. Never mark an already-superseded
            // (locally corrected) item as `tombstoned_by_hub = 1`, or a later
            // vault re-grant would resurrect the corrected text alongside the
            // user's correction (`forget_memory_tx` sets `state = 'resolved'`).
            if forgotten == 0 {
                memory_ledger::forget_memory_tx(
                    &mut tx,
                    &local_memory_id,
                    &[&conv_id],
                    &now,
                    "hub_pull_scope_revoked",
                    None,
                )
                .await
                .map_err(|err| HubError::Internal(err.to_string()))?;
                mark_tombstoned_by_hub = state_raw != "superseded";
                pruned = pruned.saturating_add(1);
            }
        }

        // Only mark `tombstoned_by_hub = 1` when revocation actually forgot a
        // non-superseded item. Never overwrite a user's earlier local forget or
        // correction override, or a later vault re-grant would resurrect it.
        // `withdrawn_by_hub` is set either way: it is what stops the user from
        // restoring a copy they can no longer read on the Hub.
        if mark_tombstoned_by_hub || !already_withdrawn {
            sqlx::query(
                "UPDATE hub_pulled_memories \
                 SET tombstoned_by_hub = ?, withdrawn_by_hub = 1, last_synced_at = ? \
                 WHERE hub_instance_id = ? AND remote_memory_id = ?",
            )
            .bind(i64::from(mark_tombstoned_by_hub))
            .bind(&now)
            .bind(hub_instance_id)
            .bind(&remote_memory_id)
            .execute(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to mark revoked pulled memory: {err}"))
            })?;
        }
    }

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit scope revocations: {err}")))?;
    Ok(pruned)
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

        let existing_link = sqlx::query(
            "SELECT local_memory_id, last_remote_updated_at, tombstoned_by_hub, \
                    forget_requested_here, origin \
             FROM hub_pulled_memories \
             WHERE hub_instance_id = ? AND remote_memory_id = ?",
        )
        .bind(hub_instance_id)
        .bind(&entry.id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to check pulled memory ledger: {err}"))
        })?;

        let forget_requested_here = existing_link
            .as_ref()
            .is_some_and(|row| row.get::<i64, _>("forget_requested_here") != 0);
        let (linked_local_id, prev_remote_updated_at, prev_tombstoned_by_hub, origin) =
            match existing_link {
                Some(row) => {
                    let local_id: String = row.get("local_memory_id");
                    let last_updated: Option<String> = row.get("last_remote_updated_at");
                    let tb_by_hub = row.get::<i64, _>("tombstoned_by_hub") != 0;
                    let origin: String = row.get("origin");
                    (Some(local_id), last_updated, tb_by_hub, origin)
                }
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
                        let origin = if forwarded_id.is_some() {
                            "spoke_forwarded".to_owned()
                        } else {
                            "hub".to_owned()
                        };
                        (forwarded_id, None, false, origin)
                    }
                    None => (None, None, false, "hub".to_owned()),
                },
            };

        let remote_scope_kind = match entry.scope_kind.as_str() {
            "personal" => "personal",
            "space" => "space",
            other => {
                tracing::warn!(
                    remote_memory_id = %entry.id,
                    scope_kind = %other,
                    "Skipping remote memory sync entry with unrecognized scope_kind"
                );
                continue;
            }
        };
        let remote_vault_id = entry.vault_id.as_deref();

        if matches!(
            entry.status.as_str(),
            "forgotten" | "resolved" | "superseded"
        ) {
            if let Some(local_id) = linked_local_id {
                let forgotten_for_us = entry.status == "forgotten" && forget_requested_here;
                apply_terminal_status_tx(
                    tx,
                    &entry.status,
                    PulledMemoryMeta {
                        hub_instance_id,
                        remote_memory_id: &entry.id,
                        local_memory_id: &local_id,
                        last_remote_updated_at: &entry.updated_at,
                        tombstoned_by_hub: prev_tombstoned_by_hub,
                        withdrawn_by_hub: entry.status == "forgotten"
                            && origin != "spoke_forwarded"
                            && !forgotten_for_us,
                        origin: &origin,
                        remote_scope_kind,
                        remote_vault_id,
                    },
                    forgotten_for_us,
                    now,
                )
                .await?;
                counts.deduped = counts.deduped.saturating_add(1);
            }
            continue;
        }

        if entry.status != "active" {
            tracing::warn!(
                remote_memory_id = %entry.id,
                status = %entry.status,
                "Skipping remote memory sync entry with unrecognized status"
            );
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }

        let scope = match remote_scope_kind {
            "personal" => KnowledgeScope::Personal,
            "space" => {
                let Some(raw_vault) = remote_vault_id else {
                    tracing::warn!(
                        remote_memory_id = %entry.id,
                        "Skipping remote space memory missing vault_id"
                    );
                    continue;
                };
                let local_space_id = spoke_store::resolve_local_space_id_tx(tx, raw_vault).await?;
                ensure_memory_space_exists_tx(tx, &local_space_id, now).await?;
                KnowledgeScope::Space(local_space_id)
            }
            other => {
                tracing::warn!(
                    remote_memory_id = %entry.id,
                    scope_kind = %other,
                    "Skipping remote memory sync entry with unrecognized scope_kind"
                );
                continue;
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

            if origin == "spoke_forwarded" {
                // Locally authored forwarded memory: spoke owns its statement,
                // scope, and validity dates. Backfill `remote_memory_id` for
                // future local revisions and only monotonically advance
                // `verified_at` while the local item is still active.
                backfill_forwarded_remote_id_tx(tx, &local_id, &entry.id).await?;
                if state_raw == "active" && forgotten == 0 {
                    let effective_verified = merge_monotonic_verified_at(
                        existing_verified.as_deref(),
                        norm_verified.as_deref(),
                    );
                    if effective_verified != existing_verified.as_deref() {
                        sqlx::query(
                            "UPDATE conversation_memory_attributes SET verified_at = ? \
                             WHERE item_id = ?",
                        )
                        .bind(effective_verified)
                        .bind(&local_id)
                        .execute(&mut **tx)
                        .await
                        .map_err(|err| {
                            HubError::Internal(format!(
                                "failed to advance verified_at on forwarded memory: {err}"
                            ))
                        })?;
                    }
                }
                upsert_pulled_mapping_tx(
                    tx,
                    PulledMemoryMeta {
                        hub_instance_id,
                        remote_memory_id: &entry.id,
                        local_memory_id: &local_id,
                        last_remote_updated_at: &entry.updated_at,
                        tombstoned_by_hub: false,
                        withdrawn_by_hub: false,
                        origin: &origin,
                        remote_scope_kind,
                        remote_vault_id,
                    },
                    now,
                )
                .await?;
                counts.deduped = counts.deduped.saturating_add(1);
                continue;
            }

            let locally_overridden =
                state_raw == "superseded" || (forgotten != 0 && !prev_tombstoned_by_hub);
            let unchanged_on_hub = prev_remote_updated_at.as_deref()
                == Some(entry.updated_at.as_str())
                && state_raw == "active"
                && forgotten == 0;

            if locally_overridden {
                // Never undo a local forget or correction; only refresh sync metadata.
                upsert_pulled_mapping_tx(
                    tx,
                    PulledMemoryMeta {
                        hub_instance_id,
                        remote_memory_id: &entry.id,
                        local_memory_id: &local_id,
                        last_remote_updated_at: &entry.updated_at,
                        tombstoned_by_hub: prev_tombstoned_by_hub,
                        withdrawn_by_hub: false,
                        origin: &origin,
                        remote_scope_kind,
                        remote_vault_id,
                    },
                    now,
                )
                .await?;
                counts.deduped = counts.deduped.saturating_add(1);
                continue;
            }

            if unchanged_on_hub {
                upsert_pulled_mapping_tx(
                    tx,
                    PulledMemoryMeta {
                        hub_instance_id,
                        remote_memory_id: &entry.id,
                        local_memory_id: &local_id,
                        last_remote_updated_at: &entry.updated_at,
                        tombstoned_by_hub: false,
                        withdrawn_by_hub: false,
                        origin: &origin,
                        remote_scope_kind,
                        remote_vault_id,
                    },
                    now,
                )
                .await?;
                counts.deduped = counts.deduped.saturating_add(1);
                continue;
            }

            let effective_verified =
                merge_monotonic_verified_at(existing_verified.as_deref(), norm_verified.as_deref());
            let was_inactive = state_raw != "active" || forgotten != 0;
            if was_inactive || current_label != trimmed {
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
                        verified_at: effective_verified,
                        preserve_existing_verified_at: true,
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

            upsert_pulled_mapping_tx(
                tx,
                PulledMemoryMeta {
                    hub_instance_id,
                    remote_memory_id: &entry.id,
                    local_memory_id: &local_id,
                    last_remote_updated_at: &entry.updated_at,
                    tombstoned_by_hub: false,
                    withdrawn_by_hub: false,
                    origin: &origin,
                    remote_scope_kind,
                    remote_vault_id,
                },
                now,
            )
            .await?;

            counts.deduped = counts.deduped.saturating_add(1);
            continue;
        }

        let Ok(kind) = KnowledgeKind::from_str(&entry.kind) else {
            tracing::warn!(
                remote_memory_id = %entry.id,
                kind = %entry.kind,
                "Skipping remote memory sync entry with unrecognized kind"
            );
            continue;
        };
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

        upsert_pulled_mapping_tx(
            tx,
            PulledMemoryMeta {
                hub_instance_id,
                remote_memory_id: &entry.id,
                local_memory_id: &local_id,
                last_remote_updated_at: &entry.updated_at,
                tombstoned_by_hub: false,
                withdrawn_by_hub: false,
                origin: "hub",
                remote_scope_kind,
                remote_vault_id,
            },
            now,
        )
        .await?;
        counts.synced = counts.synced.saturating_add(1);
    }

    Ok(counts)
}

async fn apply_terminal_status_tx(
    tx: &mut WriteTx,
    status: &str,
    mut meta: PulledMemoryMeta<'_>,
    forgotten_for_us: bool,
    now: &str,
) -> HubResult<()> {
    // The Hub did what this device asked. The local copy is already forgotten,
    // or the user has restored it since; either way it is the user's to decide.
    if forgotten_for_us {
        return upsert_pulled_mapping_tx(tx, meta, now).await;
    }
    // Never let hub tombstones or other clients' `revise forget` mutations
    // forget, resolve, or supersede a locally authored `spoke_forwarded` item.
    if meta.origin == "spoke_forwarded" {
        backfill_forwarded_remote_id_tx(tx, meta.local_memory_id, meta.remote_memory_id).await?;
        meta.tombstoned_by_hub = false;
        return upsert_pulled_mapping_tx(tx, meta, now).await;
    }

    if let Some((conv_id, state_raw, forgotten, _, _)) =
        load_item_sync_snapshot_tx(tx, meta.local_memory_id).await?
    {
        match status {
            "forgotten" if forgotten == 0 => {
                // Apply hub forget to active, resolved, and superseded hub
                // copies alike so retracted facts never remain readable.
                // Preserve `tombstoned_by_hub = false` when the local copy was
                // already `superseded` (locally corrected), because
                // `forget_memory_tx` sets `state = 'resolved'` and marking
                // `tombstoned_by_hub = true` would let a later re-grant or
                // reactivation resurrect the corrected text.
                memory_ledger::forget_memory_tx(
                    tx,
                    meta.local_memory_id,
                    &[&conv_id],
                    now,
                    "hub_pull_forget",
                    None,
                )
                .await
                .map_err(|err| HubError::Internal(err.to_string()))?;
                meta.tombstoned_by_hub = state_raw != "superseded";
            }
            "resolved" if state_raw == "active" && forgotten == 0 => {
                memory_ledger::resolve_memory_tx(
                    tx,
                    meta.local_memory_id,
                    &[&conv_id],
                    now,
                    "hub_pull_resolve",
                    None,
                )
                .await
                .map_err(|err| HubError::Internal(err.to_string()))?;
                meta.tombstoned_by_hub = false;
            }
            "superseded" if state_raw == "active" && forgotten == 0 => {
                memory_ledger::supersede_memory_tx(
                    tx,
                    meta.local_memory_id,
                    &[&conv_id],
                    now,
                    "hub_pull_supersede",
                    None,
                )
                .await
                .map_err(|err| HubError::Internal(err.to_string()))?;
                meta.tombstoned_by_hub = false;
            }
            _ => {}
        }
    }
    // Note: if the local item was already forgotten locally (`forgotten != 0`
    // and `meta.tombstoned_by_hub == false`), preserve `false` so a later hub
    // reactivation cannot resurrect a user's local forget decision.

    upsert_pulled_mapping_tx(tx, meta, now).await
}

async fn backfill_forwarded_remote_id_tx(
    tx: &mut WriteTx,
    local_memory_id: &str,
    remote_memory_id: &str,
) -> HubResult<()> {
    sqlx::query(
        "UPDATE hub_forwarded_memories \
         SET remote_memory_id = COALESCE(remote_memory_id, ?) \
         WHERE local_memory_id = ?",
    )
    .bind(remote_memory_id)
    .bind(local_memory_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to backfill forwarded remote id: {err}")))?;
    Ok(())
}

async fn upsert_pulled_mapping_tx(
    tx: &mut WriteTx,
    meta: PulledMemoryMeta<'_>,
    now: &str,
) -> HubResult<()> {
    sqlx::query(
        "INSERT INTO hub_pulled_memories \
            (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at, \
             last_remote_updated_at, tombstoned_by_hub, withdrawn_by_hub, origin, \
             remote_scope_kind, remote_vault_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(hub_instance_id, remote_memory_id) DO UPDATE SET \
            last_synced_at = excluded.last_synced_at, \
            last_remote_updated_at = excluded.last_remote_updated_at, \
            tombstoned_by_hub = excluded.tombstoned_by_hub, \
            withdrawn_by_hub = excluded.withdrawn_by_hub, \
            origin = excluded.origin, \
            remote_scope_kind = excluded.remote_scope_kind, \
            remote_vault_id = excluded.remote_vault_id",
    )
    .bind(meta.hub_instance_id)
    .bind(meta.remote_memory_id)
    .bind(meta.local_memory_id)
    .bind(now)
    .bind(meta.last_remote_updated_at)
    .bind(i64::from(meta.tombstoned_by_hub))
    .bind(i64::from(meta.withdrawn_by_hub))
    .bind(meta.origin)
    .bind(meta.remote_scope_kind)
    .bind(meta.remote_vault_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to upsert pulled memory mapping: {err}")))?;
    Ok(())
}

fn merge_monotonic_verified_at<'a>(
    existing: Option<&'a str>,
    incoming: Option<&'a str>,
) -> Option<&'a str> {
    match (existing, incoming) {
        (Some(a), Some(b)) => {
            let ta = DateTime::parse_from_rfc3339(a)
                .ok()
                .map(|dt| dt.with_timezone(&Utc));
            let tb = DateTime::parse_from_rfc3339(b)
                .ok()
                .map(|dt| dt.with_timezone(&Utc));
            match (ta, tb) {
                (Some(da), Some(db)) => Some(if db > da { b } else { a }),
                _ => Some(if b > a { b } else { a }),
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

async fn ensure_memory_space_exists_tx(
    tx: &mut WriteTx,
    local_space_id: &str,
    now: &str,
) -> HubResult<()> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM conversation_spaces WHERE id = ?")
        .bind(local_space_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to check local space: {err}")))?;
    if exists.is_some() {
        return Ok(());
    }
    let unique_name = resolve_unique_space_name_tx(tx, local_space_id, local_space_id).await?;
    sqlx::query(
        "INSERT INTO conversation_spaces (id, name, sensitivity, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(local_space_id)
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
