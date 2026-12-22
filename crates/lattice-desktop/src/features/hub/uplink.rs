//! Durable `hub.uplink` job handler and enqueue service on `JobRuntime`.

use crate::features::hub::repository::spoke_store::{self, SpokeRole};
use crate::features::hub::spoke_client::{is_same_hub, SpokeError, SpokeHttpClient};
use async_trait::async_trait;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{
    JobContext, JobHandler, JobKindConfig, JobKindRegistration, JobOutcome, JobRecord, JobRuntime,
    JobStatus, NewJob, RecoveryPolicy,
};
use lattice_hub::domain::{ContentDigest, ImportFilename, ImportMeta, InstanceId, VaultId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

/// Durable job kind identifier registered on `JobRuntime`.
pub const HUB_UPLINK_JOB_KIND: &str = "hub.uplink";

const RESTRICTED_DOCUMENT: &str =
    "This document is Restricted, so it stays on this device. Lower its space's sensitivity to send it.";

/// Maximum bytes read from a bearer-token file (prevents OOM on bad paths).
const MAX_TOKEN_FILE_BYTES: u64 = 16 * 1024;

/// Payload persisted in the `jobs` table for a single `hub.uplink` request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UplinkJobPayload {
    pub document_id: String,
    pub target_vault: Option<String>,
    /// Hub address configured when this uplink was queued, so switching to
    /// another Hub never sends queued documents to the wrong server.
    #[serde(default)]
    pub hub_url: Option<String>,
}

/// Resolves a spoke bearer token without logging or leaking it.
#[async_trait]
pub trait SpokeTokenProvider: Send + Sync {
    async fn resolve(&self, credential_ref: Option<&str>) -> Result<Zeroizing<String>>;

    /// Whether a token set outside the app is used whatever `credential_ref` names.
    fn overrides_saved(&self) -> bool {
        false
    }
}

fn token_from_env() -> Option<Zeroizing<String>> {
    let raw = Zeroizing::new(std::env::var("LATTICE_HUB_TOKEN").ok()?);
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| Zeroizing::new(trimmed.to_owned()))
}

/// Default token resolver: checks `LATTICE_HUB_TOKEN`, then `credential_ref`
/// as an owner-only file path (e.g. `0400`/`0600`) on Unix.
pub struct EnvOrFileTokenProvider;

#[async_trait]
impl SpokeTokenProvider for EnvOrFileTokenProvider {
    async fn resolve(&self, credential_ref: Option<&str>) -> Result<Zeroizing<String>> {
        if let Some(token) = token_from_env() {
            return Ok(token);
        }
        if let Some(reference) = credential_ref {
            let trimmed = reference.trim();
            if !trimmed.is_empty() {
                return read_token_file(Path::new(trimmed));
            }
        }
        Err(AppError::InvalidState(
            "No hub bearer token configured (set LATTICE_HUB_TOKEN or an owner-only token file)"
                .into(),
        ))
    }

    fn overrides_saved(&self) -> bool {
        token_from_env().is_some()
    }
}

