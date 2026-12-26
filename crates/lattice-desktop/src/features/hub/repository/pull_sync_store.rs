//! SQLite persistence for resumable hub -> local pull sync state, monotonic
//! vault reconciliation, document deduplication/adoption, and the
//! `hub_pulled_memories` relational idempotency ledger.

pub use super::pull_sync_memory::{
    reconcile_memory_page, reconcile_memory_page_tx, reconcile_scope_revocations,
};
use super::spoke_store::{self, MemoryForwarding};
use crate::features::hub::scope::{now_utc_millis, sensitivity_rank};
use crate::features::hub::spoke_client::is_same_hub;
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_hub::domain::{HubError, HubResult, Sensitivity, Trust};
use sqlx::Row;
use std::str::FromStr;
use url::Url;

/// Remote vault metadata carried inside a manifest page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteVaultSummary {
    pub id: String,
    pub name: String,
    pub sensitivity: Sensitivity,
}

/// Remote document metadata carried inside a manifest page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteManifestDoc {
    pub document_id: String,
    pub sha256: String,
    pub filename: String,
    pub title: String,
    pub mime_type: Option<String>,
    pub source_url: Option<String>,
    pub size_bytes: u64,
    pub vaults: Vec<RemoteVaultSummary>,
    pub provenance_instance: String,
    pub provenance_client: Option<String>,
    pub provenance_trust: Trust,
    pub provenance_observed_at: String,
    pub created_at: String,
    pub updated_at: String,
}

/// One tombstone-capable memory sync entry returned by `GET /v1/sync/memories`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMemorySyncEntry {
    pub id: String,
    pub statement: String,
    pub kind: String,
    /// `"personal"` or `"space"`.
    pub scope_kind: String,
    pub vault_id: Option<String>,
    /// `"active"`, `"forgotten"`, or `"superseded"`.
    pub status: String,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub verified_at: Option<String>,
    pub origin_operation_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Snapshot of the singleton `hub_pull_sync_state` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullSyncState {
    pub hub_url: Option<String>,
    pub hub_instance_id: Option<String>,
    pub state: String,
    pub doc_cursor: Option<String>,
    pub docs_complete: bool,
    pub memory_cursor: Option<String>,
    pub memories_complete: bool,
    pub disconnect_on_complete: bool,
    pub docs_synced: u64,
    pub docs_deduped: u64,
    pub memories_synced: u64,
    pub memories_deduped: u64,
    pub last_error: Option<String>,
    pub last_scope_fingerprint: Option<String>,
    /// When the last sync finished; `None` while one is under way.
    pub completed_at: Option<String>,
}

/// Counts produced by reconciling one memory recall page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryPageCounts {
    pub synced: u64,
    pub deduped: u64,
}

/// Metadata required to commit a newly downloaded blob into SQLite.
#[derive(Debug, Clone)]
pub struct CommitPulledDocumentParams {
    pub local_document_id: String,
    pub library_path: String,
    pub doc: RemoteManifestDoc,
}

fn sensitivity_from_rank(rank: i64) -> Sensitivity {
    match rank {
        0 => Sensitivity::Public,
        1 => Sensitivity::Personal,
        2 => Sensitivity::Sensitive,
        _ => Sensitivity::Restricted,
    }
}

