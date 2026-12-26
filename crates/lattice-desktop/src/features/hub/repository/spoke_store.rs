//! SQLite persistence for spoke uplink settings, memory forwarding, and
//! auto-push space toggles.

use crate::features::hub::spoke_client::SpokeHttpClient;
use chrono::Utc;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_hub::domain::{HubError, HubResult};
use sqlx::Row;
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
    /// `true` if the document belongs to ANY space with `restricted` (or
    /// unrecognized) sensitivity (max-sensitivity dominance).
    pub has_restricted_space: bool,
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
    /// `true` if either the source conversation's space or `scope_key` space
    /// has `restricted` (or unrecognized) sensitivity.
    pub is_restricted_space: bool,
}

/// Reads the singleton spoke configuration row.
pub async fn load_spoke_settings(db: &Database) -> Result<SpokeSettings> {
    let mut read = db.begin_read().await?;
    let row = sqlx::query(
        "SELECT role, hub_url, credential_ref, memory_forwarding, allow_insecure_http \
         FROM hub_spoke_settings WHERE id = 1",
    )
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to load hub spoke settings: {err}")))?;
    read.commit().await?;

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
    let mut tx = db.begin_write().await?;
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
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to save hub spoke settings: {err}")))?;
    tx.commit().await?;
    Ok(())
}

/// Enables or disables automatic hub uplink for a space.
pub async fn set_uplink_space_enabled(db: &Database, space_id: &str, enabled: bool) -> Result<()> {
    set_uplink_space_mapping(db, space_id, enabled, None).await
}

/// Enables or disables automatic hub uplink for a space and optionally sets
/// its remote Memory Hub vault ID mapping.
///
/// Rejects enabling or mapping any space with `restricted` (or unrecognized)
/// sensitivity; disabling an existing row (`enabled == false` and
/// `remote_vault_id.is_none()`) remains permitted so previously-enabled spaces
/// upgraded to `restricted` can always be turned off.
pub async fn set_uplink_space_mapping(
    db: &Database,
    space_id: &str,
    enabled: bool,
    remote_vault_id: Option<&str>,
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let trimmed_remote = remote_vault_id.map(str::trim).filter(|s| !s.is_empty());
    let mut tx = db.begin_write().await?;
    if enabled || trimmed_remote.is_some() {
        let sensitivity: Option<String> =
            sqlx::query_scalar("SELECT sensitivity FROM conversation_spaces WHERE id = ?")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|err| {
                    AppError::Database(format!("Failed to check space sensitivity: {err}"))
                })?;
        let Some(sensitivity) = sensitivity else {
            return Err(AppError::NotFound(format!(
                "Space '{space_id}' does not exist"
            )));
        };
        if !matches!(sensitivity.as_str(), "public" | "personal" | "sensitive") {
            return Err(AppError::PermissionDenied(format!(
                "Restricted space '{space_id}' cannot be enabled for Memory Hub uplink"
            )));
        }
    }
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

