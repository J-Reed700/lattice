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
use crate::features::hub::spoke_client::{
    RemoteMemorySyncScopeSummary, SpokeError, SpokeHttpClient,
};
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
use sha2::{Digest, Sha256};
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
        self.run_pull_sync_classified(hub_url, token, disconnect_on_complete)
            .await
            .map_err(PullSyncError::into_hub_error)
    }

    async fn run_pull_sync_classified(
        &self,
        hub_url: Url,
        token: Zeroizing<String>,
        disconnect_on_complete: bool,
    ) -> std::result::Result<PullSyncState, PullSyncError> {
        let client =
            SpokeHttpClient::new_with_options(hub_url.clone(), token, self.allow_insecure_http)
                .map_err(PullSyncError::Spoke)?;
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
    ) -> std::result::Result<PullSyncState, PullSyncError> {
        // Protocol convergence bound: cap full scope-change rescans per sync
        // invocation so continuous concurrent admin grant edits cannot loop
        // indefinitely while still permitting a start-of-pass reset plus
        // multiple mid-pass rescans.
        const MAX_SCOPE_RESTARTS: u8 = 3;

        let mut hub_instance_id = state.hub_instance_id.clone();
        let mut scope_restarts: u8 = 0;

        let omitted = loop {
            let mut omitted: u64 = 0;
            // Capture the caller's scope snapshot BEFORE Phase 1 runs so any
            // grant change before OR during this sync pass resets cursors cleanly
            // instead of silently saving an end-of-pass fingerprint.
            let start_probe = client
                .fetch_memory_sync_page(state.memory_cursor.as_deref(), 1)
                .await
                .map_err(PullSyncError::Spoke)?;
            pull_sync_store::record_hub_instance_id(&self.database, &start_probe.hub_instance_id)
                .await?;
            if let Some(ref prev) = hub_instance_id {
                if prev != &start_probe.hub_instance_id {
                    return Err(HubError::InvalidQuery(format!(
                        "hub instance identity changed mid-sync (expected {prev}, got {})",
                        start_probe.hub_instance_id
                    ))
                    .into());
                }
            } else {
                hub_instance_id = Some(start_probe.hub_instance_id.clone());
            }

            let start_fp = compute_scope_fingerprint(&start_probe.scope_summary);
            if state.last_scope_fingerprint.as_deref() != Some(start_fp.as_str()) {
                let should_reset = (state.doc_cursor.is_some() || state.memory_cursor.is_some())
                    && scope_restarts < MAX_SCOPE_RESTARTS;
                pull_sync_store::update_scope_fingerprint_and_maybe_reset(
                    &self.database,
                    &start_fp,
                    should_reset,
                )
                .await?;
                state.last_scope_fingerprint = Some(start_fp.clone());
                if should_reset {
                    scope_restarts = scope_restarts.saturating_add(1);
                    state.doc_cursor = None;
                    state.docs_complete = false;
                    state.memory_cursor = None;
                    state.memories_complete = false;
                }
            }

            // Phase 1: document manifest + conditional blob downloads.
            while !state.docs_complete {
                let page = client
                    .fetch_manifest_page(state.doc_cursor.as_deref(), DEFAULT_MANIFEST_LIMIT)
                    .await
                    .map_err(PullSyncError::Spoke)?;

                if let Some(ref next) = page.next_cursor {
                    if state.doc_cursor.as_deref() == Some(next.as_str()) {
                        return Err(HubError::InvalidQuery(
                            "hub document manifest pagination did not advance cursor".into(),
                        )
                        .into());
                    }
                }

                if let Some(ref prev) = hub_instance_id {
                    if prev != &page.hub_instance_id {
                        return Err(HubError::InvalidQuery(format!(
                            "hub instance identity changed mid-sync (expected {prev}, got {})",
                            page.hub_instance_id
                        ))
                        .into());
                    }
                }

                omitted = omitted.saturating_add(page.omitted);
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

            let resolved_instance_id = hub_instance_id
                .clone()
                .unwrap_or_else(|| start_probe.hub_instance_id.clone());

            // Phase 2: tombstone-capable memory sync feed (`GET /v1/sync/memories`).
            // Ledger updates (including explicit `forgotten`/`resolved`/`superseded`
            // tombstones and reactivations) commit atomically with `memory_cursor`.
            let mut last_scope_summary = None;
            while !state.memories_complete {
                let page = client
                    .fetch_memory_sync_page(
                        state.memory_cursor.as_deref(),
                        DEFAULT_MEMORY_SYNC_LIMIT,
                    )
                    .await
                    .map_err(PullSyncError::Spoke)?;
                if page.hub_instance_id != resolved_instance_id {
                    return Err(HubError::InvalidQuery(format!(
                        "hub instance identity changed during memory sync (expected {resolved_instance_id}, got {})",
                        page.hub_instance_id
                    ))
                    .into());
                }
                if let Some(ref next) = page.next_cursor {
                    if state.memory_cursor.as_deref() == Some(next.as_str()) {
                        return Err(HubError::InvalidQuery(
                            "hub memory sync pagination did not advance cursor".into(),
                        )
                        .into());
                    }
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
                omitted = omitted.saturating_add(page.omitted);
                last_scope_summary = Some(page.scope_summary);
                state.memories_complete = complete;
            }

            // When Phase 2 was skipped because `memories_complete` was already
            // true, re-probe scope summary so grant changes during Phase 1 are
            // still detected before completion or disconnect.
            let end_scope_summary = match last_scope_summary {
                Some(summary) => summary,
                None => {
                    let end_probe = client
                        .fetch_memory_sync_page(state.memory_cursor.as_deref(), 1)
                        .await
                        .map_err(PullSyncError::Spoke)?;
                    if end_probe.hub_instance_id != resolved_instance_id {
                        return Err(HubError::InvalidQuery(format!(
                            "hub instance identity changed during scope verification (expected {resolved_instance_id}, got {})",
                            end_probe.hub_instance_id
                        ))
                        .into());
                    }
                    end_probe.scope_summary
                }
            };
            let end_fp = compute_scope_fingerprint(&end_scope_summary);
            if end_fp != start_fp {
                if scope_restarts < MAX_SCOPE_RESTARTS {
                    // Scope changed mid-pass: reset cursors and re-scan so items
                    // exposed mid-pass are never skipped.
                    pull_sync_store::update_scope_fingerprint_and_maybe_reset(
                        &self.database,
                        &end_fp,
                        true,
                    )
                    .await?;
                    state.last_scope_fingerprint = Some(end_fp);
                    scope_restarts = scope_restarts.saturating_add(1);
                    state.doc_cursor = None;
                    state.docs_complete = false;
                    state.memory_cursor = None;
                    state.memories_complete = false;
                    continue;
                }
                pull_sync_store::update_scope_fingerprint_and_maybe_reset(
                    &self.database,
                    &end_fp,
                    true,
                )
                .await?;
                tracing::warn!(
                    restarts = scope_restarts,
                    disconnect_on_complete,
                    "Hub scope kept changing across maximum rescan attempts; aborting pass with reset cursors"
                );
                return Err(PullSyncError::ScopeUnstable {
                    disconnect_on_complete,
                });
            }

            pull_sync_store::reconcile_scope_revocations(
                &self.database,
                &resolved_instance_id,
                &end_scope_summary,
            )
            .await?;
            break omitted;
        };

        // A disconnecting pass reads the feeds from the start, so `omitted` is
        // every damaged row in scope. Disconnecting would leave them behind for
        // good, on a machine that believes it has everything.
        if omitted > 0 {
            if disconnect_on_complete {
                return Err(PullSyncError::Incomplete { omitted });
            }
            tracing::warn!(
                omitted,
                "The hub passed over damaged rows in this pull sync"
            );
        }

        // Phase 3: atomic completion + optional safe disconnect.
        pull_sync_store::complete_sync_and_maybe_disconnect(&self.database, disconnect_on_complete)
            .await
            .map_err(PullSyncError::from)
    }

    /// Reconciles one manifest document. Returns `true` when newly downloaded
    /// and inserted, or `false` when deduplicated against an existing local row.
    async fn reconcile_document(
        &self,
        client: &SpokeHttpClient,
        doc: RemoteManifestDoc,
    ) -> std::result::Result<bool, PullSyncError> {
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
            .map_err(PullSyncError::Spoke)?;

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

        let params = CommitPulledDocumentParams {
            local_document_id: Uuid::new_v4().to_string(),
            library_path: imported.path.to_string_lossy().into_owned(),
            doc,
        };

        // Keep `imported.lease` alive until SQLite commits so `LibraryGc` cannot
        // delete the newly adopted blob mid-transaction.
        let committed = pull_sync_store::commit_pulled_document(&self.database, &params).await?;
        drop(imported.lease);

        if let Err(err) = intents.forget(&[intent_id]).await {
            tracing::warn!(
                intent_id,
                error = %err,
                "Committed pulled document but failed to clear CAS import intent"
            );
        }

        if committed.inserted {
            if let Some(ref indexer) = self.indexer {
                let _ = indexer
                    .queue_indexing(
                        &committed.document_id,
                        std::path::Path::new(&committed.file_path),
                        committed.primary_local_space.as_deref(),
                    )
                    .await;
            }
        }

        Ok(committed.inserted)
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
                    .run_pull_sync_classified(hub_url, token, payload.disconnect),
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
            Err(err) => Err(err.into_job_error()),
        }
    }
}