/// Reads the singleton pull-sync checkpoint row.
pub async fn load_sync_state(db: &Database) -> HubResult<PullSyncState> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let row = sqlx::query(
        "SELECT hub_url, hub_instance_id, state, doc_cursor, docs_complete, \
                memory_cursor, memories_complete, disconnect_on_complete, \
                docs_synced, docs_deduped, memories_synced, memories_deduped, \
                last_error, last_scope_fingerprint, completed_at \
         FROM hub_pull_sync_state WHERE id = 1",
    )
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| HubError::Internal(format!("failed to load pull sync state: {err}")))?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let Some(row) = row else {
        return Ok(PullSyncState {
            hub_url: None,
            hub_instance_id: None,
            state: "idle".to_owned(),
            doc_cursor: None,
            docs_complete: false,
            memory_cursor: None,
            memories_complete: false,
            disconnect_on_complete: false,
            docs_synced: 0,
            docs_deduped: 0,
            memories_synced: 0,
            memories_deduped: 0,
            last_error: None,
            last_scope_fingerprint: None,
            completed_at: None,
        });
    };

    Ok(PullSyncState {
        hub_url: row.get("hub_url"),
        hub_instance_id: row.get("hub_instance_id"),
        state: row.get("state"),
        doc_cursor: row.get("doc_cursor"),
        docs_complete: row.get::<i64, _>("docs_complete") != 0,
        memory_cursor: row.get("memory_cursor"),
        memories_complete: row.get::<i64, _>("memories_complete") != 0,
        disconnect_on_complete: row.get::<i64, _>("disconnect_on_complete") != 0,
        docs_synced: u64::try_from(row.get::<i64, _>("docs_synced")).unwrap_or(0),
        docs_deduped: u64::try_from(row.get::<i64, _>("docs_deduped")).unwrap_or(0),
        memories_synced: u64::try_from(row.get::<i64, _>("memories_synced")).unwrap_or(0),
        memories_deduped: u64::try_from(row.get::<i64, _>("memories_deduped")).unwrap_or(0),
        last_error: row.get("last_error"),
        last_scope_fingerprint: row.get("last_scope_fingerprint"),
        completed_at: row.get("completed_at"),
    })
}

