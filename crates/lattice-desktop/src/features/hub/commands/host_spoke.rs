//! In-app Memory Hub host configuration, Spoke uplink settings, connection
//! probing, and durable Pull-Sync / Safe Disconnect commands (`plugin:hub`).

use crate::features::hub::commands::map_hub_err;
use crate::features::hub::dto::{
    HubConnectionTestResultDto, HubHostStatusDto, HubPullSyncStatusDto,
    HubSaveHostConfigRequestDto, HubSaveSpokeConfigRequestDto, HubSpokeStatusDto,
};
use crate::features::hub::memory_forwarding::{
    HubMemoryForwardingService, HUB_MEMORY_FORWARD_JOB_KIND,
};
use crate::features::hub::pull_sync::{PullSyncJobPayload, HUB_PULL_SYNC_JOB_KIND};
use crate::features::hub::repository::control_store::{self, HubHostConfig, HubHostSettingsRow};
use crate::features::hub::repository::pull_sync_store;
use crate::features::hub::repository::spoke_store::{
    self, MemoryForwarding, SpokeRole, SpokeSettings,
};
use crate::features::hub::runtime_host::{HubHostController, HubHostRuntimeState, UI_DRAIN};
use crate::features::hub::spoke_client::{is_same_hub, SpokeError, SpokeHttpClient};
use crate::features::hub::spoke_token;
use crate::features::hub::uplink::{HubUplinkService, SpokeTokenProvider, HUB_UPLINK_JOB_KIND};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobRuntime, JobStatus, JobStore, NewJob};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use url::Url;

fn has_saved_token(settings: &SpokeSettings) -> bool {
    settings
        .credential_ref
        .as_deref()
        .is_some_and(|reference| !reference.trim().is_empty())
}

/// Refuses to reach `target` with a token that belongs to the saved Hub.
fn ensure_token_belongs_to(
    target: &Url,
    settings: &SpokeSettings,
    tokens: &dyn SpokeTokenProvider,
) -> Result<()> {
    let saved = settings.hub_url.as_deref();
    if saved.is_some_and(|saved| is_same_hub(saved, target)) {
        return Ok(());
    }
    if tokens.overrides_saved() && saved.is_some() {
        return Err(AppError::InvalidInput(
            "LATTICE_HUB_TOKEN holds the token for the Hub you saved. To use it with this \
             address, save the connection with no address first."
                .into(),
        ));
    }
    if has_saved_token(settings) && !tokens.overrides_saved() {
        return Err(AppError::InvalidInput(
            "Enter a token for this Hub. The saved one belongs to a different address.".into(),
        ));
    }
    Ok(())
}

pub fn compose_host_status(
    runtime: HubHostRuntimeState,
    settings: HubHostSettingsRow,
) -> HubHostStatusDto {
    let (state, bound_addr, started_at, error) = match runtime {
        HubHostRuntimeState::Stopped => ("stopped".to_owned(), None, None, None),
        HubHostRuntimeState::Running {
            bound_addr,
            started_at,
        } => (
            "running".to_owned(),
            Some(bound_addr),
            Some(started_at),
            None,
        ),
        HubHostRuntimeState::Failed { message } => ("failed".to_owned(), None, None, Some(message)),
    };
    HubHostStatusDto {
        state,
        bound_addr,
        started_at,
        error,
        enabled: settings.enabled,
        auto_start: settings.auto_start,
        configured_bind_addr: settings.bind_addr,
        allow_hosts: settings.allow_hosts,
        allow_origins: settings.allow_origins,
        default_vault_sensitivity: settings.default_vault_sensitivity.as_str().to_owned(),
    }
}

pub async fn hub_get_host_status_impl(
    db: &Database,
    controller: &HubHostController,
) -> Result<HubHostStatusDto> {
    let settings = control_store::load_host_settings(db)
        .await
        .map_err(map_hub_err)?;
    let runtime = controller.status().await;
    Ok(compose_host_status(runtime, settings))
}

/// Result of saving the in-app host's settings.
#[derive(Debug)]
pub struct SavedHostConfig {
    pub status: HubHostStatusDto,
    pub restart: HostRestart,
}

/// What a save asks of the server, if it is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostRestart {
    NotNeeded,
    /// Only its address changed, so it may stay where it is if it cannot move.
    ToMove,
    /// Whom it lets in changed. Until it restarts, a removed entry keeps working.
    ToApplyAccess,
}

impl HostRestart {
    fn after(
        runtime: &HubHostRuntimeState,
        previous: &HubHostSettingsRow,
        saved: &HubHostSettingsRow,
    ) -> Self {
        let HubHostRuntimeState::Running { bound_addr, .. } = runtime else {
            return Self::NotNeeded;
        };
        if !saved.exposes_the_same_as(previous) {
            Self::ToApplyAccess
        } else if !serves_on(bound_addr, &saved.bind_addr) {
            Self::ToMove
        } else {
            Self::NotNeeded
        }
    }
}