/// Reads a bearer token from `path`, rejecting group/other permissions on Unix
/// (allowing owner-only modes such as `0400` and `0600`) via `fstat` on the
/// opened file descriptor (no path-based TOCTOU).
pub fn read_token_file(path: &Path) -> Result<Zeroizing<String>> {
    use std::io::Read;

    let file = std::fs::File::open(path).map_err(|err| AppError::FileRead {
        path: path.display().to_string(),
        reason: format!("Failed to open token file: {err}"),
    })?;
    let meta = file.metadata().map_err(|err| AppError::FileRead {
        path: path.display().to_string(),
        reason: format!("Failed to stat token file: {err}"),
    })?;
    if !meta.is_file() {
        return Err(AppError::InvalidInput(format!(
            "Token file {} is not a regular file",
            path.display()
        )));
    }
    if meta.len() > MAX_TOKEN_FILE_BYTES {
        return Err(AppError::InvalidInput(format!(
            "Token file {} exceeds maximum size of {MAX_TOKEN_FILE_BYTES} bytes",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(AppError::PermissionDenied(format!(
                "Token file {} must not grant group or other permissions (found {:04o})",
                path.display(),
                mode
            )));
        }
    }

    let mut raw = Zeroizing::new(String::new());
    // Read one byte past the cap to detect concurrent file growth after fstat.
    file.take(MAX_TOKEN_FILE_BYTES + 1)
        .read_to_string(&mut raw)
        .map_err(|err| AppError::FileRead {
            path: path.display().to_string(),
            reason: format!("Failed to read token file: {err}"),
        })?;
    if raw.len() as u64 > MAX_TOKEN_FILE_BYTES {
        return Err(AppError::InvalidInput(format!(
            "Token file {} exceeds maximum size of {MAX_TOKEN_FILE_BYTES} bytes",
            path.display()
        )));
    }

    // Trim in place so no unzeroized copy of the secret token is allocated.
    let leading = raw.len().saturating_sub(raw.trim_start().len());
    let trimmed_len = raw.trim().len();
    if trimmed_len == 0 {
        return Err(AppError::InvalidInput(format!(
            "Token file {} is empty",
            path.display()
        )));
    }
    raw.truncate(leading.saturating_add(trimmed_len));
    if leading > 0 {
        raw.replace_range(..leading, "");
    }
    Ok(raw)
}

/// Durable job handler implementing `hub.uplink` on Lattice's `JobRuntime`.
pub struct HubUplinkJobHandler {
    database: Database,
    tokens: Arc<dyn SpokeTokenProvider>,
}

impl HubUplinkJobHandler {
    pub fn new(
        database: Database,
        _instance_id: InstanceId,
        tokens: Arc<dyn SpokeTokenProvider>,
    ) -> Self {
        Self { database, tokens }
    }

    /// Builds the [`JobKindRegistration`] ready to register on [`JobRuntime`].
    pub fn registration(self: Arc<Self>) -> JobKindRegistration {
        JobKindRegistration {
            kind: HUB_UPLINK_JOB_KIND.to_owned(),
            handler: self,
            config: JobKindConfig::new(RecoveryPolicy::Requeue).exclusive_per_subject(),
        }
    }
}

#[async_trait]
impl JobHandler for HubUplinkJobHandler {
    async fn run(&self, context: &JobContext) -> Result<JobOutcome> {
        if context.is_cancelled() {
            return Ok(JobOutcome::Stopped);
        }

        let payload: UplinkJobPayload = serde_json::from_value(context.job().requested.clone())
            .map_err(|err| AppError::InvalidInput(format!("Invalid hub.uplink payload: {err}")))?;

        let settings = spoke_store::load_spoke_settings(&self.database).await?;
        if settings.role != SpokeRole::Spoke {
            return Ok(JobOutcome::Failed {
                code: "not_spoke".to_owned(),
                message: "Instance is not configured in spoke mode".to_owned(),
            });
        }
        let Some(hub_url_raw) = settings.hub_url.as_deref() else {
            return Ok(JobOutcome::Failed {
                code: "hub_url_missing".to_owned(),
                message: "No hub URL configured for spoke uplink".to_owned(),
            });
        };
        let hub_url = Url::parse(hub_url_raw)
            .map_err(|err| AppError::InvalidInput(format!("Invalid configured hub URL: {err}")))?;
        if payload
            .hub_url
            .as_deref()
            .is_some_and(|queued_for| !is_same_hub(queued_for, &hub_url))
        {
            return Ok(JobOutcome::Failed {
                code: "hub_changed".to_owned(),
                message:
                    "The Hub address changed after this document was queued, so it was not sent."
                        .to_owned(),
            });
        }

        let Some(doc) =
            spoke_store::load_document_for_uplink(&self.database, &payload.document_id).await?
        else {
            return Ok(JobOutcome::Failed {
                code: "document_not_found".to_owned(),
                message: format!("Document {} no longer exists", payload.document_id),
            });
        };
        if doc.is_chat_attachment {
            return Ok(JobOutcome::Failed {
                code: "chat_attachment_excluded".to_owned(),
                message: "Private chat attachments are never uplinked to the hub".to_owned(),
            });
        }
        // Checked again here: the space may have become Restricted since the
        // document was queued.
        if doc.is_restricted {
            return Ok(JobOutcome::Failed {
                code: "restricted_space".to_owned(),
                message: RESTRICTED_DOCUMENT.to_owned(),
            });
        }

        let token = self
            .tokens
            .resolve(settings.credential_ref.as_deref())
            .await?;
        let client =
            SpokeHttpClient::new_with_options(hub_url, token, settings.allow_insecure_http)
                .map_err(|err| AppError::InvalidInput(err.to_string()))?;

        let file_path = PathBuf::from(&doc.file_path);
        let sha256 = match ContentDigest::from_str(&doc.checksum) {
            Ok(digest) => digest,
            Err(_) => SpokeHttpClient::hash_file(&file_path)
                .await
                .map_err(map_spoke_err)?,
        };
        let filename = ImportFilename::new(&doc.file_name)
            .map_err(|err| AppError::InvalidInput(format!("Invalid filename for uplink: {err}")))?;
        let mut meta = ImportMeta::new(filename);
        if let Some(mime) = doc.mime_type {
            meta = meta.with_mime_type(mime);
        }
        if let Some(url) = doc.canonical_url {
            meta = meta.with_source_url(url);
        }
        if let Some(vault_raw) = payload.target_vault {
            let mapped = spoke_store::resolve_remote_vault_id(&self.database, &vault_raw).await?;
            let vault = VaultId::new(mapped)
                .map_err(|err| AppError::InvalidInput(format!("Invalid target vault: {err}")))?;
            meta = meta.with_target_vault(vault);
        }

        let Some(result) = context
            .until_cancelled(client.uplink_file(&file_path, &sha256, &meta))
            .await
        else {
            return Ok(JobOutcome::Stopped);
        };

        match result {
            Ok(outcome) => {
                let note = if outcome.deduplicated {
                    format!(
                        "Deduplicated and imported as {}",
                        outcome.receipt.document.id
                    )
                } else {
                    format!("Uploaded and imported as {}", outcome.receipt.document.id)
                };
                Ok(JobOutcome::Completed {
                    result_ref: outcome.receipt.document.id,
                    message: note,
                })
            }
            Err(err) => Err(map_spoke_err(err)),
        }
    }
}

fn map_spoke_err(err: SpokeError) -> AppError {
    if err.is_transient() {
        AppError::ServiceNotAvailable(err.to_string())
    } else {
        AppError::Other(err.to_string())
    }
}

fn ended_unsent(status: JobStatus) -> bool {
    status.is_finished() && status != JobStatus::Completed
}

/// Helper for enqueueing manual or automatic `hub.uplink` jobs onto `JobRuntime`.
#[derive(Clone)]
pub struct HubUplinkService {
    database: Database,
    jobs: Arc<JobRuntime>,
}

impl HubUplinkService {
    pub fn new(database: Database, jobs: Arc<JobRuntime>) -> Self {
        Self { database, jobs }
    }

    /// Enqueues `hub.uplink` only when this instance is in `spoke` mode, at
    /// least one space in `space_ids` has automatic uplink enabled, and the
    /// document is not Restricted.
    pub async fn enqueue_document_if_configured(
        &self,
        document_id: &str,
        space_ids: &[String],
    ) -> Result<Option<String>> {
        let settings = spoke_store::load_spoke_settings(&self.database).await?;
        if settings.role != SpokeRole::Spoke || settings.hub_url.is_none() {
            return Ok(None);
        }
        let Some(target_vault) =
            spoke_store::first_enabled_uplink_space(&self.database, space_ids).await?
        else {
            return Ok(None);
        };
        if self.is_restricted(document_id).await? {
            return Ok(None);
        }
        let job_id = self
            .enqueue_document(document_id, Some(&target_vault))
            .await?;
        Ok(Some(job_id))
    }

    async fn is_restricted(&self, document_id: &str) -> Result<bool> {
        Ok(
            spoke_store::load_document_for_uplink(&self.database, document_id)
                .await?
                .is_some_and(|doc| doc.is_restricted),
        )
    }

    /// Explicitly enqueues a `hub.uplink` job (used by manual "Send to hub").
    /// Returns the job already there for this Hub and vault if the document is
    /// queued or was sent, and tries again if it was not.
    ///
    /// Refuses a Restricted document before queueing it, so the user learns why
    /// at once instead of from a failed job.
    pub async fn enqueue_document(
        &self,
        document_id: &str,
        target_vault: Option<&str>,
    ) -> Result<String> {
        if self.is_restricted(document_id).await? {
            return Err(AppError::InvalidInput(RESTRICTED_DOCUMENT.to_owned()));
        }
        let hub_url = spoke_store::load_spoke_settings(&self.database)
            .await?
            .hub_url
            .ok_or_else(|| AppError::InvalidInput("Connect to a Hub before sending".into()))?;
        // The Hub is part of the id: sent to another one, it is another upload.
        let operation_id = format!(
            "hub.uplink:{hub_url}:{document_id}:{}",
            target_vault.unwrap_or("default")
        );
        let payload = UplinkJobPayload {
            document_id: document_id.to_owned(),
            target_vault: target_vault.map(str::to_owned),
            hub_url: Some(hub_url),
        };
        let requested = serde_json::to_value(&payload).map_err(|err| {
            AppError::InternalError(format!("Failed to encode uplink job: {err}"))
        })?;
        let payload_hash = hex::encode(Sha256::digest(requested.to_string().as_bytes()));
        let record = self
            .jobs
            .submit(&NewJob {
                kind: HUB_UPLINK_JOB_KIND.to_owned(),
                subject_id: Some(document_id.to_owned()),
                operation_id,
                payload_hash,
                requested,
                progress_total: 1,
                message: "Queued for uplink to Memory Hub".to_owned(),
            })
            .await?;
        self.retry_if_unsent(document_id, record).await
    }

    /// Queues a new attempt when the newest one ended without sending. A finished
    /// job keeps its operation id, so submitting it again only finds it.
    async fn retry_if_unsent(&self, document_id: &str, submitted: JobRecord) -> Result<String> {
        if !ended_unsent(submitted.status) {
            return Ok(submitted.id);
        }
        let jobs = self
            .jobs
            .store()
            .list_for_subject(HUB_UPLINK_JOB_KIND, document_id)
            .await?;
        // Only the newest attempt of a chain can be tried again.
        let mut newest = &submitted;
        while let Some(next) = jobs
            .iter()
            .find(|job| job.retry_of_job_id.as_deref() == Some(newest.id.as_str()))
        {
            newest = next;
        }
        if !ended_unsent(newest.status) {
            return Ok(newest.id.clone());
        }
        let retry = self
            .jobs
            .retry(&newest.id, &Uuid::new_v4().to_string())
            .await?;
        Ok(retry.id)
    }
}
