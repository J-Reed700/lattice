//! SQLite persistence for spoke uplink settings, memory forwarding, and
//! auto-push space toggles.

use super::scope_sql::{sensitivity_rank_sql, SensitivityAlias};
use crate::features::hub::memory_forwarding::{
    HUB_MEMORY_FORWARD_JOB_KIND, NOTHING_LEFT_TO_FORWARD,
};
use crate::features::hub::scope::sensitivity_rank;
use crate::features::hub::spoke_client::{is_same_hub, SpokeHttpClient};
use chrono::Utc;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::ipc::ErrorCode;
use lattice_core::shared::persistence::{Database, Reading, WriteTx};
use lattice_core::shared::runtime::jobs::JobStatus;
use lattice_hub::domain::{HubError, HubResult, Sensitivity};
use sqlx::{Row, SqliteConnection};
use std::collections::{HashSet, VecDeque};
use url::Url;

/// Role of this Lattice installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpokeRole {
    Hub,
    Spoke,
}

impl SpokeRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hub => "hub",
            Self::Spoke => "spoke",
        }
    }
}

/// Whether a spoke forwards newly extracted/saved memory items to the hub
/// as `remember` proposals for review (design §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemoryForwarding {
    #[default]
    Off,
    ProposeToHub,
}

impl MemoryForwarding {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::ProposeToHub => "propose_to_hub",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "propose_to_hub" => Self::ProposeToHub,
            _ => Self::Off,
        }
    }
}

/// Persisted spoke uplink & memory-forwarding settings stored in `hub_spoke_settings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpokeSettings {
    pub role: SpokeRole,
    pub hub_url: Option<String>,
    pub credential_ref: Option<String>,
    pub memory_forwarding: MemoryForwarding,
    /// Explicit opt-in allowing plain `http://` to non-loopback hubs.
    pub allow_insecure_http: bool,
}

/// Document metadata required to uplink a local library document to the hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentUplinkRow {
    pub id: String,
    pub file_path: String,
    pub file_name: String,
    pub mime_type: Option<String>,
    pub checksum: String,
    pub size_bytes: u64,
    pub canonical_url: Option<String>,
    pub is_chat_attachment: bool,
    /// In a Restricted space, or unfiled while unfiled documents are Restricted.
    /// Such a document never leaves this device.
    pub is_restricted: bool,
}

/// Local memory item metadata loaded for spoke -> hub `remember` forwarding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryForwardRow {
    pub id: String,
    pub kind: String,
    pub statement: String,
    pub scope_kind: Option<String>,
    pub scope_key: Option<String>,
    pub conv_space_id: String,
    pub explorer_root: Option<String>,
    pub program_id: Option<String>,
    pub review_id: Option<String>,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub verified_at: Option<String>,
    pub forgotten: bool,
    pub state: String,
    /// The later version of it, once a correction has replaced it.
    pub superseded_by: Option<String>,
    /// Learned in a Restricted space, or shared with one. The text of such a
    /// memory never leaves this device, whatever its own scope.
    pub is_restricted: bool,
}

/// Cancels all pending/running durable jobs of `kinds` inside the caller's
/// transaction, returning the cancelled job IDs so callers can notify
/// `JobRuntime::cancelled` once the transaction commits.
pub async fn cancel_live_spoke_jobs_in(tx: &mut WriteTx, kinds: &[&str]) -> Result<Vec<String>> {
    use lattice_core::shared::runtime::jobs::JobStore;

    let mut cancelled = Vec::new();
    for kind in kinds {
        let rows = sqlx::query(
            "SELECT id FROM jobs WHERE kind = ? AND status IN (?, ?) ORDER BY created_at, rowid",
        )
        .bind(kind)
        .bind(JobStatus::Pending.as_str())
        .bind(JobStatus::Running.as_str())
        .fetch_all(&mut **tx)
        .await
        .map_err(|err| AppError::Database(format!("Failed to list live spoke jobs: {err}")))?;
        for row in rows {
            let id: String = row.get("id");
            JobStore::cancel_in(tx, &id).await?;
            cancelled.push(id);
        }
    }
    Ok(cancelled)
}

