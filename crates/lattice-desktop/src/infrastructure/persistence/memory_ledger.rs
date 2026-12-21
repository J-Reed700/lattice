//! Single canonical transactional writer for `conversation_memory_items` and
//! its evidence, attributes, suppressions, state, summaries, and events.
//!
//! Shared by:
//! - `ConversationRepository::knowledge` (UI/IPC manual memory edits)
//! - `features::hub::repository::ledger_apply` (accepted proposals & auto-apply)
//! - `features::hub::repository::pull_sync_memory` (spoke pull-sync tombstones
//!   and reactivations)
//!
//! Every primitive operates inside the caller's active [`WriteTx`] so state,
//! evidence, suppressions, revision bumps, and audit events commit atomically.

use lattice_core::application::ports::llm_port::estimate_tokens;
use lattice_core::domain::conversation::memory::compute_digest;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;
use sqlx::Row;
use std::collections::BTreeSet;
use uuid::Uuid;

/// Parameters for creating a new memory item backed by a synthetic `memoryNote`.
pub struct RememberParams<'a> {
    pub conv_id: &'a str,
    pub text: &'a str,
    pub kind: &'a str,
    pub scope_kind: Option<&'a str>,
    pub scope_key: Option<&'a str>,
    pub valid_from: Option<&'a str>,
    pub valid_until: Option<&'a str>,
    pub verified_at: Option<&'a str>,
    pub now: &'a str,
    pub operation: &'a str,
    pub event_operation_id: Option<&'a str>,
}

/// Parameters for superseding an active memory item with corrected text.
pub struct CorrectParams<'a> {
    pub write_conv_id: &'a str,
    pub target_id: &'a str,
    pub target_owner_conv_id: &'a str,
    pub text: &'a str,
    pub scope_kind: Option<&'a str>,
    pub scope_key: Option<&'a str>,
    /// When `true`, preserve the target item's existing `scope_kind`/`scope_key`
    /// unless overridden by `scope_kind`.
    pub keep_target_scope_if_none: bool,
    pub valid_from: Option<&'a str>,
    pub valid_until: Option<&'a str>,
    pub verified_at: Option<&'a str>,
    pub now: &'a str,
    pub operation: &'a str,
    pub event_operation_id: Option<&'a str>,
}

/// Parameters for reactivating a previously forgotten or resolved memory item.
pub struct ReactivateParams<'a> {
    pub item_id: &'a str,
    pub conv_id: &'a str,
    /// If `Some` and different from the item's current `label`, appends a new
    /// `memoryNote` message and updates `label` + assertion evidence.
    pub new_statement: Option<&'a str>,
    pub scope_kind: Option<&'a str>,
    pub scope_key: Option<&'a str>,
    pub valid_from: Option<&'a str>,
    pub valid_until: Option<&'a str>,
    pub verified_at: Option<&'a str>,
    /// When `true`, keep any existing non-null `verified_at` instead of
    /// overwriting it with `None`.
    pub preserve_existing_verified_at: bool,
    pub now: &'a str,
    pub operation: &'a str,
    pub event_operation_id: Option<&'a str>,
}

/// Allocates the next monotonic message sequence inside `conv_id`, advancing
/// `conversations.next_message_sequence` atomically so future chat messages
/// never collide with `idx_conversation_messages_sequence`.
pub async fn allocate_message_sequence_tx(tx: &mut WriteTx, conv_id: &str) -> Result<i64> {
    let max_existing: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence), 0) FROM conversation_messages WHERE conversation_id = ?",
    )
    .bind(conv_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to read max message sequence: {err}")))?;
    let current_next: i64 =
        sqlx::query_scalar("SELECT next_message_sequence FROM conversations WHERE id = ?")
            .bind(conv_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|err| {
                AppError::Database(format!("Failed to read next_message_sequence: {err}"))
            })?
            .ok_or_else(|| AppError::NotFound(format!("Conversation not found: {conv_id}")))?;
    let next_seq = current_next.max(max_existing.saturating_add(1)).max(1);
    sqlx::query("UPDATE conversations SET next_message_sequence = ? WHERE id = ?")
        .bind(next_seq.saturating_add(1))
        .bind(conv_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| {
            AppError::Database(format!("Failed to advance next_message_sequence: {err}"))
        })?;
    Ok(next_seq)
}

