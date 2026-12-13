//! `SyncService` — orchestrates E2EE multi-device sync over `SyncCrypto`,
//! `SyncTransport`, `SyncStateStore`, and `CredentialsPort`.
//!
//! Secrets (bearer token and E2EE passphrase) are read on demand from
//! `CredentialsPort` into `Zeroizing<String>` buffers and are never written to
//! SQLite or emitted to logs.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use tokio::sync::Mutex;
use uuid::Uuid;
use zeroize::Zeroizing;

use lattice_core::application::ports::CredentialsPort;
use lattice_core::application::services::credentials::CredentialKey;
use lattice_core::shared::error::{AppError, Result};

use super::crypto::sha256_hex;
use super::repository::workspace_note_digest;
use super::transport::{normalize_server_url, validate_bearer_token};
use super::types::{
    AckRequest, ConflictInfo, ConflictResolution, ConflictStatus, NewOutboxOp, PullChangesRequest,
    PushChange, PushChangesRequest, RegisterDeviceRequest, RemoteSyncStatusResponse,
    ResolveConflictRequest, SyncAction, SyncConfigRecord, SyncConflictRecord, SyncCrypto,
    SyncDocumentRecord, SyncPlaintextPayload, SyncRunSummary, SyncStateStore, SyncTransport,
    DEFAULT_PULL_PAGE_SIZE, MAX_PULL_PAGES_PER_SYNC, MAX_PUSH_BATCH_SIZE,
};

const MIN_PASSPHRASE_LEN: usize = 8;

/// Input to configure or update the local device's sync connection.
#[derive(Clone)]
pub struct ConfigureSyncInput {
    pub server_url: String,
    pub device_name: String,
    pub bearer_token: Option<String>,
    pub passphrase: Option<String>,
}

impl std::fmt::Debug for ConfigureSyncInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigureSyncInput")
            .field("server_url", &self.server_url)
            .field("device_name", &self.device_name)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "passphrase",
                &self.passphrase.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// Consolidated status snapshot returned to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatusSnapshot {
    pub configured: bool,
    pub registered: bool,
    pub server_url: Option<String>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub has_bearer_token: bool,
    pub has_passphrase: bool,
    pub registered_at: Option<String>,
    pub last_synced_at: Option<String>,
    pub last_acked_seq: i64,
    pub server_high_watermark_seq: i64,
    pub pending_outbox_count: i64,
    pub pending_conflicts_count: i64,
    pub synced_documents_count: i64,
    pub last_error: Option<String>,
    pub remote_reachable: Option<bool>,
}

/// Orchestrator for client-side E2EE multi-device sync.
pub struct SyncService {
    crypto: Arc<dyn SyncCrypto>,
    transport: Arc<dyn SyncTransport>,
    store: Arc<dyn SyncStateStore>,
    credentials: Arc<dyn CredentialsPort>,
    sync_lock: Mutex<()>,
}

impl SyncService {
    pub fn new(
        crypto: Arc<dyn SyncCrypto>,
        transport: Arc<dyn SyncTransport>,
        store: Arc<dyn SyncStateStore>,
        credentials: Arc<dyn CredentialsPort>,
    ) -> Self {
        Self {
            crypto,
            transport,
            store,
            credentials,
            sync_lock: Mutex::new(()),
        }
    }