/// A change to a memory here that the Hub has not heard of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndeliveredForward {
    pub job_id: String,
    /// Still to be sent. If not, sending it gave up.
    pub is_queued: bool,
}

/// What `hub` has yet to hear of the memories here, oldest first.
pub async fn undelivered_forwards(db: &Database, hub: &Url) -> Result<Vec<UndeliveredForward>> {
    let mut read = db.begin_read().await?;
    let undelivered = undelivered_forwards_in(&mut read, hub).await?;
    read.commit().await?;
    Ok(undelivered)
}

/// [`undelivered_forwards`] inside a transaction the caller already holds.
pub async fn undelivered_forwards_in(
    conn: &mut SqliteConnection,
    hub: &Url,
) -> Result<Vec<UndeliveredForward>> {
    let settled = serde_json::to_string(&NOTHING_LEFT_TO_FORWARD)
        .map_err(|err| AppError::Serialization(err.to_string()))?;
    // A request that could not be built, or that the Hub calls invalid, meets the
    // same end every time. One the user cancelled is not to be sent.
    let rows = sqlx::query(
        "SELECT id, status IN (?, ?) AS is_queued, json_extract(requested_json, '$.hub_url') AS hub_url \
         FROM jobs \
         WHERE kind = ? \
           AND (status IN (?, ?) \
                OR (status IN (?, ?) \
                    AND coalesce(error_code, '') NOT IN (SELECT value FROM json_each(?)) \
                    AND coalesce(cause_code, '') <> ?)) \
           AND NOT EXISTS (SELECT 1 FROM jobs later WHERE later.retry_of_job_id = jobs.id) \
         ORDER BY created_at, rowid",
    )
    .bind(JobStatus::Pending.as_str())
    .bind(JobStatus::Running.as_str())
    .bind(HUB_MEMORY_FORWARD_JOB_KIND)
    .bind(JobStatus::Pending.as_str())
    .bind(JobStatus::Running.as_str())
    .bind(JobStatus::Failed.as_str())
    .bind(JobStatus::Interrupted.as_str())
    .bind(settled)
    .bind(ErrorCode::InvalidInput.to_string())
    .fetch_all(&mut *conn)
    .await
    .map_err(|err| AppError::Database(format!("Failed to list undelivered forwards: {err}")))?;
    Ok(rows
        .into_iter()
        .filter(|row| {
            let queued_for: Option<String> = row.get("hub_url");
            queued_for.is_none_or(|queued_for| is_same_hub(&queued_for, hub))
        })
        .map(|row| UndeliveredForward {
            job_id: row.get("id"),
            is_queued: row.get("is_queued"),
        })
        .collect())
}

/// Reads the singleton spoke configuration row.
pub async fn load_spoke_settings(db: &Database) -> Result<SpokeSettings> {
    let mut read = db.begin_read().await?;
    let settings = load_spoke_settings_in(read.reading()).await?;
    read.commit().await?;
    Ok(settings)
}

/// [`load_spoke_settings`] inside a transaction the caller already holds.
pub async fn load_spoke_settings_in(mut db: Reading<'_>) -> Result<SpokeSettings> {
    let row = sqlx::query(
        "SELECT role, hub_url, credential_ref, memory_forwarding, allow_insecure_http \
         FROM hub_spoke_settings WHERE id = 1",
    )
    .fetch_optional(&mut *db)
    .await
    .map_err(|err| AppError::Database(format!("Failed to load hub spoke settings: {err}")))?;

    let Some(row) = row else {
        return Ok(SpokeSettings {
            role: SpokeRole::Hub,
            hub_url: None,
            credential_ref: None,
            memory_forwarding: MemoryForwarding::Off,
            allow_insecure_http: false,
        });
    };
    let role_raw: String = row.get("role");
    let role = match role_raw.as_str() {
        "spoke" => SpokeRole::Spoke,
        _ => SpokeRole::Hub,
    };
    let forwarding_raw: String = row.get("memory_forwarding");
    Ok(SpokeSettings {
        role,
        hub_url: row.get("hub_url"),
        credential_ref: row.get("credential_ref"),
        memory_forwarding: MemoryForwarding::from_db_str(&forwarding_raw),
        allow_insecure_http: row.get::<i64, _>("allow_insecure_http") != 0,
    })
}