/// Inserts a synthetic `memoryNote` user message carrying exact evidence text
/// and updates `conversations.message_count`, `total_tokens`, and `updated_at`.
/// Returns `(message_id, sequence)`.
pub async fn insert_memory_note_tx(
    tx: &mut WriteTx,
    conv_id: &str,
    text: &str,
    now: &str,
) -> Result<(String, i64)> {
    let sequence = allocate_message_sequence_tx(tx, conv_id).await?;
    let message_id = Uuid::new_v4().to_string();
    let digest = compute_digest(text);
    let tokens = i64::try_from(estimate_tokens(text)).unwrap_or(i64::MAX);

    sqlx::query(
        "INSERT INTO conversation_messages \
            (id, conversation_id, role, content, tokens, status, sequence, \
             content_digest, metadata) \
         VALUES (?, ?, 'user', ?, ?, 'completed', ?, ?, '{\"memoryNote\":true}')",
    )
    .bind(&message_id)
    .bind(conv_id)
    .bind(text)
    .bind(tokens)
    .bind(sequence)
    .bind(&digest)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to insert memoryNote message: {err}")))?;

    sqlx::query(
        "UPDATE conversations \
         SET message_count = message_count + 1, total_tokens = total_tokens + ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(tokens)
    .bind(now)
    .bind(conv_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to update conversation counts: {err}")))?;

    Ok((message_id, sequence))
}

/// Checks `conversation_memory_events` for a previously committed operation id
/// in `conv_id` and returns its first affected item ID when present.
pub async fn find_existing_event_item_tx(
    tx: &mut WriteTx,
    conv_id: &str,
    event_operation_id: &str,
) -> Result<Option<String>> {
    let raw: Option<String> = sqlx::query_scalar(
        "SELECT item_ids FROM conversation_memory_events \
         WHERE conversation_id = ? AND operation_id = ? LIMIT 1",
    )
    .bind(conv_id)
    .bind(event_operation_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| {
        AppError::Database(format!("Failed to check memory event idempotency: {err}"))
    })?;
    let Some(json) = raw else {
        return Ok(None);
    };
    let ids: Vec<String> = serde_json::from_str(&json).map_err(|err| {
        AppError::Database(format!("Corrupt item_ids in memory event row: {err}"))
    })?;
    Ok(ids.into_iter().next())
}

/// Advances `conversation_memory_state.memory_revision`, clears or updates
/// `conversation_summaries`, and appends a `conversation_memory_events` row.
pub async fn bump_memory_state_tx(
    tx: &mut WriteTx,
    conv_id: &str,
    operation: &str,
    event_operation_id: Option<&str>,
    item_ids: &[&str],
    clear_summaries: bool,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO conversation_memory_state (conversation_id, memory_revision, validity, schema_version) \
         VALUES (?, 1, 'ready', 1) \
         ON CONFLICT(conversation_id) DO UPDATE SET \
            memory_revision = memory_revision + 1, \
            updated_at = CURRENT_TIMESTAMP",
    )
    .bind(conv_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to bump memory revision: {err}")))?;

    if clear_summaries {
        sqlx::query("DELETE FROM conversation_summaries WHERE conversation_id = ?")
            .bind(conv_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| AppError::Database(format!("Failed to invalidate summary: {err}")))?;
    } else {
        sqlx::query(
            "UPDATE conversation_summaries \
             SET memory_revision = (SELECT memory_revision FROM conversation_memory_state WHERE conversation_id = ?) \
             WHERE conversation_id = ?",
        )
        .bind(conv_id)
        .bind(conv_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to advance summary revision: {err}")))?;
    }

    let op_id = match event_operation_id {
        Some(explicit) => explicit.to_owned(),
        None => Uuid::new_v4().to_string(),
    };
    let ids_json = serde_json::to_string(item_ids).map_err(|err| {
        AppError::Serialization(format!("Failed to encode affected item ids: {err}"))
    })?;
    sqlx::query(
        "INSERT INTO conversation_memory_events \
            (id, conversation_id, operation_id, memory_revision, operation, item_ids) \
         SELECT ?, ?, ?, memory_revision, ?, ? \
         FROM conversation_memory_state WHERE conversation_id = ?",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(conv_id)
    .bind(&op_id)
    .bind(operation)
    .bind(&ids_json)
    .bind(conv_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to record memory event: {err}")))?;

    Ok(())
}

/// Inserts a new active memory item with exact text evidence and attributes.
/// Returns the existing item ID if `params.event_operation_id` already ran.
pub async fn remember_memory_tx(tx: &mut WriteTx, params: RememberParams<'_>) -> Result<String> {
    if let Some(op_id) = params.event_operation_id {
        if let Some(existing_id) = find_existing_event_item_tx(tx, params.conv_id, op_id).await? {
            return Ok(existing_id);
        }
    }
    let (message_id, sequence) =
        insert_memory_note_tx(tx, params.conv_id, params.text, params.now).await?;
    let item_id = Uuid::new_v4().to_string();
    let digest = compute_digest(params.text);

    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, \
             changed_at_sequence, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&item_id)
    .bind(params.conv_id)
    .bind(params.kind)
    .bind(params.text)
    .bind(sequence)
    .bind(sequence)
    .bind(params.now)
    .bind(params.now)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to insert memory item: {err}")))?;

    sqlx::query(
        "INSERT INTO conversation_memory_evidence \
            (item_id, ordinal, message_id, sequence, role, \
             start_byte, end_byte, content_digest, purpose) \
         VALUES (?, 0, ?, ?, 'user', 0, ?, ?, 'assertion')",
    )
    .bind(&item_id)
    .bind(&message_id)
    .bind(sequence)
    .bind(i64::try_from(params.text.len()).unwrap_or(i64::MAX))
    .bind(&digest)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to insert memory evidence: {err}")))?;

    sqlx::query(
        "INSERT INTO conversation_memory_attributes \
            (item_id, scope_kind, scope_key, valid_from, valid_until, verified_at) \
         VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(item_id) DO UPDATE SET \
            scope_kind = excluded.scope_kind, \
            scope_key = excluded.scope_key, \
            valid_from = excluded.valid_from, \
            valid_until = excluded.valid_until, \
            verified_at = excluded.verified_at",
    )
    .bind(&item_id)
    .bind(params.scope_kind)
    .bind(params.scope_key)
    .bind(params.valid_from)
    .bind(params.valid_until)
    .bind(params.verified_at)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to insert memory attributes: {err}")))?;

    bump_memory_state_tx(
        tx,
        params.conv_id,
        params.operation,
        params.event_operation_id,
        &[&item_id],
        false,
    )
    .await?;
    Ok(item_id)
}

/// Supersedes an active memory item with corrected text and invalidates prose
/// summaries on every touched conversation. Returns the newly created item ID.
pub async fn correct_memory_tx(tx: &mut WriteTx, params: CorrectParams<'_>) -> Result<String> {
    let row = sqlx::query(
        "SELECT i.kind, a.scope_kind, a.scope_key \
         FROM conversation_memory_items i \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = ? AND i.state = 'active' AND COALESCE(a.forgotten, 0) = 0",
    )
    .bind(params.target_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to load target memory: {err}")))?
    .ok_or_else(|| AppError::NotFound("Memory item not found or not active".into()))?;

    let kind: String = row.get("kind");
    let existing_scope_kind: Option<String> = row.get("scope_kind");
    let existing_scope_key: Option<String> = row.get("scope_key");

    let (eff_scope_kind, eff_scope_key) =
        if params.keep_target_scope_if_none && params.scope_kind.is_none() {
            (
                existing_scope_kind.as_deref(),
                existing_scope_key.as_deref(),
            )
        } else {
            (params.scope_kind, params.scope_key)
        };

    let (message_id, sequence) =
        insert_memory_note_tx(tx, params.write_conv_id, params.text, params.now).await?;
    let new_id = Uuid::new_v4().to_string();
    let digest = compute_digest(params.text);

    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, \
             changed_at_sequence, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&new_id)
    .bind(params.write_conv_id)
    .bind(&kind)
    .bind(params.text)
    .bind(sequence)
    .bind(sequence)
    .bind(params.now)
    .bind(params.now)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to insert corrected memory item: {err}")))?;

    sqlx::query(
        "INSERT INTO conversation_memory_evidence \
            (item_id, ordinal, message_id, sequence, role, \
             start_byte, end_byte, content_digest, purpose) \
         VALUES (?, 0, ?, ?, 'user', 0, ?, ?, 'assertion')",
    )
    .bind(&new_id)
    .bind(&message_id)
    .bind(sequence)
    .bind(i64::try_from(params.text.len()).unwrap_or(i64::MAX))
    .bind(&digest)
    .execute(&mut **tx)
    .await
    .map_err(|err| {
        AppError::Database(format!("Failed to insert corrected memory evidence: {err}"))
    })?;

    sqlx::query(
        "UPDATE conversation_memory_items \
         SET state = 'superseded', superseded_by = ?, changed_at_sequence = ?, \
             revision = revision + 1, updated_at = ? \
         WHERE id = ? AND state = 'active'",
    )
    .bind(&new_id)
    .bind(sequence)
    .bind(params.now)
    .bind(params.target_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to supersede memory item: {err}")))?;

    sqlx::query(
        "INSERT INTO conversation_memory_attributes \
            (item_id, scope_kind, scope_key, valid_from, valid_until, verified_at) \
         VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(item_id) DO UPDATE SET \
            scope_kind = excluded.scope_kind, \
            scope_key = excluded.scope_key, \
            valid_from = excluded.valid_from, \
            valid_until = excluded.valid_until, \
            verified_at = excluded.verified_at",
    )
    .bind(&new_id)
    .bind(eff_scope_kind)
    .bind(eff_scope_key)
    .bind(params.valid_from)
    .bind(params.valid_until)
    .bind(params.verified_at)
    .execute(&mut **tx)
    .await
    .map_err(|err| {
        AppError::Database(format!(
            "Failed to upsert corrected memory attributes: {err}"
        ))
    })?;

    let affected = [params.target_id, new_id.as_str()];
    let touched = BTreeSet::from([params.write_conv_id, params.target_owner_conv_id]);
    for conv_id in touched {
        bump_memory_state_tx(
            tx,
            conv_id,
            params.operation,
            params.event_operation_id,
            &affected,
            true,
        )
        .await?;
    }
    Ok(new_id)
}

/// Forgets an item using all 4 canonical ledger invariants, and records a
/// `hub_memory_tombstones` row ONLY when the item was previously shareable
/// (`personal`, `space`, or `NULL` scope on a plain space chat with a shared
/// kind) so forgotten private items never leak via `/v1/sync/memories`:
/// 1. Record pre-forget shareable scope in `hub_memory_tombstones` (if any)
/// 2. `state = 'resolved'`, `revision = revision + 1`
/// 3. Suppress every `'assertion'` evidence span in `conversation_memory_suppressions`
/// 4. `forgotten = 1, scope_kind = 'conversation', scope_key = NULL`
/// 5. Bump `memory_revision`, delete `conversation_summaries`, and record an event
///    on every touched conversation.
pub async fn forget_memory_tx(
    tx: &mut WriteTx,
    item_id: &str,
    touch_conv_ids: &[&str],
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    let meta = sqlx::query(
        "SELECT a.scope_kind, a.scope_key, i.kind, c.space_id, \
                c.explorer_root, c.program_id, c.review_id \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = ?",
    )
    .bind(item_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to load memory scope before forget: {err}")))?
    .ok_or_else(|| AppError::NotFound(format!("Memory item not found: {item_id}")))?;

    let scope_kind: Option<String> = meta.get("scope_kind");
    let scope_key: Option<String> = meta.get("scope_key");
    let kind: String = meta.get("kind");
    let space_id: String = meta.get("space_id");
    let explorer_root: Option<String> = meta.get("explorer_root");
    let program_id: Option<String> = meta.get("program_id");
    let review_id: Option<String> = meta.get("review_id");

    let tombstone_scope: Option<(&str, Option<&str>)> = match scope_kind.as_deref() {
        Some("personal") => Some(("personal", None)),
        Some("space") => scope_key.as_deref().map(|key| ("space", Some(key))),
        None if matches!(kind.as_str(), "user_fact" | "preference" | "goal")
            && explorer_root.is_none()
            && program_id.is_none()
            && review_id.is_none() =>
        {
            Some(("space", Some(space_id.as_str())))
        }
        _ => None,
    };

    if let Some((tb_kind, tb_key)) = tombstone_scope {
        sqlx::query(
            "INSERT OR REPLACE INTO hub_memory_tombstones (item_id, scope_kind, scope_key, forgotten_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(item_id)
        .bind(tb_kind)
        .bind(tb_key)
        .bind(now)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to record memory tombstone: {err}")))?;
    }

    sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
        .bind(item_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to init memory attributes: {err}")))?;

    let updated = sqlx::query(
        "UPDATE conversation_memory_items \
         SET state = 'resolved', revision = revision + 1, updated_at = ? \
         WHERE id = ?",
    )
    .bind(now)
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to forget memory item: {err}")))?;
    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Memory item not found: {item_id}"
        )));
    }

    sqlx::query(
        "INSERT OR IGNORE INTO conversation_memory_suppressions \
            (message_id, start_byte, end_byte, content_digest) \
         SELECT message_id, start_byte, end_byte, content_digest \
         FROM conversation_memory_evidence \
         WHERE item_id = ? AND purpose = 'assertion'",
    )
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to suppress memory evidence: {err}")))?;

    sqlx::query(
        "UPDATE conversation_memory_attributes \
         SET forgotten = 1, scope_kind = 'conversation', scope_key = NULL \
         WHERE item_id = ?",
    )
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to mark memory forgotten: {err}")))?;

    let unique: BTreeSet<&str> = touch_conv_ids.iter().copied().collect();
    for conv_id in unique {
        bump_memory_state_tx(tx, conv_id, operation, event_operation_id, &[item_id], true).await?;
    }
    Ok(())
}

/// Restores a previously forgotten/resolved memory item back to active state,
/// removes its assertion spans from `conversation_memory_suppressions`,
/// updates scope/validity (optionally preserving any existing non-null
/// `verified_at`), appends a new `memoryNote` if `new_statement` changed,
/// bumps `memory_revision`, and records the event.
pub async fn reactivate_memory_tx(tx: &mut WriteTx, params: ReactivateParams<'_>) -> Result<()> {
    let existing = sqlx::query(
        "SELECT i.label, a.verified_at \
         FROM conversation_memory_items i \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = ?",
    )
    .bind(params.item_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to load memory for reactivation: {err}")))?
    .ok_or_else(|| AppError::NotFound(format!("Memory item not found: {}", params.item_id)))?;

    let current_label: String = existing.get("label");
    let existing_verified_at: Option<String> = existing.get("verified_at");

    sqlx::query(
        "DELETE FROM conversation_memory_suppressions \
         WHERE (message_id, start_byte, end_byte, content_digest) IN ( \
             SELECT message_id, start_byte, end_byte, content_digest \
             FROM conversation_memory_evidence \
             WHERE item_id = ? AND purpose = 'assertion' \
         )",
    )
    .bind(params.item_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to lift memory suppression: {err}")))?;

    if let Some(statement) = params.new_statement {
        if statement != current_label {
            let (message_id, sequence) =
                insert_memory_note_tx(tx, params.conv_id, statement, params.now).await?;
            let digest = compute_digest(statement);
            sqlx::query(
                "UPDATE conversation_memory_items \
                 SET state = 'active', superseded_by = NULL, label = ?, \
                     changed_at_sequence = ?, revision = revision + 1, updated_at = ? \
                 WHERE id = ?",
            )
            .bind(statement)
            .bind(sequence)
            .bind(params.now)
            .bind(params.item_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                AppError::Database(format!("Failed to reactivate memory item: {err}"))
            })?;
            sqlx::query(
                "DELETE FROM conversation_memory_evidence WHERE item_id = ? AND purpose = 'assertion'",
            )
            .bind(params.item_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                AppError::Database(format!("Failed to replace reactivated evidence: {err}"))
            })?;
            sqlx::query(
                "INSERT INTO conversation_memory_evidence \
                    (item_id, ordinal, message_id, sequence, role, \
                     start_byte, end_byte, content_digest, purpose) \
                 VALUES (?, 0, ?, ?, 'user', 0, ?, ?, 'assertion')",
            )
            .bind(params.item_id)
            .bind(&message_id)
            .bind(sequence)
            .bind(i64::try_from(statement.len()).unwrap_or(i64::MAX))
            .bind(&digest)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                AppError::Database(format!("Failed to insert reactivated evidence: {err}"))
            })?;
        } else {
            sqlx::query(
                "UPDATE conversation_memory_items \
                 SET state = 'active', superseded_by = NULL, revision = revision + 1, updated_at = ? \
                 WHERE id = ?",
            )
            .bind(params.now)
            .bind(params.item_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                AppError::Database(format!("Failed to reactivate memory item: {err}"))
            })?;
        }
    } else {
        sqlx::query(
            "UPDATE conversation_memory_items \
             SET state = 'active', superseded_by = NULL, revision = revision + 1, updated_at = ? \
             WHERE id = ?",
        )
        .bind(params.now)
        .bind(params.item_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to reactivate memory item: {err}")))?;
    }

    let next_verified_at = if params.preserve_existing_verified_at {
        params.verified_at.or(existing_verified_at.as_deref())
    } else {
        params.verified_at
    };

    sqlx::query(
        "INSERT INTO conversation_memory_attributes \
            (item_id, scope_kind, scope_key, valid_from, valid_until, verified_at, forgotten) \
         VALUES (?, ?, ?, ?, ?, ?, 0) \
         ON CONFLICT(item_id) DO UPDATE SET \
            scope_kind = excluded.scope_kind, \
            scope_key = excluded.scope_key, \
            valid_from = excluded.valid_from, \
            valid_until = excluded.valid_until, \
            verified_at = excluded.verified_at, \
            forgotten = 0",
    )
    .bind(params.item_id)
    .bind(params.scope_kind)
    .bind(params.scope_key)
    .bind(params.valid_from)
    .bind(params.valid_until)
    .bind(next_verified_at)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to restore memory attributes: {err}")))?;

    sqlx::query("DELETE FROM hub_memory_tombstones WHERE item_id = ?")
        .bind(params.item_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to clear memory tombstone: {err}")))?;

    bump_memory_state_tx(
        tx,
        params.conv_id,
        params.operation,
        params.event_operation_id,
        &[params.item_id],
        false,
    )
    .await
}

/// Stamps `verified_at` on an existing item and bumps state on `touch_conv_ids`.
pub async fn verify_memory_tx(
    tx: &mut WriteTx,
    item_id: &str,
    touch_conv_ids: &[&str],
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
        .bind(item_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to init memory attributes: {err}")))?;
    sqlx::query("UPDATE conversation_memory_attributes SET verified_at = ? WHERE item_id = ?")
        .bind(now)
        .bind(item_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to verify memory item: {err}")))?;
    let unique: BTreeSet<&str> = touch_conv_ids.iter().copied().collect();
    for conv_id in unique {
        bump_memory_state_tx(
            tx,
            conv_id,
            operation,
            event_operation_id,
            &[item_id],
            false,
        )
        .await?;
    }
    Ok(())
}

/// Updates an existing item's sharing scope and bumps state on `touch_conv_ids`.
pub async fn set_scope_tx(
    tx: &mut WriteTx,
    item_id: &str,
    scope_kind: Option<&str>,
    scope_key: Option<&str>,
    touch_conv_ids: &[&str],
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
        .bind(item_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to init memory attributes: {err}")))?;
    sqlx::query(
        "UPDATE conversation_memory_attributes SET scope_kind = ?, scope_key = ? WHERE item_id = ?",
    )
    .bind(scope_kind)
    .bind(scope_key)
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to update memory scope: {err}")))?;
    let unique: BTreeSet<&str> = touch_conv_ids.iter().copied().collect();
    for conv_id in unique {
        bump_memory_state_tx(
            tx,
            conv_id,
            operation,
            event_operation_id,
            &[item_id],
            false,
        )
        .await?;
    }
    Ok(())
}

/// Updates an existing item's temporal validity bounds and bumps state on `touch_conv_ids`.
pub async fn set_dates_tx(
    tx: &mut WriteTx,
    item_id: &str,
    valid_from: Option<&str>,
    valid_until: Option<&str>,
    touch_conv_ids: &[&str],
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
        .bind(item_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to init memory attributes: {err}")))?;
    sqlx::query(
        "UPDATE conversation_memory_attributes SET valid_from = ?, valid_until = ? WHERE item_id = ?",
    )
    .bind(valid_from)
    .bind(valid_until)
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to update memory dates: {err}")))?;
    let unique: BTreeSet<&str> = touch_conv_ids.iter().copied().collect();
    for conv_id in unique {
        bump_memory_state_tx(
            tx,
            conv_id,
            operation,
            event_operation_id,
            &[item_id],
            false,
        )
        .await?;
    }
    Ok(())
}
