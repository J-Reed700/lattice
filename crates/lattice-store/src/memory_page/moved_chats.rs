//! Keeps a correction with the chat its memory was learned in when that chat moves.
//!
//! A correction made on the Memory page is kept in the hidden conversation of the
//! chat's space, not in the chat. The memories still in the chat move with it, to
//! the readers and the sensitivity of the new space, and a correction must too: left
//! behind, it would go on being read in a space the user took the chat out of.

use super::ensure_manual_anchor_tx;
use crate::memory_ledger::{move_memory_tx, set_scope_tx, MoveParams};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;

/// What the ledger records of such a move.
const CHAT_MOVED: &str = "chat_moved";

/// A version of a correction whose memory was learned in one of the moved chats.
#[derive(sqlx::FromRow)]
struct LeftBehind {
    id: String,
    conversation_id: String,
    space_id: String,
    is_forgotten: bool,
    /// Whom it is shared with, or was when it was forgotten.
    scope_kind: Option<String>,
    scope_key: Option<String>,
    /// What it corrects had no audience of its own, and so had its chat's.
    followed_its_chat: bool,
}

/// Moves the corrections of what was learned in `chats` to `space_id`, where the
/// caller has just moved those chats.
///
/// One that had the chat's audience gets the new space's. One the user shared
/// with somebody else stays shared with them. Earlier versions and forgotten ones
/// move too, or a client of the old space could still read them, or read them again
/// once restored. A correction that also replaces a memory of a chat still in its
/// space stays there until that chat moves too.
pub async fn corrections_follow_chats_tx(
    tx: &mut WriteTx,
    chats: &[String],
    space_id: &str,
    now: &str,
) -> Result<()> {
    let chats = serde_json::to_string(chats).map_err(|e| AppError::Serialization(e.to_string()))?;
    let left_behind: Vec<LeftBehind> = sqlx::query_as(
        "WITH RECURSIVE \
         moved(chat_id) AS (SELECT value FROM json_each(?1)), \
         later(id) AS ( \
             SELECT i.superseded_by FROM conversation_memory_items i \
             WHERE i.conversation_id IN (SELECT chat_id FROM moved) \
               AND i.superseded_by IS NOT NULL \
             UNION \
             SELECT i.superseded_by FROM conversation_memory_items i \
             JOIN later ON later.id = i.id \
             WHERE i.superseded_by IS NOT NULL \
         ), \
         kept(id) AS ( \
             SELECT i.id FROM later \
             JOIN conversation_memory_items i ON i.id = later.id \
             JOIN conversations c ON c.id = i.conversation_id \
             WHERE i.conversation_id = 'manual_memory:' || c.space_id AND c.space_id <> ?2 \
         ), \
         earlier(kept_id, id) AS ( \
             SELECT kept.id, i.id FROM kept \
             JOIN conversation_memory_items i ON i.superseded_by = kept.id \
             UNION \
             SELECT earlier.kept_id, i.id FROM earlier \
             JOIN conversation_memory_items i ON i.superseded_by = earlier.id \
         ), \
         learned(kept_id, space_id, scope_kind) AS ( \
             SELECT earlier.kept_id, c.space_id, a.scope_kind \
             FROM earlier \
             JOIN conversation_memory_items i ON i.id = earlier.id \
             JOIN conversations c ON c.id = i.conversation_id AND c.is_system_ledger = 0 \
             LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         ) \
         SELECT i.id, i.conversation_id, c.space_id, \
                COALESCE(a.forgotten, 0) AS is_forgotten, \
                IIF(a.forgotten = 1, a.forgotten_scope_kind, a.scope_kind) AS scope_kind, \
                IIF(a.forgotten = 1, a.forgotten_scope_key, a.scope_key) AS scope_key, \
                EXISTS (SELECT 1 FROM learned \
                        WHERE learned.kept_id = i.id AND learned.scope_kind IS NULL) \
                    AS followed_its_chat \
         FROM kept \
         JOIN conversation_memory_items i ON i.id = kept.id \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE NOT EXISTS (SELECT 1 FROM learned \
                           WHERE learned.kept_id = i.id AND learned.space_id = c.space_id) \
         ORDER BY i.created_at, i.id",
    )
    .bind(chats)
    .bind(space_id)
    .fetch_all(&mut **tx)
    .await?;
    if left_behind.is_empty() {
        return Ok(());
    }
    let anchor = ensure_manual_anchor_tx(tx, space_id, now).await?;
    for memory in left_behind {
        let had_the_chats_audience = memory.followed_its_chat
            && memory.scope_kind.as_deref() == Some("space")
            && memory.scope_key.as_deref() == Some(memory.space_id.as_str());
        if had_the_chats_audience && memory.is_forgotten {
            // Restored, it is shared there only if that is no more open than the
            // space it was forgotten in.
            sqlx::query(
                "UPDATE conversation_memory_attributes SET forgotten_scope_key = ? \
                 WHERE item_id = ?",
            )
            .bind(space_id)
            .bind(&memory.id)
            .execute(&mut **tx)
            .await?;
        } else if had_the_chats_audience {
            set_scope_tx(
                tx,
                &memory.id,
                Some("space"),
                Some(space_id),
                &[&memory.conversation_id],
                now,
                CHAT_MOVED,
                None,
            )
            .await?;
        }
        move_memory_tx(
            tx,
            MoveParams {
                item_id: &memory.id,
                from_conv_id: &memory.conversation_id,
                from_space_id: &memory.space_id,
                to_conv_id: &anchor,
                is_personal: !memory.is_forgotten
                    && memory.scope_kind.as_deref() == Some("personal"),
                now,
                operation: CHAT_MOVED,
            },
        )
        .await?;
    }
    Ok(())
}
