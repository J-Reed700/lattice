//! Moving a memory to another conversation without making another memory of it.
//!
//! It keeps its id, so what a Hub knows it by, the versions before it and any
//! proposal about it all still lead to it.

use super::memory_ledger_tombstones::insert_tombstone_tx;
use super::{allocate_message_sequence_tx, bump_memory_state_tx, db_err};
use lattice_core::domain::conversation::memory::ShareableMemoryScope;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::WriteTx;

/// A memory to move between two hidden conversations, with the notes it rests on.
/// Such a note is written for one memory, so no other loses its evidence.
pub struct MoveParams<'a> {
    pub item_id: &'a str,
    pub from_conv_id: &'a str,
    pub from_space_id: &'a str,
    pub to_conv_id: &'a str,
    /// Shared everywhere, but with a Hub client only up to the level of the space
    /// it is kept in, so a move can take it from one.
    pub is_personal: bool,
    pub now: &'a str,
    pub operation: &'a str,
}

pub async fn move_memory_tx(tx: &mut WriteTx, params: MoveParams<'_>) -> Result<()> {
    if params.is_personal {
        // A client that can still read it is sent the memory, not this.
        insert_tombstone_tx(
            tx,
            params.item_id,
            ShareableMemoryScope::Personal,
            params.from_space_id,
            params.now,
        )
        .await?;
    }

    let notes: Vec<(String, i64)> = sqlx::query_as(
        "SELECT m.id, m.tokens FROM conversation_messages m \
         WHERE m.conversation_id = ? \
           AND m.id IN (SELECT message_id FROM conversation_memory_evidence WHERE item_id = ?) \
         ORDER BY m.sequence, m.id",
    )
    .bind(params.from_conv_id)
    .bind(params.item_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(db_err("Failed to load the notes of a memory"))?;
    for (note, tokens) in &notes {
        let sequence = allocate_message_sequence_tx(tx, params.to_conv_id).await?;
        sqlx::query(
            "UPDATE conversation_messages SET conversation_id = ?, sequence = ? WHERE id = ?",
        )
        .bind(params.to_conv_id)
        .bind(sequence)
        .bind(note)
        .execute(&mut **tx)
        .await
        .map_err(db_err("Failed to move the note of a memory"))?;
        sqlx::query("UPDATE conversation_memory_evidence SET sequence = ? WHERE message_id = ?")
            .bind(sequence)
            .bind(note)
            .execute(&mut **tx)
            .await
            .map_err(db_err("Failed to move the evidence of a memory"))?;
        for (conversation, messages, tokens) in [
            (params.from_conv_id, -1, -tokens),
            (params.to_conv_id, 1, *tokens),
        ] {
            sqlx::query(
                "UPDATE conversations \
                 SET message_count = message_count + ?, total_tokens = total_tokens + ?, \
                     updated_at = ? \
                 WHERE id = ?",
            )
            .bind(messages)
            .bind(tokens)
            .bind(params.now)
            .bind(conversation)
            .execute(&mut **tx)
            .await
            .map_err(db_err("Failed to update conversation counts"))?;
        }
    }

    sqlx::query(
        "UPDATE conversation_memory_items \
         SET conversation_id = ?1, revision = revision + 1, updated_at = ?2, \
             created_at_sequence = COALESCE((SELECT MIN(sequence) \
                 FROM conversation_memory_evidence WHERE item_id = ?3), created_at_sequence), \
             changed_at_sequence = COALESCE((SELECT MAX(sequence) \
                 FROM conversation_memory_evidence WHERE item_id = ?3), changed_at_sequence) \
         WHERE id = ?3",
    )
    .bind(params.to_conv_id)
    .bind(params.now)
    .bind(params.item_id)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to move a memory"))?;

    for conversation in [params.from_conv_id, params.to_conv_id] {
        bump_memory_state_tx(
            tx,
            conversation,
            params.operation,
            None,
            &[params.item_id],
            true,
        )
        .await?;
    }
    Ok(())
}
