//! Single canonical transactional writer for `conversation_memory_items` and
//! its evidence, attributes, suppressions, state, summaries, and events.
//!
//! Shared by:
//! - `ConversationRepository::knowledge` (UI/IPC manual memory edits)
//! - `features::hub::repository::ledger_apply` (accepted proposals & auto-apply)
//! - `features::hub::repository::pull_sync_memory` (spoke pull-sync tombstones
//!   and reactivations)
//! - [`crate::memory_page`] (Memory page edits by memory id)
//!
//! Every primitive operates inside the caller's active [`WriteTx`] so state,
//! evidence, suppressions, revision bumps, and audit events commit atomically.

use lattice_core::application::ports::llm_port::estimate_tokens;
use lattice_core::domain::conversation::memory::{compute_digest, MEMORY_SCHEMA_VERSION};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;
use sqlx::Row;
use std::collections::BTreeSet;
use uuid::Uuid;

#[path = "memory_ledger_tombstones.rs"]
mod memory_ledger_tombstones;
use memory_ledger_tombstones::{delete_tombstone_tx, insert_tombstone_tx, load_scope_meta_tx};

#[path = "memory_ledger_restore.rs"]
mod memory_ledger_restore;
pub use memory_ledger_restore::restore_memory_tx;

#[path = "memory_ledger_move.rs"]
mod memory_ledger_move;
pub use memory_ledger_move::{move_memory_tx, MoveParams};

/// SQL `IN (...)` list matching [`lattice_core::domain::conversation::memory::SHARED_POOL_MEMORY_KINDS`].
///
/// Lives in the SQL persistence layer so `lattice-core::domain` stays pure.
/// A unit test in this module enforces parity with `SHARED_POOL_MEMORY_KINDS`.
pub const MEMORY_POOL_SHARED_KINDS_SQL: &str = "'user_fact','preference','goal'";

/// SQL predicate restricting `NULL`-scoped memory inheritance to plain space
/// chats (`explorer_root`, `program_id`, and `review_id` all `NULL`).
pub const MEMORY_POOL_SPACE_CHAT_FILTER_SQL: &str =
    "c.explorer_root IS NULL AND c.program_id IS NULL AND c.review_id IS NULL";

// Keep `MEMORY_STATE_READY_FILTER_SQL` locked to `MEMORY_SCHEMA_VERSION`.
const _: () = assert!(MEMORY_SCHEMA_VERSION == 1);

/// SQL predicate requiring a conversation's memory state to be ready at the
/// current schema version (`MEMORY_SCHEMA_VERSION == 1`).
pub const MEMORY_STATE_READY_FILTER_SQL: &str = "s.validity = 'ready' AND s.schema_version = 1";

/// SQL predicate for a memory in use now: active, not forgotten, and inside its
/// validity dates. Reads `i` (items) and `a` (attributes).
pub const MEMORY_CURRENT_FILTER_SQL: &str = "i.state = 'active' AND COALESCE(a.forgotten, 0) = 0 \
     AND (a.valid_from IS NULL OR julianday(a.valid_from) <= julianday('now')) \
     AND (a.valid_until IS NULL OR julianday(a.valid_until) > julianday('now'))";

/// SQL expression for who can read a memory: the scope the user chose, or the
/// one it inherits from its chat, which a memory about anything but the user
/// does not. Reads `i` (items), `a` (attributes) and `c` (conversations).
///
/// Agrees with `effective_shareable_scope` and with the pool a chat is given
/// (`ConversationRepository::chat_pool`): a folder, then a course, then the
/// space, while a review thread with no folder keeps to itself.
pub const MEMORY_EFFECTIVE_SCOPE_SQL: &str = "CASE \
     WHEN a.scope_kind IS NOT NULL THEN a.scope_kind \
     WHEN i.kind NOT IN ('user_fact','preference','goal') THEN 'conversation' \
     WHEN c.explorer_root IS NOT NULL THEN 'folder' \
     WHEN c.program_id IS NOT NULL THEN 'course' \
     WHEN c.review_id IS NOT NULL THEN 'conversation' \
     ELSE 'space' END";