/// Initializes a fresh pull-sync pass or resumes an interrupted pass for the
/// exact same `hub_url`.
pub async fn begin_or_resume_sync(
    db: &Database,
    hub_url: &str,
    disconnect_on_complete: bool,
) -> HubResult<PullSyncState> {
    let now = now_utc_millis();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let existing = sqlx::query(
        "SELECT hub_url, hub_instance_id, state, doc_cursor, docs_complete, \
                memory_cursor, memories_complete, disconnect_on_complete, \
                docs_synced, docs_deduped, memories_synced, memories_deduped, \
                last_scope_fingerprint \
         FROM hub_pull_sync_state WHERE id = 1",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to load sync state: {err}")))?;

    let same_hub = existing.as_ref().is_some_and(|row| {
        let prev_url: Option<String> = row.get("hub_url");
        prev_url.as_deref() == Some(hub_url)
    });

    let next_state = if let (true, false, Some(row)) = (same_hub, disconnect_on_complete, existing)
    {
        let prev_state: String = row.get("state");
        let is_resume = matches!(prev_state.as_str(), "running" | "failed");
        let doc_cursor: Option<String> = row.get("doc_cursor");
        let memory_cursor: Option<String> = row.get("memory_cursor");
        let last_scope_fingerprint: Option<String> = row.get("last_scope_fingerprint");

        // Resume interrupted passes in place; for completed passes on the same
        // hub, keep both cursors as incremental watermarks and re-open both phases
        // so only newly added/updated documents, memories, and tombstones transfer.
        let (
            docs_complete,
            memories_complete,
            docs_synced,
            docs_deduped,
            memories_synced,
            memories_deduped,
        ) = if is_resume {
            (
                row.get::<i64, _>("docs_complete") != 0,
                row.get::<i64, _>("memories_complete") != 0,
                u64::try_from(row.get::<i64, _>("docs_synced")).unwrap_or(0),
                u64::try_from(row.get::<i64, _>("docs_deduped")).unwrap_or(0),
                u64::try_from(row.get::<i64, _>("memories_synced")).unwrap_or(0),
                u64::try_from(row.get::<i64, _>("memories_deduped")).unwrap_or(0),
            )
        } else {
            (false, false, 0, 0, 0, 0)
        };

        sqlx::query(
            "UPDATE hub_pull_sync_state \
             SET state = 'running', doc_cursor = ?, docs_complete = ?, \
                 memory_cursor = ?, memories_complete = ?, \
                 disconnect_on_complete = 0, \
                 docs_synced = ?, docs_deduped = ?, \
                 memories_synced = ?, memories_deduped = ?, \
                 last_error = NULL, updated_at = ?, completed_at = NULL \
             WHERE id = 1",
        )
        .bind(doc_cursor.as_deref())
        .bind(i64::from(docs_complete))
        .bind(memory_cursor.as_deref())
        .bind(i64::from(memories_complete))
        .bind(i64::try_from(docs_synced).unwrap_or(i64::MAX))
        .bind(i64::try_from(docs_deduped).unwrap_or(i64::MAX))
        .bind(i64::try_from(memories_synced).unwrap_or(i64::MAX))
        .bind(i64::try_from(memories_deduped).unwrap_or(i64::MAX))
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to resume sync state: {err}")))?;

        PullSyncState {
            hub_url: Some(hub_url.to_owned()),
            hub_instance_id: row.get("hub_instance_id"),
            state: "running".to_owned(),
            doc_cursor,
            docs_complete,
            memory_cursor,
            memories_complete,
            disconnect_on_complete: false,
            docs_synced,
            docs_deduped,
            memories_synced,
            memories_deduped,
            last_error: None,
            last_scope_fingerprint,
            completed_at: None,
        }
    } else {
        sqlx::query(
            "UPDATE hub_pull_sync_state \
             SET hub_url = ?, hub_instance_id = NULL, state = 'running', \
                 doc_cursor = NULL, docs_complete = 0, \
                 memory_cursor = NULL, memories_complete = 0, \
                 disconnect_on_complete = ?, \
                 docs_synced = 0, docs_deduped = 0, \
                 memories_synced = 0, memories_deduped = 0, \
                 last_error = NULL, last_scope_fingerprint = NULL, \
                 started_at = ?, updated_at = ?, completed_at = NULL \
             WHERE id = 1",
        )
        .bind(hub_url)
        .bind(i64::from(disconnect_on_complete))
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to start sync state: {err}")))?;

        PullSyncState {
            hub_url: Some(hub_url.to_owned()),
            hub_instance_id: None,
            state: "running".to_owned(),
            doc_cursor: None,
            docs_complete: false,
            memory_cursor: None,
            memories_complete: false,
            disconnect_on_complete,
            docs_synced: 0,
            docs_deduped: 0,
            memories_synced: 0,
            memories_deduped: 0,
            last_error: None,
            last_scope_fingerprint: None,
            completed_at: None,
        }
    };

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit sync state tx: {err}")))?;
    Ok(next_state)
}

/// Pins the remote `hub_instance_id` on the current sync pass, failing if the
/// server identity changed mid-sync.
pub async fn record_hub_instance_id(db: &Database, hub_instance_id: &str) -> HubResult<()> {
    let now = now_utc_millis();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let existing: Option<String> =
        sqlx::query_scalar("SELECT hub_instance_id FROM hub_pull_sync_state WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to read hub_instance_id: {err}")))?
            .flatten();

    if let Some(ref prev) = existing {
        if prev != hub_instance_id {
            return Err(HubError::InvalidQuery(format!(
                "hub instance identity changed mid-sync (expected {prev}, got {hub_instance_id})"
            )));
        }
    } else {
        sqlx::query(
            "UPDATE hub_pull_sync_state SET hub_instance_id = ?, updated_at = ? WHERE id = 1",
        )
        .bind(hub_instance_id)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to record hub_instance_id: {err}")))?;
    }

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit hub_instance_id tx: {err}")))?;
    Ok(())
}