/// Updates the singleton spoke configuration row, validating `hub_url` against
/// `allow_insecure_http` immediately so invalid URLs fail at save time.
pub async fn save_spoke_settings(db: &Database, settings: &SpokeSettings) -> Result<()> {
    let mut tx = db.begin_write().await?;
    save_spoke_settings_in(&mut tx, settings).await?;
    tx.commit().await?;
    Ok(())
}

/// [`save_spoke_settings`] inside a transaction the caller commits.
pub async fn save_spoke_settings_in(tx: &mut WriteTx, settings: &SpokeSettings) -> Result<()> {
    if let Some(raw_url) = settings
        .hub_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let parsed = Url::parse(raw_url)
            .map_err(|err| AppError::InvalidInput(format!("Invalid hub URL: {err}")))?;
        SpokeHttpClient::validate_hub_url(&parsed, settings.allow_insecure_http)
            .map_err(|err| AppError::InvalidInput(err.to_string()))?;
    }

    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO hub_spoke_settings \
            (id, role, hub_url, credential_ref, memory_forwarding, allow_insecure_http, updated_at) \
         VALUES (1, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET \
            role = excluded.role, \
            hub_url = excluded.hub_url, \
            credential_ref = excluded.credential_ref, \
            memory_forwarding = excluded.memory_forwarding, \
            allow_insecure_http = excluded.allow_insecure_http, \
            updated_at = excluded.updated_at",
    )
    .bind(settings.role.as_str())
    .bind(settings.hub_url.as_deref())
    .bind(settings.credential_ref.as_deref())
    .bind(settings.memory_forwarding.as_str())
    .bind(i64::from(settings.allow_insecure_http))
    .bind(&now)
    .execute(&mut **tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to save hub spoke settings: {err}")))?;
    Ok(())
}

/// Enables or disables automatic hub uplink for a space.
pub async fn set_uplink_space_enabled(db: &Database, space_id: &str, enabled: bool) -> Result<()> {
    set_uplink_space_mapping(db, space_id, enabled, None).await
}

/// Enables or disables automatic hub uplink for a space and optionally sets
/// its remote Memory Hub vault ID mapping.
pub async fn set_uplink_space_mapping(
    db: &Database,
    space_id: &str,
    enabled: bool,
    remote_vault_id: Option<&str>,
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let trimmed_remote = remote_vault_id.map(str::trim).filter(|s| !s.is_empty());
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "INSERT INTO hub_uplink_spaces (space_id, enabled, remote_vault_id, updated_at) \
         VALUES (?, ?, ?, ?) \
         ON CONFLICT(space_id) DO UPDATE SET \
            enabled = excluded.enabled, \
            remote_vault_id = COALESCE(excluded.remote_vault_id, hub_uplink_spaces.remote_vault_id), \
            updated_at = excluded.updated_at",
    )
    .bind(space_id)
    .bind(i64::from(enabled))
    .bind(trimmed_remote)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to update hub uplink space: {err}")))?;
    tx.commit().await?;
    Ok(())
}

/// Resolves the remote Memory Hub vault ID for `local_space_id`, falling back
/// to `local_space_id` when no explicit mapping exists in `hub_uplink_spaces`.
///
/// By design, the built-in default space (`space_general`) shares its ID across
/// installs so General-space documents and memories merge seamlessly unless the
/// user configures an explicit per-spoke override via `hub_uplink_spaces`.
pub async fn resolve_remote_vault_id(db: &Database, local_space_id: &str) -> Result<String> {
    let mut read = db.begin_read().await?;
    let mapped: Option<Option<String>> =
        sqlx::query_scalar("SELECT remote_vault_id FROM hub_uplink_spaces WHERE space_id = ?")
            .bind(local_space_id)
            .fetch_optional(&mut *read)
            .await
            .map_err(|err| {
                AppError::Database(format!("Failed to resolve remote vault mapping: {err}"))
            })?;
    read.commit().await?;
    Ok(mapped
        .flatten()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| local_space_id.to_owned()))
}