/// SQL expression for the space a memory is shared with, NULL when it is not
/// shared with one. A space scope with no key of its own is the chat's.
pub fn memory_shared_space_sql() -> String {
    format!(
        "CASE WHEN {MEMORY_EFFECTIVE_SCOPE_SQL} = 'space' \
         THEN COALESCE(a.scope_key, c.space_id) END"
    )
}

fn db_err(ctx: &'static str) -> impl FnOnce(sqlx::Error) -> AppError {
    move |err| AppError::Database(format!("{ctx}: {err}"))
}

async fn bump_many_tx(
    tx: &mut WriteTx,
    convs: &[&str],
    id: &str,
    op: &str,
    op_id: Option<&str>,
    clear: bool,
) -> Result<()> {
    for c in convs.iter().copied().collect::<BTreeSet<_>>() {
        bump_memory_state_tx(tx, c, op, op_id, &[id], clear).await?;
    }
    Ok(())
}

async fn ensure_attrs_row_tx(tx: &mut WriteTx, item_id: &str) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
        .bind(item_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err("Failed to init memory attributes"))?;
    Ok(())
}

async fn bump_item_updated_at_tx(tx: &mut WriteTx, item_id: &str, now: &str) -> Result<()> {
    let updated = sqlx::query("UPDATE conversation_memory_items SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(item_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err("Failed to bump memory updated_at"))?;
    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Memory item not found: {item_id}"
        )));
    }
    Ok(())
}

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
    .map_err(db_err("Failed to read max message sequence"))?;
    let current_next: i64 =
        sqlx::query_scalar("SELECT next_message_sequence FROM conversations WHERE id = ?")
            .bind(conv_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_err("Failed to read next_message_sequence"))?
            .ok_or_else(|| AppError::NotFound(format!("Conversation not found: {conv_id}")))?;
    let next_seq = current_next.max(max_existing.saturating_add(1)).max(1);
    sqlx::query("UPDATE conversations SET next_message_sequence = ? WHERE id = ?")
        .bind(next_seq.saturating_add(1))
        .bind(conv_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err("Failed to advance next_message_sequence"))?;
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
             content_digest, created_at, metadata) \
         VALUES (?, ?, 'user', ?, ?, 'completed', ?, ?, ?, '{\"memoryNote\":true}')",
    )
    .bind(&message_id)
    .bind(conv_id)
    .bind(text)
    .bind(tokens)
    .bind(sequence)
    .bind(&digest)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to insert memoryNote message"))?;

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
    .map_err(db_err("Failed to update conversation counts"))?;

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
    .map_err(db_err("Failed to check memory event idempotency"))?;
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
    .map_err(db_err("Failed to bump memory revision"))?;

    if clear_summaries {
        sqlx::query("DELETE FROM conversation_summaries WHERE conversation_id = ?")
            .bind(conv_id)
            .execute(&mut **tx)
            .await
            .map_err(db_err("Failed to invalidate summary"))?;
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
        .map_err(db_err("Failed to advance summary revision"))?;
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

async fn insert_evidence_tx(
    tx: &mut WriteTx,
    item_id: &str,
    message_id: &str,
    sequence: i64,
    text: &str,
) -> Result<()> {
    let digest = compute_digest(text);
    sqlx::query(
        "INSERT INTO conversation_memory_evidence \
            (item_id, ordinal, message_id, sequence, role, \
             start_byte, end_byte, content_digest, purpose) \
         VALUES (?, 0, ?, ?, 'user', 0, ?, ?, 'assertion')",
    )
    .bind(item_id)
    .bind(message_id)
    .bind(sequence)
    .bind(i64::try_from(text.len()).unwrap_or(i64::MAX))
    .bind(&digest)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to insert memory evidence: {err}")))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn upsert_attrs_tx(
    tx: &mut WriteTx,
    item_id: &str,
    scope_kind: Option<&str>,
    scope_key: Option<&str>,
    valid_from: Option<&str>,
    valid_until: Option<&str>,
    verified_at: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO conversation_memory_attributes \
            (item_id, scope_kind, scope_key, valid_from, valid_until, verified_at, forgotten) \
         VALUES (?, ?, ?, ?, ?, ?, 0) \
         ON CONFLICT(item_id) DO UPDATE SET \
            scope_kind = excluded.scope_kind, scope_key = excluded.scope_key, \
            valid_from = excluded.valid_from, valid_until = excluded.valid_until, \
            verified_at = excluded.verified_at, forgotten = 0, \
            forgotten_scope_kind = NULL, forgotten_scope_key = NULL, \
            forgotten_space_level = NULL",
    )
    .bind(item_id)
    .bind(scope_kind)
    .bind(scope_key)
    .bind(valid_from)
    .bind(valid_until)
    .bind(verified_at)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to upsert memory attributes"))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn insert_item_with_evidence_tx(
    tx: &mut WriteTx,
    conv_id: &str,
    kind: &str,
    text: &str,
    message_id: &str,
    sequence: i64,
    now: &str,
    scope_kind: Option<&str>,
    scope_key: Option<&str>,
    valid_from: Option<&str>,
    valid_until: Option<&str>,
    verified_at: Option<&str>,
) -> Result<String> {
    let item_id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, \
             changed_at_sequence, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&item_id)
    .bind(conv_id)
    .bind(kind)
    .bind(text)
    .bind(sequence)
    .bind(sequence)
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to insert memory item"))?;
    insert_evidence_tx(tx, &item_id, message_id, sequence, text).await?;
    upsert_attrs_tx(
        tx,
        &item_id,
        scope_kind,
        scope_key,
        valid_from,
        valid_until,
        verified_at,
    )
    .await?;
    Ok(item_id)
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
    let item_id = insert_item_with_evidence_tx(
        tx,
        params.conv_id,
        params.kind,
        params.text,
        &message_id,
        sequence,
        params.now,
        params.scope_kind,
        params.scope_key,
        params.valid_from,
        params.valid_until,
        params.verified_at,
    )
    .await?;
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
/// summaries on every touched conversation. Returns the newly created item ID
/// (or the previously created correction ID when `params.event_operation_id`
/// was already committed on `params.write_conv_id`).
pub async fn correct_memory_tx(tx: &mut WriteTx, params: CorrectParams<'_>) -> Result<String> {
    if let Some(op_id) = params.event_operation_id {
        if let Some(existing_id) =
            find_existing_event_item_tx(tx, params.write_conv_id, op_id).await?
        {
            return Ok(existing_id);
        }
    }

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
    let new_id = insert_item_with_evidence_tx(
        tx,
        params.write_conv_id,
        &kind,
        params.text,
        &message_id,
        sequence,
        params.now,
        eff_scope_kind,
        eff_scope_key,
        params.valid_from,
        params.valid_until,
        params.verified_at,
    )
    .await?;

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

    // Put `new_id` first so `find_existing_event_item_tx` returns the
    // already-created correction ID when an `event_operation_id` is replayed.
    let affected = [new_id.as_str(), params.target_id];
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
/// 4. `forgotten = 1, scope_kind = 'conversation', scope_key = NULL`, keeping the
///    previous scope in `forgotten_scope_*` so a restore returns to exactly that
///    audience and never a wider one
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
    let meta = load_scope_meta_tx(tx, item_id).await?;
    if meta.forgotten == 0 {
        if let Some(tb_scope) =
            meta.scope_for(meta.scope_kind.as_deref(), meta.scope_key.as_deref())
        {
            insert_tombstone_tx(tx, item_id, tb_scope, &meta.space_id, now).await?;
        }
    }

    ensure_attrs_row_tx(tx, item_id).await?;
    if meta.forgotten == 0 {
        memory_ledger_restore::record_forgotten_scope_tx(tx, item_id, &meta).await?;
    }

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

    bump_many_tx(
        tx,
        touch_conv_ids,
        item_id,
        operation,
        event_operation_id,
        true,
    )
    .await
}