/// Upserts missing vaults and enforces **monotonic sensitivity** (an existing
/// local space's sensitivity is NEVER downgraded).
pub async fn reconcile_vaults_tx(
    tx: &mut WriteTx,
    vaults: &[RemoteVaultSummary],
    now: &str,
) -> HubResult<()> {
    for vault in vaults {
        let local_space_id = spoke_store::resolve_local_space_id_tx(tx, &vault.id).await?;
        let incoming_rank = sensitivity_rank(vault.sensitivity);
        let existing_raw: Option<String> =
            sqlx::query_scalar("SELECT sensitivity FROM conversation_spaces WHERE id = ?")
                .bind(&local_space_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(|err| HubError::Internal(format!("failed to check local space: {err}")))?;

        match existing_raw {
            None => {
                let unique_name =
                    resolve_unique_space_name_tx(tx, &vault.name, &local_space_id).await?;
                sqlx::query(
                    "INSERT INTO conversation_spaces \
                        (id, name, sensitivity, created_at, updated_at) \
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(&local_space_id)
                .bind(&unique_name)
                .bind(vault.sensitivity.as_str())
                .bind(now)
                .bind(now)
                .execute(&mut **tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to create local space: {err}"))
                })?;
            }
            Some(ref current_raw) => {
                let current_rank = Sensitivity::from_str(current_raw)
                    .map(sensitivity_rank)
                    .unwrap_or(3);
                let effective = sensitivity_from_rank(current_rank.max(incoming_rank));
                if effective.as_str() != current_raw.as_str() {
                    sqlx::query(
                        "UPDATE conversation_spaces SET sensitivity = ?, updated_at = ? WHERE id = ?",
                    )
                    .bind(effective.as_str())
                    .bind(now)
                    .bind(&local_space_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(|err| {
                        HubError::Internal(format!("failed to update space sensitivity: {err}"))
                    })?;
                }
            }
        }
        // Backfill `hub_uplink_spaces.remote_vault_id` only when unset so
        // explicit user mappings (`S -> V`) are never clobbered.
        sqlx::query(
            "UPDATE hub_uplink_spaces SET remote_vault_id = ?, updated_at = ? \
             WHERE space_id = ? AND (remote_vault_id IS NULL OR TRIM(remote_vault_id) = '')",
        )
        .bind(&vault.id)
        .bind(now)
        .bind(&local_space_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to persist remote_vault_id mapping: {err}"))
        })?;
    }
    Ok(())
}

/// Checks if a non-chat document with `sha256` already exists locally. If so,
/// reconciles its vaults, memberships, and provenance atomically in one write
/// tx and returns `Some((local_document_id, needs_indexing, primary_local_space_id))`
/// (zero network blob download). `needs_indexing` is `true` when
/// `documents.status != 'indexed'` so a prior crash mid-index is retried automatically.
pub async fn reconcile_existing_document_by_sha(
    db: &Database,
    doc: &RemoteManifestDoc,
) -> HubResult<Option<(String, bool, Option<String>)>> {
    let now = now_utc_millis();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let existing = sqlx::query(
        "SELECT id, status FROM documents WHERE owner_conversation_id IS NULL AND checksum = ? LIMIT 1",
    )
    .bind(&doc.sha256)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to check local document: {err}")))?;

    let Some(row) = existing else {
        tx.commit()
            .await
            .map_err(|err| HubError::Internal(format!("failed to commit read check tx: {err}")))?;
        return Ok(None);
    };
    let local_id: String = row.get("id");
    let status: Option<String> = row.get("status");
    let needs_indexing = !matches!(status.as_deref(), Some("indexed" | "processing"));

    reconcile_vaults_tx(&mut tx, &doc.vaults, &now).await?;
    let primary_local_space =
        link_document_vaults_and_provenance_tx(&mut tx, &local_id, doc).await?;

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit doc dedup tx: {err}")))?;
    Ok(Some((local_id, needs_indexing, primary_local_space)))
}

/// Result of committing a pulled document to SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedPulledDocument {
    pub document_id: String,
    pub inserted: bool,
    pub primary_local_space: Option<String>,
    /// Actual local CAS filesystem path persisted in `documents.file_path`.
    pub file_path: String,
}

