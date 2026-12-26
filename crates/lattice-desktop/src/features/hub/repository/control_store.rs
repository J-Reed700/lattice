//! SQLite persistence for the Memory Hub Control Plane:
//! - Detailed clients, live grant updates, and atomic token rotation
//! - Space vault listing and what the read paths currently serve of a memory
//! - In-app host settings (`hub_host_settings`)
//! - Keyset-paginated metadata-only `hub_audit` queries & streamed batch reads
//! - Document provenance lookup and staged-blob telemetry

use crate::features::hub::repository::grant_store;
use crate::features::hub::scope::{
    decode_capabilities, decode_vault_selector, encode_capabilities, encode_vault_selector,
    parse_sensitivity,
};
use crate::infrastructure::persistence::memory_ledger::{
    memory_shared_space_sql, MEMORY_CURRENT_FILTER_SQL, MEMORY_STATE_READY_FILTER_SQL,
};
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    AuditOutcomeClass, ClientId, Grant, GrantableSensitivity, HubError, HubResult, MemoryExposure,
    MemoryVisibilityTarget, Sensitivity, VaultId, VaultMeta,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};
use std::str::FromStr;

/// Default and maximum page size for `hub_audit` queries (protocol/UI budget).
pub const DEFAULT_AUDIT_PAGE_SIZE: u32 = 50;
pub const MAX_AUDIT_PAGE_SIZE: u32 = 200;

/// Detailed client row including full persisted [`Grant`] and last audit timestamp.
#[derive(Debug, Clone)]
pub struct DetailedHubClient {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub revoked_at: Option<String>,
    pub last_seen_at: Option<String>,
    pub grant: Grant,
}

/// Space/vault summary for the Vaults & Sensitivity control plane.
#[derive(Debug, Clone)]
pub struct HubVaultSummaryRow {
    pub space_id: String,
    pub name: String,
    pub icon: Option<String>,
    pub accent_color: Option<String>,
    pub sensitivity: Sensitivity,
    pub is_archived: bool,
    pub document_count: u32,
    pub memory_count: u32,
    pub auto_push_enabled: bool,
}

/// Singleton persisted in-app Memory Hub HTTP host settings (`hub_host_settings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubHostSettingsRow {
    pub enabled: bool,
    pub auto_start: bool,
    pub bind_addr: String,
    pub allow_hosts: Vec<String>,
    pub allow_origins: Vec<String>,
    pub default_vault_sensitivity: Sensitivity,
    pub updated_at: String,
}

impl HubHostSettingsRow {
    /// Whether a server started with `other` serves the same content to the same
    /// callers.
    pub fn exposes_the_same_as(&self, other: &Self) -> bool {
        self.default_vault_sensitivity == other.default_vault_sensitivity
            && self.allow_hosts == other.allow_hosts
            && self.allow_origins == other.allow_origins
    }
}

/// The part of [`HubHostSettingsRow`] that the server's own form saves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubHostConfig {
    pub enabled: bool,
    pub auto_start: bool,
    pub bind_addr: String,
    pub allow_hosts: Vec<String>,
    pub allow_origins: Vec<String>,
}

impl Default for HubHostSettingsRow {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_start: false,
            bind_addr: "127.0.0.1:7420".to_owned(),
            allow_hosts: Vec::new(),
            allow_origins: Vec::new(),
            default_vault_sensitivity: Sensitivity::Personal,
            updated_at: "1970-01-01T00:00:00Z".to_owned(),
        }
    }
}

/// Keyset cursor for `hub_audit` ordered by `(at DESC, id DESC)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditCursor {
    pub at: String,
    pub id: i64,
}