/// Restores a previously forgotten/resolved memory item back to active state,
/// removes its assertion spans from `conversation_memory_suppressions` unless
/// another forgotten item rests on the same text and must not be learned again,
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
         ) \
         AND NOT EXISTS ( \
             SELECT 1 FROM conversation_memory_evidence other \
             JOIN conversation_memory_attributes a ON a.item_id = other.item_id \
             WHERE other.message_id = conversation_memory_suppressions.message_id \
               AND other.content_digest = conversation_memory_suppressions.content_digest \
               AND other.start_byte = conversation_memory_suppressions.start_byte \
               AND other.end_byte = conversation_memory_suppressions.end_byte \
               AND other.purpose = 'assertion' \
               AND other.item_id != ? AND a.forgotten = 1 \
         )",
    )
    .bind(params.item_id)
    .bind(params.item_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to lift memory suppression: {err}")))?;

    let changed_statement = params.new_statement.filter(|s| *s != current_label);
    if let Some(statement) = changed_statement {
        let (message_id, sequence) =
            insert_memory_note_tx(tx, params.conv_id, statement, params.now).await?;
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
        .map_err(|err| AppError::Database(format!("Failed to reactivate memory item: {err}")))?;
        sqlx::query(
            "DELETE FROM conversation_memory_evidence WHERE item_id = ? AND purpose = 'assertion'",
        )
        .bind(params.item_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| {
            AppError::Database(format!("Failed to replace reactivated evidence: {err}"))
        })?;
        insert_evidence_tx(tx, params.item_id, &message_id, sequence, statement).await?;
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
    upsert_attrs_tx(
        tx,
        params.item_id,
        params.scope_kind,
        params.scope_key,
        params.valid_from,
        params.valid_until,
        next_verified_at,
    )
    .await?;

    // Clear only the tombstone matching the reactivated scope (inherited scope
    // included) so any earlier un-share tombstone for a different space stays
    // intact for that space.
    let meta = load_scope_meta_tx(tx, params.item_id).await?;
    if let Some(scope) = meta.scope_for(params.scope_kind, params.scope_key) {
        delete_tombstone_tx(tx, params.item_id, scope).await?;
    }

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

/// Stamps `verified_at` on an existing item, advances `updated_at`, and bumps
/// state on `touch_conv_ids`.
pub async fn verify_memory_tx(
    tx: &mut WriteTx,
    item_id: &str,
    touch_conv_ids: &[&str],
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    bump_item_updated_at_tx(tx, item_id, now).await?;
    ensure_attrs_row_tx(tx, item_id).await?;
    let updated =
        sqlx::query("UPDATE conversation_memory_attributes SET verified_at = ? WHERE item_id = ?")
            .bind(now)
            .bind(item_id)
            .execute(&mut **tx)
            .await
            .map_err(db_err("Failed to verify memory item"))?;
    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Memory item not found: {item_id}"
        )));
    }
    bump_many_tx(
        tx,
        touch_conv_ids,
        item_id,
        operation,
        event_operation_id,
        false,
    )
    .await
}