/// Whether a server bound to `bound` is where the setting `wanted` puts it. Port
/// 0 asks for any free port, so any port satisfies it.
fn serves_on(bound: &str, wanted: &str) -> bool {
    match (bound.parse::<SocketAddr>(), wanted.parse::<SocketAddr>()) {
        (Ok(bound), Ok(wanted)) => {
            bound.ip() == wanted.ip() && (wanted.port() == 0 || bound.port() == wanted.port())
        }
        _ => false,
    }
}

pub async fn hub_save_host_config_impl(
    db: &Database,
    controller: &HubHostController,
    request: HubSaveHostConfigRequestDto,
) -> Result<SavedHostConfig> {
    let bind_addr = request.bind_addr.trim().to_owned();
    if bind_addr.parse::<SocketAddr>().is_err() {
        return Err(AppError::InvalidInput(format!(
            "Invalid bind address '{bind_addr}' (expected host:port, e.g. 127.0.0.1:7420)"
        )));
    }
    let allow_hosts: Vec<String> = request
        .allow_hosts
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let allow_origins: Vec<String> = request
        .allow_origins
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    // Validate host/origin allowlists eagerly via `OriginHostPolicy` so invalid
    // entries are rejected on save rather than failing later on host startup.
    let mut probe_policy = lattice_mcp::OriginHostPolicy::loopback();
    for host in &allow_hosts {
        probe_policy = probe_policy.with_host(host).map_err(|err| {
            AppError::InvalidInput(format!("Invalid allowed host '{host}': {err}"))
        })?;
    }
    for origin in &allow_origins {
        probe_policy = probe_policy.with_origin(origin).map_err(|err| {
            AppError::InvalidInput(format!("Invalid allowed origin '{origin}': {err}"))
        })?;
    }
    let _ = probe_policy;

    let previous = control_store::load_host_settings(db)
        .await
        .map_err(map_hub_err)?;
    let config = HubHostConfig {
        enabled: request.enabled,
        auto_start: request.auto_start,
        bind_addr,
        allow_hosts,
        allow_origins,
    };
    control_store::save_host_config(db, &config)
        .await
        .map_err(map_hub_err)?;

    let saved = control_store::load_host_settings(db)
        .await
        .map_err(map_hub_err)?;
    let runtime = if saved.enabled {
        controller.status().await
    } else {
        controller.stop(UI_DRAIN).await
    };
    let restart = HostRestart::after(&runtime, &previous, &saved);
    Ok(SavedHostConfig {
        status: compose_host_status(runtime, saved),
        restart,
    })
}

pub async fn hub_stop_host_impl(
    db: &Database,
    controller: &HubHostController,
) -> Result<HubHostStatusDto> {
    let runtime = controller.stop(UI_DRAIN).await;
    control_store::set_host_enabled(db, false)
        .await
        .map_err(map_hub_err)?;
    let settings = control_store::load_host_settings(db)
        .await
        .map_err(map_hub_err)?;
    Ok(compose_host_status(runtime, settings))
}

pub async fn hub_get_spoke_status_impl(
    db: &Database,
    tokens: &dyn SpokeTokenProvider,
) -> Result<HubSpokeStatusDto> {
    let settings = spoke_store::load_spoke_settings(db).await?;
    let pull_sync = pull_sync_store::load_sync_state(db)
        .await
        .map_err(map_hub_err)?;

    // A sync that is queued but has not reached the Hub yet is already under way.
    // One waiting to retry is not: its error is what the user needs to see.
    let queued_or_running = JobStore::new(db.clone())
        .live(HUB_PULL_SYNC_JOB_KIND)
        .await?
        .iter()
        .any(|job| job.status == JobStatus::Running || job.retry_not_before.is_none());

    let has_file = settings
        .credential_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        // repository-barrier-allow: the token is a file outside the database, and this reports whether it is there.
        .is_some_and(|p| Path::new(p).is_file());

    let (sync_state, last_error) = if queued_or_running {
        ("running".to_owned(), None)
    } else if pull_sync.state == "running" {
        // Its job is gone, so nothing will ever finish it.
        (
            "failed".to_owned(),
            Some("The last sync stopped before it finished. Start it again.".to_owned()),
        )
    } else {
        (pull_sync.state, pull_sync.last_error)
    };

    Ok(HubSpokeStatusDto {
        role: settings.role.as_str().to_owned(),
        hub_url: settings.hub_url,
        has_credential: tokens.overrides_saved() || has_file,
        memory_forwarding: settings.memory_forwarding.as_str().to_owned(),
        pull_sync: HubPullSyncStatusDto {
            state: sync_state,
            hub_url: pull_sync.hub_url,
            docs_complete: pull_sync.docs_complete,
            memories_complete: pull_sync.memories_complete,
            disconnect_on_complete: pull_sync.disconnect_on_complete,
            docs_synced: pull_sync.docs_synced,
            docs_deduped: pull_sync.docs_deduped,
            memories_synced: pull_sync.memories_synced,
            memories_deduped: pull_sync.memories_deduped,
            last_error,
            completed_at: pull_sync.completed_at,
        },
    })
}