enum PullSyncError {
    Spoke(SpokeError),
    Hub(HubError),
    /// The hub could not read some rows, so this machine must stay connected.
    Incomplete {
        omitted: u64,
    },
    /// The hub's grant scope kept changing across all rescan passes, so
    /// completing (or disconnecting) could leave newly granted items behind.
    ScopeUnstable {
        disconnect_on_complete: bool,
    },
}

impl From<HubError> for PullSyncError {
    fn from(err: HubError) -> Self {
        Self::Hub(err)
    }
}

impl std::fmt::Display for PullSyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spoke(err) => write!(f, "{err}"),
            Self::Hub(err) => write!(f, "{err}"),
            Self::Incomplete { omitted } => write!(
                f,
                "Still connected to the hub: it holds {omitted} damaged item(s) that could not be \
                 copied here. Everything else was copied. The hub's log names the damaged items."
            ),
            Self::ScopeUnstable {
                disconnect_on_complete: true,
            } => write!(
                f,
                "Still connected to the hub: access scope changed repeatedly during pull sync. \
                 Retry disconnect once hub grants stabilize."
            ),
            Self::ScopeUnstable {
                disconnect_on_complete: false,
            } => write!(
                f,
                "Pull sync stopped because hub access scope changed repeatedly during sync. \
                 Retry once hub grants stabilize."
            ),
        }
    }
}

