//! Shared transactional writer applying typed [`KnowledgeCommand`] mutations
//! onto Lattice's `conversation_memory_items` ledger.
//!
//! Used by both `accept_proposal` (atomic proposal -> ledger commit in one
//! write transaction) and `SqlMemoryWriter::apply` (auto-accepted space facts).
//!
//! Embedding parity: like `ConversationRepository::change_knowledge`, this
//! writer intentionally does **not** write `conversation_memory_vectors`
//! eagerly; memory semantic scoring joins `conversation_memory_vectors` lazily
//! on read when message embeddings exist (populated only by the chat
//! persistence pipeline).

use lattice_core::application::ports::llm_port::estimate_tokens;
use lattice_core::domain::conversation::memory::compute_digest;
use lattice_core::domain::knowledge_command::{KnowledgeCommand, KnowledgeScope};
use lattice_core::shared::persistence::WriteTx;
use lattice_hub::domain::{HubError, HubResult, MAX_MEMORY_STATEMENT_BYTES};
use sqlx::Row;
use uuid::Uuid;

/// Space ID used to anchor `Personal`-scoped inbox notes (seeded in init schema).
const GENERAL_SPACE_ID: &str = "space_general";

fn inbox_conversation_id(space_id: &str) -> String {
    format!("hub_inbox:{space_id}")
}