pub async fn hub_save_spoke_config_impl(
    db: &Database,
    data_dir: &Path,
    tokens: &dyn SpokeTokenProvider,
    jobs: Option<&Arc<JobRuntime>>,
    request: HubSaveSpokeConfigRequestDto,
) -> Result<HubSpokeStatusDto> {
    let cancelled_jobs = save_connection(db, data_dir, tokens, request).await?;
    if let Some(jobs) = jobs {
        for job_id in &cancelled_jobs {
            jobs.cancelled(job_id).await;
        }
        // A new token, or forwarding switched on again, may be all they needed.
        let forwarding = HubMemoryForwardingService::new(db.clone(), Arc::clone(jobs));
        if let Err(error) = forwarding.send_again().await {
            tracing::warn!(%error, "Could not queue unsent memory changes for the Hub again");
        }
    }
    if let Err(error) = spoke_token::clean_up(db, data_dir).await {
        tracing::warn!(%error, "Could not remove the token of a replaced Hub connection");
    }
    hub_get_spoke_status_impl(db, tokens).await
}

/// Saves the connection and any new token as one change, so neither can be
/// saved without the other. Also cancels any live spoke jobs atomically when
/// leaving spoke mode or changing the target Hub.
async fn save_connection(
    db: &Database,
    data_dir: &Path,
    tokens: &dyn SpokeTokenProvider,
    request: HubSaveSpokeConfigRequestDto,
) -> Result<Vec<String>> {
    let role = match request.role.trim() {
        "hub" => SpokeRole::Hub,
        "spoke" => SpokeRole::Spoke,
        other => {
            return Err(AppError::InvalidInput(format!(
                "Invalid role '{other}' (expected 'hub' or 'spoke')"
            )));
        }
    };
    let memory_forwarding = match request.memory_forwarding.trim() {
        "off" => MemoryForwarding::Off,
        "propose_to_hub" => MemoryForwarding::ProposeToHub,
        other => {
            return Err(AppError::InvalidInput(format!(
                "Invalid memory forwarding mode '{other}' (expected 'off' or 'propose_to_hub')"
            )));
        }
    };
    let new_token = request
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if new_token.is_some() && tokens.overrides_saved() {
        return Err(AppError::InvalidInput(
            "Lattice was started with LATTICE_HUB_TOKEN, which is used instead of a token \
             entered here. Unset it and restart Lattice to use this one."
                .into(),
        ));
    }
    let mut tx = db.begin_write().await?;
    let existing = spoke_store::load_spoke_settings_in(tx.reading()).await?;
    let (hub_url, allow_insecure_http, same_hub) = match request
        .hub_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let parsed = Url::parse(raw)
                .map_err(|e| AppError::InvalidInput(format!("Invalid hub URL '{raw}': {e}")))?;
            let same_hub = existing
                .hub_url
                .as_deref()
                .is_some_and(|saved| is_same_hub(saved, &parsed));
            // The opt-in to plain `http://` belongs to one Hub too.
            let allow_insecure_http = existing.allow_insecure_http && same_hub;
            SpokeHttpClient::validate_hub_url(&parsed, allow_insecure_http)
                .map_err(|e| AppError::InvalidInput(e.to_string()))?;
            if new_token.is_none() {
                ensure_token_belongs_to(&parsed, &existing, tokens)?;
            }
            (
                Some(raw.trim_end_matches('/').to_owned()),
                allow_insecure_http,
                same_hub,
            )
        }
        None => (None, false, false),
    };

    let written = new_token
        .map(|token| spoke_token::write_new(data_dir, token))
        .transpose()?;
    let target_changed =
        role != SpokeRole::Spoke || hub_url.is_none() || (existing.hub_url.is_some() && !same_hub);
    let settings = SpokeSettings {
        role,
        hub_url,
        // Never keep a prior Hub's credential file when clearing the URL or
        // switching to a different Hub.
        credential_ref: match &written {
            Some(path) => Some(path.display().to_string()),
            None if same_hub => existing.credential_ref,
            None => None,
        },
        memory_forwarding,
        allow_insecure_http,
    };
    let saved = match spoke_store::save_spoke_settings_in(&mut tx, &settings).await {
        Ok(()) => {
            let cancelled = if target_changed {
                spoke_store::cancel_live_spoke_jobs_in(
                    &mut tx,
                    &[
                        HUB_UPLINK_JOB_KIND,
                        HUB_MEMORY_FORWARD_JOB_KIND,
                        HUB_PULL_SYNC_JOB_KIND,
                    ],
                )
                .await
            } else {
                Ok(Vec::new())
            };
            match cancelled {
                Ok(ids) => tx.commit().await.map(|()| ids).map_err(AppError::from),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    if let (Err(_), Some(path)) = (&saved, &written) {
        spoke_token::discard(path);
    }
    saved
}

pub async fn hub_test_hub_connection_impl(
    db: &Database,
    tokens: &dyn SpokeTokenProvider,
    hub_url: Option<String>,
    token: Option<String>,
) -> Result<HubConnectionTestResultDto> {
    let settings = spoke_store::load_spoke_settings(db).await?;
    let target_url_raw = hub_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| settings.hub_url.clone())
        .ok_or_else(|| AppError::InvalidInput("Enter a Hub URL first".into()))?;
    let parsed_url = Url::parse(&target_url_raw)
        .map_err(|e| AppError::InvalidInput(format!("Invalid Hub URL: {e}")))?;
    let allow_insecure_http = settings.allow_insecure_http
        && settings
            .hub_url
            .as_deref()
            .is_some_and(|saved| is_same_hub(saved, &parsed_url));

    let bearer = if let Some(t) = token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        zeroize::Zeroizing::new(t.to_owned())
    } else {
        ensure_token_belongs_to(&parsed_url, &settings, tokens)?;
        tokens.resolve(settings.credential_ref.as_deref()).await?
    };

    let client = SpokeHttpClient::new_with_options(parsed_url, bearer, allow_insecure_http)
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    match client.probe_connection().await {
        Ok(tools) => Ok(HubConnectionTestResultDto {
            reachable: true,
            authenticated: true,
            tools,
            message: "Connected and authenticated to Memory Hub".to_owned(),
        }),
        Err(err) => Ok(HubConnectionTestResultDto {
            // Any answer at all, even a refusal, means the address is right.
            reachable: !matches!(err, SpokeError::Transport(_)),
            authenticated: false,
            tools: Vec::new(),
            message: err.to_string(),
        }),
    }
}

