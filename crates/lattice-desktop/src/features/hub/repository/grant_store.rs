//! Per-request SQLite `GrantStore` plus headless client lifecycle operations.

use crate::features::hub::scope::{
    decode_capabilities, decode_vault_selector, encode_capabilities, encode_vault_selector,
};
use async_trait::async_trait;
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ClientId, Grant, GrantableSensitivity, HubError, HubResult, TokenDigest,
};
use lattice_hub::ports::GrantStore;
use sqlx::Row;
use std::str::FromStr;

/// Non-secret metadata for a registered hub client (used by CLI `client list`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubClientSummary {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub revoked_at: Option<String>,
    pub read_ceiling: Option<String>,
    pub capabilities: String,
}

/// Newly created client record containing the one-time plaintext bearer token.
#[derive(Clone)]
pub struct CreatedHubClient {
    pub id: ClientId,
    pub name: String,
    pub token: String,
}

impl std::fmt::Debug for CreatedHubClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedHubClient")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

/// SQLite-backed [`GrantStore`] evaluating token revocation and grant state
/// on every request with zero stale caching.
#[derive(Clone)]
pub struct SqlGrantStore {
    database: Database,
}

impl SqlGrantStore {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
}

#[async_trait]
impl GrantStore for SqlGrantStore {
    async fn by_token(&self, digest: &TokenDigest) -> HubResult<Option<(ClientId, Grant)>> {
        let mut read = self
            .database
            .begin_read()
            .await
            .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
        let row = sqlx::query(
            "SELECT c.id, g.read_vaults_json, g.read_ceiling, \
                    g.include_personal_memory, g.write_vaults_json, \
                    g.capabilities, g.auto_accept_pool_memory \
             FROM hub_clients c \
             JOIN hub_grants g ON g.client_id = c.id \
             WHERE c.token_digest = ? AND c.revoked_at IS NULL",
        )
        .bind(digest.as_bytes().as_slice())
        .fetch_optional(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to query hub grant: {err}")))?;
        read.commit()
            .await
            .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

        let Some(row) = row else {
            return Ok(None);
        };

        let client_id_raw: String = row.get("id");
        let read_vaults_json: String = row.get("read_vaults_json");
        let read_ceiling_raw: Option<String> = row.get("read_ceiling");
        let include_personal: i64 = row.get("include_personal_memory");
        let write_vaults_json: String = row.get("write_vaults_json");
        let capabilities_raw: String = row.get("capabilities");
        let auto_accept: i64 = row.get("auto_accept_pool_memory");

        let client_id = ClientId::new(client_id_raw)
            .map_err(|err| HubError::Internal(format!("invalid hub_clients.id: {err}")))?;
        let read_vaults = decode_vault_selector(&read_vaults_json)?;
        let write_vaults = decode_vault_selector(&write_vaults_json)?;
        let read_ceiling = match read_ceiling_raw {
            Some(raw) => Some(GrantableSensitivity::from_str(&raw).map_err(|err| {
                HubError::Internal(format!("invalid hub_grants.read_ceiling: {err}"))
            })?),
            None => None,
        };
        let capabilities = decode_capabilities(&capabilities_raw)?;

        let grant = Grant::new(
            read_vaults,
            read_ceiling,
            include_personal != 0,
            write_vaults,
            capabilities,
            auto_accept != 0,
        )
        .map_err(|err| HubError::Internal(format!("invalid persisted hub grant: {err}")))?;

        Ok(Some((client_id, grant)))
    }
}

/// Generates a 256-bit cryptographically random bearer token and its SHA-256
/// digest using the canonical `lattice_mcp` helpers.
pub fn generate_bearer_token() -> (String, TokenDigest) {
    lattice_mcp::generate_bearer_token()
}

/// Computes the SHA-256 digest stored in `hub_clients.token_digest`.
pub fn hash_bearer_token(token: &str) -> TokenDigest {
    lattice_mcp::hash_token(token)
}

/// Inserts a new client and its grant in one write transaction, returning the
/// one-time plaintext bearer token.
pub async fn create_client(
    db: &Database,
    name: &str,
    grant: &Grant,
) -> HubResult<CreatedHubClient> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(HubError::InvalidQuery("client name cannot be empty".into()));
    }
    let id = lattice_hub::generate_client_id();
    let (token, digest) = generate_bearer_token();
    let now = Utc::now().to_rfc3339();
    let read_vaults_json = encode_vault_selector(grant.read_vaults())?;
    let write_vaults_json = encode_vault_selector(grant.write_vaults())?;
    let read_ceiling = grant.read_ceiling().map(GrantableSensitivity::as_str);
    let capabilities = encode_capabilities(grant.capabilities());

    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    sqlx::query(
        "INSERT INTO hub_clients (id, name, token_digest, created_at, revoked_at) \
         VALUES (?, ?, ?, ?, NULL)",
    )
    .bind(id.as_str())
    .bind(trimmed)
    .bind(digest.as_bytes().as_slice())
    .bind(&now)
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to insert hub client: {err}")))?;

    sqlx::query(
        "INSERT INTO hub_grants \
            (client_id, read_vaults_json, read_ceiling, include_personal_memory, \
             write_vaults_json, capabilities, auto_accept_pool_memory) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id.as_str())
    .bind(&read_vaults_json)
    .bind(read_ceiling)
    .bind(i64::from(grant.include_personal_memory()))
    .bind(&write_vaults_json)
    .bind(&capabilities)
    .bind(i64::from(grant.auto_accept_pool_memory()))
    .execute(&mut *tx)
    .await
    .map_err(|err| HubError::Internal(format!("failed to insert hub grant: {err}")))?;

    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit write tx: {err}")))?;

    Ok(CreatedHubClient {
        id,
        name: trimmed.to_owned(),
        token,
    })
}

/// Revokes a client immediately by setting `revoked_at`. Returns `true` if an
/// active client row was revoked.
pub async fn revoke_client(db: &Database, client_id: &str) -> HubResult<bool> {
    let now = Utc::now().to_rfc3339();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    let outcome =
        sqlx::query("UPDATE hub_clients SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(&now)
            .bind(client_id)
            .execute(&mut *tx)
            .await
            .map_err(|err| HubError::Internal(format!("failed to revoke hub client: {err}")))?;
    tx.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit write tx: {err}")))?;
    Ok(outcome.rows_affected() > 0)
}

/// Lists all registered hub clients without exposing token material.
pub async fn list_clients(db: &Database) -> HubResult<Vec<HubClientSummary>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let rows = sqlx::query(
        "SELECT c.id, c.name, c.created_at, c.revoked_at, g.read_ceiling, g.capabilities \
         FROM hub_clients c \
         LEFT JOIN hub_grants g ON g.client_id = c.id \
         ORDER BY c.created_at ASC, c.id ASC",
    )
    .fetch_all(&mut *read)
    .await
    .map_err(|err| HubError::Internal(format!("failed to list hub clients: {err}")))?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    Ok(rows
        .into_iter()
        .map(|row| HubClientSummary {
            id: row.get("id"),
            name: row.get("name"),
            created_at: row.get("created_at"),
            revoked_at: row.get("revoked_at"),
            read_ceiling: row.get("read_ceiling"),
            capabilities: row
                .get::<Option<String>, _>("capabilities")
                .unwrap_or_default(),
        })
        .collect())
}