/// Reverse-resolves a local `conversation_spaces.id` from a remote Memory Hub
/// vault ID via `hub_uplink_spaces.remote_vault_id`, falling back to
/// `remote_vault_id` when no explicit mapping exists.
pub async fn resolve_local_space_id_tx(
    tx: &mut WriteTx,
    remote_vault_id: &str,
) -> HubResult<String> {
    let mapped: Option<String> = sqlx::query_scalar(
        "SELECT space_id FROM hub_uplink_spaces \
         WHERE remote_vault_id = ? \
         ORDER BY enabled DESC, space_id ASC LIMIT 1",
    )
    .bind(remote_vault_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to reverse-resolve local space: {err}")))?;
    Ok(mapped.unwrap_or_else(|| remote_vault_id.to_owned()))
}

/// Remote target associated with a local memory item for forwarding revisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardedTarget {
    /// Already linked to a hub ledger memory ID (`tools/call` `revise`).
    RemoteMemory(String),
    /// Forwarded to the hub and awaiting review (`DELETE /v1/proposals/{id}`).
    PendingProposal(String),
}

/// Records that a locally authored memory item was forwarded to the hub with
/// `operation_id`, optional queued `proposal_id`, and optional
/// `remote_memory_id` (when auto-applied), enabling exact round-trip dedup,
/// pending-proposal withdrawal, and subsequent `revise` forwarding.
///
/// Never overwrites an existing `operation_id` on conflict so repeated jobs
/// cannot break pull-sync correlation.
pub async fn record_forwarded_memory(
    db: &Database,
    local_memory_id: &str,
    operation_id: &str,
    proposal_id: Option<&str>,
    remote_memory_id: Option<&str>,
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let trimmed_proposal = proposal_id.map(str::trim).filter(|s| !s.is_empty());
    let trimmed_remote = remote_memory_id.map(str::trim).filter(|s| !s.is_empty());
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "INSERT INTO hub_forwarded_memories \
            (local_memory_id, operation_id, proposal_id, remote_memory_id, forwarded_at) \
         VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT(local_memory_id) DO UPDATE SET \
            proposal_id = COALESCE(excluded.proposal_id, hub_forwarded_memories.proposal_id), \
            remote_memory_id = COALESCE(excluded.remote_memory_id, hub_forwarded_memories.remote_memory_id), \
            forwarded_at = excluded.forwarded_at",
    )
    .bind(local_memory_id)
    .bind(operation_id)
    .bind(trimmed_proposal)
    .bind(trimmed_remote)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to record forwarded memory: {err}")))?;
    tx.commit().await?;
    Ok(())
}

/// Backfills `remote_memory_id` on an existing `hub_forwarded_memories` row
/// once its pending proposal has been accepted on the hub.
pub async fn link_forwarded_remote_memory_id(
    db: &Database,
    local_memory_id: &str,
    remote_memory_id: &str,
) -> Result<()> {
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "UPDATE hub_forwarded_memories \
         SET remote_memory_id = COALESCE(remote_memory_id, ?) \
         WHERE local_memory_id = ?",
    )
    .bind(remote_memory_id)
    .bind(local_memory_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| {
        AppError::Database(format!("Failed to link forwarded remote memory id: {err}"))
    })?;
    tx.commit().await?;
    Ok(())
}

/// Drops a proposal the Hub no longer holds, so that nothing asks for it again.
pub async fn clear_forwarded_proposal(
    db: &Database,
    local_memory_id: &str,
    proposal_id: &str,
) -> Result<()> {
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "UPDATE hub_forwarded_memories SET proposal_id = NULL \
         WHERE local_memory_id = ? AND proposal_id = ?",
    )
    .bind(local_memory_id)
    .bind(proposal_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to clear the hub proposal: {err}")))?;
    tx.commit().await?;
    Ok(())
}

