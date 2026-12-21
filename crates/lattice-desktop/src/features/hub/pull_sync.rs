//! Resumable, idempotent Hub -> local pull sync and safe permanent disconnect
//! (design §10, P3.5).
//!
//! Guarantees:
//! - Existing local non-chat documents matching `sha256` are deduplicated with
//!   zero network download (vault memberships & provenance reconciled atomically).
//! - New blobs stream into `data_dir/hub_pull_tmp/{sha256}.{uuid}.part` with
//!   RAII `.part` cleanup, SHA-256 verification, and `ContentAddressedStorage`
//!   adoption under a live `BlobLease`.
//! - Memory recall pages commit ledger updates and advance `memory_cursor` in
//!   one SQLite write transaction keyed by `hub_pulled_memories(hub_instance_id, remote_memory_id)`.
//! - Safe disconnect (`role = 'hub', memory_forwarding = 'off'`) happens ONLY
//!   in the same final write transaction that marks both `docs_complete = 1`
//!   and `memories_complete = 1`. Any error preserves cursors and leaves
//!   `role = 'spoke'` untouched.

use crate::features::hub::ingestor::AdoptedDocumentIndexer;
use crate::features::hub::repository::pull_sync_store::{
    self, CommitPulledDocumentParams, PullSyncState, RemoteManifestDoc,
};
use crate::features::hub::repository::spoke_store;
use crate::features::hub::spoke_client::{SpokeError, SpokeHttpClient};
use crate::features::hub::uplink::SpokeTokenProvider;
use crate::infrastructure::storage::file_intents::{FileIntents, FileStore, IntentKind};
use async_trait::async_trait;
use lattice_core::application::ports::ContentAddressedStoragePort;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{
    JobContext, JobHandler, JobKindConfig, JobKindRegistration, JobOutcome, RecoveryPolicy,
};
use lattice_hub::domain::{
    ContentDigest, HubError, HubResult, DEFAULT_MANIFEST_LIMIT, DEFAULT_MAX_BLOB_BYTES,
    DEFAULT_MEMORY_SYNC_LIMIT,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

/// Subdirectory inside `data_dir` holding temporary `.part` files during pull sync.
pub const PULL_TMP_DIR_NAME: &str = "hub_pull_tmp";

/// Durable job kind identifier registered on `JobRuntime`.
pub const HUB_PULL_SYNC_JOB_KIND: &str = "hub.pull_sync";

/// Payload persisted in the `jobs` table for a durable `hub.pull_sync` job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullSyncJobPayload {
    /// Optional explicit hub URL (falls back to `hub_spoke_settings.hub_url`).
    pub hub_url: Option<String>,
    /// When `true`, atomically switches `role = 'hub', memory_forwarding = 'off'`
    /// only after both documents and memories complete.
    pub disconnect: bool,
}

/// Orchestrates resumable, idempotent Hub -> local pull sync.
#[derive(Clone)]
pub struct HubPullSyncService {
    database: Database,
    content_storage: Arc<dyn ContentAddressedStoragePort>,
    pull_tmp_dir: PathBuf,
    max_blob_bytes: u64,
    allow_insecure_http: bool,
    indexer: Option<Arc<dyn AdoptedDocumentIndexer>>,
}

impl HubPullSyncService {
    pub fn new(
        database: Database,
        content_storage: Arc<dyn ContentAddressedStoragePort>,
        data_dir: &Path,
    ) -> Self {
        Self {
            database,
            content_storage,
            pull_tmp_dir: data_dir.join(PULL_TMP_DIR_NAME),
            max_blob_bytes: DEFAULT_MAX_BLOB_BYTES,
            allow_insecure_http: false,
            indexer: None,
        }
    }

    pub fn with_max_blob_bytes(mut self, max_blob_bytes: u64) -> Self {
        self.max_blob_bytes = max_blob_bytes;
        self
    }