/// Applies a typed [`KnowledgeCommand`] against `conversation_memory_items`
/// inside the caller's active SQLite write transaction.
///
/// When `event_operation_id` is supplied on [`KnowledgeCommand::Remember`], the
/// call is idempotent on `(inbox_conversation_id, event_operation_id)` via
/// `conversation_memory_events`'s `UNIQUE` index so auto-apply retries never
/// duplicate memory facts.
///
/// Returns the created (or previously committed) memory item ID.
pub async fn apply_knowledge_command_tx(
    tx: &mut WriteTx,
    cmd: &KnowledgeCommand,
    now: &str,
    event_operation_id: Option<&str>,
) -> HubResult<String> {
    match cmd {
        KnowledgeCommand::Remember {
            text,
            kind,
            scope,
            valid_from,
            valid_until,
        } => {
            let trimmed = validate_statement_text(text)?;
            let (norm_from, norm_until) =
                normalize_validity_bounds(valid_from.as_deref(), valid_until.as_deref())?;
            let (space_id, scope_kind, scope_key) = match scope {
                KnowledgeScope::Space(vault_id) => {
                    ensure_space_exists_tx(tx, vault_id).await?;
                    (vault_id.as_str(), "space", Some(vault_id.as_str()))
                }
                KnowledgeScope::Personal => (GENERAL_SPACE_ID, "personal", None),
                KnowledgeScope::Conversation | KnowledgeScope::Pool => {
                    return Err(HubError::InvalidQuery(
                        "hub remember requires personal or space scope".into(),
                    ));
                }
            };
            let conv_id = ensure_inbox_conversation_tx(tx, space_id, now).await?;
            if let Some(op_id) = event_operation_id {
                if let Some(existing_id) = find_existing_event_item_tx(tx, &conv_id, op_id).await? {
                    return Ok(existing_id);
                }
            }
            let (message_id, sequence) =
                insert_memory_note_tx(&mut *tx, &conv_id, trimmed, now).await?;
            let item_id = Uuid::new_v4().to_string();
            let digest = compute_digest(trimmed);

            sqlx::query(
                "INSERT INTO conversation_memory_items \
                    (id, conversation_id, kind, label, created_at_sequence, \
                     changed_at_sequence, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&item_id)
            .bind(&conv_id)
            .bind(kind.as_str())
            .bind(trimmed)
            .bind(sequence)
            .bind(sequence)
            .bind(now)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to insert memory item: {err}")))?;

            sqlx::query(
                "INSERT INTO conversation_memory_evidence \
                    (item_id, ordinal, message_id, sequence, role, \
                     start_byte, end_byte, content_digest, purpose) \
                 VALUES (?, 0, ?, ?, 'user', 0, ?, ?, 'assertion')",
            )
            .bind(&item_id)
            .bind(&message_id)
            .bind(sequence)
            .bind(i64::try_from(trimmed.len()).unwrap_or(i64::MAX))
            .bind(&digest)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to insert memory evidence: {err}"))
            })?;

            sqlx::query(
                "INSERT INTO conversation_memory_attributes \
                    (item_id, scope_kind, scope_key, valid_from, valid_until, verified_at) \
                 VALUES (?, ?, ?, ?, ?, NULL)",
            )
            .bind(&item_id)
            .bind(scope_kind)
            .bind(scope_key)
            .bind(norm_from.as_deref())
            .bind(norm_until.as_deref())
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to insert memory attributes: {err}"))
            })?;

            bump_memory_state_tx(
                tx,
                &conv_id,
                "hub_remember",
                event_operation_id,
                &[&item_id],
                false,
            )
            .await?;
            Ok(item_id)
        }
        KnowledgeCommand::Correct {
            memory_id,
            text,
            valid_from,
            valid_until,
        } => {
            let trimmed = validate_statement_text(text)?;
            let (norm_from, norm_until) =
                normalize_validity_bounds(valid_from.as_deref(), valid_until.as_deref())?;
            let row = sqlx::query(
                "SELECT i.conversation_id, i.kind, a.scope_kind, a.scope_key \
                 FROM conversation_memory_items i \
                 LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
                 WHERE i.id = ? AND i.state = 'active' AND COALESCE(a.forgotten, 0) = 0",
            )
            .bind(memory_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to load target memory: {err}")))?;
            let Some(row) = row else {
                return Err(HubError::NotFound);
            };
            let conv_id: String = row.get("conversation_id");
            let kind: String = row.get("kind");
            let scope_kind: Option<String> = row.get("scope_kind");
            let scope_key: Option<String> = row.get("scope_key");

            let (message_id, sequence) =
                insert_memory_note_tx(&mut *tx, &conv_id, trimmed, now).await?;
            let new_id = Uuid::new_v4().to_string();
            let digest = compute_digest(trimmed);

            sqlx::query(
                "INSERT INTO conversation_memory_items \
                    (id, conversation_id, kind, label, created_at_sequence, \
                     changed_at_sequence, created_at, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&new_id)
            .bind(&conv_id)
            .bind(&kind)
            .bind(trimmed)
            .bind(sequence)
            .bind(sequence)
            .bind(now)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to insert corrected item: {err}")))?;

            sqlx::query(
                "INSERT INTO conversation_memory_evidence \
                    (item_id, ordinal, message_id, sequence, role, \
                     start_byte, end_byte, content_digest, purpose) \
                 VALUES (?, 0, ?, ?, 'user', 0, ?, ?, 'assertion')",
            )
            .bind(&new_id)
            .bind(&message_id)
            .bind(sequence)
            .bind(i64::try_from(trimmed.len()).unwrap_or(i64::MAX))
            .bind(&digest)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to insert corrected evidence: {err}"))
            })?;

            sqlx::query(
                "UPDATE conversation_memory_items \
                 SET state = 'superseded', superseded_by = ?, changed_at_sequence = ?, \
                     revision = revision + 1, updated_at = ? \
                 WHERE id = ? AND state = 'active'",
            )
            .bind(&new_id)
            .bind(sequence)
            .bind(now)
            .bind(memory_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to supersede memory item: {err}")))?;

            sqlx::query(
                "INSERT INTO conversation_memory_attributes \
                    (item_id, scope_kind, scope_key, valid_from, valid_until, verified_at) \
                 VALUES (?, ?, ?, ?, ?, NULL) \
                 ON CONFLICT(item_id) DO UPDATE SET \
                    scope_kind = excluded.scope_kind, \
                    scope_key = excluded.scope_key, \
                    valid_from = excluded.valid_from, \
                    valid_until = excluded.valid_until, \
                    verified_at = NULL",
            )
            .bind(&new_id)
            .bind(scope_kind.as_deref())
            .bind(scope_key.as_deref())
            .bind(norm_from.as_deref())
            .bind(norm_until.as_deref())
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to upsert corrected attributes: {err}"))
            })?;

            bump_memory_state_tx(
                tx,
                &conv_id,
                "hub_correct",
                None,
                &[memory_id, &new_id],
                true,
            )
            .await?;
            Ok(new_id)
        }
        KnowledgeCommand::Forget { memory_id } => {
            let conv_id: Option<String> = sqlx::query_scalar(
                "SELECT i.conversation_id \
                 FROM conversation_memory_items i \
                 LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
                 WHERE i.id = ? AND i.state = 'active' AND COALESCE(a.forgotten, 0) = 0",
            )
            .bind(memory_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to load target memory: {err}")))?;
            let Some(conv_id) = conv_id else {
                return Err(HubError::NotFound);
            };

            sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
                .bind(memory_id)
                .execute(&mut **tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to init memory attributes: {err}"))
                })?;

            sqlx::query(
                "UPDATE conversation_memory_items \
                 SET state = 'resolved', revision = revision + 1, updated_at = ? \
                 WHERE id = ?",
            )
            .bind(now)
            .bind(memory_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to forget memory item: {err}")))?;

            sqlx::query(
                "INSERT OR IGNORE INTO conversation_memory_suppressions \
                    (message_id, start_byte, end_byte, content_digest) \
                 SELECT message_id, start_byte, end_byte, content_digest \
                 FROM conversation_memory_evidence \
                 WHERE item_id = ? AND purpose = 'assertion'",
            )
            .bind(memory_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to suppress assertion: {err}")))?;

            sqlx::query(
                "UPDATE conversation_memory_attributes \
                 SET forgotten = 1, scope_kind = 'conversation', scope_key = NULL \
                 WHERE item_id = ?",
            )
            .bind(memory_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to mark memory forgotten: {err}")))?;

            bump_memory_state_tx(tx, &conv_id, "hub_forget", None, &[memory_id], true).await?;
            Ok(memory_id.clone())
        }
        KnowledgeCommand::Verify { memory_id } => {
            let conv_id: Option<String> = sqlx::query_scalar(
                "SELECT i.conversation_id \
                 FROM conversation_memory_items i \
                 LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
                 WHERE i.id = ? AND i.state = 'active' AND COALESCE(a.forgotten, 0) = 0",
            )
            .bind(memory_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to load target memory: {err}")))?;
            let Some(conv_id) = conv_id else {
                return Err(HubError::NotFound);
            };

            sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
                .bind(memory_id)
                .execute(&mut **tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to init memory attributes: {err}"))
                })?;

            sqlx::query(
                "UPDATE conversation_memory_attributes SET verified_at = ? WHERE item_id = ?",
            )
            .bind(now)
            .bind(memory_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to verify memory item: {err}")))?;

            bump_memory_state_tx(tx, &conv_id, "hub_verify", None, &[memory_id], false).await?;
            Ok(memory_id.clone())
        }
        _ => Err(HubError::InvalidQuery(
            "unsupported knowledge command for hub write path".into(),
        )),
    }
}

pub(super) fn normalize_validity_bounds(
    valid_from: Option<&str>,
    valid_until: Option<&str>,
) -> HubResult<(Option<String>, Option<String>)> {
    let parse_opt =
        |raw: Option<&str>, label: &str| -> HubResult<Option<chrono::DateTime<chrono::Utc>>> {
            match raw.map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) => chrono::DateTime::parse_from_rfc3339(s)
                    .map(|dt| Some(dt.with_timezone(&chrono::Utc)))
                    .map_err(|_| {
                        HubError::InvalidQuery(format!("{label} must be an RFC 3339 timestamp"))
                    }),
                None => Ok(None),
            }
        };
    let from = parse_opt(valid_from, "valid_from")?;
    let until = parse_opt(valid_until, "valid_until")?;
    if let (Some(a), Some(b)) = (from, until) {
        if a >= b {
            return Err(HubError::InvalidQuery(
                "valid_until must be strictly later than valid_from".into(),
            ));
        }
    }
    Ok((
        from.map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        until.map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
    ))
}

