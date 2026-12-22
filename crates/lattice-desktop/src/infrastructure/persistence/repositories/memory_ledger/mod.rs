//! Memory page access to the ledger: creating memories without a chat and
//! changing any memory by its id.
//!
//! Every write goes through the shared primitives in
//! [`crate::infrastructure::persistence::memory_ledger`], so evidence,
//! suppressions, tombstones, revisions and events follow the same rules as
//! edits made in a chat or by the Hub. This module only adds what a chat would
//! otherwise supply: an anchor conversation, and the check that the memory is
//! still active.

pub mod catalog;

pub use catalog::{
    get_detail, get_summary_counts, list_catalog, MemoryCatalogItemRecord, MemoryCatalogPage,
    MemoryDetailRecord, MemoryEvidenceRecord, MemoryRevisionRecord, MemorySpaceCountRecord,
    MemorySummaryCountsRecord,
};

use crate::infrastructure::persistence::memory_ledger::{
    correct_memory_tx, forget_memory_tx, remember_memory_tx, restore_memory_tx, set_dates_tx,
    set_scope_tx, verify_memory_tx, CorrectParams, RememberParams,
};
use chrono::{DateTime, SecondsFormat, Utc};
use lattice_core::domain::knowledge_command::{KnowledgeCommand, KnowledgeKind, KnowledgeScope};
use lattice_core::domain::memory_catalog::MemoryBulkAction;
use lattice_core::shared::constants::MAX_CHAT_MESSAGE_CHARS;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};

/// Seeded default space used to anchor `Personal` memories written on the
/// Memory page.
pub const GENERAL_SPACE_ID: &str = "space_general";

/// What one batch of a bulk action changed. Skipped ids are memories the action
/// no longer applies to: gone, already forgotten, replaced, or withdrawn by the
/// Hub.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryBulkOutcome {
    pub updated_ids: Vec<String>,
    pub skipped_ids: Vec<String>,
}

/// Trims user-authored memory text and holds it to the single-message limit.
pub fn validate_memory_text(raw: &str) -> Result<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || (trimmed.len() > MAX_CHAT_MESSAGE_CHARS
            && trimmed.chars().count() > MAX_CHAT_MESSAGE_CHARS)
    {
        return Err(AppError::InvalidInput(format!(
            "Memory must contain between 1 and {MAX_CHAT_MESSAGE_CHARS} characters of text"
        )));
    }
    Ok(trimmed)
}

/// Parses optional RFC 3339 bounds into the ledger's one stored format (UTC,
/// milliseconds, `Z`). The table compares the two bounds as text, so every
/// writer must use the same format.
pub fn normalize_validity_bounds(
    valid_from: Option<&str>,
    valid_until: Option<&str>,
) -> Result<(Option<String>, Option<String>)> {
    let parse = |raw: Option<&str>| -> Result<Option<DateTime<Utc>>> {
        raw.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                DateTime::parse_from_rfc3339(s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .map_err(|_| AppError::InvalidInput("Dates must be ISO 8601 timestamps".into()))
            })
            .transpose()
    };
    let from = parse(valid_from)?;
    let until = parse(valid_until)?;
    if let (Some(a), Some(b)) = (from, until) {
        if a >= b {
            return Err(AppError::InvalidInput(
                "Valid until must follow valid from".into(),
            ));
        }
    }
    let format = |dt: DateTime<Utc>| dt.to_rfc3339_opts(SecondsFormat::Millis, true);
    Ok((from.map(format), until.map(format)))
}