    pub fn with_allow_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }

    pub fn with_indexer(mut self, indexer: Arc<dyn AdoptedDocumentIndexer>) -> Self {
        self.indexer = Some(indexer);
        self
    }

    /// Runs (or resumes) a full Hub -> local pull sync pass.
    pub async fn run_pull_sync(
        &self,
        hub_url: Url,
        token: Zeroizing<String>,
        disconnect_on_complete: bool,
    ) -> HubResult<PullSyncState> {
        let client =
            SpokeHttpClient::new_with_options(hub_url.clone(), token, self.allow_insecure_http)
                .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
        let hub_url_str = hub_url.as_str().trim_end_matches('/').to_owned();

        let state = pull_sync_store::begin_or_resume_sync(
            &self.database,
            &hub_url_str,
            disconnect_on_complete,
        )
        .await?;

        let result = self.run_loops(&client, state, disconnect_on_complete).await;
        if let Err(ref err) = result {
            let _ = pull_sync_store::mark_sync_failed(&self.database, &err.to_string()).await;
        }
        result
    }

    async fn run_loops(
        &self,
        client: &SpokeHttpClient,
        mut state: PullSyncState,
        disconnect_on_complete: bool,
    ) -> HubResult<PullSyncState> {
        let mut hub_instance_id = state.hub_instance_id.clone();

        // Phase 1: document manifest + conditional blob downloads.
        while !state.docs_complete {
            let page = client
                .fetch_manifest_page(state.doc_cursor.as_deref(), DEFAULT_MANIFEST_LIMIT)
                .await
                .map_err(map_spoke_to_hub_err)?;

            pull_sync_store::record_hub_instance_id(&self.database, &page.hub_instance_id).await?;
            if let Some(ref prev) = hub_instance_id {
                if prev != &page.hub_instance_id {
                    return Err(HubError::InvalidQuery(format!(
                        "hub instance identity changed mid-sync (expected {prev}, got {})",
                        page.hub_instance_id
                    )));
                }
            } else {
                hub_instance_id = Some(page.hub_instance_id.clone());
            }

            let mut synced_delta: u64 = 0;
            let mut deduped_delta: u64 = 0;
            for doc in page.items {
                if self.reconcile_document(client, doc).await? {
                    synced_delta = synced_delta.saturating_add(1);
                } else {
                    deduped_delta = deduped_delta.saturating_add(1);
                }
            }

            let complete = page.next_cursor.is_none();
            let cursor_to_save = page.next_cursor.as_deref().or(page.watermark.as_deref());
            pull_sync_store::save_doc_progress(
                &self.database,
                cursor_to_save,
                complete,
                synced_delta,
                deduped_delta,
            )
            .await?;

            if let Some(next) = cursor_to_save {
                state.doc_cursor = Some(next.to_owned());
            }
            state.docs_complete = complete;
        }

        // Guarantee we have the hub's stable identity before keying `hub_pulled_memories`.
        let resolved_instance_id = match hub_instance_id {
            Some(id) => id,
            None => {
                let probe = client
                    .fetch_manifest_page(None, 1)
                    .await
                    .map_err(map_spoke_to_hub_err)?;
                pull_sync_store::record_hub_instance_id(&self.database, &probe.hub_instance_id)
                    .await?;
                probe.hub_instance_id
            }
        };

        // Phase 2: tombstone-capable memory sync feed (`GET /v1/sync/memories`).
        // Ledger updates (including explicit `forgotten`/`resolved`/`superseded`
        // tombstones and reactivations) commit atomically with `memory_cursor`.
        let mut last_scope_summary = None;
        while !state.memories_complete {
            let page = client
                .fetch_memory_sync_page(state.memory_cursor.as_deref(), DEFAULT_MEMORY_SYNC_LIMIT)
                .await
                .map_err(map_spoke_to_hub_err)?;
            if page.hub_instance_id != resolved_instance_id {
                return Err(HubError::InvalidQuery(format!(
                    "hub instance identity changed during memory sync (expected {resolved_instance_id}, got {})",
                    page.hub_instance_id
                )));
            }
            let complete = page.next_cursor.is_none();
            let cursor_to_save = page.next_cursor.as_deref().or(page.watermark.as_deref());

            pull_sync_store::reconcile_memory_page(
                &self.database,
                &resolved_instance_id,
                &page.items,
                cursor_to_save,
                complete,
            )
            .await?;

            if let Some(next) = cursor_to_save {
                state.memory_cursor = Some(next.to_owned());
            }
            last_scope_summary = Some(page.scope_summary);
            state.memories_complete = complete;
        }

        if let Some(ref scope_summary) = last_scope_summary {
            pull_sync_store::reconcile_scope_revocations(
                &self.database,
                &resolved_instance_id,
                scope_summary,
            )
            .await?;
        }

        // Phase 3: atomic completion + optional safe disconnect.
        pull_sync_store::complete_sync_and_maybe_disconnect(&self.database, disconnect_on_complete)
            .await
    }

    /// Reconciles one manifest document. Returns `true` when newly downloaded
    /// and inserted, or `false` when deduplicated against an existing local row.
    async fn reconcile_document(
        &self,
        client: &SpokeHttpClient,
        doc: RemoteManifestDoc,
    ) -> HubResult<bool> {
        let digest = ContentDigest::from_str(&doc.sha256)
            .map_err(|err| HubError::InvalidQuery(format!("invalid manifest sha256: {err}")))?;
        let hex = digest.to_hex();

        if let Some((local_id, needs_indexing, primary_local_space)) =
            pull_sync_store::reconcile_existing_document_by_sha(&self.database, &doc).await?
        {
            if needs_indexing {
                if let Some(ref indexer) = self.indexer {
                    if let Ok(Some(library_path)) =
                        self.content_storage.get_path_by_hash(&hex).await
                    {
                        let _ = indexer
                            .queue_indexing(
                                &local_id,
                                &library_path,
                                primary_local_space.as_deref(),
                            )
                            .await;
                    }
                }
            }
            return Ok(false);
        }

        let part_path = self
            .pull_tmp_dir
            .join(format!("{hex}.{}.part", Uuid::new_v4()));
        let _part_guard = TempPartGuard::new(part_path.clone());

        client
            .download_blob_to_file(&digest, &part_path, self.max_blob_bytes)
            .await
            .map_err(map_spoke_to_hub_err)?;

        let intents = FileIntents::new(self.database.clone());
        let intent_id = intents
            .record(FileStore::Library, IntentKind::Import, &hex)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to journal CAS import intent: {err}"))
            })?;

        let imported = self
            .content_storage
            .import_file_named(&part_path, &hex, &doc.filename)
            .await
            .map_err(|err| HubError::Internal(format!("CAS adoption failed during pull: {err}")))?;

        let library_path = imported.path.clone();
        let params = CommitPulledDocumentParams {
            local_document_id: Uuid::new_v4().to_string(),
            library_path: library_path.to_string_lossy().into_owned(),
            doc,
        };

        // Keep `imported.lease` alive until SQLite commits so `LibraryGc` cannot
        // delete the newly adopted blob mid-transaction.
        let (local_id, inserted, primary_local_space) =
            pull_sync_store::commit_pulled_document(&self.database, &params).await?;
        drop(imported.lease);

        if let Err(err) = intents.forget(&[intent_id]).await {
            tracing::warn!(
                intent_id,
                error = %err,
                "Committed pulled document but failed to clear CAS import intent"
            );
        }

        if inserted {
            if let Some(ref indexer) = self.indexer {
                let _ = indexer
                    .queue_indexing(&local_id, &library_path, primary_local_space.as_deref())
                    .await;
            }
        }

        Ok(inserted)
    }
}

