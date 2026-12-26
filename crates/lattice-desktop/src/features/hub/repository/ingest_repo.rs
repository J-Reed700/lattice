//! Atomic SQLite persistence for adopting staged hub blobs into the library.

use crate::features::hub::scope::{now_utc_millis, vault_ids_json};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ClientId, Denied, HubError, HubResult, InstanceId, Trust, VaultId, VaultSelector,
};
use lattice_hub::policy::WriteScope;
use sqlx::Row;

/// Returns `true` only for hub-grantable sensitivities (`public`, `personal`,
/// `sensitive`), failing closed on `restricted` or any unrecognized label.
fn is_grantable_sensitivity(raw: &str) -> bool {
    matches!(raw, "public" | "personal" | "sensitive")
}

/// Metadata persisted atomically with a newly adopted hub document.
#[derive(Debug, Clone)]
pub struct AdoptDocumentParams {
    pub document_id: String,
    pub sha256: String,
    pub library_path: String,
    pub filename: String,
    pub mime_type: Option<String>,
    pub size_bytes: u64,
    pub source_url: Option<String>,
    pub target_vault: Option<String>,
    pub origin_instance: InstanceId,
    pub client_id: ClientId,
    pub trust: Trust,
}

/// Existing non-chat document discovered on the fast deduplicated import path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingImportDoc {
    pub document_id: String,
    pub file_name: String,
    /// Local CAS filesystem path (`documents.file_path`), never a `canonical_url`.
    pub file_path: String,
    /// Display reference (`canonical_url` when present, otherwise `file_path`).
    pub path_or_url: Option<String>,
    /// `true` when `documents.status != 'indexed'` so indexing should be retried.
    pub needs_indexing: bool,
}

/// Result of committing an adopted blob to SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptDocumentResult {
    pub document_id: String,
    pub file_name: String,
    /// Actual local CAS filesystem path persisted in `documents.file_path`.
    pub file_path: String,
    pub path_or_url: Option<String>,
    pub already_existed: bool,
    /// `true` when `documents.status != 'indexed'` so deduped re-imports retry
    /// background indexing instead of leaving an unindexed document stranded.
    pub needs_indexing: bool,
    /// `true` only when this transaction deleted `(client_id, sha256)` from
    /// `hub_staged_blobs` and the caller owns unlinking its staged file.
    pub staged_deleted: bool,
}

/// Commits document metadata, optional vault membership, provenance, and
/// consumed staged-blob cleanup inside **one** SQLite write transaction.
///
/// The caller must hold a `BlobLease` from `ContentAddressedStoragePort` until
/// this function returns so `LibraryGc` cannot remove the adopted blob mid-tx.
pub async fn adopt_document_tx(
    db: &Database,
    params: &AdoptDocumentParams,
    scope: &WriteScope,
) -> HubResult<AdoptDocumentResult> {
    if params.target_vault.is_none() && !scope.vaults().is_all() {
        return Err(HubError::Denied(Denied::NoWriteAccess));
    }

    let size_i64 = i64::try_from(params.size_bytes)
        .map_err(|_| HubError::Internal("document size overflows i64".into()))?;
    let source_type = if params
        .source_url
        .as_deref()
        .is_some_and(|u| !u.trim().is_empty())
    {
        "web"
    } else {
        "local"
    };

    let (mut effective_path, mut created_alias) =
        super::cas_path_guard::resolve_non_colliding_library_path(
            db,
            &params.sha256,
            &params.library_path,
            &format!("hub-{}", params.document_id),
            &params.filename,
        )
        .await?;

    let outcome = adopt_document_attempts(
        db,
        params,
        scope,
        size_i64,
        source_type,
        &mut effective_path,
        &mut created_alias,
    )
    .await;

    match outcome {
        Ok((result, inserted_new_row)) => {
            if !inserted_new_row {
                super::cas_path_guard::cleanup_created_alias(&mut created_alias).await;
            }
            Ok(result)
        }
        Err(err) => {
            super::cas_path_guard::cleanup_created_alias(&mut created_alias).await;
            Err(err)
        }
    }
}