    /// Save sync server URL, device name, bearer token, and E2EE passphrase.
    ///
    /// On subsequent updates, `bearer_token` or `passphrase` may be `None` to
    /// keep the already-stored keyring secret intact.
    pub async fn configure(&self, input: ConfigureSyncInput) -> Result<SyncStatusSnapshot> {
        let _guard = self.sync_lock.lock().await;

        let server_url = normalize_server_url(&input.server_url)?;
        let device_name = input.device_name.trim().to_string();
        if device_name.is_empty() {
            return Err(AppError::InvalidInput(
                "Device name cannot be empty".to_string(),
            ));
        }

        let new_token = input
            .bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let new_passphrase = input
            .passphrase
            .as_deref()
            .filter(|value| !value.is_empty());

        if let Some(token) = new_token {
            validate_bearer_token(token)?;
        } else if !self
            .credentials
            .has_api_key(CredentialKey::SyncBearerToken.as_str())
            .await?
        {
            return Err(AppError::InvalidInput(
                "Bearer token is required to configure sync".to_string(),
            ));
        }

        if let Some(passphrase) = new_passphrase {
            if passphrase.chars().count() < MIN_PASSPHRASE_LEN {
                return Err(AppError::InvalidInput(format!(
                    "E2EE passphrase must be at least {MIN_PASSPHRASE_LEN} characters long"
                )));
            }
        } else if !self
            .credentials
            .has_api_key(CredentialKey::SyncPassphrase.as_str())
            .await?
        {
            return Err(AppError::InvalidInput(
                "E2EE passphrase is required to configure sync".to_string(),
            ));
        }

        if let Some(token) = new_token {
            self.credentials
                .set_api_key(CredentialKey::SyncBearerToken.as_str(), token)
                .await?;
        }
        if let Some(passphrase) = new_passphrase {
            self.credentials
                .set_api_key(CredentialKey::SyncPassphrase.as_str(), passphrase)
                .await?;
            self.crypto.clear_cache();
        }

        let existing = self.store.load_config().await?;
        let config = match existing {
            Some(prev) if prev.server_url == server_url => SyncConfigRecord {
                server_url,
                device_id: prev.device_id,
                device_name,
                key_salt_b64: prev.key_salt_b64,
                registered_at: prev.registered_at,
                last_acked_seq: prev.last_acked_seq,
                server_high_watermark_seq: prev.server_high_watermark_seq,
                last_synced_at: prev.last_synced_at,
                last_error: None,
            },
            Some(prev) => SyncConfigRecord {
                server_url,
                device_id: prev.device_id,
                device_name,
                key_salt_b64: prev.key_salt_b64,
                registered_at: None,
                last_acked_seq: 0,
                server_high_watermark_seq: 0,
                last_synced_at: None,
                last_error: None,
            },
            None => SyncConfigRecord {
                server_url,
                device_id: Uuid::new_v4(),
                device_name,
                key_salt_b64: self.crypto.generate_kdf_salt_b64(),
                registered_at: None,
                last_acked_seq: 0,
                server_high_watermark_seq: 0,
                last_synced_at: None,
                last_error: None,
            },
        };

        self.store.save_config(&config).await?;
        self.build_status_snapshot(false).await
    }

    /// Register (or refresh) this device with the configured `lattice-sync` server.
    pub async fn register_device(&self) -> Result<SyncStatusSnapshot> {
        let _guard = self.sync_lock.lock().await;
        let config = self.require_config().await?;
        let token = self.require_bearer_token().await?;

        let response = self
            .transport
            .register_device(
                &config.server_url,
                token.as_str(),
                &RegisterDeviceRequest {
                    device_id: config.device_id,
                    device_name: config.device_name.clone(),
                },
            )
            .await;

        match response {
            Ok(device) => {
                self.store
                    .mark_registered(&device.created_at.to_rfc3339())
                    .await?;
                self.build_status_snapshot(false).await
            }
            Err(err) => {
                let _ = self.store.record_error(&err.to_string()).await;
                Err(err)
            }
        }
    }

    /// Execute one full end-to-end encrypted sync cycle:
    /// register (if needed) -> capture local note changes -> push (batched <= 1000)
    /// -> pull (cursor paginated) -> decrypt & apply -> ack.
    pub async fn sync_now(&self) -> Result<SyncRunSummary> {
        let _guard = self.sync_lock.lock().await;
        let result = self.run_sync_cycle().await;
        if let Err(ref err) = result {
            let _ = self.store.record_error(&err.to_string()).await;
        }
        result
    }

