//! Hub `Ingestor` adapter: adopts staged blobs into `ContentAddressedStorage`
//! under a `BlobLease`, commits document + vault + provenance atomically, and
//! triggers optional background indexing.

use crate::features::hub::blob_staging::FsBlobStaging;
use crate::features::hub::repository::ingest_repo::{self, AdoptDocumentParams};
use crate::features::hub::repository::staging_store;
use crate::infrastructure::storage::file_intents::{FileIntents, FileStore, IntentKind};
use async_trait::async_trait;
use lattice_core::application::ports::ContentAddressedStoragePort;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ClientId, Denied, DocumentRef, HubError, HubResult, ImportReceipt, ImportRequest, InstanceId,
    Trust, VaultId,
};
use lattice_hub::policy::WriteScope;
use lattice_hub::ports::Ingestor;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

/// Optional callback notifying the host to extract/chunk/embed a newly
/// adopted document without coupling `features::hub` to `features::indexing`.
#[async_trait]
pub trait AdoptedDocumentIndexer: Send + Sync {
    async fn queue_indexing(
        &self,
        document_id: &str,
        library_path: &Path,
        target_vault: Option<&str>,
    ) -> bool;
}

/// Adopts staged spoke uploads into Lattice's content-addressed library.
pub struct CasHubIngestor {
    database: Database,
    content_storage: Arc<dyn ContentAddressedStoragePort>,
    staging: FsBlobStaging,
    instance_id: InstanceId,
    indexer: Option<Arc<dyn AdoptedDocumentIndexer>>,
}

impl CasHubIngestor {
    pub fn new(
        database: Database,
        content_storage: Arc<dyn ContentAddressedStoragePort>,
        staging: FsBlobStaging,
        instance_id: InstanceId,
    ) -> Self {
        Self {
            database,
            content_storage,
            staging,
            instance_id,
            indexer: None,
        }
    }

    pub fn with_indexer(mut self, indexer: Arc<dyn AdoptedDocumentIndexer>) -> Self {
        self.indexer = Some(indexer);
        self
    }
}