/// Commits a newly downloaded document, its vault memberships (with monotonic
/// sensitivity), and provenance in **one** SQLite write transaction.
///
/// The caller must hold a `BlobLease` until this function returns. Owns CAS
/// sibling-alias resolution and unlinks any freshly materialized alias if the
/// transaction deduplicates against an existing Library row or fails.
pub async fn commit_pulled_document(
    db: &Database,
    params: &CommitPulledDocumentParams,
) -> HubResult<CommittedPulledDocument> {
    let doc = &params.doc;
    let size_i64 = i64::try_from(doc.size_bytes)
        .map_err(|_| HubError::Internal("document size overflows i64".into()))?;
    let source_type = if doc
        .source_url
        .as_deref()
        .is_some_and(|u| !u.trim().is_empty())
    {
        "web"
    } else {
        "local"
    };
    let file_type = std::path::Path::new(&doc.filename)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);

    let (mut effective_path, mut created_alias) =
        super::cas_path_guard::resolve_non_colliding_library_path(
            db,
            &doc.sha256,
            &params.library_path,
            &format!("hub-{}", params.local_document_id),
            &doc.filename,
        )
        .await?;

    let outcome = commit_pulled_document_attempts(
        db,
        params,
        size_i64,
        source_type,
        file_type.as_deref(),
        &mut effective_path,
        &mut created_alias,
    )
    .await;

    match outcome {
        Ok(committed) => {
            if !committed.inserted {
                super::cas_path_guard::cleanup_created_alias(&mut created_alias).await;
            }
            Ok(committed)
        }
        Err(err) => {
            super::cas_path_guard::cleanup_created_alias(&mut created_alias).await;
            Err(err)
        }
    }
}

async fn commit_pulled_document_attempts(
    db: &Database,
    params: &CommitPulledDocumentParams,
    size_i64: i64,
    source_type: &str,
    file_type: Option<&str>,
    effective_path: &mut String,
    created_alias: &mut Option<std::path::PathBuf>,
) -> HubResult<CommittedPulledDocument> {
    let doc = &params.doc;

    // Bounded 2-attempt loop handles the narrow race where a private chat
    // attachment claims `effective_path` between the read pre-check and
    // acquiring SQLite's write lock, without performing filesystem I/O inside
    // the write transaction.
    for attempt in 0..2 {
        let now = now_utc_millis();
        let mut tx = db
            .begin_write()
            .await
            .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

        reconcile_vaults_tx(&mut tx, &doc.vaults, &now).await?;

        let existing = sqlx::query(
            "SELECT id, file_path FROM documents \
             WHERE owner_conversation_id IS NULL \
               AND (checksum = ? OR file_path = ? OR file_path = ?) \
             LIMIT 1",
        )
        .bind(&doc.sha256)
        .bind(&params.library_path)
        .bind(effective_path.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to recheck local document: {err}")))?;

        if let Some(row) = existing {
            let id: String = row.get("id");
            let existing_path: String = row.get("file_path");
            let primary = link_document_vaults_and_provenance_tx(&mut tx, &id, doc).await?;
            tx.commit().await.map_err(|err| {
                HubError::Internal(format!("failed to commit pulled doc tx: {err}"))
            })?;
            return Ok(CommittedPulledDocument {
                document_id: id,
                inserted: false,
                primary_local_space: primary,
                file_path: existing_path,
            });
        }

        let occupied_by_attachment: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM documents WHERE file_path = ? AND owner_conversation_id IS NOT NULL LIMIT 1",
        )
        .bind(effective_path.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!(
                "failed to recheck private attachment collision: {err}"
            ))
        })?;
        if occupied_by_attachment.is_some() && attempt == 0 {
            tx.rollback().await.map_err(|err| {
                HubError::Internal(format!("failed to rollback pulled doc retry tx: {err}"))
            })?;
            super::cas_path_guard::cleanup_created_alias(created_alias).await;
            let (alias_path, created) = super::cas_path_guard::materialize_retry_alias(
                &params.library_path,
                &format!("hub-{}-r", params.local_document_id),
                &doc.filename,
            )
            .await?;
            *created_alias = created;
            *effective_path = alias_path;
            continue;
        }

        sqlx::query(
            "INSERT INTO documents \
                (id, file_path, file_name, file_type, mime_type, size_bytes, \
                 modified_at, indexed_at, checksum, status, created_at, updated_at, \
                 source_type, canonical_url, owner_conversation_id) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?, ?, ?, NULL)",
        )
        .bind(&params.local_document_id)
        .bind(effective_path.as_str())
        .bind(&doc.filename)
        .bind(file_type)
        .bind(doc.mime_type.as_deref())
        .bind(size_i64)
        .bind(&doc.updated_at)
        .bind(&now)
        .bind(&doc.sha256)
        .bind(&doc.created_at)
        .bind(&doc.updated_at)
        .bind(source_type)
        .bind(doc.source_url.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to insert pulled document: {err}")))?;

        let primary =
            link_document_vaults_and_provenance_tx(&mut tx, &params.local_document_id, doc).await?;
        tx.commit()
            .await
            .map_err(|err| HubError::Internal(format!("failed to commit pulled doc tx: {err}")))?;
        return Ok(CommittedPulledDocument {
            document_id: params.local_document_id.clone(),
            inserted: true,
            primary_local_space: primary,
            file_path: effective_path.clone(),
        });
    }

    Err(HubError::Internal(
        "failed to resolve non-colliding CAS path for pulled document".into(),
    ))
}