fn validate_statement_text(raw: &str) -> HubResult<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(HubError::InvalidQuery(
            "memory statement cannot be empty".into(),
        ));
    }
    if trimmed.len() > MAX_MEMORY_STATEMENT_BYTES {
        return Err(HubError::InvalidQuery(format!(
            "memory statement exceeds {MAX_MEMORY_STATEMENT_BYTES} bytes"
        )));
    }
    Ok(trimmed)
}

async fn ensure_space_exists_tx(tx: &mut WriteTx, space_id: &str) -> HubResult<()> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM conversation_spaces WHERE id = ?")
        .bind(space_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to verify space: {err}")))?;
    if exists.is_none() {
        return Err(HubError::InvalidQuery(format!(
            "target space does not exist: {space_id}"
        )));
    }
    Ok(())
}

async fn ensure_inbox_conversation_tx(
    tx: &mut WriteTx,
    space_id: &str,
    now: &str,
) -> HubResult<String> {
    let conv_id = inbox_conversation_id(space_id);
    let title = format!("Memory Hub Inbox ({space_id})");
    sqlx::query(
        "INSERT OR IGNORE INTO conversations \
            (id, title, space_id, created_at, updated_at, message_count, total_tokens) \
         VALUES (?, ?, ?, ?, ?, 0, 0)",
    )
    .bind(&conv_id)
    .bind(&title)
    .bind(space_id)
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to ensure hub inbox conversation: {err}")))?;
    Ok(conv_id)
}