#[async_trait]
impl Ingestor for CasHubIngestor {
    async fn import(
        &self,
        client: &ClientId,
        scope: &WriteScope,
        req: ImportRequest,
    ) -> HubResult<ImportReceipt> {
        // Defense in depth: verify target vault falls inside the permitted write scope.
        // Scoped (`Only(...)`) spokes must specify an explicit granted target vault so
        // they cannot inject unfiled documents outside their grant.
        match req.meta.target_vault {
            Some(ref vault) => {
                if !scope.vaults().contains(vault) {
                    return Err(HubError::Denied(Denied::ForbiddenVault(vault.clone())));
                }
            }
            None => {
                if !scope.vaults().is_all() {
                    return Err(HubError::Denied(Denied::NoWriteAccess));
                }
            }
        }

        let hex = req.blob.to_hex();
        let target_vault_str = req.meta.target_vault.as_ref().map(VaultId::as_str);
        let staged_path = self.staging.staged_path(client, &hex);
        let staged_size = staging_store::staged_blob_size(&self.database, &hex, client).await?;

        let intents = FileIntents::new(self.database.clone());
        let (library_path, size_bytes, lease, from_staging, import_intent_id) =
            if let (Some(size), true) = (staged_size, staged_path.is_file()) {
                let intent_id = intents
                    .record(FileStore::Library, IntentKind::Import, &hex)
                    .await
                    .map_err(|err| {
                        HubError::Internal(format!("failed to journal CAS import intent: {err}"))
                    })?;
                let imported = self
                    .content_storage
                    .import_file_named(&staged_path, &hex, req.meta.filename.as_str())
                    .await
                    .map_err(|err| HubError::Internal(format!("CAS adoption failed: {err}")))?;
                (
                    imported.path,
                    size,
                    Some(imported.lease),
                    true,
                    Some(intent_id),
                )
            } else {
                // Allow idempotent `import` after a deduplicated `HEAD` (200)
                // strictly when this client can already see the blob in its
                // `write_vaults`.
                let Some(doc_size_bytes) =
                    staging_store::find_doc_blob_in_write_vaults(&self.database, &hex, scope)
                        .await?
                else {
                    return Err(HubError::BlobNotFound);
                };
                if let Some((existing_path, existing_lease)) = self
                    .content_storage
                    .lease_existing_by_hash(&hex)
                    .await
                    .map_err(|err| HubError::Internal(format!("CAS lookup failed: {err}")))?
                {
                    (
                        existing_path,
                        doc_size_bytes,
                        Some(existing_lease),
                        false,
                        None,
                    )
                } else {
                    let Some(existing) = ingest_repo::find_existing_document_for_import(
                        &self.database,
                        &hex,
                        target_vault_str,
                        scope,
                    )
                    .await?
                    else {
                        return Err(HubError::BlobNotFound);
                    };
                    let indexing_queued = match (existing.needs_indexing, &self.indexer) {
                        (true, Some(indexer)) if !existing.file_path.trim().is_empty() => {
                            indexer
                                .queue_indexing(
                                    &existing.document_id,
                                    Path::new(&existing.file_path),
                                    target_vault_str,
                                )
                                .await
                        }
                        _ => false,
                    };
                    return Ok(ImportReceipt {
                        document: DocumentRef {
                            id: existing.document_id,
                            title: existing.file_name,
                            path_or_url: existing.path_or_url,
                        },
                        vault: req.meta.target_vault,
                        already_existed: true,
                        indexing_queued,
                    });
                }
            };

        // Never trust client-supplied provenance: always stamp this hub's own
        // `instance_id`, and downgrade web-sourced imports to `Trust::Untrusted`.
        let trust = if req
            .meta
            .source_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
        {
            Trust::Untrusted
        } else {
            Trust::Client
        };
        let params = AdoptDocumentParams {
            document_id: Uuid::new_v4().to_string(),
            sha256: hex.clone(),
            library_path: library_path.to_string_lossy().into_owned(),
            filename: req.meta.filename.as_str().to_owned(),
            mime_type: req.meta.mime_type.clone(),
            size_bytes,
            source_url: req.meta.source_url.clone(),
            target_vault: target_vault_str.map(str::to_owned),
            origin_instance: self.instance_id.clone(),
            client_id: client.clone(),
            trust,
        };

        // `lease` stays alive until `adopt_document_tx` commits, preventing
        // `LibraryGc` from removing the adopted blob mid-transaction.
        let adopted = ingest_repo::adopt_document_tx(&self.database, &params, scope).await?;
        drop(lease);

        if let Some(intent_id) = import_intent_id {
            if let Err(err) = intents.forget(&[intent_id]).await {
                tracing::warn!(
                    intent_id,
                    error = %err,
                    "Adopted hub document but failed to clear CAS import intent"
                );
            }
        }

        // Unlink only when this transaction actually deleted this client's row.
        if from_staging && adopted.staged_deleted {
            if let Err(err) = tokio::fs::remove_file(&staged_path).await {
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(
                        path = %staged_path.display(),
                        error = %err,
                        "Adopted staged blob but failed to unlink staging file"
                    );
                }
            }
        }

        let indexing_queued = match (
            !adopted.already_existed || adopted.needs_indexing,
            &self.indexer,
        ) {
            (true, Some(indexer)) => {
                indexer
                    .queue_indexing(
                        &adopted.document_id,
                        Path::new(&adopted.file_path),
                        target_vault_str,
                    )
                    .await
            }
            _ => false,
        };

        Ok(ImportReceipt {
            document: DocumentRef {
                id: adopted.document_id,
                title: req.meta.title.unwrap_or(adopted.file_name),
                path_or_url: adopted.path_or_url,
            },
            vault: req.meta.target_vault,
            already_existed: adopted.already_existed,
            indexing_queued,
        })
    }
}