async fn link_document_vaults_and_provenance_tx(
    tx: &mut WriteTx,
    local_document_id: &str,
    doc: &RemoteManifestDoc,
) -> HubResult<Option<String>> {
    let mut primary_local_space: Option<String> = None;
    for vault in &doc.vaults {
        let local_space_id = spoke_store::resolve_local_space_id_tx(tx, &vault.id).await?;
        sqlx::query(
            "INSERT OR IGNORE INTO document_space_memberships (document_id, space_id) \
             VALUES (?, ?)",
        )
        .bind(local_document_id)
        .bind(&local_space_id)
        .execute(&mut **tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to link pulled doc vault: {err}")))?;
        if primary_local_space.is_none() {
            primary_local_space = Some(local_space_id);
        }
    }

    sqlx::query(
        "INSERT OR IGNORE INTO document_provenance \
            (document_id, instance_id, client_id, trust, observed_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(local_document_id)
    .bind(&doc.provenance_instance)
    .bind(doc.provenance_client.as_deref())
    .bind(doc.provenance_trust.as_str())
    .bind(&doc.provenance_observed_at)
    .execute(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to insert pulled doc provenance: {err}")))?;

    Ok(primary_local_space)
}

/// Persists the caller's latest visible scope fingerprint and, when
/// `reset_cursors` is `true`, resets both incremental cursors and phase flags
/// so newly visible older documents and memories are fetched in full.
pub async fn update_scope_fingerprint_and_maybe_reset(
    db: &Database,
    fingerprint: &str,
    reset_cursors: bool,
) -> HubResult<()> {
    let now = now_utc_millis();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    if reset_cursors {
        sqlx::query(
            "UPDATE hub_pull_sync_state \
             SET last_scope_fingerprint = ?, \
                 doc_cursor = NULL, docs_complete = 0, \
                 memory_cursor = NULL, memories_complete = 0, \
                 updated_at = ? \
             WHERE id = 1",
        )
        .bind(fingerprint)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!(
                "failed to reset sync cursors on scope change: {err}"
            ))
        })?;
    } else {
        sqlx::query(
            "UPDATE hub_pull_sync_state \
             SET last_scope_fingerprint = ?, updated_at = ? \
             WHERE id = 1",
        )
        .bind(fingerprint)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to persist sync scope fingerprint: {err}"))
        })?;
    }
    tx.commit().await.map_err(|err| {
        HubError::Internal(format!("failed to commit scope fingerprint update: {err}"))
    })?;
    Ok(())
}

