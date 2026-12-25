//! Restoring a forgotten memory to the audience it had when it was forgotten.
//!
//! `forget_memory_tx` narrows an item to its own conversation, so the scope it
//! had before is kept in `forgotten_scope_kind` / `forgotten_scope_key`, with the
//! level its space had then in `forgotten_space_level`. The tombstones are no
//! substitute: an item keeps one for every space it was ever un-shared from, and
//! picking one of those would share it there again.

use super::memory_ledger_tombstones::{load_scope_meta_tx, MemoryScopeMeta};
use super::{db_err, reactivate_memory_tx, ReactivateParams};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;
use sqlx::Row;

/// `forgotten_scope_kind` value for an item that had no scope of its own and
/// followed its chat; the key is then the space the chat shared it with, if any.
/// SQL `NULL` in the kind means the scope is unknown.
const INHERITED: &str = "inherited";

/// Shared everywhere, except that a Hub client reads it only up to the level of
/// the space its chat is in. The key is that space.
const PERSONAL: &str = "personal";

/// Shared with the one space the key names.
const SPACE: &str = "space";

/// Keeps the scope an item had just before it is forgotten.
pub(super) async fn record_forgotten_scope_tx(
    tx: &mut WriteTx,
    item_id: &str,
    meta: &MemoryScopeMeta,
) -> Result<()> {
    let (scope_kind, scope_key) = match meta.scope_kind.as_deref() {
        Some(PERSONAL) => (PERSONAL, Some(meta.space_id.as_str())),
        Some(kind) => (kind, meta.scope_key.as_deref()),
        None => (INHERITED, meta.inherited_space()),
    };
    sqlx::query(
        "UPDATE conversation_memory_attributes \
         SET forgotten_scope_kind = ?1, forgotten_scope_key = ?2, \
             forgotten_space_level = (SELECT s.sensitivity FROM conversation_spaces s \
                                      WHERE s.id = ?2 \
                                        AND ?1 IN ('space', 'personal', 'inherited')) \
         WHERE item_id = ?3",
    )
    .bind(scope_kind)
    .bind(scope_key)
    .bind(item_id)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to record the forgotten scope"))?;
    Ok(())
}

/// Where a space's level stands from the least to the most sensitive. One that is
/// not recognised counts as the most, as it does wherever the Hub reads a level.
fn level_rank(level: &str) -> u8 {
    match level {
        "public" => 0,
        "personal" => 1,
        "sensitive" => 2,
        _ => 3,
    }
}

/// Brings a forgotten memory back with the scope, dates and verification it had.
///
/// An item forgotten before its scope was recorded, whose space or course has
/// since been deleted, whose space has since been opened to more clients, or whose
/// chat has since moved to a space more can read, comes back private to its own
/// conversation: the user can share it again, but a restore never widens who can
/// read it.
///
/// Fails with `NotFound` when the item is not forgotten or was replaced by a
/// correction, and with `PermissionDenied` when the Hub it was pulled from has
/// withdrawn it.
pub async fn restore_memory_tx(
    tx: &mut WriteTx,
    item_id: &str,
    now: &str,
    operation: &str,
    event_operation_id: Option<&str>,
) -> Result<()> {
    let row = sqlx::query(
        "SELECT i.conversation_id, a.valid_from, a.valid_until, \
                a.forgotten_scope_kind, a.forgotten_scope_key, \
                CASE a.forgotten_scope_kind \
                    WHEN 'course' THEN EXISTS( \
                        SELECT 1 FROM learning_programs p WHERE p.id = a.forgotten_scope_key) \
                    ELSE 1 \
                END AS scope_exists, \
                (SELECT s.sensitivity FROM conversation_spaces s \
                 WHERE s.id = CASE a.forgotten_scope_kind \
                     WHEN 'space' THEN a.forgotten_scope_key ELSE c.space_id END) AS level_now, \
                a.forgotten_space_level AS level_then, \
                EXISTS( \
                    SELECT 1 FROM hub_pulled_memories pm \
                    WHERE pm.local_memory_id = i.id \
                      AND (pm.withdrawn_by_hub = 1 OR pm.tombstoned_by_hub = 1) \
                ) AS withdrawn \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = ? AND a.forgotten = 1 AND i.superseded_by IS NULL",
    )
    .bind(item_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err("Failed to load the forgotten memory"))?
    .ok_or_else(|| AppError::NotFound("Forgotten memory not found".into()))?;

    if row.get::<i64, _>("withdrawn") != 0 {
        return Err(AppError::PermissionDenied(
            "This memory was removed on the Hub, so it can't be restored here".into(),
        ));
    }

    let conv_id: String = row.get("conversation_id");
    let valid_from: Option<String> = row.get("valid_from");
    let valid_until: Option<String> = row.get("valid_until");
    let previous_kind: Option<String> = row.get("forgotten_scope_kind");
    let previous_key: Option<String> = row.get("forgotten_scope_key");
    let scope_exists = row.get::<i64, _>("scope_exists") != 0;
    let level_now: Option<String> = row.get("level_now");
    let level_then: Option<String> = row.get("level_then");
    // Also false for a space that no longer exists.
    let its_space_is_no_more_open = matches!(
        (&level_then, &level_now),
        (Some(then), Some(now)) if level_rank(now) >= level_rank(then)
    );
    let meta = load_scope_meta_tx(tx, item_id).await?;
    let still_inherits_its_audience = meta
        .inherited_space()
        .is_none_or(|space| its_space_is_no_more_open && previous_key.as_deref() == Some(space));
    let (scope_kind, scope_key) = match previous_kind.as_deref() {
        Some(INHERITED) if still_inherits_its_audience => (None, None),
        Some(INHERITED) => (Some("conversation"), None),
        Some(PERSONAL) if its_space_is_no_more_open => (Some(PERSONAL), None),
        Some(SPACE) if its_space_is_no_more_open => (Some(SPACE), previous_key.as_deref()),
        Some(PERSONAL | SPACE) => (Some("conversation"), None),
        Some(kind) if scope_exists => (Some(kind), previous_key.as_deref()),
        _ => (Some("conversation"), None),
    };

    reactivate_memory_tx(
        tx,
        ReactivateParams {
            item_id,
            conv_id: &conv_id,
            new_statement: None,
            scope_kind,
            scope_key,
            valid_from: valid_from.as_deref(),
            valid_until: valid_until.as_deref(),
            verified_at: None,
            preserve_existing_verified_at: true,
            now,
            operation,
            event_operation_id,
        },
    )
    .await
}
