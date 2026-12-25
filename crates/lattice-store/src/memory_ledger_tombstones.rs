//! Shareable-scope metadata loader and `hub_memory_tombstones` write helpers
//! backing [`super`].

use super::db_err;
use lattice_core::domain::conversation::memory::{effective_shareable_scope, ShareableMemoryScope};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;
use sqlx::Row;

pub(super) struct MemoryScopeMeta {
    pub(super) scope_kind: Option<String>,
    pub(super) scope_key: Option<String>,
    pub(super) forgotten: i64,
    pub(super) kind: String,
    pub(super) space_id: String,
    pub(super) is_plain_space_chat: bool,
    /// Held for the Memory page or a Hub client rather than learned in a chat.
    pub(super) is_system_ledger: bool,
}

impl MemoryScopeMeta {
    pub(super) fn scope_for<'a>(
        &'a self,
        sk: Option<&'a str>,
        key: Option<&'a str>,
    ) -> Option<ShareableMemoryScope<'a>> {
        effective_shareable_scope(
            sk,
            key,
            &self.kind,
            &self.space_id,
            self.is_plain_space_chat,
        )
    }

    /// The space an item with no scope of its own is shared with now: its
    /// chat's, or `None` when it is kept to the chat.
    pub(super) fn inherited_space(&self) -> Option<&str> {
        match self.scope_for(None, None) {
            Some(ShareableMemoryScope::Space(space)) => Some(space),
            Some(ShareableMemoryScope::Personal) | None => None,
        }
    }
}

pub(super) async fn load_scope_meta_tx(tx: &mut WriteTx, item_id: &str) -> Result<MemoryScopeMeta> {
    let row = sqlx::query(
        "SELECT a.scope_kind, a.scope_key, COALESCE(a.forgotten, 0) AS forgotten, \
                i.kind, c.space_id, c.explorer_root, c.program_id, c.review_id, \
                c.is_system_ledger \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = ?",
    )
    .bind(item_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err("Failed to load memory scope metadata"))?
    .ok_or_else(|| AppError::NotFound(format!("Memory item not found: {item_id}")))?;
    let explorer_root: Option<String> = row.get("explorer_root");
    let program_id: Option<String> = row.get("program_id");
    let review_id: Option<String> = row.get("review_id");
    Ok(MemoryScopeMeta {
        scope_kind: row.get("scope_kind"),
        scope_key: row.get("scope_key"),
        forgotten: row.get("forgotten"),
        kind: row.get("kind"),
        space_id: row.get("space_id"),
        is_plain_space_chat: explorer_root.is_none() && program_id.is_none() && review_id.is_none(),
        is_system_ledger: row.get("is_system_ledger"),
    })
}

fn scope_key_pair(scope: ShareableMemoryScope<'_>) -> (&'static str, &str) {
    match scope {
        ShareableMemoryScope::Personal => ("personal", ""),
        ShareableMemoryScope::Space(key) => ("space", key),
    }
}

pub(super) async fn insert_tombstone_tx(
    tx: &mut WriteTx,
    item_id: &str,
    scope: ShareableMemoryScope<'_>,
    source_space_id: &str,
    now: &str,
) -> Result<()> {
    let (tb_kind, tb_key) = scope_key_pair(scope);
    let origin = sqlx::query(
        "SELECT client_id, operation_id FROM hub_memory_origins WHERE item_id = ? LIMIT 1",
    )
    .bind(item_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err("Failed to load memory origin for tombstone"))?;
    let origin_client_id: Option<String> = origin.as_ref().map(|r| r.get("client_id"));
    let origin_operation_id: Option<String> = origin.as_ref().map(|r| r.get("operation_id"));

    sqlx::query(
        "INSERT INTO hub_memory_tombstones \
            (item_id, scope_kind, scope_key, source_space_id, source_sensitivity, \
             origin_client_id, origin_operation_id, tombstoned_at) \
         VALUES ( \
             ?, ?, ?, ?, \
             (SELECT cs.sensitivity FROM conversation_spaces cs WHERE cs.id = ?), \
             ?, ?, ? \
         ) \
         ON CONFLICT(item_id, scope_kind, scope_key) DO UPDATE SET \
            source_space_id = excluded.source_space_id, \
            source_sensitivity = CASE \
                WHEN hub_memory_tombstones.source_sensitivity IS NULL THEN excluded.source_sensitivity \
                WHEN excluded.source_sensitivity IS NULL THEN hub_memory_tombstones.source_sensitivity \
                WHEN (CASE excluded.source_sensitivity \
                        WHEN 'public' THEN 0 WHEN 'personal' THEN 1 WHEN 'sensitive' THEN 2 ELSE 3 END) \
                   < (CASE hub_memory_tombstones.source_sensitivity \
                        WHEN 'public' THEN 0 WHEN 'personal' THEN 1 WHEN 'sensitive' THEN 2 ELSE 3 END) \
                THEN excluded.source_sensitivity \
                ELSE hub_memory_tombstones.source_sensitivity \
            END, \
            origin_client_id = COALESCE(excluded.origin_client_id, hub_memory_tombstones.origin_client_id), \
            origin_operation_id = COALESCE(excluded.origin_operation_id, hub_memory_tombstones.origin_operation_id), \
            tombstoned_at = excluded.tombstoned_at",
    )
    .bind(item_id)
    .bind(tb_kind)
    .bind(tb_key)
    .bind(source_space_id)
    .bind(source_space_id)
    .bind(origin_client_id.as_deref())
    .bind(origin_operation_id.as_deref())
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to record memory tombstone"))?;
    Ok(())
}

pub(super) async fn delete_tombstone_tx(
    tx: &mut WriteTx,
    item_id: &str,
    scope: ShareableMemoryScope<'_>,
) -> Result<()> {
    let (tb_kind, tb_key) = scope_key_pair(scope);
    sqlx::query(
        "DELETE FROM hub_memory_tombstones WHERE item_id = ? AND scope_kind = ? AND scope_key = ?",
    )
    .bind(item_id)
    .bind(tb_kind)
    .bind(tb_key)
    .execute(&mut **tx)
    .await
    .map_err(db_err("Failed to clear memory tombstone"))?;
    Ok(())
}
