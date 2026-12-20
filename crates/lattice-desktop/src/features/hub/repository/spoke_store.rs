//! SQLite persistence for spoke uplink settings and auto-push space toggles.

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

/// Persisted spoke uplink settings stored in `hub_spoke_settings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpokeSettings {
    pub role: SpokeRole,
    pub hub_url: Option<String>,
    pub credential_ref: Option<String>,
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

/// Reads the singleton spoke configuration row.
pub async fn load_spoke_settings(db: &Database) -> Result<SpokeSettings> {
    let mut read = db.begin_read().await?;
    let row =
        sqlx::query("SELECT role, hub_url, credential_ref FROM hub_spoke_settings WHERE id = 1")
            .fetch_optional(&mut *read)
            .await
            .map_err(|err| {
                AppError::Database(format!("Failed to load hub spoke settings: {err}"))
            })?;
    read.commit().await?;

    let Some(row) = row else {
        return Ok(SpokeSettings {
            role: SpokeRole::Hub,
            hub_url: None,
            credential_ref: None,
        });
    };
    let role_raw: String = row.get("role");
    let role = match role_raw.as_str() {
        "spoke" => SpokeRole::Spoke,
        _ => SpokeRole::Hub,
    };
    Ok(SpokeSettings {
        role,
        hub_url: row.get("hub_url"),
        credential_ref: row.get("credential_ref"),
    })
}

/// Updates the singleton spoke configuration row.
pub async fn save_spoke_settings(db: &Database, settings: &SpokeSettings) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "INSERT INTO hub_spoke_settings (id, role, hub_url, credential_ref, updated_at) \
         VALUES (1, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET \
            role = excluded.role, \
            hub_url = excluded.hub_url, \
            credential_ref = excluded.credential_ref, \
            updated_at = excluded.updated_at",
    )
    .bind(settings.role.as_str())
    .bind(settings.hub_url.as_deref())
    .bind(settings.credential_ref.as_deref())
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to save hub spoke settings: {err}")))?;
    tx.commit().await?;
    Ok(())
}

/// Enables or disables automatic hub uplink for a space.
pub async fn set_uplink_space_enabled(db: &Database, space_id: &str, enabled: bool) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "INSERT INTO hub_uplink_spaces (space_id, enabled, updated_at) \
         VALUES (?, ?, ?) \
         ON CONFLICT(space_id) DO UPDATE SET \
            enabled = excluded.enabled, \
            updated_at = excluded.updated_at",
    )
    .bind(space_id)
    .bind(i64::from(enabled))
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| AppError::Database(format!("Failed to update hub uplink space: {err}")))?;
    tx.commit().await?;
    Ok(())
}

/// Returns the first space in `space_ids` configured for automatic uplink.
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
        "SELECT space_id FROM hub_uplink_spaces \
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