pub async fn hub_uplink_document_impl(
    db: &Database,
    jobs: Arc<JobRuntime>,
    document_id: String,
    target_vault: Option<String>,
) -> Result<String> {
    let trimmed = document_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Document ID is required".into()));
    }
    let service = HubUplinkService::new(db.clone(), jobs);
    service
        .enqueue_document(trimmed, target_vault.as_deref())
        .await
}

pub async fn hub_start_pull_sync_impl(
    db: &Database,
    jobs: Arc<JobRuntime>,
    disconnect: bool,
) -> Result<String> {
    let settings = spoke_store::load_spoke_settings(db).await?;
    if settings.role != SpokeRole::Spoke {
        return Err(AppError::InvalidInput(
            "Connect this Lattice to a Hub before syncing".into(),
        ));
    }
    let hub_url = settings
        .hub_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::InvalidInput("Configure a remote Hub URL before syncing".into())
        })?;
    // A sync that disconnects ends only once the Hub has heard of everything.
    HubMemoryForwardingService::new(db.clone(), Arc::clone(&jobs))
        .send_again()
        .await?;
    let payload = PullSyncJobPayload {
        hub_url: Some(hub_url.to_owned()),
        disconnect,
    };
    let requested = serde_json::to_value(&payload)
        .map_err(|e| AppError::InternalError(format!("Failed to encode pull sync payload: {e}")))?;
    let payload_hash = hex::encode(Sha256::digest(requested.to_string().as_bytes()));
    let operation_id = format!(
        "{HUB_PULL_SYNC_JOB_KIND}:{}:{}",
        if disconnect { "disconnect" } else { "sync" },
        chrono::Utc::now().timestamp_millis()
    );
    let record = jobs
        .submit(&NewJob {
            kind: HUB_PULL_SYNC_JOB_KIND.to_owned(),
            subject_id: Some("hub_pull_sync".to_owned()),
            operation_id,
            payload_hash,
            requested,
            progress_total: 1,
            message: if disconnect {
                "Pulling all data from Hub before disconnecting".to_owned()
            } else {
                "Syncing documents and memories from Hub".to_owned()
            },
        })
        .await?;
    Ok(record.id)
}