    async fn run_sync_cycle(&self) -> Result<SyncRunSummary> {
        let mut config = self.require_config().await?;
        let token = self.require_bearer_token().await?;
        let passphrase = self.require_passphrase().await?;

        // 1. Ensure device is registered on the server.
        if config.registered_at.is_none() {
            let device = self
                .transport
                .register_device(
                    &config.server_url,
                    token.as_str(),
                    &RegisterDeviceRequest {
                        device_id: config.device_id,
                        device_name: config.device_name.clone(),
                    },
                )
                .await?;
            let registered_at = device.created_at.to_rfc3339();
            self.store.mark_registered(&registered_at).await?;
            config.registered_at = Some(registered_at);
        }

        // 2. Capture any local edits from `daily_notes_workspace` into `sync_outbox`.
        let _ = self.store.capture_workspace_note_changes().await?;

        let mut pushed_count = 0usize;
        let mut conflicts_detected = 0usize;
        let mut high_watermark_seq = config.server_high_watermark_seq;

        // 3. Push outbox in batches strictly bounded by MAX_PUSH_BATCH_SIZE (1000).
        loop {
            let batch = self.store.list_outbox(MAX_PUSH_BATCH_SIZE).await?;
            if batch.is_empty() {
                break;
            }

            let mut wire_changes = Vec::with_capacity(batch.len());
            for op in &batch {
                let (encrypted_content, content_hash) = match op.action {
                    SyncAction::Delete => (None, None),
                    SyncAction::Create | SyncAction::Update => {
                        let payload = SyncPlaintextPayload {
                            path: op.path.clone(),
                            title: op.title.clone(),
                            content: op.content.clone().unwrap_or_default(),
                            updated_at: Utc::now(),
                        };
                        let envelope = self.crypto.encrypt(
                            passphrase.as_str(),
                            &config.key_salt_b64,
                            &payload,
                        )?;
                        let hash = sha256_hex(&envelope);
                        (Some(envelope), Some(hash))
                    }
                };

                // Title is sealed inside the encrypted envelope and NEVER sent in plaintext.
                wire_changes.push(PushChange {
                    client_op_id: op.client_op_id,
                    action: op.action,
                    path: op.path.clone(),
                    title: None,
                    content: encrypted_content,
                    content_hash,
                    base_version: op.base_version,
                });
            }

            let push_resp = self
                .transport
                .push_changes(
                    &config.server_url,
                    token.as_str(),
                    &PushChangesRequest {
                        device_id: config.device_id,
                        changes: wire_changes,
                    },
                )
                .await?;

            high_watermark_seq = high_watermark_seq.max(push_resp.high_watermark_seq);

            let mut accepted_counts: HashMap<String, usize> = HashMap::new();
            for path in &push_resp.accepted_paths {
                *accepted_counts.entry(path.clone()).or_insert(0) += 1;
            }

            let mut conflicts_by_path: HashMap<String, Vec<ConflictInfo>> = HashMap::new();
            for conflict in push_resp.conflicts {
                conflicts_by_path
                    .entry(conflict.path.clone())
                    .or_default()
                    .push(conflict);
            }

            let now = Utc::now().to_rfc3339();
            let mut processed_ids = Vec::with_capacity(batch.len());

            for op in &batch {
                let is_accepted = accepted_counts
                    .get_mut(&op.path)
                    .map(|count| {
                        if *count > 0 {
                            *count -= 1;
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);

                if is_accepted {
                    pushed_count += 1;
                    processed_ids.push(op.id);

                    let existing = self.store.get_document(&op.path).await?;
                    let next_version = op
                        .base_version
                        .or_else(|| existing.as_ref().map(|d| d.version))
                        .unwrap_or(0)
                        + 1;
                    let (title, content, content_hash, deleted) = match op.action {
                        SyncAction::Delete => (None, None, None, true),
                        SyncAction::Create | SyncAction::Update => {
                            let t = op.title.clone();
                            let c = op.content.clone().unwrap_or_default();
                            let digest = workspace_note_digest(t.as_deref().unwrap_or(""), &c);
                            (t, Some(c), Some(digest), false)
                        }
                    };
                    self.store
                        .upsert_document(&SyncDocumentRecord {
                            path: op.path.clone(),
                            title,
                            content,
                            content_hash,
                            version: next_version,
                            deleted,
                            updated_at: now.clone(),
                        })
                        .await?;
                } else if let Some(conflict_list) = conflicts_by_path.get_mut(&op.path) {
                    if let Some(conflict) = conflict_list.pop() {
                        conflicts_detected += 1;
                        processed_ids.push(op.id);
                        let remote_doc = self.store.get_document(&op.path).await?;
                        self.store
                            .upsert_conflict(&SyncConflictRecord {
                                id: conflict.id,
                                path: conflict.path,
                                server_version: conflict.server_version,
                                incoming_base_version: conflict.incoming_base_version,
                                status: conflict.status,
                                local_title: op.title.clone(),
                                local_content: op.content.clone(),
                                remote_title: remote_doc.as_ref().and_then(|d| d.title.clone()),
                                remote_content: remote_doc.as_ref().and_then(|d| d.content.clone()),
                                created_at: conflict.created_at.to_rfc3339(),
                                resolved_at: conflict.resolved_at.map(|ts| ts.to_rfc3339()),
                            })
                            .await?;
                    }
                }
            }

            // Persist any additional conflicts not matched to a specific op.
            for (_, remaining) in conflicts_by_path {
                for conflict in remaining {
                    conflicts_detected += 1;
                    let remote_doc = self.store.get_document(&conflict.path).await?;
                    self.store
                        .upsert_conflict(&SyncConflictRecord {
                            id: conflict.id,
                            path: conflict.path,
                            server_version: conflict.server_version,
                            incoming_base_version: conflict.incoming_base_version,
                            status: conflict.status,
                            local_title: None,
                            local_content: None,
                            remote_title: remote_doc.as_ref().and_then(|d| d.title.clone()),
                            remote_content: remote_doc.as_ref().and_then(|d| d.content.clone()),
                            created_at: conflict.created_at.to_rfc3339(),
                            resolved_at: conflict.resolved_at.map(|ts| ts.to_rfc3339()),
                        })
                        .await?;
                }
            }

            self.store.delete_outbox_ids(&processed_ids).await?;

            if processed_ids.is_empty() || batch.len() < MAX_PUSH_BATCH_SIZE {
                break;
            }
        }

        // 4. Pull remote changes paginated by sequence cursor.
        let mut cursor = config.last_acked_seq;
        let mut pulled_count = 0usize;
        let mut decrypted_remote_by_path: HashMap<String, (Option<String>, Option<String>)> =
            HashMap::new();

        for _ in 0..MAX_PULL_PAGES_PER_SYNC {
            let pull_resp = self
                .transport
                .pull_changes(
                    &config.server_url,
                    token.as_str(),
                    &PullChangesRequest {
                        device_id: config.device_id,
                        since_seq: Some(cursor),
                        limit: Some(DEFAULT_PULL_PAGE_SIZE),
                    },
                )
                .await?;

            let page_len = pull_resp.changes.len();
            high_watermark_seq = high_watermark_seq.max(pull_resp.next_seq);

            for change in pull_resp.changes {
                let applied_version = change.applied_version.unwrap_or(1);
                let updated_at = change.created_at.to_rfc3339();

                match change.action {
                    SyncAction::Delete => {
                        self.store
                            .upsert_document(&SyncDocumentRecord {
                                path: change.path.clone(),
                                title: None,
                                content: None,
                                content_hash: None,
                                version: applied_version,
                                deleted: true,
                                updated_at,
                            })
                            .await?;
                        self.store
                            .apply_workspace_note_change(
                                &change.path,
                                SyncAction::Delete,
                                None,
                                None,
                            )
                            .await?;
                        decrypted_remote_by_path.insert(change.path, (None, None));
                        pulled_count += 1;
                    }
                    SyncAction::Create | SyncAction::Update => {
                        let envelope = change.content.as_deref().ok_or_else(|| {
                            AppError::InvalidData(format!(
                                "Pulled change seq {} for `{}` is missing encrypted content",
                                change.seq, change.path
                            ))
                        })?;
                        let decrypted =
                            self.crypto
                                .decrypt(passphrase.as_str(), &change.path, envelope)?;
                        let digest = workspace_note_digest(
                            decrypted.title.as_deref().unwrap_or(""),
                            &decrypted.content,
                        );
                        self.store
                            .upsert_document(&SyncDocumentRecord {
                                path: change.path.clone(),
                                title: decrypted.title.clone(),
                                content: Some(decrypted.content.clone()),
                                content_hash: Some(digest),
                                version: applied_version,
                                deleted: false,
                                updated_at,
                            })
                            .await?;
                        self.store
                            .apply_workspace_note_change(
                                &change.path,
                                change.action,
                                decrypted.title.as_deref(),
                                Some(&decrypted.content),
                            )
                            .await?;
                        decrypted_remote_by_path
                            .insert(change.path, (decrypted.title, Some(decrypted.content)));
                        pulled_count += 1;
                    }
                }
            }

            for conflict in pull_resp.conflicts {
                let (remote_title, remote_content) =
                    if let Some(remote) = decrypted_remote_by_path.get(&conflict.path) {
                        remote.clone()
                    } else if let Some(doc) = self.store.get_document(&conflict.path).await? {
                        (doc.title, doc.content)
                    } else {
                        (None, None)
                    };
                self.store
                    .upsert_conflict(&SyncConflictRecord {
                        id: conflict.id,
                        path: conflict.path,
                        server_version: conflict.server_version,
                        incoming_base_version: conflict.incoming_base_version,
                        status: conflict.status,
                        local_title: None,
                        local_content: None,
                        remote_title,
                        remote_content,
                        created_at: conflict.created_at.to_rfc3339(),
                        resolved_at: conflict.resolved_at.map(|ts| ts.to_rfc3339()),
                    })
                    .await?;
            }

            let prev_cursor = cursor;
            cursor = cursor.max(pull_resp.next_seq);

            if page_len < usize::try_from(DEFAULT_PULL_PAGE_SIZE).unwrap_or(200)
                || cursor <= prev_cursor
            {
                break;
            }
        }

        // 5. Acknowledge checkpoint if sequence cursor advanced.
        let mut final_acked_seq = config.last_acked_seq;
        if cursor > config.last_acked_seq {
            let ack = self
                .transport
                .ack_checkpoint(
                    &config.server_url,
                    token.as_str(),
                    &AckRequest {
                        device_id: config.device_id,
                        ack_seq: cursor,
                    },
                )
                .await?;
            final_acked_seq = ack.last_acked_seq.max(cursor);
        }

        let synced_at = Utc::now().to_rfc3339();
        self.store
            .update_sync_progress(final_acked_seq, high_watermark_seq, Some(&synced_at), None)
            .await?;

        Ok(SyncRunSummary {
            pushed_count,
            pulled_count,
            conflicts_detected,
            last_acked_seq: final_acked_seq,
            server_high_watermark_seq: high_watermark_seq,
            synced_at,
        })
    }

    /// Return current local sync status, optionally querying the server for live metrics.
    pub async fn get_status(&self, query_remote: bool) -> Result<SyncStatusSnapshot> {
        self.build_status_snapshot(query_remote).await
    }

    /// List locally tracked conflicts (pending only by default).
    pub async fn list_conflicts(&self, include_resolved: bool) -> Result<Vec<SyncConflictRecord>> {
        self.store.list_conflicts(include_resolved).await
    }

    /// Resolve a pending conflict on the sync server and converge local state.
    pub async fn resolve_conflict(
        &self,
        conflict_id: i64,
        resolution: ConflictResolution,
        merged_title: Option<String>,
        merged_content: Option<String>,
    ) -> Result<SyncConflictRecord> {
        let _guard = self.sync_lock.lock().await;
        if conflict_id <= 0 {
            return Err(AppError::InvalidInput(
                "conflict_id must be positive".to_string(),
            ));
        }

        let config = self.require_config().await?;
        let token = self.require_bearer_token().await?;
        let passphrase = self.require_passphrase().await?;

        let conflict =
            self.store.get_conflict(conflict_id).await?.ok_or_else(|| {
                AppError::NotFound(format!("Sync conflict {conflict_id} not found"))
            })?;

        if conflict.status != ConflictStatus::Pending {
            return Err(AppError::InvalidInput(format!(
                "Sync conflict {conflict_id} is already resolved"
            )));
        }

        let (wire_merged_content, winning_title, winning_content, enqueue_push) = match resolution {
            ConflictResolution::ResolvedLocal => {
                let local_title = conflict.local_title.clone();
                let local_content = conflict.local_content.clone();
                (None, local_title, local_content, true)
            }
            ConflictResolution::ResolvedRemote => (
                None,
                conflict.remote_title.clone(),
                conflict.remote_content.clone(),
                false,
            ),
            ConflictResolution::ResolvedMerge => {
                let body = merged_content
                    .as_deref()
                    .map(str::to_string)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        AppError::InvalidInput(
                            "Merged content is required when resolving with merge".to_string(),
                        )
                    })?;
                let title = merged_title
                    .or_else(|| conflict.local_title.clone())
                    .or_else(|| conflict.remote_title.clone());
                let payload = SyncPlaintextPayload {
                    path: conflict.path.clone(),
                    title: title.clone(),
                    content: body.clone(),
                    updated_at: Utc::now(),
                };
                let envelope =
                    self.crypto
                        .encrypt(passphrase.as_str(), &config.key_salt_b64, &payload)?;
                (Some(envelope), title, Some(body), true)
            }
        };

        self.transport
            .resolve_conflict(
                &config.server_url,
                token.as_str(),
                &ResolveConflictRequest {
                    device_id: config.device_id,
                    conflict_id,
                    resolution,
                    merged_content: wire_merged_content,
                },
            )
            .await?;

        let now = Utc::now().to_rfc3339();
        let next_status = resolution.as_conflict_status();

        // Converge local document & outbox cleanly after server accepts resolution.
        self.store.delete_outbox_for_path(&conflict.path).await?;
        if let Some(body) = winning_content {
            let digest = workspace_note_digest(winning_title.as_deref().unwrap_or(""), &body);
            let target_version = conflict.server_version.unwrap_or(0);
            self.store
                .upsert_document(&SyncDocumentRecord {
                    path: conflict.path.clone(),
                    title: winning_title.clone(),
                    content: Some(body.clone()),
                    content_hash: Some(digest),
                    version: target_version,
                    deleted: false,
                    updated_at: now.clone(),
                })
                .await?;
            self.store
                .apply_workspace_note_change(
                    &conflict.path,
                    SyncAction::Update,
                    winning_title.as_deref(),
                    Some(&body),
                )
                .await?;
            if enqueue_push {
                self.store
                    .enqueue_outbox(&NewOutboxOp {
                        client_op_id: Uuid::new_v4(),
                        action: SyncAction::Update,
                        path: conflict.path.clone(),
                        title: winning_title,
                        content: Some(body),
                        base_version: conflict.server_version,
                    })
                    .await?;
            }
        }

        self.store
            .mark_conflict_resolved(conflict_id, next_status, &now)
            .await?;

        self.store
            .get_conflict(conflict_id)
            .await?
            .ok_or_else(|| AppError::internal("Resolved conflict disappeared"))
    }