impl AuditCursor {
    pub fn encode(&self) -> String {
        let raw = format!("{}\x1f{}", self.at, self.id);
        let mut out = String::with_capacity(3 + raw.len() * 2);
        out.push_str("a1:");
        for b in raw.as_bytes() {
            use std::fmt::Write;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    pub fn decode(raw: &str) -> HubResult<Self> {
        let hex = raw.strip_prefix("a1:").ok_or(HubError::InvalidCursor)?;
        if hex.is_empty() || !hex.len().is_multiple_of(2) || hex.len() > 512 {
            return Err(HubError::InvalidCursor);
        }
        let bytes = hex::decode(hex).map_err(|_| HubError::InvalidCursor)?;
        let decoded = String::from_utf8(bytes).map_err(|_| HubError::InvalidCursor)?;
        let (at, id_str) = decoded.split_once('\x1f').ok_or(HubError::InvalidCursor)?;
        let id = id_str.parse::<i64>().map_err(|_| HubError::InvalidCursor)?;
        if at.is_empty() || id < 0 {
            return Err(HubError::InvalidCursor);
        }
        Ok(Self {
            at: at.to_owned(),
            id,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct AuditQueryFilter {
    pub client_id: Option<String>,
    pub operation: Option<String>,
    pub outcome_class: AuditOutcomeClass,
    pub cursor: Option<AuditCursor>,
    pub page_size: u32,
}

#[derive(Debug, Clone)]
pub struct HubAuditEntryRow {
    pub id: i64,
    pub at: String,
    pub client_id: String,
    pub client_name: Option<String>,
    pub operation: String,
    pub outcome: String,
    pub result_count: u32,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
pub struct HubAuditPage {
    pub entries: Vec<HubAuditEntryRow>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DocumentProvenanceRow {
    pub document_id: String,
    pub instance_id: String,
    pub client_id: Option<String>,
    pub client_name: Option<String>,
    pub trust: String,
    pub observed_at: String,
}

#[derive(Debug, Clone, Default)]
pub struct HubStagingStatusRow {
    pub blob_count: u32,
    pub total_bytes: u64,
    pub oldest_uploaded_at: Option<String>,
}

/// Lists all clients with full grant payloads and last-seen audit timestamp.
pub async fn list_clients_detailed(db: &Database) -> HubResult<Vec<DetailedHubClient>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let clients = list_clients_detailed_on(&mut read).await?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;
    Ok(clients)
}

async fn list_clients_detailed_on(
    conn: &mut SqliteConnection,
) -> HubResult<Vec<DetailedHubClient>> {
    let rows = sqlx::query(
        "SELECT c.id, c.name, c.created_at, c.revoked_at, \
                g.read_vaults_json, g.read_ceiling, g.include_personal_memory, \
                g.write_vaults_json, g.capabilities, g.auto_accept_pool_memory, \
                (SELECT MAX(a.at) FROM hub_audit a WHERE a.client_id = c.id) AS last_seen_at \
         FROM hub_clients c \
         JOIN hub_grants g ON g.client_id = c.id \
         ORDER BY (c.revoked_at IS NOT NULL) ASC, c.created_at DESC, c.id ASC",
    )
    .fetch_all(conn)
    .await
    .map_err(|e| HubError::Internal(format!("failed to list detailed hub clients: {e}")))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let grant = decode_grant_row(&row)?;
        out.push(DetailedHubClient {
            id: row.get("id"),
            name: row.get("name"),
            created_at: row.get("created_at"),
            revoked_at: row.get("revoked_at"),
            last_seen_at: row.get("last_seen_at"),
            grant,
        });
    }
    Ok(out)
}

/// Loads all active (non-revoked) clients as `(ClientId, name, Grant)` for pure
/// `lattice_hub::Policy` evaluation.
pub async fn list_active_client_grants(db: &Database) -> HubResult<Vec<(ClientId, String, Grant)>> {
    active_grants(list_clients_detailed(db).await?)
}

/// [`list_active_client_grants`] inside the caller's transaction.
pub(super) async fn list_active_client_grants_on(
    conn: &mut SqliteConnection,
) -> HubResult<Vec<(ClientId, String, Grant)>> {
    active_grants(list_clients_detailed_on(conn).await?)
}

fn active_grants(clients: Vec<DetailedHubClient>) -> HubResult<Vec<(ClientId, String, Grant)>> {
    let mut out = Vec::new();
    for client in clients {
        if client.revoked_at.is_some() {
            continue;
        }
        let cid = ClientId::new(client.id)
            .map_err(|e| HubError::Internal(format!("invalid client_id: {e}")))?;
        out.push((cid, client.name, client.grant));
    }
    Ok(out)
}

/// Updates an active client's grant atomically. Takes effect on the very next
/// HTTP request because `SqlGrantStore` reads grants per request.
pub async fn update_client_grant(db: &Database, client_id: &str, grant: &Grant) -> HubResult<()> {
    let read_vaults_json = encode_vault_selector(grant.read_vaults())?;
    let write_vaults_json = encode_vault_selector(grant.write_vaults())?;
    let read_ceiling = grant.read_ceiling().map(GrantableSensitivity::as_str);
    let capabilities = encode_capabilities(grant.capabilities());

    let mut tx = db
        .begin_write()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin write tx: {e}")))?;
    let active: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM hub_clients WHERE id = ? AND revoked_at IS NULL")
            .bind(client_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| HubError::Internal(format!("failed to check hub client: {e}")))?;
    if active.is_none() {
        return Err(HubError::NotFound);
    }

    sqlx::query(
        "UPDATE hub_grants \
         SET read_vaults_json = ?, read_ceiling = ?, include_personal_memory = ?, \
             write_vaults_json = ?, capabilities = ?, auto_accept_pool_memory = ? \
         WHERE client_id = ?",
    )
    .bind(&read_vaults_json)
    .bind(read_ceiling)
    .bind(i64::from(grant.include_personal_memory()))
    .bind(&write_vaults_json)
    .bind(&capabilities)
    .bind(i64::from(grant.auto_accept_pool_memory()))
    .bind(client_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| HubError::Internal(format!("failed to update hub grant: {e}")))?;
    tx.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit write tx: {e}")))?;
    Ok(())
}

/// Atomically rotates an active client's bearer token, invalidating the old token
/// immediately and returning the client's name and new one-time plaintext token.
pub async fn rotate_client_token(db: &Database, client_id: &str) -> HubResult<(String, String)> {
    let (token, digest) = grant_store::generate_bearer_token();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin write tx: {e}")))?;
    let name: String = sqlx::query_scalar(
        "UPDATE hub_clients SET token_digest = ? WHERE id = ? AND revoked_at IS NULL \
         RETURNING name",
    )
    .bind(digest.as_bytes().as_slice())
    .bind(client_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| HubError::Internal(format!("failed to rotate client token: {e}")))?
    .ok_or(HubError::NotFound)?;
    tx.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit write tx: {e}")))?;
    Ok((name, token))
}

/// Lists every Space with its sensitivity, doc count, count of memories served
/// to clients, and spoke auto-push status. Archiving a Space hides it in the
/// app but not from clients, so archived ones are listed too, last.
pub async fn list_vaults(db: &Database) -> HubResult<Vec<HubVaultSummaryRow>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let sql = format!(
        "SELECT cs.id, cs.name, cs.icon, cs.accent_color, cs.sensitivity, \
                cs.is_archived, \
                COALESCE(us.enabled, 0) AS auto_push_enabled, \
                (SELECT COUNT(DISTINCT dsm.document_id) \
                 FROM document_space_memberships dsm \
                 JOIN documents d ON d.id = dsm.document_id \
                 WHERE dsm.space_id = cs.id AND d.owner_conversation_id IS NULL) AS doc_count, \
                COALESCE(mem.mem_count, 0) AS mem_count \
         FROM conversation_spaces cs \
         LEFT JOIN hub_uplink_spaces us ON us.space_id = cs.id \
         LEFT JOIN ( \
             SELECT {} AS space_id, COUNT(*) AS mem_count \
             FROM conversation_memory_items i \
             JOIN conversations c ON c.id = i.conversation_id \
             LEFT JOIN conversation_memory_state s ON s.conversation_id = i.conversation_id \
             LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
             WHERE {MEMORY_CURRENT_FILTER_SQL} AND {MEMORY_STATE_READY_FILTER_SQL} \
             GROUP BY 1 \
         ) mem ON mem.space_id = cs.id \
         ORDER BY cs.is_archived ASC, cs.sort_order ASC, cs.name ASC",
        memory_shared_space_sql()
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .fetch_all(&mut *read)
        .await
        .map_err(|e| HubError::Internal(format!("failed to list hub vaults: {e}")))?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;

    let to_u32 = |v: i64| u32::try_from(v.max(0)).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let raw_sens: String = row.get("sensitivity");
        let sensitivity = parse_sensitivity(&raw_sens)?;
        out.push(HubVaultSummaryRow {
            space_id: row.get("id"),
            name: row.get("name"),
            icon: row.get("icon"),
            accent_color: row.get("accent_color"),
            sensitivity,
            is_archived: row.get::<i64, _>("is_archived") != 0,
            document_count: to_u32(row.get::<i64, _>("doc_count")),
            memory_count: to_u32(row.get::<i64, _>("mem_count")),
            auto_push_enabled: row.get::<i64, _>("auto_push_enabled") != 0,
        });
    }
    Ok(out)
}

/// Converts vault rows into pure [`VaultMeta`] descriptors for [`lattice_hub::Policy`].
pub fn vaults_to_meta(vaults: &[HubVaultSummaryRow]) -> HubResult<Vec<VaultMeta>> {
    vaults
        .iter()
        .map(|v| {
            Ok(VaultMeta {
                id: VaultId::new(v.space_id.clone())
                    .map_err(|e| HubError::Internal(format!("invalid vault id: {e}")))?,
                name: v.name.clone(),
                sensitivity: v.sensitivity,
            })
        })
        .collect()
}

/// Loads a memory's audience and which read paths carry it now, using the same
/// eligibility and fail-closed sensitivity rules as `memory_repo::recall_memories`
/// and `memory_sync_repo::list_memory_sync_entries`.
pub async fn load_memory_exposure(db: &Database, memory_id: &str) -> HubResult<MemoryExposure> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    // The same filters recall and the sync feed apply, so the preview never
    // promises a client a memory that those would leave out, or hides one that
    // sync still carries.
    let sql = format!(
        "SELECT i.kind, \
                COALESCE(({MEMORY_CURRENT_FILTER_SQL}) AND ({MEMORY_STATE_READY_FILTER_SQL}), 0) \
                    AS recallable, \
                COALESCE(COALESCE(a.forgotten, 0) = 0 AND ({MEMORY_STATE_READY_FILTER_SQL}), 0) \
                    AS syncable, \
                a.scope_kind, a.scope_key, \
                c.space_id AS conv_space_id, c.explorer_root, c.program_id, c.review_id, \
                cs.id AS conv_space_exists, cs.sensitivity AS conv_sensitivity, \
                cs_scope.id AS scope_space_exists, cs_scope.sensitivity AS scope_sensitivity \
         FROM conversation_memory_items i \
         JOIN conversations c ON c.id = i.conversation_id \
         LEFT JOIN conversation_memory_state s ON s.conversation_id = i.conversation_id \
         LEFT JOIN conversation_memory_attributes a ON a.item_id = i.id \
         LEFT JOIN conversation_spaces cs ON cs.id = c.space_id \
         LEFT JOIN conversation_spaces cs_scope ON a.scope_kind = 'space' AND cs_scope.id = a.scope_key \
         WHERE i.id = ?"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(memory_id)
        .fetch_optional(&mut *read)
        .await
        .map_err(|e| HubError::Internal(format!("failed to load memory visibility target: {e}")))?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;

    let Some(row) = row else {
        return Err(HubError::NotFound);
    };
    Ok(MemoryExposure {
        recallable: row.get::<i64, _>("recallable") != 0,
        syncable: row.get::<i64, _>("syncable") != 0,
        target: memory_visibility_target(&row)?,
    })
}

fn memory_visibility_target(row: &SqliteRow) -> HubResult<MemoryVisibilityTarget> {
    let kind: String = row.get("kind");
    let scope_kind: Option<String> = row.get("scope_kind");
    let scope_key: Option<String> = row.get("scope_key");
    let conv_space_id: Option<String> = row.get("conv_space_id");
    let explorer_root: Option<String> = row.get("explorer_root");
    let program_id: Option<String> = row.get("program_id");
    let review_id: Option<String> = row.get("review_id");
    let conv_space_exists: Option<String> = row.get("conv_space_exists");
    let conv_sens: Option<String> = row.get("conv_sensitivity");
    let scope_space_exists: Option<String> = row.get("scope_space_exists");
    let scope_sens: Option<String> = row.get("scope_sensitivity");

    match scope_kind.as_deref() {
        Some("personal") => {
            // Fail closed if the source conversation's space row is missing.
            let source_space_sensitivity = match (
                conv_space_id.as_deref(),
                conv_space_exists.as_deref(),
                conv_sens.as_deref(),
            ) {
                (Some(_), Some(_), Some(raw)) => Some(parse_sensitivity(raw)?),
                (Some(_), _, _) => Some(Sensitivity::Restricted),
                (None, _, _) => None,
            };
            Ok(MemoryVisibilityTarget::Personal {
                source_space_sensitivity,
            })
        }
        Some("space") => {
            let (Some(raw_id), Some(_), Some(raw_sens)) =
                (scope_key, scope_space_exists, scope_sens)
            else {
                return Ok(MemoryVisibilityTarget::PrivateScope {
                    scope_kind: "orphaned_space".to_owned(),
                });
            };
            let vault_id = VaultId::new(raw_id)
                .map_err(|e| HubError::Internal(format!("invalid vault id: {e}")))?;
            Ok(MemoryVisibilityTarget::Space {
                vault_id,
                sensitivity: parse_sensitivity(&raw_sens)?,
            })
        }
        None => {
            // Matches `memory_repo.rs`: implicit space inheritance applies ONLY to
            // shared kinds in plain space chats (not Explorer/Studio/Review chats)
            // whose space still exists.
            let is_shared_kind = matches!(kind.as_str(), "user_fact" | "preference" | "goal");
            let is_plain_chat =
                explorer_root.is_none() && program_id.is_none() && review_id.is_none();
            if !is_shared_kind || !is_plain_chat {
                return Ok(MemoryVisibilityTarget::PrivateScope {
                    scope_kind: "conversation".to_owned(),
                });
            }
            let (Some(raw_id), Some(_), Some(raw_sens)) =
                (conv_space_id, conv_space_exists, conv_sens)
            else {
                return Ok(MemoryVisibilityTarget::PrivateScope {
                    scope_kind: "orphaned_space".to_owned(),
                });
            };
            let vault_id = VaultId::new(raw_id)
                .map_err(|e| HubError::Internal(format!("invalid vault id: {e}")))?;
            Ok(MemoryVisibilityTarget::Space {
                vault_id,
                sensitivity: parse_sensitivity(&raw_sens)?,
            })
        }
        Some(other) => Ok(MemoryVisibilityTarget::PrivateScope {
            scope_kind: other.to_owned(),
        }),
    }
}

/// Loads persisted in-app host settings (`hub_host_settings`).
pub async fn load_host_settings(db: &Database) -> HubResult<HubHostSettingsRow> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let row = sqlx::query(
        "SELECT enabled, auto_start, bind_addr, allow_hosts_json, allow_origins_json, \
                default_vault_sensitivity, updated_at \
         FROM hub_host_settings WHERE id = 1",
    )
    .fetch_optional(&mut *read)
    .await
    .map_err(|e| HubError::Internal(format!("failed to load hub host settings: {e}")))?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;

    let Some(row) = row else {
        return Ok(HubHostSettingsRow::default());
    };
    let hosts_json: String = row.get("allow_hosts_json");
    let origins_json: String = row.get("allow_origins_json");
    let raw_sens: String = row.get("default_vault_sensitivity");
    Ok(HubHostSettingsRow {
        enabled: row.get::<i64, _>("enabled") != 0,
        auto_start: row.get::<i64, _>("auto_start") != 0,
        bind_addr: row.get("bind_addr"),
        allow_hosts: serde_json::from_str(&hosts_json).unwrap_or_default(),
        allow_origins: serde_json::from_str(&origins_json).unwrap_or_default(),
        default_vault_sensitivity: parse_sensitivity(&raw_sens)?,
        updated_at: row.get("updated_at"),
    })
}

/// Saves how the in-app server runs and whom it lets in. The level of documents
/// in no space is left alone: it is changed by [`set_default_vault_sensitivity`]
/// only, so that saving a form opened earlier cannot put an older level back.
pub async fn save_host_config(db: &Database, config: &HubHostConfig) -> HubResult<()> {
    let hosts_json = serde_json::to_string(&config.allow_hosts)
        .map_err(|e| HubError::Internal(format!("failed to serialize allow_hosts: {e}")))?;
    let origins_json = serde_json::to_string(&config.allow_origins)
        .map_err(|e| HubError::Internal(format!("failed to serialize allow_origins: {e}")))?;

    let mut tx = db
        .begin_write()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin write tx: {e}")))?;
    sqlx::query(
        "UPDATE hub_host_settings \
         SET enabled = ?, auto_start = ?, bind_addr = ?, allow_hosts_json = ?, \
             allow_origins_json = ?, updated_at = ? \
         WHERE id = 1",
    )
    .bind(i64::from(config.enabled))
    .bind(i64::from(config.auto_start))
    .bind(&config.bind_addr)
    .bind(&hosts_json)
    .bind(&origins_json)
    .bind(Utc::now().to_rfc3339())
    .execute(&mut *tx)
    .await
    .map_err(|e| HubError::Internal(format!("failed to save hub host settings: {e}")))?;
    tx.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit write tx: {e}")))?;
    Ok(())
}

/// Records whether the user wants the in-app server on, and nothing else.
pub async fn set_host_enabled(db: &Database, enabled: bool) -> HubResult<()> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin write tx: {e}")))?;
    sqlx::query("UPDATE hub_host_settings SET enabled = ?, updated_at = ? WHERE id = 1")
        .bind(i64::from(enabled))
        .bind(Utc::now().to_rfc3339())
        .execute(&mut *tx)
        .await
        .map_err(|e| HubError::Internal(format!("failed to switch the hub host: {e}")))?;
    tx.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit write tx: {e}")))?;
    Ok(())
}

/// Updates only `default_vault_sensitivity` (firing the scope-generation trigger).
pub async fn set_default_vault_sensitivity(
    db: &Database,
    sensitivity: Sensitivity,
) -> HubResult<()> {
    let now = Utc::now().to_rfc3339();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin write tx: {e}")))?;
    sqlx::query(
        "UPDATE hub_host_settings SET default_vault_sensitivity = ?, updated_at = ? WHERE id = 1",
    )
    .bind(sensitivity.as_str())
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|e| HubError::Internal(format!("failed to update default sensitivity: {e}")))?;
    tx.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit write tx: {e}")))?;
    Ok(())
}

/// Counts currently pending proposals for the sidebar badge.
pub async fn count_pending_proposals(db: &Database) -> HubResult<u32> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM hub_proposals WHERE state = 'pending'")
            .fetch_one(&mut *read)
            .await
            .map_err(|e| HubError::Internal(format!("failed to count pending proposals: {e}")))?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;
    Ok(u32::try_from(count.max(0)).unwrap_or(u32::MAX))
}