async fn adopt_document_attempts(
    db: &Database,
    params: &AdoptDocumentParams,
    scope: &WriteScope,
    size_i64: i64,
    source_type: &str,
    effective_path: &mut String,
    created_alias: &mut Option<std::path::PathBuf>,
) -> HubResult<(AdoptDocumentResult, bool)> {
    // Bounded 2-attempt loop handles the narrow race where a private chat
    // attachment claims `effective_path` between the pre-check and acquiring
    // SQLite's write lock, without doing filesystem I/O inside the write tx.
    for attempt in 0..2 {
        let mut tx = db
            .begin_write()
            .await
            .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
        // Capture timestamp AFTER acquiring SQLite's write lock.
        let now = now_utc_millis();

        // Verify target space exists and is not `restricted` before mutating anything.
        if let Some(ref vault_id) = params.target_vault {
            let sensitivity: Option<String> =
                sqlx::query_scalar("SELECT sensitivity FROM conversation_spaces WHERE id = ?")
                    .bind(vault_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|err| {
                        HubError::Internal(format!("failed to verify target space: {err}"))
                    })?;
            let Some(sensitivity) = sensitivity else {
                return Err(HubError::InvalidQuery(format!(
                    "target vault does not exist: {vault_id}"
                )));
            };
            if !is_grantable_sensitivity(&sensitivity) {
                let denied = VaultId::new(vault_id.clone())
                    .map(Denied::ForbiddenVault)
                    .unwrap_or(Denied::NoWriteAccess);
                return Err(HubError::Denied(denied));
            }
        } else {
            let default_sens: Option<String> =
                sqlx::query_scalar("SELECT default_sensitivity FROM hub_scope_state WHERE id = 1")
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|err| {
                        HubError::Internal(format!(
                            "failed to verify default hub sensitivity: {err}"
                        ))
                    })?
                    .flatten();
            if let Some(ref sens) = default_sens {
                if !is_grantable_sensitivity(sens) {
                    return Err(HubError::Denied(Denied::NoWriteAccess));
                }
            }
        }

        // Check idempotency against non-chat documents sharing this checksum or path.
        let existing = sqlx::query(
            "SELECT id, file_name, file_path, canonical_url, status FROM documents \
             WHERE owner_conversation_id IS NULL \
               AND (checksum = ? OR file_path = ? OR file_path = ?) \
             LIMIT 1",
        )
        .bind(&params.sha256)
        .bind(&params.library_path)
        .bind(effective_path.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|err| HubError::Internal(format!("failed to check existing document: {err}")))?;

        let (
            doc_id,
            file_name,
            persisted_path,
            path_or_url,
            already_existed,
            needs_indexing,
            inserted_new_row,
        ) = if let Some(row) = existing {
            let existing_id: String = row.get("id");

            // Max-sensitivity dominance: unconditionally fail closed if the
            // colliding document belongs to ANY `restricted` (or unrecognized)
            // space, or is unfiled under a `restricted` default sensitivity.
            let has_restricted_space: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM document_space_memberships m_deny \
                 JOIN conversation_spaces s_deny ON s_deny.id = m_deny.space_id \
                 WHERE m_deny.document_id = ? \
                   AND s_deny.sensitivity NOT IN ('public', 'personal', 'sensitive') \
                 LIMIT 1",
            )
            .bind(&existing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!(
                    "failed to verify existing document sensitivity: {err}"
                ))
            })?;
            if has_restricted_space.is_some() {
                return Err(HubError::Denied(Denied::NoWriteAccess));
            }

            let unfiled_and_restricted: Option<i64> = sqlx::query_scalar(
                "SELECT 1 \
                 WHERE NOT EXISTS ( \
                     SELECT 1 FROM document_space_memberships WHERE document_id = ? \
                 ) \
                   AND COALESCE( \
                       (SELECT default_sensitivity FROM hub_scope_state WHERE id = 1), \
                       'personal' \
                   ) NOT IN ('public', 'personal', 'sensitive')",
            )
            .bind(&existing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!(
                    "failed to verify unfiled document sensitivity: {err}"
                ))
            })?;
            if unfiled_and_restricted.is_some() {
                return Err(HubError::Denied(Denied::NoWriteAccess));
            }

            // Enforce strict write-scope isolation before touching memberships or
            // returning any metadata for an existing document. If the colliding
            // document lies outside `scope.vaults()`, fail closed without mutating
            // it or leaking its ID, title, path, URL, or vault membership.
            if let VaultSelector::Only(allowed) = scope.vaults() {
                if allowed.is_empty() {
                    return Err(HubError::Denied(Denied::NoWriteAccess));
                }
                let vaults_json = vault_ids_json(allowed)?;
                let visible: Option<i64> = sqlx::query_scalar(
                    "SELECT 1 FROM document_space_memberships \
                     WHERE document_id = ? AND space_id IN (SELECT value FROM json_each(?)) \
                     LIMIT 1",
                )
                .bind(&existing_id)
                .bind(vaults_json)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to verify existing document scope: {err}"))
                })?;
                if visible.is_none() {
                    return Err(HubError::Denied(Denied::NoWriteAccess));
                }
            }

            let existing_name: String = row.get("file_name");
            let existing_path: String = row.get("file_path");
            let existing_url: Option<String> = row.get("canonical_url");
            let existing_status: Option<String> = row.get("status");
            let needs_indexing =
                !matches!(existing_status.as_deref(), Some("indexed" | "processing"));
            let mut already_in_vault = true;
            if let Some(ref vault_id) = params.target_vault {
                let linked = sqlx::query(
                    "INSERT OR IGNORE INTO document_space_memberships (document_id, space_id) \
                     VALUES (?, ?)",
                )
                .bind(&existing_id)
                .bind(vault_id)
                .execute(&mut *tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to link existing document to vault: {err}"))
                })?;
                if linked.rows_affected() > 0 {
                    already_in_vault = false;
                    sqlx::query("UPDATE documents SET updated_at = ? WHERE id = ?")
                        .bind(&now)
                        .bind(&existing_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|err| {
                            HubError::Internal(format!(
                                "failed to touch document updated_at on vault link: {err}"
                            ))
                        })?;
                }
            }
            let ref_path = existing_url
                .filter(|url| !url.trim().is_empty())
                .or_else(|| (!existing_path.trim().is_empty()).then(|| existing_path.clone()));
            (
                existing_id,
                existing_name,
                existing_path,
                ref_path,
                already_in_vault,
                needs_indexing,
                false,
            )
        } else {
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
                    HubError::Internal(format!("failed to rollback import retry tx: {err}"))
                })?;
                super::cas_path_guard::cleanup_created_alias(created_alias).await;
                let (alias_path, created) = super::cas_path_guard::materialize_retry_alias(
                    &params.library_path,
                    &format!("hub-{}-r", params.document_id),
                    &params.filename,
                )
                .await?;
                *created_alias = created;
                *effective_path = alias_path;
                continue;
            }

            let file_type = std::path::Path::new(&params.filename)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase);

            sqlx::query(
                "INSERT INTO documents \
                    (id, file_path, file_name, file_type, mime_type, size_bytes, \
                     modified_at, indexed_at, checksum, status, created_at, updated_at, \
                     source_type, canonical_url, owner_conversation_id) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?, ?, ?, NULL)",
            )
            .bind(&params.document_id)
            .bind(effective_path.as_str())
            .bind(&params.filename)
            .bind(file_type.as_deref())
            .bind(params.mime_type.as_deref())
            .bind(size_i64)
            .bind(&now)
            .bind(&now)
            .bind(&params.sha256)
            .bind(&now)
            .bind(&now)
            .bind(source_type)
            .bind(params.source_url.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to insert imported document: {err}"))
            })?;

            if let Some(ref vault_id) = params.target_vault {
                sqlx::query(
                    "INSERT INTO document_space_memberships (document_id, space_id) VALUES (?, ?)",
                )
                .bind(&params.document_id)
                .bind(vault_id)
                .execute(&mut *tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to link imported document to vault: {err}"))
                })?;
            }

            sqlx::query(
                "INSERT INTO document_provenance \
                    (document_id, instance_id, client_id, trust, observed_at) \
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(&params.document_id)
            .bind(params.origin_instance.as_str())
            .bind(params.client_id.as_str())
            .bind(params.trust.as_str())
            .bind(&now)
            .execute(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to insert document provenance: {err}"))
            })?;

            let ref_path = params
                .source_url
                .clone()
                .filter(|url| !url.trim().is_empty())
                .or_else(|| Some(effective_path.clone()));
            (
                params.document_id.clone(),
                params.filename.clone(),
                effective_path.clone(),
                ref_path,
                false,
                true,
                true,
            )
        };

        // Delete the staged-blob row owned by this client inside the same tx so
        // the file is unlinked only when this exact row was consumed.
        let deleted =
            sqlx::query("DELETE FROM hub_staged_blobs WHERE client_id = ? AND sha256 = ?")
                .bind(params.client_id.as_str())
                .bind(&params.sha256)
                .execute(&mut *tx)
                .await
                .map_err(|err| {
                    HubError::Internal(format!("failed to clear staged blob row: {err}"))
                })?;
        let staged_deleted = deleted.rows_affected() > 0;

        tx.commit()
            .await
            .map_err(|err| HubError::Internal(format!("failed to commit import tx: {err}")))?;

        return Ok((
            AdoptDocumentResult {
                document_id: doc_id,
                file_name,
                file_path: persisted_path,
                path_or_url,
                already_existed,
                needs_indexing,
                staged_deleted,
            },
            inserted_new_row,
        ));
    }

    Err(HubError::Internal(
        "failed to resolve non-colliding CAS path for imported document".into(),
    ))
}