/// Marks an item `state = 'resolved'` (completed goal) without setting
/// `forgotten = 1` or suppressing its assertion evidence spans.
pub async fn resolve_memory_tx(
    tx: &mut WriteTx,
    item_id: &str,
    touch_conv_ids: &[&str],
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    update_terminal_state_tx(
        tx,
        item_id,
        "resolved",
        touch_conv_ids,
        now,
        operation,
        event_operation_id,
    )
    .await
}

/// Marks an item `state = 'superseded'` without setting `forgotten = 1` or
/// suppressing its assertion evidence spans.
pub async fn supersede_memory_tx(
    tx: &mut WriteTx,
    item_id: &str,
    touch_conv_ids: &[&str],
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    update_terminal_state_tx(
        tx,
        item_id,
        "superseded",
        touch_conv_ids,
        now,
        operation,
        event_operation_id,
    )
    .await
}

async fn update_terminal_state_tx(
    tx: &mut WriteTx,
    item_id: &str,
    state: &str,
    touch_conv_ids: &[&str],
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    let updated = sqlx::query(
        "UPDATE conversation_memory_items \
         SET state = ?, revision = revision + 1, updated_at = ? \
         WHERE id = ?",
    )
    .bind(state)
    .bind(now)
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to mark memory {state}: {err}")))?;
    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Memory item not found: {item_id}"
        )));
    }
    bump_many_tx(
        tx,
        touch_conv_ids,
        item_id,
        operation,
        event_operation_id,
        true,
    )
    .await
}