/// Lists pending proposal IDs strictly owned by the user (`provenance.trust == 'owner'`
/// and `evidence_trust == 'owner'`). Untrusted and external-client proposals are never returned.
pub async fn list_owner_pending_proposal_ids(db: &Database) -> HubResult<Vec<String>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM hub_proposals \
         WHERE state = 'pending' \
           AND evidence_trust = 'owner' \
           AND json_extract(provenance_json, '$.trust') = 'owner' \
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(&mut *read)
    .await
    .map_err(|e| HubError::Internal(format!("failed to list owner proposals: {e}")))?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;
    Ok(ids)
}

/// Keyset-paginated metadata-only `hub_audit` query ordered by `(at DESC, id DESC)`.
pub async fn list_audit_entries(
    db: &Database,
    filter: &AuditQueryFilter,
) -> HubResult<HubAuditPage> {
    let page_size = filter.page_size.clamp(1, MAX_AUDIT_PAGE_SIZE) as usize;
    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT a.id, a.at, a.client_id, c.name AS client_name, \
                a.operation, a.outcome, a.result_ids_json, a.latency_ms \
         FROM hub_audit a \
         LEFT JOIN hub_clients c ON c.id = a.client_id \
         WHERE 1 = 1",
    );

    if let Some(cid) = filter
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(" AND a.client_id = ").push_bind(cid.to_owned());
    }
    if let Some(op) = filter
        .operation
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(" AND a.operation = ").push_bind(op.to_owned());
    }
    match filter.outcome_class {
        AuditOutcomeClass::All => {}
        AuditOutcomeClass::Ok => {
            qb.push(" AND a.outcome = 'ok'");
        }
        AuditOutcomeClass::Denied => {
            qb.push(" AND a.outcome LIKE 'denied:%'");
        }
        AuditOutcomeClass::Error => {
            qb.push(" AND a.outcome != 'ok' AND a.outcome NOT LIKE 'denied:%'");
        }
    }
    if let Some(cursor) = &filter.cursor {
        qb.push(" AND (a.at < ")
            .push_bind(cursor.at.clone())
            .push(" OR (a.at = ")
            .push_bind(cursor.at.clone())
            .push(" AND a.id < ")
            .push_bind(cursor.id)
            .push("))");
    }
    qb.push(" ORDER BY a.at DESC, a.id DESC LIMIT ")
        .push_bind((page_size + 1) as i64);

    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let mut rows = qb
        .build()
        .fetch_all(&mut *read)
        .await
        .map_err(|e| HubError::Internal(format!("failed to query hub_audit: {e}")))?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;

    let has_more = rows.len() > page_size;
    rows.truncate(page_size);

    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let ids_json: String = row.get("result_ids_json");
        let result_count = serde_json::from_str::<Vec<String>>(&ids_json)
            .map(|v| u32::try_from(v.len()).unwrap_or(u32::MAX))
            .unwrap_or(0);
        entries.push(HubAuditEntryRow {
            id: row.get("id"),
            at: row.get("at"),
            client_id: row.get("client_id"),
            client_name: row.get("client_name"),
            operation: row.get("operation"),
            outcome: row.get("outcome"),
            result_count,
            latency_ms: u64::try_from(row.get::<i64, _>("latency_ms").max(0)).unwrap_or(0),
        });
    }

    let next_cursor = if has_more {
        entries.last().map(|e| {
            AuditCursor {
                at: e.at.clone(),
                id: e.id,
            }
            .encode()
        })
    } else {
        None
    };

    Ok(HubAuditPage {
        entries,
        next_cursor,
    })
}