fn now_utc_millis() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Saves a memory the user typed on the Memory page. It counts as verified: the
/// user just stated it. Returns the new item's id.
pub async fn create_standalone_memory(
    db: &Database,
    text: &str,
    kind: KnowledgeKind,
    scope: &KnowledgeScope,
    valid_from: Option<&str>,
    valid_until: Option<&str>,
) -> Result<String> {
    if !kind.is_user_writable() {
        return Err(AppError::InvalidInput("Choose a user memory kind".into()));
    }
    let text = validate_memory_text(text)?;
    let (valid_from, valid_until) = normalize_validity_bounds(valid_from, valid_until)?;
    let now = now_utc_millis();

    let mut tx = db.begin_write().await?;
    let (space_id, scope_kind, scope_key) = match scope {
        KnowledgeScope::Personal => (GENERAL_SPACE_ID, "personal", None),
        KnowledgeScope::Space(id) => (id.as_str(), "space", Some(id.as_str())),
        KnowledgeScope::Conversation | KnowledgeScope::Pool => {
            return Err(AppError::InvalidInput(
                "Choose Personal or a space for this memory".into(),
            ));
        }
    };
    ensure_space_exists_tx(&mut tx, space_id).await?;
    let conv_id = ensure_manual_anchor_tx(&mut tx, space_id, &now).await?;
    let item_id = remember_memory_tx(
        &mut tx,
        RememberParams {
            conv_id: &conv_id,
            text,
            kind: kind.as_str(),
            scope_kind: Some(scope_kind),
            scope_key,
            valid_from: valid_from.as_deref(),
            valid_until: valid_until.as_deref(),
            verified_at: Some(&now),
            now: &now,
            operation: "user_remember",
            event_operation_id: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(item_id)
}

/// Applies one command to any memory by id. Returns the id that now carries the
/// memory: the replacement after a correction, otherwise the same one.
pub async fn apply_global_command(db: &Database, cmd: &KnowledgeCommand) -> Result<String> {
    let mut tx = db.begin_write().await?;
    let item_id = apply_command_tx(&mut tx, cmd, &now_utc_millis()).await?;
    tx.commit().await?;
    Ok(item_id)
}

/// Applies a bulk action to one batch of memories in one transaction.
///
/// The caller splits a selection into batches of
/// [`lattice_core::domain::memory_catalog::MEMORY_BULK_TX_BATCH_SIZE`] so other
/// writers get their turn, and learns after each batch what has been committed.
pub async fn apply_bulk_batch(
    db: &Database,
    memory_ids: &[String],
    action: &MemoryBulkAction,
) -> Result<MemoryBulkOutcome> {
    let now = now_utc_millis();
    let mut tx = db.begin_write().await?;
    let mut outcome = MemoryBulkOutcome::default();
    for id in memory_ids {
        let memory_id = id.clone();
        let cmd = match action {
            MemoryBulkAction::Verify => KnowledgeCommand::Verify { memory_id },
            MemoryBulkAction::Forget => KnowledgeCommand::Forget { memory_id },
            MemoryBulkAction::Restore => KnowledgeCommand::Restore { memory_id },
            MemoryBulkAction::SetScope { scope } => KnowledgeCommand::SetScope {
                memory_id,
                scope: scope.clone(),
            },
        };
        // Both errors are raised before the command writes anything, so the
        // rest of the batch can go on in the same transaction.
        match apply_command_tx(&mut tx, &cmd, &now).await {
            Ok(_) => outcome.updated_ids.push(id.clone()),
            Err(AppError::NotFound(_) | AppError::PermissionDenied(_)) => {
                outcome.skipped_ids.push(id.clone());
            }
            Err(err) => return Err(err),
        }
    }
    tx.commit().await?;
    Ok(outcome)
}

async fn apply_command_tx(tx: &mut WriteTx, cmd: &KnowledgeCommand, now: &str) -> Result<String> {
    match cmd {
        KnowledgeCommand::Correct {
            memory_id,
            text,
            valid_from,
            valid_until,
        } => {
            let text = validate_memory_text(text)?;
            let (valid_from, valid_until) =
                normalize_validity_bounds(valid_from.as_deref(), valid_until.as_deref())?;
            let owner = active_owner_tx(tx, memory_id).await?;
            correct_memory_tx(
                tx,
                CorrectParams {
                    write_conv_id: &owner,
                    target_id: memory_id,
                    target_owner_conv_id: &owner,
                    text,
                    scope_kind: None,
                    scope_key: None,
                    keep_target_scope_if_none: true,
                    valid_from: valid_from.as_deref(),
                    valid_until: valid_until.as_deref(),
                    verified_at: Some(now),
                    now,
                    operation: "user_correct",
                    event_operation_id: None,
                },
            )
            .await
        }
        KnowledgeCommand::SetScope { memory_id, scope } => {
            let (scope_kind, scope_key) = match scope {
                KnowledgeScope::Conversation => ("conversation", None),
                KnowledgeScope::Personal => ("personal", None),
                KnowledgeScope::Space(id) => {
                    // Checked first: a missing space is the user's choice to
                    // correct, not a memory for a bulk action to skip.
                    ensure_space_exists_tx(tx, id).await?;
                    ("space", Some(id.as_str()))
                }
                KnowledgeScope::Pool => {
                    return Err(AppError::InvalidInput(
                        "Choose Personal, a space or the memory's own chat".into(),
                    ));
                }
            };
            let owner = active_owner_tx(tx, memory_id).await?;
            set_scope_tx(
                tx,
                memory_id,
                Some(scope_kind),
                scope_key,
                &[&owner],
                now,
                "user_scope",
                None,
            )
            .await?;
            Ok(memory_id.clone())
        }
        KnowledgeCommand::SetDates {
            memory_id,
            valid_from,
            valid_until,
        } => {
            let (valid_from, valid_until) =
                normalize_validity_bounds(valid_from.as_deref(), valid_until.as_deref())?;
            let owner = active_owner_tx(tx, memory_id).await?;
            set_dates_tx(
                tx,
                memory_id,
                valid_from.as_deref(),
                valid_until.as_deref(),
                &[&owner],
                now,
                "user_dates",
                None,
            )
            .await?;
            Ok(memory_id.clone())
        }
        KnowledgeCommand::Verify { memory_id } => {
            let owner = active_owner_tx(tx, memory_id).await?;
            verify_memory_tx(tx, memory_id, &[&owner], now, "user_verify", None).await?;
            Ok(memory_id.clone())
        }
        KnowledgeCommand::Forget { memory_id } => {
            let owner = active_owner_tx(tx, memory_id).await?;
            forget_memory_tx(tx, memory_id, &[&owner], now, "user_forget", None).await?;
            Ok(memory_id.clone())
        }
        KnowledgeCommand::Restore { memory_id } => {
            restore_memory_tx(tx, memory_id, now, "user_restore", None).await?;
            Ok(memory_id.clone())
        }
        KnowledgeCommand::List { .. } | KnowledgeCommand::Remember { .. } => Err(
            AppError::InvalidInput("This command does not change an existing memory".into()),
        ),
    }
}

/// The conversation holding an active, unforgotten memory. The ledger
/// primitives do not check this themselves.
async fn active_owner_tx(tx: &mut WriteTx, memory_id: &str) -> Result<String> {
    sqlx::query_scalar(
        "SELECT i.conversation_id \
         FROM conversation_memory_items i \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = ? AND i.state = 'active' AND COALESCE(a.forgotten, 0) = 0",
    )
    .bind(memory_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| AppError::NotFound("This memory is no longer active".into()))
}

async fn ensure_space_exists_tx(tx: &mut WriteTx, space_id: &str) -> Result<()> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_spaces WHERE id = ?)")
            .bind(space_id)
            .fetch_one(&mut **tx)
            .await?;
    if exists {
        Ok(())
    } else {
        Err(AppError::InvalidInput("That space no longer exists".into()))
    }
}

/// The hidden conversation that holds a space's Memory page entries. The ledger
/// ties every memory to a message, and these have no chat of their own.
async fn ensure_manual_anchor_tx(tx: &mut WriteTx, space_id: &str, now: &str) -> Result<String> {
    let conv_id = format!("manual_memory:{space_id}");
    sqlx::query(
        "INSERT OR IGNORE INTO conversations \
            (id, title, space_id, created_at, updated_at, message_count, total_tokens, is_system_ledger) \
         VALUES (?, 'Saved Memories', ?, ?, ?, 0, 0, 1)",
    )
    .bind(&conv_id)
    .bind(space_id)
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(conv_id)
}