impl PullSyncError {
    fn into_hub_error(self) -> HubError {
        match self {
            Self::Spoke(SpokeError::Unauthorized) => {
                HubError::Internal("hub authentication failed (401)".into())
            }
            Self::Spoke(SpokeError::Forbidden(msg)) => {
                HubError::Internal(format!("hub denied pull sync (403): {msg}"))
            }
            Self::Spoke(SpokeError::InvalidUrl(msg)) => HubError::InvalidQuery(msg),
            Self::Spoke(SpokeError::InvalidToken) => {
                HubError::InvalidQuery("invalid bearer token header".into())
            }
            Self::Spoke(other) => HubError::Internal(other.to_string()),
            Self::Hub(err) => err,
            incomplete @ (Self::Incomplete { .. } | Self::ScopeUnstable { .. }) => {
                HubError::Internal(incomplete.to_string())
            }
        }
    }

    /// Maps permanent auth/permission/protocol failures to non-retryable
    /// [`AppError`] variants so `JobRuntime` does not retry permanent failures
    /// as transient outages.
    fn into_job_error(self) -> AppError {
        match self {
            Self::Spoke(SpokeError::Unauthorized) => {
                AppError::PermissionDenied("hub authentication failed (401)".into())
            }
            Self::Spoke(SpokeError::Forbidden(msg)) => {
                AppError::PermissionDenied(format!("hub denied pull sync (403): {msg}"))
            }
            Self::Spoke(err) if err.is_transient() => {
                AppError::ServiceNotAvailable(err.to_string())
            }
            Self::Spoke(err) => AppError::InvalidData(err.to_string()),
            Self::Hub(HubError::Denied(denied)) => AppError::PermissionDenied(denied.to_string()),
            Self::Hub(
                err @ (HubError::InvalidQuery(_)
                | HubError::InvalidCursor
                | HubError::DigestMismatch
                | HubError::PayloadTooLarge { .. }
                | HubError::FeatureDisabled),
            ) => AppError::InvalidData(err.to_string()),
            Self::Hub(err) => AppError::ServiceNotAvailable(err.to_string()),
            incomplete @ Self::Incomplete { .. } => AppError::InvalidData(incomplete.to_string()),
            unstable @ Self::ScopeUnstable { .. } => {
                AppError::ServiceNotAvailable(unstable.to_string())
            }
        }
    }
}

/// Deterministic SHA-256 fingerprint of the caller's visible memory/vault scope
/// so any grant expansion, personal-memory toggle, sensitivity lowering, or
/// vault re-grant automatically triggers a full cursor reset.
fn compute_scope_fingerprint(summary: &RemoteMemorySyncScopeSummary) -> String {
    let mut vaults: Vec<&str> = summary
        .accessible_vaults
        .iter()
        .map(String::as_str)
        .collect();
    vaults.sort_unstable();
    vaults.dedup();
    let mut hasher = Sha256::new();
    hasher.update(if summary.include_personal_memory {
        b"1\0"
    } else {
        b"0\0"
    });
    for vault in vaults {
        hasher.update(vault.as_bytes());
        hasher.update(b"\0");
    }
    hex::encode(hasher.finalize())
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
