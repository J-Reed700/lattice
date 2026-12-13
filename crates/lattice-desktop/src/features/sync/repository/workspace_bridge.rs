//! Workspace note bridge SQL helpers (`daily_notes_workspace` <-> `sync_documents` / `sync_outbox`).

use std::collections::{HashMap, HashSet};

use sqlx::Row;
use uuid::Uuid;

use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;

use super::db_err;
use crate::features::sync::crypto::sha256_hex;
use crate::features::sync::types::SyncAction;

const WORKSPACE_NOTE_PREFIX: &str = "notes/";

/// Computes a deterministic local change-detection digest for a workspace note.
pub fn workspace_note_digest(title: &str, content: &str) -> String {
    sha256_hex(&format!("{title}\0{content}"))
}

pub(super) async fn capture_workspace_note_changes(db: &Database) -> Result<usize> {
    let mut write = db
        .begin_write()
        .await
        .map_err(|e| db_err("Failed to begin write for workspace note diff", e))?;

    let note_rows = sqlx::query(
        r#"
        SELECT id, title, content
        FROM daily_notes_workspace
        ORDER BY id ASC
        "#,
    )
    .fetch_all(&mut *write)
    .await
    .map_err(|e| db_err("Failed to read daily_notes_workspace", e))?;

    let synced_rows = sqlx::query(
        r#"
        SELECT path, content_hash, version, deleted
        FROM sync_documents
        WHERE path LIKE 'notes/%'
        "#,
    )
    .fetch_all(&mut *write)
    .await
    .map_err(|e| db_err("Failed to read sync_documents for workspace diff", e))?;

    let outbox_rows = sqlx::query(
        r#"
        SELECT path, action, title, content
        FROM sync_outbox
        WHERE path LIKE 'notes/%'
        ORDER BY id ASC
        "#,
    )
    .fetch_all(&mut *write)
    .await
    .map_err(|e| db_err("Failed to read sync_outbox for workspace diff", e))?;

    let mut synced_map: HashMap<String, (Option<String>, i64, bool)> = HashMap::new();
    for row in synced_rows {
        let path: String = row
            .try_get("path")
            .map_err(|e| db_err("Failed to read sync_documents.path", e))?;
        let content_hash: Option<String> = row
            .try_get("content_hash")
            .map_err(|e| db_err("Failed to read sync_documents.content_hash", e))?;
        let version: i64 = row
            .try_get("version")
            .map_err(|e| db_err("Failed to read sync_documents.version", e))?;
        let deleted: i64 = row
            .try_get("deleted")
            .map_err(|e| db_err("Failed to read sync_documents.deleted", e))?;
        synced_map.insert(path, (content_hash, version, deleted != 0));
    }

    // Latest queued state per path so repeated sync attempts don't duplicate ops.
    let mut latest_outbox: HashMap<String, (String, Option<String>, Option<String>)> =
        HashMap::new();
    for row in outbox_rows {
        let path: String = row
            .try_get("path")
            .map_err(|e| db_err("Failed to read outbox path", e))?;
        let action: String = row
            .try_get("action")
            .map_err(|e| db_err("Failed to read outbox action", e))?;
        let title: Option<String> = row
            .try_get("title")
            .map_err(|e| db_err("Failed to read outbox title", e))?;
        let content: Option<String> = row
            .try_get("content")
            .map_err(|e| db_err("Failed to read outbox content", e))?;
        latest_outbox.insert(path, (action, title, content));
    }

    let mut seen_paths = HashSet::new();
    let mut enqueued = 0usize;

    for row in note_rows {
        let id: String = row
            .try_get("id")
            .map_err(|e| db_err("Failed to read workspace note id", e))?;
        let title: String = row
            .try_get("title")
            .map_err(|e| db_err("Failed to read workspace note title", e))?;
        let content: String = row
            .try_get("content")
            .map_err(|e| db_err("Failed to read workspace note content", e))?;

        let path = format!("{WORKSPACE_NOTE_PREFIX}{id}");
        seen_paths.insert(path.clone());
        let local_hash = workspace_note_digest(&title, &content);

        let (action, base_version) = match synced_map.get(&path) {
            None => (SyncAction::Create, Some(0)),
            Some((_, version, true)) => (SyncAction::Create, Some(*version)),
            Some((Some(synced_hash), _, false)) if synced_hash == &local_hash => continue,
            Some((_, version, false)) => (SyncAction::Update, Some(*version)),
        };

        if let Some((queued_action, queued_title, queued_content)) = latest_outbox.get(&path) {
            if queued_action == action.as_db_str()
                && queued_title.as_deref() == Some(title.as_str())
                && queued_content.as_deref() == Some(content.as_str())
            {
                continue;
            }
        }

        sqlx::query(
            r#"
            INSERT INTO sync_outbox (
                client_op_id,
                action,
                path,
                title,
                content,
                base_version
            )
            VALUES (?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(Uuid::new_v4().to_string())
        .bind(action.as_db_str())
        .bind(&path)
        .bind(&title)
        .bind(&content)
        .bind(base_version)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to enqueue workspace note change", e))?;
        enqueued += 1;
    }

    for (path, (_, version, deleted)) in &synced_map {
        if *deleted || seen_paths.contains(path) {
            continue;
        }
        if let Some((queued_action, _, _)) = latest_outbox.get(path) {
            if queued_action == SyncAction::Delete.as_db_str() {
                continue;
            }
        }
        sqlx::query(
            r#"
            INSERT INTO sync_outbox (
                client_op_id,
                action,
                path,
                title,
                content,
                base_version
            )
            VALUES (?, 'delete', ?, NULL, NULL, ?)
            "#,
        )
        .bind(Uuid::new_v4().to_string())
        .bind(path)
        .bind(*version)
        .execute(&mut *write)
        .await
        .map_err(|e| db_err("Failed to enqueue workspace note deletion", e))?;
        enqueued += 1;
    }

    write
        .commit()
        .await
        .map_err(|e| db_err("Failed to commit workspace note diff", e))?;

    Ok(enqueued)
}

pub(super) async fn apply_workspace_note_change(
    db: &Database,
    path: &str,
    action: SyncAction,
    title: Option<&str>,
    content: Option<&str>,
) -> Result<()> {
    let Some(note_id) = path.strip_prefix(WORKSPACE_NOTE_PREFIX) else {
        return Ok(());
    };
    if note_id.trim().is_empty() {
        return Ok(());
    }

    let mut write = db
        .begin_write()
        .await
        .map_err(|e| db_err("Failed to begin write for apply_workspace_note_change", e))?;

    match action {
        SyncAction::Delete => {
            sqlx::query("DELETE FROM daily_notes_workspace WHERE id = ?")
                .bind(note_id)
                .execute(&mut *write)
                .await
                .map_err(|e| db_err("Failed to delete workspace note", e))?;
        }
        SyncAction::Create | SyncAction::Update => {
            let effective_title = title.unwrap_or("Untitled Note");
            let effective_content = content.unwrap_or_default();
            sqlx::query(
                r#"
                INSERT INTO daily_notes_workspace (id, title, content, updated_at)
                VALUES (?, ?, ?, CURRENT_TIMESTAMP)
                ON CONFLICT(id) DO UPDATE SET
                    title = excluded.title,
                    content = excluded.content,
                    updated_at = CURRENT_TIMESTAMP
                "#,
            )
            .bind(note_id)
            .bind(effective_title)
            .bind(effective_content)
            .execute(&mut *write)
            .await
            .map_err(|e| db_err("Failed to upsert workspace note", e))?;
        }
    }

    write
        .commit()
        .await
        .map_err(|e| db_err("Failed to commit apply_workspace_note_change", e))?;
    Ok(())
}