pub(super) async fn insert_memory_note_tx(
    tx: &mut WriteTx,
    conv_id: &str,
    text: &str,
    now: &str,
) -> HubResult<(String, i64)> {
    // Advance `conversations.next_message_sequence` atomically inside `tx` so
    // future chat messages never collide with `idx_conversation_messages_sequence`.
    let max_existing: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence), 0) FROM conversation_messages WHERE conversation_id = ?",
    )
    .bind(conv_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to read max message sequence: {err}")))?;
    let current_next: i64 =
        sqlx::query_scalar("SELECT next_message_sequence FROM conversations WHERE id = ?")
            .bind(conv_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to read next_message_sequence: {err}"))
            })?;
    let next_seq = current_next.max(max_existing.saturating_add(1)).max(1);
    sqlx::query("UPDATE conversations SET next_message_sequence = ? WHERE id = ?")
        .bind(next_seq.saturating_add(1))
        .bind(conv_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to advance next_message_sequence: {err}"))
        })?;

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
    .bind(next_seq)
    .bind(&digest)
    .execute(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to insert memoryNote message: {err}")))?;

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
    .map_err(|err| HubError::Internal(format!("failed to update inbox conversation: {err}")))?;

    Ok((message_id, next_seq))
}

async fn find_existing_event_item_tx(
    tx: &mut WriteTx,
    conv_id: &str,
    event_operation_id: &str,
) -> HubResult<Option<String>> {
    let raw: Option<String> = sqlx::query_scalar(
        "SELECT item_ids FROM conversation_memory_events \
         WHERE conversation_id = ? AND operation_id = ? LIMIT 1",
    )
    .bind(conv_id)
    .bind(event_operation_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| {
        HubError::Internal(format!("failed to check memory event idempotency: {err}"))
    })?;
    let Some(json) = raw else {
        return Ok(None);
    };
    let ids: Vec<String> = serde_json::from_str(&json).map_err(|err| {
        HubError::Internal(format!("corrupt item_ids in memory event row: {err}"))
    })?;
    Ok(ids.into_iter().next())
}

async fn bump_memory_state_tx(
    tx: &mut WriteTx,
    conv_id: &str,
    operation: &str,
    event_operation_id: Option<&str>,
    item_ids: &[&str],
    clear_summaries: bool,
) -> HubResult<()> {
    sqlx::query(
        "INSERT INTO conversation_memory_state (conversation_id, memory_revision) \
         VALUES (?, 1) \
         ON CONFLICT(conversation_id) DO UPDATE SET \
            memory_revision = memory_revision + 1, \
            updated_at = CURRENT_TIMESTAMP",
    )
    .bind(conv_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to bump memory revision: {err}")))?;

    if clear_summaries {
        sqlx::query("DELETE FROM conversation_summaries WHERE conversation_id = ?")
            .bind(conv_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to invalidate summary: {err}")))?;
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
        .map_err(|err| HubError::Internal(format!("failed to advance summary revision: {err}")))?;
    }

    let op_id = match event_operation_id {
        Some(explicit) => explicit.to_owned(),
        None => Uuid::new_v4().to_string(),
    };
    let ids_json = serde_json::to_string(item_ids)
        .map_err(|err| HubError::Internal(format!("failed to encode affected item ids: {err}")))?;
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
    .map_err(|err| HubError::Internal(format!("failed to record memory event: {err}")))?;

    Ok(())
}