/// Updates an existing item's sharing scope, emitting a `hub_memory_tombstones`
/// row if the item leaves a previously shareable scope (and clearing any
/// matching tombstone for the new scope), advances `updated_at`, and bumps
/// state on `touch_conv_ids`.
#[allow(clippy::too_many_arguments)]
pub async fn set_scope_tx(
    tx: &mut WriteTx,
    item_id: &str,
    scope_kind: Option<&str>,
    scope_key: Option<&str>,
    touch_conv_ids: &[&str],
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    let meta = load_scope_meta_tx(tx, item_id).await?;
    if meta.is_system_ledger && scope_kind == Some("conversation") {
        // No chat could use it, and the user would find it nowhere but here.
        return Err(AppError::PermissionDenied(
            "This memory doesn't come from a chat, so it can't be kept to one. Choose Personal \
             or a space."
                .into(),
        ));
    }
    if meta.forgotten == 0 {
        let old = meta.scope_for(meta.scope_kind.as_deref(), meta.scope_key.as_deref());
        let new = meta.scope_for(scope_kind, scope_key);
        if let Some(old_s) = old.filter(|o| new != Some(*o)) {
            insert_tombstone_tx(tx, item_id, old_s, &meta.space_id, now).await?;
        }
        if let Some(new_s) = new {
            delete_tombstone_tx(tx, item_id, new_s).await?;
        }
    }

    ensure_attrs_row_tx(tx, item_id).await?;
    sqlx::query(
        "UPDATE conversation_memory_attributes SET scope_kind = ?, scope_key = ? WHERE item_id = ?",
    )
    .bind(scope_kind)
    .bind(scope_key)
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to update memory scope"))?;
    bump_item_updated_at_tx(tx, item_id, now).await?;
    bump_many_tx(
        tx,
        touch_conv_ids,
        item_id,
        operation,
        event_operation_id,
        false,
    )
    .await
}

/// Updates an existing item's temporal validity bounds, advances `updated_at`,
/// and bumps state on `touch_conv_ids`.
#[allow(clippy::too_many_arguments)]
pub async fn set_dates_tx(
    tx: &mut WriteTx,
    item_id: &str,
    valid_from: Option<&str>,
    valid_until: Option<&str>,
    touch_conv_ids: &[&str],
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    bump_item_updated_at_tx(tx, item_id, now).await?;
    ensure_attrs_row_tx(tx, item_id).await?;
    let updated = sqlx::query(
        "UPDATE conversation_memory_attributes SET valid_from = ?, valid_until = ? WHERE item_id = ?",
    )
    .bind(valid_from)
    .bind(valid_until)
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to update memory dates"))?;
    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Memory item not found: {item_id}"
        )));
    }
    bump_many_tx(
        tx,
        touch_conv_ids,
        item_id,
        operation,
        event_operation_id,
        false,
    )
    .await
}

#[cfg(test)]
#[path = "memory_ledger_tests.rs"]
mod tests;