/// The operation a memory was sent to the Hub with, if it was sent.
pub async fn forwarded_operation_id(
    db: &Database,
    local_memory_id: &str,
) -> Result<Option<String>> {
    let mut read = db.begin_read().await?;
    let operation_id: Option<String> = sqlx::query_scalar(
        "SELECT operation_id FROM hub_forwarded_memories WHERE local_memory_id = ?",
    )
    .bind(local_memory_id)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to read the forwarded memory: {err}")))?;
    read.commit().await?;
    Ok(operation_id)
}

/// An earlier version of a memory that the Hub has, or was asked to take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardedVersion {
    pub local_memory_id: String,
    pub target: ForwardedTarget,
}

/// The versions of a memory before `local_memory_id` that reached the Hub, the
/// latest first.
pub async fn earlier_versions_on_hub(
    db: &Database,
    local_memory_id: &str,
) -> Result<Vec<ForwardedVersion>> {
    let mut read = db.begin_read().await?;
    let mut found = Vec::new();
    let mut seen = HashSet::from([local_memory_id.to_owned()]);
    let mut to_visit = VecDeque::from([local_memory_id.to_owned()]);
    while let Some(id) = to_visit.pop_front() {
        let replaced: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM conversation_memory_items WHERE superseded_by = ? \
             ORDER BY created_at DESC, id DESC",
        )
        .bind(&id)
        .fetch_all(&mut *read)
        .await
        .map_err(|err| AppError::Database(format!("Failed to load earlier versions: {err}")))?;
        for earlier in replaced {
            if !seen.insert(earlier.clone()) {
                continue;
            }
            if let Some(target) = lookup_forwarded_target_in(read.reading(), &earlier).await? {
                found.push(ForwardedVersion {
                    local_memory_id: earlier.clone(),
                    target,
                });
            }
            to_visit.push_back(earlier);
        }
    }
    read.commit().await?;
    Ok(found)
}

/// A version of a memory that came after another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaterVersion {
    pub is_in_use: bool,
    pub local_memory_id: String,
    /// The operation it was sent to the Hub with, if it was sent.
    pub operation_id: Option<String>,
}

/// Every version of a memory after `local_memory_id`.
pub async fn later_versions(db: &Database, local_memory_id: &str) -> Result<Vec<LaterVersion>> {
    let mut read = db.begin_read().await?;
    // `UNION` drops an id it has already found, so a cycle ends.
    let rows = sqlx::query(
        "WITH RECURSIVE later(id) AS ( \
             SELECT superseded_by FROM conversation_memory_items \
             WHERE id = ? AND superseded_by IS NOT NULL \
             UNION \
             SELECT i.superseded_by FROM conversation_memory_items i \
             JOIN later l ON i.id = l.id \
             WHERE i.superseded_by IS NOT NULL \
         ) \
         SELECT i.id, f.operation_id, \
                (i.state = 'active' AND COALESCE(a.forgotten, 0) = 0) AS is_in_use \
         FROM later l \
         JOIN conversation_memory_items i ON i.id = l.id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         LEFT JOIN hub_forwarded_memories f ON f.local_memory_id = i.id",
    )
    .bind(local_memory_id)
    .fetch_all(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to load later versions: {err}")))?;
    read.commit().await?;
    Ok(rows
        .iter()
        .map(|row| LaterVersion {
            is_in_use: row.get("is_in_use"),
            local_memory_id: row.get("id"),
            operation_id: row.get("operation_id"),
        })
        .collect())
}

/// Looks up the remote hub memory ID or pending hub proposal ID associated with
/// `local_memory_id`, checking `hub_pulled_memories` first and falling back to
/// `hub_forwarded_memories`.
pub async fn lookup_forwarded_target(
    db: &Database,
    local_memory_id: &str,
) -> Result<Option<ForwardedTarget>> {
    let mut read = db.begin_read().await?;
    let target = lookup_forwarded_target_in(read.reading(), local_memory_id).await?;
    read.commit().await?;
    Ok(target)
}

/// [`lookup_forwarded_target`] inside a transaction the caller already holds.
async fn lookup_forwarded_target_in(
    mut db: Reading<'_>,
    local_memory_id: &str,
) -> Result<Option<ForwardedTarget>> {
    let pulled: Option<String> = sqlx::query_scalar(
        "SELECT remote_memory_id FROM hub_pulled_memories \
         WHERE local_memory_id = ? \
         ORDER BY last_synced_at DESC LIMIT 1",
    )
    .bind(local_memory_id)
    .fetch_optional(&mut *db)
    .await
    .map_err(|err| AppError::Database(format!("Failed to look up pulled memory id: {err}")))?;
    if let Some(remote_id) = pulled {
        return Ok(Some(ForwardedTarget::RemoteMemory(remote_id)));
    }
    let forwarded = sqlx::query(
        "SELECT remote_memory_id, proposal_id FROM hub_forwarded_memories \
         WHERE local_memory_id = ?",
    )
    .bind(local_memory_id)
    .fetch_optional(&mut *db)
    .await
    .map_err(|err| {
        AppError::Database(format!("Failed to look up forwarded memory target: {err}"))
    })?;
    let Some(row) = forwarded else {
        return Ok(None);
    };
    let remote_id: Option<String> = row.get("remote_memory_id");
    if let Some(id) = remote_id
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        return Ok(Some(ForwardedTarget::RemoteMemory(id)));
    }
    let proposal_id: Option<String> = row.get("proposal_id");
    if let Some(pid) = proposal_id
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        return Ok(Some(ForwardedTarget::PendingProposal(pid)));
    }
    Ok(None)
}