/// Persists document manifest cursor progress and updated doc counters.
pub async fn save_doc_progress(
    db: &Database,
    doc_cursor: Option<&str>,
    docs_complete: bool,
    docs_synced_delta: u64,
    docs_deduped_delta: u64,
) -> HubResult<()> {
    let now = now_utc_millis();
    let synced_i64 = i64::try_from(docs_synced_delta).unwrap_or(i64::MAX);
    let deduped_i64 = i64::try_from(docs_deduped_delta).unwrap_or(i64::MAX);

    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    sqlx::query(
        "UPDATE hub_pull_sync_state \
         SET doc_cursor = COALESCE(?, doc_cursor), docs_complete = ?, \
             docs_synced = docs_synced + ?, docs_deduped = docs_deduped + ?, \
             updated_at = ? \
         WHERE id = 1",
    )
    .bind(doc_cursor)
    .bind(i64::from(docs_complete))
    .bind(synced_i64)
    .bind(deduped_i64)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to save doc sync progress: {err}")))?;
    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit doc sync progress: {err}")))?;
    Ok(())
}

/// Returns `base_name` if unused in `conversation_spaces`, otherwise appends
/// a deterministic short `vault_id` suffix so distinct space IDs never collide
/// on `conversation_spaces.name UNIQUE`.
pub(super) async fn resolve_unique_space_name_tx(
    tx: &mut WriteTx,
    base_name: &str,
    vault_id: &str,
) -> HubResult<String> {
    let trimmed = base_name.trim();
    let candidate_base = if trimmed.is_empty() {
        vault_id
    } else {
        trimmed
    };
    let first_exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM conversation_spaces WHERE name = ? LIMIT 1")
            .bind(candidate_base)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to check space name: {err}")))?;
    if first_exists.is_none() {
        return Ok(candidate_base.to_owned());
    }

    let short_id: String = vault_id.chars().take(8).collect();
    let mut attempt = 1usize;
    loop {
        let candidate = if attempt == 1 {
            format!("{candidate_base} ({short_id})")
        } else {
            format!("{candidate_base} ({short_id}-{attempt})")
        };
        let exists: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM conversation_spaces WHERE name = ? LIMIT 1")
                .bind(&candidate)
                .fetch_optional(&mut **tx)
                .await
                .map_err(|err| HubError::Internal(format!("failed to check space name: {err}")))?;
        if exists.is_none() {
            return Ok(candidate);
        }
        attempt = attempt.saturating_add(1);
    }
}

/// How a pull sync that has copied everything ended.
#[derive(Debug)]
pub enum SyncCompletion {
    Completed(Box<PullSyncState>),
    /// Nothing was saved and the connection stays: the Hub has yet to hear of
    /// changes made here.
    ChangesNotSent(ChangesNotSent),
}

/// Memory changes that disconnecting now would keep from the Hub for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangesNotSent {
    pub changes: usize,
    /// All of them are still queued, so waiting may be all it takes.
    pub all_queued: bool,
}