/// Durable job handler implementing `hub.pull_sync` on Lattice's `JobRuntime`.
pub struct HubPullSyncJobHandler {
    database: Database,
    service: HubPullSyncService,
    tokens: Arc<dyn SpokeTokenProvider>,
}

impl HubPullSyncJobHandler {
    pub fn new(
        database: Database,
        content_storage: Arc<dyn ContentAddressedStoragePort>,
        data_dir: PathBuf,
        tokens: Arc<dyn SpokeTokenProvider>,
    ) -> Self {
        let service = HubPullSyncService::new(database.clone(), content_storage, &data_dir);
        Self {
            database,
            service,
            tokens,
        }
    }

    pub fn with_indexer(mut self, indexer: Arc<dyn AdoptedDocumentIndexer>) -> Self {
        self.service = self.service.with_indexer(indexer);
        self
    }

    pub fn registration(self: Arc<Self>) -> JobKindRegistration {
        JobKindRegistration {
            kind: HUB_PULL_SYNC_JOB_KIND.to_owned(),
            handler: self,
            config: JobKindConfig::new(RecoveryPolicy::Requeue).exclusive_per_subject(),
        }
    }
}

#[async_trait]
impl JobHandler for HubPullSyncJobHandler {
    async fn run(&self, context: &JobContext) -> Result<JobOutcome> {
        if context.is_cancelled() {
            return Ok(JobOutcome::Stopped);
        }

        let payload: PullSyncJobPayload = serde_json::from_value(context.job().requested.clone())
            .map_err(|err| {
            AppError::InvalidInput(format!("Invalid hub.pull_sync payload: {err}"))
        })?;

        let settings = spoke_store::load_spoke_settings(&self.database).await?;
        let Some(hub_url_raw) = payload.hub_url.as_deref().or(settings.hub_url.as_deref()) else {
            return Ok(JobOutcome::Failed {
                code: "hub_url_missing".to_owned(),
                message: "No hub URL configured for pull sync".to_owned(),
            });
        };
        let hub_url = Url::parse(hub_url_raw)
            .map_err(|err| AppError::InvalidInput(format!("Invalid hub URL: {err}")))?;
        let token = self
            .tokens
            .resolve(settings.credential_ref.as_deref())
            .await?;

        let Some(result) = context
            .until_cancelled(
                self.service
                    .clone()
                    .with_allow_insecure_http(settings.allow_insecure_http)
                    .run_pull_sync(hub_url, token, payload.disconnect),
            )
            .await
        else {
            return Ok(JobOutcome::Stopped);
        };

        match result {
            Ok(state) => Ok(JobOutcome::Completed {
                result_ref: state
                    .hub_instance_id
                    .unwrap_or_else(|| "completed".to_owned()),
                message: format!(
                    "Pull sync completed (docs synced={}, deduped={}; memories synced={}, deduped={}; disconnected={})",
                    state.docs_synced,
                    state.docs_deduped,
                    state.memories_synced,
                    state.memories_deduped,
                    state.disconnect_on_complete
                ),
            }),
            Err(err) => Err(AppError::ServiceNotAvailable(err.to_string())),
        }
    }
}

fn map_spoke_to_hub_err(err: SpokeError) -> HubError {
    match err {
        SpokeError::Unauthorized => HubError::Internal("hub authentication failed (401)".into()),
        SpokeError::Forbidden(msg) => {
            HubError::Internal(format!("hub denied pull sync (403): {msg}"))
        }
        other => HubError::Internal(other.to_string()),
    }
}

/// Removes temporary `.part` download files on completion, error, or cancellation.
struct TempPartGuard {
    path: PathBuf,
}

impl TempPartGuard {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for TempPartGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