/// Looks up the remote hub memory ID associated with `local_memory_id`,
/// checking `hub_pulled_memories` first and falling back to
/// `hub_forwarded_memories`.
pub async fn lookup_remote_memory_id(
    db: &Database,
    local_memory_id: &str,
) -> Result<Option<String>> {
    match lookup_forwarded_target(db, local_memory_id).await? {
        Some(ForwardedTarget::RemoteMemory(id)) => Ok(Some(id)),
        _ => Ok(None),
    }
}

/// Records that this device asked the Hub to forget a memory it had pulled, so
/// that the Hub's answer is not mistaken for the Hub withdrawing the memory.
/// Does nothing for a memory that was not pulled.
///
/// The mark is never cleared: the Hub may answer much later, when its owner
/// accepts the request, and nothing it sends says which request it answers.
pub async fn record_forget_requested_here(
    db: &Database,
    local_memory_id: &str,
    remote_memory_id: &str,
) -> Result<()> {
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "UPDATE hub_pulled_memories SET forget_requested_here = 1 \
         WHERE local_memory_id = ? AND remote_memory_id = ?",
    )
    .bind(local_memory_id)
    .bind(remote_memory_id)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to record the forget request: {err}")))?;
    tx.commit().await?;
    Ok(())
}

/// SQL condition for `cs` being a Restricted space. An unrecognised level counts
/// as Restricted, as it does wherever the Hub reads a space's level.
fn restricted_space_sql() -> String {
    format!(
        "({}) >= {}",
        sensitivity_rank_sql(SensitivityAlias::Space),
        sensitivity_rank(Sensitivity::Restricted)
    )
}

/// Whether `space_id` is a Restricted space. False when there is no such space.
pub async fn is_restricted_space(db: &Database, space_id: &str) -> Result<bool> {
    let mut read = db.begin_read().await?;
    let restricted: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS(SELECT 1 FROM conversation_spaces cs WHERE cs.id = ? AND {})",
        restricted_space_sql()
    )))
    .bind(space_id)
    .fetch_one(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to read space sensitivity: {err}")))?;
    read.commit().await?;
    Ok(restricted)
}