/// Fetches provenance metadata for a Library document (`document_provenance`).
pub async fn get_document_provenance(
    db: &Database,
    document_id: &str,
) -> HubResult<Option<DocumentProvenanceRow>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let row = sqlx::query(
        "SELECT dp.document_id, dp.instance_id, dp.client_id, c.name AS client_name, \
                dp.trust, dp.observed_at \
         FROM document_provenance dp \
         LEFT JOIN hub_clients c ON c.id = dp.client_id \
         WHERE dp.document_id = ?",
    )
    .bind(document_id)
    .fetch_optional(&mut *read)
    .await
    .map_err(|e| HubError::Internal(format!("failed to query document_provenance: {e}")))?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;

    Ok(row.map(|r| DocumentProvenanceRow {
        document_id: r.get("document_id"),
        instance_id: r.get("instance_id"),
        client_id: r.get("client_id"),
        client_name: r.get("client_name"),
        trust: r.get("trust"),
        observed_at: r.get("observed_at"),
    }))
}

/// Summarizes staged upload blobs (`hub_staged_blobs`) for Storage diagnostics.
pub async fn get_staging_status(db: &Database) -> HubResult<HubStagingStatusRow> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let row = sqlx::query(
        "SELECT COUNT(*) AS cnt, COALESCE(SUM(size_bytes), 0) AS bytes, MIN(uploaded_at) AS oldest \
         FROM hub_staged_blobs",
    )
    .fetch_one(&mut *read)
    .await
    .map_err(|e| HubError::Internal(format!("failed to query hub_staged_blobs: {e}")))?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;

    Ok(HubStagingStatusRow {
        blob_count: u32::try_from(row.get::<i64, _>("cnt").max(0)).unwrap_or(u32::MAX),
        total_bytes: u64::try_from(row.get::<i64, _>("bytes").max(0)).unwrap_or(0),
        oldest_uploaded_at: row.get("oldest"),
    })
}

fn decode_grant_row(row: &sqlx::sqlite::SqliteRow) -> HubResult<Grant> {
    let read_vaults_json: String = row.get("read_vaults_json");
    let write_vaults_json: String = row.get("write_vaults_json");
    let read_ceiling_raw: Option<String> = row.get("read_ceiling");
    let include_personal: i64 = row.get("include_personal_memory");
    let capabilities_raw: String = row.get("capabilities");
    let auto_accept: i64 = row.get("auto_accept_pool_memory");

    let read_vaults = decode_vault_selector(&read_vaults_json)?;
    let write_vaults = decode_vault_selector(&write_vaults_json)?;
    let read_ceiling = match read_ceiling_raw {
        Some(raw) => Some(
            GrantableSensitivity::from_str(&raw)
                .map_err(|e| HubError::Internal(format!("invalid read_ceiling: {e}")))?,
        ),
        None => None,
    };
    let capabilities = decode_capabilities(&capabilities_raw)?;
    Grant::new(
        read_vaults,
        read_ceiling,
        include_personal != 0,
        write_vaults,
        capabilities,
        auto_accept != 0,
    )
    .map_err(|e| HubError::Internal(format!("invalid persisted grant: {e}")))
}