    /// Disconnect from the sync server, deleting stored secrets and local sync state.
    pub async fn disconnect(&self) -> Result<SyncStatusSnapshot> {
        let _guard = self.sync_lock.lock().await;
        let _ = self
            .credentials
            .delete_api_key(CredentialKey::SyncBearerToken.as_str())
            .await;
        let _ = self
            .credentials
            .delete_api_key(CredentialKey::SyncPassphrase.as_str())
            .await;
        self.crypto.clear_cache();
        self.store.clear_all().await?;
        self.build_status_snapshot(false).await
    }

    /// Enqueue a local document operation directly (primarily for programmatic callers and tests).
    pub async fn enqueue_change(&self, op: NewOutboxOp) -> Result<()> {
        self.store.enqueue_outbox(&op).await?;
        Ok(())
    }

    async fn require_config(&self) -> Result<SyncConfigRecord> {
        self.store.load_config().await?.ok_or_else(|| {
            AppError::InvalidConfig(
                "Sync is not configured yet. Configure a sync server URL, token, and passphrase first."
                    .to_string(),
            )
        })
    }

    async fn require_bearer_token(&self) -> Result<Zeroizing<String>> {
        let token = self
            .credentials
            .get_api_key(CredentialKey::SyncBearerToken.as_str())
            .await?
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| {
                AppError::InvalidConfig(
                    "Sync bearer token is missing from secure storage".to_string(),
                )
            })?;
        Ok(Zeroizing::new(token))
    }

    async fn require_passphrase(&self) -> Result<Zeroizing<String>> {
        let passphrase = self
            .credentials
            .get_api_key(CredentialKey::SyncPassphrase.as_str())
            .await?
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                AppError::InvalidConfig(
                    "Sync E2EE passphrase is missing from secure storage".to_string(),
                )
            })?;
        Ok(Zeroizing::new(passphrase))
    }

    async fn build_status_snapshot(&self, query_remote: bool) -> Result<SyncStatusSnapshot> {
        let config = self.store.load_config().await?;
        let has_bearer_token = self
            .credentials
            .has_api_key(CredentialKey::SyncBearerToken.as_str())
            .await
            .unwrap_or(false);
        let has_passphrase = self
            .credentials
            .has_api_key(CredentialKey::SyncPassphrase.as_str())
            .await
            .unwrap_or(false);
        let pending_outbox_count = self.store.count_outbox().await?;
        let mut pending_conflicts_count = self.store.count_pending_conflicts().await?;
        let mut synced_documents_count = self.store.count_synced_documents().await?;

        let Some(cfg) = config else {
            return Ok(SyncStatusSnapshot {
                configured: false,
                registered: false,
                server_url: None,
                device_id: None,
                device_name: None,
                has_bearer_token,
                has_passphrase,
                registered_at: None,
                last_synced_at: None,
                last_acked_seq: 0,
                server_high_watermark_seq: 0,
                pending_outbox_count,
                pending_conflicts_count,
                synced_documents_count,
                last_error: None,
                remote_reachable: None,
            });
        };

        let mut last_acked_seq = cfg.last_acked_seq;
        let mut server_high_watermark_seq = cfg.server_high_watermark_seq;
        let mut remote_reachable = None;

        if query_remote {
            let health_ok = self.transport.healthz(&cfg.server_url).await.is_ok();
            remote_reachable = Some(health_ok);
            if health_ok && cfg.registered_at.is_some() {
                if let Ok(token) = self.require_bearer_token().await {
                    if let Ok(remote) = self
                        .transport
                        .get_status(&cfg.server_url, token.as_str(), cfg.device_id)
                        .await
                    {
                        apply_remote_status(
                            &remote,
                            &mut last_acked_seq,
                            &mut server_high_watermark_seq,
                            &mut pending_conflicts_count,
                            &mut synced_documents_count,
                        );
                    }
                }
            }
        }

        Ok(SyncStatusSnapshot {
            configured: has_bearer_token && has_passphrase,
            registered: cfg.registered_at.is_some(),
            server_url: Some(cfg.server_url),
            device_id: Some(cfg.device_id.to_string()),
            device_name: Some(cfg.device_name),
            has_bearer_token,
            has_passphrase,
            registered_at: cfg.registered_at,
            last_synced_at: cfg.last_synced_at,
            last_acked_seq,
            server_high_watermark_seq,
            pending_outbox_count,
            pending_conflicts_count,
            synced_documents_count,
            last_error: cfg.last_error,
            remote_reachable,
        })
    }
}

fn apply_remote_status(
    remote: &RemoteSyncStatusResponse,
    last_acked_seq: &mut i64,
    server_high_watermark_seq: &mut i64,
    pending_conflicts_count: &mut i64,
    synced_documents_count: &mut i64,
) {
    *last_acked_seq = (*last_acked_seq).max(remote.last_acked_seq);
    *server_high_watermark_seq = (*server_high_watermark_seq).max(remote.server_high_watermark_seq);
    *pending_conflicts_count = (*pending_conflicts_count).max(remote.pending_conflicts);
    *synced_documents_count = (*synced_documents_count).max(remote.synced_documents);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
#[path = "service_tests.rs"]
mod tests;