/// Atomically marks pull sync completed (only when BOTH `docs_complete` and
/// `memories_complete` are true) and, when `disconnect_on_complete` is set,
/// transitions `hub_spoke_settings` back to `role = 'hub', memory_forwarding = 'off'`
/// with no credential, inside **one** SQLite write transaction. A connection the
/// user has since pointed at another Hub is left alone, and so is one through
/// which memory changes are still to be sent.
pub async fn complete_sync_and_maybe_disconnect(
    db: &Database,
    disconnect_on_complete: bool,
) -> HubResult<SyncCompletion> {
    let now = now_utc_millis();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;

    let row = sqlx::query(
        "SELECT hub_url, hub_instance_id, doc_cursor, docs_complete, \
                memory_cursor, memories_complete, disconnect_on_complete, \
                docs_synced, docs_deduped, memories_synced, memories_deduped, \
                last_scope_fingerprint \
         FROM hub_pull_sync_state WHERE id = 1",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to verify sync completion: {err}")))?;

    let docs_complete = row.get::<i64, _>("docs_complete") != 0;
    let memories_complete = row.get::<i64, _>("memories_complete") != 0;
    if !docs_complete || !memories_complete {
        return Err(HubError::Internal(
            "refusing to finalize pull sync before both documents and memories complete".into(),
        ));
    }

    let synced_hub: Option<String> = row.get("hub_url");
    let connection = spoke_store::load_spoke_settings_in(tx.reading())
        .await
        .map_err(|err| HubError::Internal(format!("failed to load the saved hub: {err}")))?;
    let still_connected = match (synced_hub.as_deref().map(Url::parse), &connection.hub_url) {
        (Some(Ok(synced)), Some(connected)) => is_same_hub(connected, &synced),
        _ => true,
    };
    let disconnecting = disconnect_on_complete && still_connected;
    // With forwarding off, the user has chosen that the Hub does not hear.
    if disconnecting && connection.memory_forwarding == MemoryForwarding::ProposeToHub {
        if let Some(Ok(hub)) = connection.hub_url.as_deref().map(Url::parse) {
            let undelivered = spoke_store::undelivered_forwards_in(&mut tx, &hub)
                .await
                .map_err(|err| HubError::Internal(err.to_string()))?;
            if !undelivered.is_empty() {
                return Ok(SyncCompletion::ChangesNotSent(ChangesNotSent {
                    changes: undelivered.len(),
                    all_queued: undelivered.iter().all(|forward| forward.is_queued),
                }));
            }
        }
    }

    sqlx::query(
        "UPDATE hub_pull_sync_state \
         SET state = 'completed', disconnect_on_complete = ?, last_error = NULL, \
             updated_at = ?, completed_at = ? \
         WHERE id = 1",
    )
    .bind(i64::from(disconnect_on_complete))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to mark pull sync completed: {err}")))?;

    if disconnecting {
        sqlx::query(
            "UPDATE hub_spoke_settings \
             SET role = 'hub', memory_forwarding = 'off', credential_ref = NULL, \
                 updated_at = ? \
             WHERE id = 1",
        )
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to disconnect spoke mode: {err}")))?;
    }

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit sync completion tx: {err}")))?;

    Ok(SyncCompletion::Completed(Box::new(PullSyncState {
        hub_url: synced_hub,
        hub_instance_id: row.get("hub_instance_id"),
        state: "completed".to_owned(),
        doc_cursor: row.get("doc_cursor"),
        docs_complete: true,
        memory_cursor: row.get("memory_cursor"),
        memories_complete: true,
        disconnect_on_complete,
        docs_synced: u64::try_from(row.get::<i64, _>("docs_synced")).unwrap_or(0),
        docs_deduped: u64::try_from(row.get::<i64, _>("docs_deduped")).unwrap_or(0),
        memories_synced: u64::try_from(row.get::<i64, _>("memories_synced")).unwrap_or(0),
        memories_deduped: u64::try_from(row.get::<i64, _>("memories_deduped")).unwrap_or(0),
        last_error: None,
        last_scope_fingerprint: row.get("last_scope_fingerprint"),
        completed_at: Some(now),
    })))
}

/// Marks the active pull sync as `'failed'` while preserving cursors and
/// keeping `hub_spoke_settings.role` untouched so safe resume is guaranteed.
pub async fn mark_sync_failed(db: &Database, error_message: &str) -> HubResult<()> {
    let now = now_utc_millis();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    sqlx::query(
        "UPDATE hub_pull_sync_state \
         SET state = 'failed', last_error = ?, updated_at = ? \
         WHERE id = 1",
    )
    .bind(error_message)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to record pull sync failure: {err}")))?;
    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit sync failure tx: {err}")))?;
    Ok(())
}