/// Returns `true` when `space_id` exists in `conversation_spaces` with a
/// non-grantable (`restricted` or unrecognized) sensitivity.
pub async fn is_space_restricted(db: &Database, space_id: &str) -> Result<bool> {
    let mut read = db.begin_read().await?;
    let sensitivity: Option<String> =
        sqlx::query_scalar("SELECT sensitivity FROM conversation_spaces WHERE id = ?")
            .bind(space_id)
            .fetch_optional(&mut *read)
            .await
            .map_err(|err| {
                AppError::Database(format!("Failed to check space sensitivity: {err}"))
            })?;
    read.commit().await?;
    Ok(sensitivity
        .as_deref()
        .is_some_and(|sens| !matches!(sens, "public" | "personal" | "sensitive")))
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

/// Looks up the remote hub memory ID or pending hub proposal ID associated with
/// `local_memory_id`, checking `hub_pulled_memories` first and falling back to
/// `hub_forwarded_memories`.
pub async fn lookup_forwarded_target(
    db: &Database,
    local_memory_id: &str,
) -> Result<Option<ForwardedTarget>> {
    let mut read = db.begin_read().await?;
    let pulled: Option<String> = sqlx::query_scalar(
        "SELECT remote_memory_id FROM hub_pulled_memories \
         WHERE local_memory_id = ? \
         ORDER BY last_synced_at DESC LIMIT 1",
    )
    .bind(local_memory_id)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to look up pulled memory id: {err}")))?;
    if let Some(remote_id) = pulled {
        read.commit().await?;
        return Ok(Some(ForwardedTarget::RemoteMemory(remote_id)));
    }
    let forwarded = sqlx::query(
        "SELECT remote_memory_id, proposal_id FROM hub_forwarded_memories \
         WHERE local_memory_id = ?",
    )
    .bind(local_memory_id)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| {
        AppError::Database(format!("Failed to look up forwarded memory target: {err}"))
    })?;
    read.commit().await?;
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

/// Returns the local `space_id` for the first non-restricted space in
/// `space_ids` configured for automatic uplink (remote vault mapping is
/// resolved once inside `HubUplinkJobHandler::run` so chained mappings
/// `a -> b -> c` never occur).
///
/// Enforces max-sensitivity dominance: if *any* space in `space_ids` has
/// `restricted` (or unrecognized) sensitivity, returns `Ok(None)`.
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
        "SELECT u.space_id \
         FROM hub_uplink_spaces u \
         JOIN conversation_spaces s ON s.id = u.space_id \
         WHERE u.enabled = 1 \
           AND u.space_id IN (SELECT value FROM json_each(?)) \
           AND s.sensitivity IN ('public', 'personal', 'sensitive') \
           AND NOT EXISTS ( \
               SELECT 1 FROM conversation_spaces s_deny \
               WHERE s_deny.id IN (SELECT value FROM json_each(?)) \
                 AND s_deny.sensitivity NOT IN ('public', 'personal', 'sensitive') \
           ) \
         ORDER BY u.space_id ASC LIMIT 1",
    )
    .bind(&json)
    .bind(&json)
    .fetch_optional(&mut *read)
    .await
    .map_err(|err| AppError::Database(format!("Failed to query hub uplink spaces: {err}")))?;
    read.commit().await?;
    Ok(space_id)
}

/// Loads local document metadata required by the `hub.uplink` job handler,
/// including max-sensitivity dominance across all space memberships.
pub async fn load_document_for_uplink(
    db: &Database,
    document_id: &str,
) -> Result<Option<DocumentUplinkRow>> {
    let mut read = db.begin_read().await?;
    let row = sqlx::query(
        "SELECT d.id, d.file_path, d.file_name, d.mime_type, d.checksum, d.size_bytes, \
                d.canonical_url, d.owner_conversation_id, \
                EXISTS ( \
                    SELECT 1 FROM document_space_memberships m_deny \
                    JOIN conversation_spaces s_deny ON s_deny.id = m_deny.space_id \
                    WHERE m_deny.document_id = d.id \
                      AND s_deny.sensitivity NOT IN ('public', 'personal', 'sensitive') \
                ) AS has_restricted_space \
         FROM documents d WHERE d.id = ?",
    )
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
            has_restricted_space: row.get::<i64, _>("has_restricted_space") != 0,
        }
    }))
}

/// Loads a local memory item for `hub.memory_forward` forwarding, marking
/// `is_restricted_space` whenever either the source conversation's space or
/// `scope_key` references a `restricted` (or unrecognized sensitivity) space.
pub async fn load_memory_item_for_forwarding(
    db: &Database,
    memory_item_id: &str,
) -> Result<Option<MemoryForwardRow>> {
    let mut read = db.begin_read().await?;
    let row = sqlx::query(
        "SELECT i.id, i.kind, i.label, i.state, c.space_id AS conv_space_id, \
                c.explorer_root, c.program_id, c.review_id, \
                a.scope_kind, a.scope_key, a.valid_from, a.valid_until, a.verified_at, \
                COALESCE(a.forgotten, 0) AS forgotten, \
                ( \
                    (s_conv.id IS NOT NULL AND s_conv.sensitivity NOT IN ('public', 'personal', 'sensitive')) \
                    OR (a.scope_key IS NOT NULL AND s_scope.id IS NOT NULL AND s_scope.sensitivity NOT IN ('public', 'personal', 'sensitive')) \
                ) AS is_restricted_space \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_spaces s_conv ON s_conv.id = c.space_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         LEFT JOIN conversation_spaces s_scope ON s_scope.id = a.scope_key \
         WHERE i.id = ?",
    )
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
        is_restricted_space: row.get::<i64, _>("is_restricted_space") != 0,
    }))
}