/// Checks whether a non-chat document with `sha256` already exists inside
/// `target_vault` and is visible under `scope`.
pub async fn find_existing_document_for_import(
    db: &Database,
    sha256: &str,
    target_vault: Option<&str>,
    scope: &WriteScope,
) -> HubResult<Option<ExistingImportDoc>> {
    match target_vault {
        Some(vault_id) => {
            if let Ok(vid) = VaultId::new(vault_id.to_owned()) {
                if !scope.vaults().contains(&vid) {
                    return Ok(None);
                }
            } else {
                return Ok(None);
            }
        }
        None => {
            if !scope.vaults().is_all() {
                return Ok(None);
            }
        }
    }

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;

    let row = match target_vault {
        Some(vault_id) => {
            sqlx::query(
                "SELECT d.id, d.file_name, d.file_path, d.canonical_url, d.status \
                 FROM documents d \
                 JOIN document_space_memberships m ON m.document_id = d.id \
                 JOIN conversation_spaces s_target ON s_target.id = m.space_id \
                 WHERE d.owner_conversation_id IS NULL \
                   AND d.checksum = ? \
                   AND m.space_id = ? \
                   AND s_target.sensitivity IN ('public', 'personal', 'sensitive') \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM document_space_memberships m_deny \
                       JOIN conversation_spaces s_deny ON s_deny.id = m_deny.space_id \
                       WHERE m_deny.document_id = d.id \
                         AND s_deny.sensitivity NOT IN ('public', 'personal', 'sensitive') \
                   ) \
                 LIMIT 1",
            )
            .bind(sha256)
            .bind(vault_id)
            .fetch_optional(&mut *read)
            .await
        }
        None => {
            sqlx::query(
                "SELECT d.id, d.file_name, d.file_path, d.canonical_url, d.status \
                 FROM documents d \
                 WHERE d.owner_conversation_id IS NULL \
                   AND d.checksum = ? \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM document_space_memberships m_deny \
                       JOIN conversation_spaces s_deny ON s_deny.id = m_deny.space_id \
                       WHERE m_deny.document_id = d.id \
                         AND s_deny.sensitivity NOT IN ('public', 'personal', 'sensitive') \
                   ) \
                   AND ( \
                       EXISTS (SELECT 1 FROM document_space_memberships m_any WHERE m_any.document_id = d.id) \
                       OR COALESCE( \
                           (SELECT default_sensitivity FROM hub_scope_state WHERE id = 1), \
                           'personal' \
                       ) IN ('public', 'personal', 'sensitive') \
                   ) \
                 LIMIT 1",
            )
            .bind(sha256)
            .fetch_optional(&mut *read)
            .await
        }
    }
    .map_err(|err| HubError::Internal(format!("failed to check existing document: {err}")))?;

    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    Ok(row.map(|row| {
        let document_id: String = row.get("id");
        let file_name: String = row.get("file_name");
        let file_path: String = row.get("file_path");
        let url: Option<String> = row.get("canonical_url");
        let status: Option<String> = row.get("status");
        let needs_indexing = !matches!(status.as_deref(), Some("indexed" | "processing"));
        let path_or_url = url
            .filter(|u| !u.trim().is_empty())
            .or_else(|| (!file_path.trim().is_empty()).then(|| file_path.clone()));
        ExistingImportDoc {
            document_id,
            file_name,
            file_path,
            path_or_url,
            needs_indexing,
        }
    }))
}