/// Returns the local `space_id` for the first space in `space_ids` configured
/// for automatic uplink (remote vault mapping is resolved once inside
/// `HubUplinkJobHandler::run` so chained mappings `a -> b -> c` never occur).
pub async fn first_enabled_uplink_space(
    db: &Database,
    space_ids: &[String],
) -> Result<Option<String>> {
    if space_ids.is_empty() {
        return Ok(None);
    }
    let json = serde_json::to_string(space_ids)
        .map_err(|err| AppError::InternalError(format!("Failed to encode space ids: {err}")))?;
    let mut read = db.begin_read().await?;
    let space_id: Option<String> = sqlx::query_scalar(
        "SELECT space_id \
         FROM hub_uplink_spaces \
         WHERE enabled = 1 AND space_id IN (SELECT value FROM json_each(?)) \
         ORDER BY space_id ASC LIMIT 1",
    )
    .bind(json)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to query hub uplink spaces: {err}")))?;
    read.commit().await?;
    Ok(space_id)
}

/// Loads local document metadata required by the `hub.uplink` job handler.
pub async fn load_document_for_uplink(
    db: &Database,
    document_id: &str,
) -> Result<Option<DocumentUplinkRow>> {
    let mut read = db.begin_read().await?;
    // One Restricted space is enough, however many others hold the document.
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT d.id, d.file_path, d.file_name, d.mime_type, d.checksum, d.size_bytes, \
                d.canonical_url, d.owner_conversation_id, \
                CASE WHEN EXISTS( \
                        SELECT 1 FROM document_space_memberships m WHERE m.document_id = d.id) \
                    THEN EXISTS( \
                        SELECT 1 FROM document_space_memberships m \
                        JOIN conversation_spaces cs ON cs.id = m.space_id \
                        WHERE m.document_id = d.id AND {}) \
                    ELSE EXISTS( \
                        SELECT 1 FROM hub_host_settings \
                        WHERE id = 1 AND default_vault_sensitivity = 'restricted') \
                END AS is_restricted \
         FROM documents d WHERE d.id = ?",
        restricted_space_sql()
    )))
    .bind(document_id)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to load document for uplink: {err}")))?;
    read.commit().await?;

    Ok(row.map(|row| {
        let owner: Option<String> = row.get("owner_conversation_id");
        DocumentUplinkRow {
            id: row.get("id"),
            file_path: row.get("file_path"),
            file_name: row.get("file_name"),
            mime_type: row.get("mime_type"),
            checksum: row.get("checksum"),
            size_bytes: u64::try_from(row.get::<i64, _>("size_bytes")).unwrap_or(0),
            canonical_url: row.get("canonical_url"),
            is_chat_attachment: owner.is_some(),
            is_restricted: row.get("is_restricted"),
        }
    }))
}

/// Loads a local memory item for `hub.memory_forward` forwarding.
pub async fn load_memory_item_for_forwarding(
    db: &Database,
    memory_item_id: &str,
) -> Result<Option<MemoryForwardRow>> {
    let mut read = db.begin_read().await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT i.id, i.kind, i.label, i.state, i.superseded_by, c.space_id AS conv_space_id, \
                c.explorer_root, c.program_id, c.review_id, \
                a.scope_kind, a.scope_key, a.valid_from, a.valid_until, a.verified_at, \
                COALESCE(a.forgotten, 0) AS forgotten, \
                EXISTS( \
                    SELECT 1 FROM conversation_spaces cs \
                    WHERE (cs.id = c.space_id \
                           OR (a.scope_kind = 'space' AND cs.id = a.scope_key)) \
                      AND {} \
                ) AS is_restricted \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         WHERE i.id = ?",
        restricted_space_sql()
    )))
    .bind(memory_item_id)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to load memory for forwarding: {err}")))?;
    read.commit().await?;

    Ok(row.map(|row| MemoryForwardRow {
        id: row.get("id"),
        kind: row.get("kind"),
        statement: row.get("label"),
        scope_kind: row.get("scope_kind"),
        scope_key: row.get("scope_key"),
        conv_space_id: row.get("conv_space_id"),
        explorer_root: row.get("explorer_root"),
        program_id: row.get("program_id"),
        review_id: row.get("review_id"),
        valid_from: row.get("valid_from"),
        valid_until: row.get("valid_until"),
        verified_at: row.get("verified_at"),
        forgotten: row.get::<i64, _>("forgotten") != 0,
        state: row.get("state"),
        superseded_by: row.get("superseded_by"),
        is_restricted: row.get("is_restricted"),
    }))
}
