//! SQLite persistence for spoke uplink settings, memory forwarding, and
//! auto-push space toggles.

use chrono::Utc;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use sqlx::Row;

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
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub verified_at: Option<String>,
    pub forgotten: bool,
    pub state: String,
}

/// Reads the singleton spoke configuration row.
pub async fn load_spoke_settings(db: &Database) -> Result<SpokeSettings> {
    let mut read = db.begin_read().await?;
    let row = sqlx::query(
        "SELECT role, hub_url, credential_ref, memory_forwarding \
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
    })
}

/// Updates the singleton spoke configuration row.
pub async fn save_spoke_settings(db: &Database, settings: &SpokeSettings) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "INSERT INTO hub_spoke_settings (id, role, hub_url, credential_ref, memory_forwarding, updated_at) \
         VALUES (1, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET \
            role = excluded.role, \
            hub_url = excluded.hub_url, \
            credential_ref = excluded.credential_ref, \
            memory_forwarding = excluded.memory_forwarding, \
            updated_at = excluded.updated_at",
    )
    .bind(settings.role.as_str())
    .bind(settings.hub_url.as_deref())
    .bind(settings.credential_ref.as_deref())
    .bind(settings.memory_forwarding.as_str())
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

/// Records that a locally authored memory item was forwarded to the hub with
/// `operation_id`, enabling exact round-trip dedup during pull sync without
/// ever matching unrelated facts by text.
pub async fn record_forwarded_memory(
    db: &Database,
    local_memory_id: &str,
    operation_id: &str,
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "INSERT INTO hub_forwarded_memories (local_memory_id, operation_id, forwarded_at) \
         VALUES (?, ?, ?) \
         ON CONFLICT(local_memory_id) DO UPDATE SET \
            operation_id = excluded.operation_id, \
            forwarded_at = excluded.forwarded_at",
    )
    .bind(local_memory_id)
    .bind(operation_id)
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to record forwarded memory: {err}")))?;
    tx.commit().await?;
    Ok(())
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
    let row = sqlx::query(
        "SELECT id, file_path, file_name, mime_type, checksum, size_bytes, \
                canonical_url, owner_conversation_id \
         FROM documents WHERE id = ?",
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
        }
    }))
}

/// Loads a local memory item for `hub.memory_forward` forwarding.
pub async fn load_memory_item_for_forwarding(
    db: &Database,
    memory_item_id: &str,
) -> Result<Option<MemoryForwardRow>> {
    let mut read = db.begin_read().await?;
    let row = sqlx::query(
        "SELECT i.id, i.kind, i.label, i.state, c.space_id AS conv_space_id, \
                a.scope_kind, a.scope_key, a.valid_from, a.valid_until, a.verified_at, \
                COALESCE(a.forgotten, 0) AS forgotten \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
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
        valid_from: row.get("valid_from"),
        valid_until: row.get("valid_until"),
        verified_at: row.get("verified_at"),
        forgotten: row.get::<i64, _>("forgotten") != 0,
        state: row.get("state"),
    }))
}
