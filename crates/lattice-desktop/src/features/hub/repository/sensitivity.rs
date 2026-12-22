//! Changing a space's sensitivity, and working out who that lets in.
//!
//! The preview and the change load the same facts and ask the same policy. The
//! change does so inside its own write transaction, so a client that was added
//! or widened after the preview cannot slip through.

use crate::features::hub::repository::control_store::list_active_client_grants_on;
use crate::features::hub::scope::parse_sensitivity;
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ClientRef, CoFiledSpaces, HubError, HubResult, Sensitivity, SensitivityChangeImpact,
    SpaceReach, VaultId,
};
use lattice_hub::policy::Policy;
use sqlx::{Row, SqliteConnection};
use std::collections::HashMap;

/// A change to a space's sensitivity and the clients it affects.
#[derive(Debug)]
pub struct SensitivityChange {
    pub current: Sensitivity,
    pub next: Sensitivity,
    pub impact: SensitivityChangeImpact,
}

/// What became of a requested change.
#[derive(Debug)]
pub enum SensitivityChangeOutcome {
    Applied(SensitivityChange),
    /// Nothing was changed: these clients would gain access and were not among
    /// the ones the user confirmed.
    Unconfirmed(Vec<ClientRef>),
}

pub async fn preview_sensitivity_change(
    db: &Database,
    vault_id: &VaultId,
    next: Sensitivity,
) -> HubResult<SensitivityChange> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin read tx: {e}")))?;
    let change = evaluate_on(&mut read, vault_id, next).await?;
    read.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit read tx: {e}")))?;
    Ok(change)
}

/// Sets a space's sensitivity unless a client outside `confirmed_gaining` would
/// gain access. The `trg_hub_scope_spaces_au_sensitivity` trigger bumps
/// `hub_scope_state.generation` in the same transaction.
pub async fn set_space_sensitivity(
    db: &Database,
    vault_id: &VaultId,
    next: Sensitivity,
    confirmed_gaining: &[String],
) -> HubResult<SensitivityChangeOutcome> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(|e| HubError::Internal(format!("failed to begin write tx: {e}")))?;
    let change = evaluate_on(&mut tx, vault_id, next).await?;
    let unconfirmed: Vec<ClientRef> = change
        .impact
        .gaining_read
        .iter()
        .filter(|client| !confirmed_gaining.iter().any(|id| id == client.id.as_str()))
        .cloned()
        .collect();
    if !unconfirmed.is_empty() {
        return Ok(SensitivityChangeOutcome::Unconfirmed(unconfirmed));
    }

    sqlx::query("UPDATE conversation_spaces SET sensitivity = ?, updated_at = ? WHERE id = ?")
        .bind(next.as_str())
        .bind(Utc::now().to_rfc3339())
        .bind(vault_id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(|e| HubError::Internal(format!("failed to update space sensitivity: {e}")))?;
    tx.commit()
        .await
        .map_err(|e| HubError::Internal(format!("failed to commit write tx: {e}")))?;
    Ok(SensitivityChangeOutcome::Applied(change))
}

async fn evaluate_on(
    conn: &mut SqliteConnection,
    vault_id: &VaultId,
    next: Sensitivity,
) -> HubResult<SensitivityChange> {
    let rows = sqlx::query("SELECT id, sensitivity FROM conversation_spaces")
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| HubError::Internal(format!("failed to load space sensitivities: {e}")))?;
    let mut spaces: HashMap<String, Sensitivity> = HashMap::with_capacity(rows.len());
    for row in rows {
        let raw: String = row.get("sensitivity");
        spaces.insert(row.get("id"), parse_sensitivity(&raw)?);
    }
    let current = *spaces.get(vault_id.as_str()).ok_or(HubError::NotFound)?;
    let reach = load_space_reach_on(conn, vault_id, &spaces).await?;
    let clients = list_active_client_grants_on(conn).await?;
    let impact =
        Policy::new().evaluate_sensitivity_change_impact(vault_id, current, next, &reach, &clients);
    Ok(SensitivityChange {
        current,
        next,
        impact,
    })
}

async fn load_space_reach_on(
    conn: &mut SqliteConnection,
    vault_id: &VaultId,
    spaces: &HashMap<String, Sensitivity>,
) -> HubResult<SpaceReach> {
    // A chat whose memories are being rebuilt counts too: they are served again
    // once it is done, under the sensitivity chosen now.
    let has_personal_memories: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 FROM conversations c \
             JOIN conversation_memory_items i ON i.conversation_id = c.id \
             JOIN conversation_memory_attributes a ON a.item_id = i.id \
             WHERE c.space_id = ? AND a.scope_kind = 'personal' \
               AND COALESCE(a.forgotten, 0) = 0)",
    )
    .bind(vault_id.as_str())
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| HubError::Internal(format!("failed to check personal memories: {e}")))?;

    // One row per distinct set of other spaces, however many documents share it.
    let groups: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT json_group_array(space_id) FROM ( \
             SELECT here.document_id AS document_id, other.space_id AS space_id \
             FROM document_space_memberships here \
             JOIN documents d ON d.id = here.document_id AND d.owner_conversation_id IS NULL \
             JOIN document_space_memberships other \
                 ON other.document_id = here.document_id AND other.space_id <> here.space_id \
             WHERE here.space_id = ? \
             ORDER BY here.document_id, other.space_id \
         ) GROUP BY document_id",
    )
    .bind(vault_id.as_str())
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| HubError::Internal(format!("failed to load shared documents: {e}")))?;

    let mut co_filed = Vec::with_capacity(groups.len());
    for group in groups {
        let ids: Vec<String> = serde_json::from_str(&group)
            .map_err(|e| HubError::Internal(format!("invalid space list: {e}")))?;
        let highest = ids
            .iter()
            .filter_map(|id| spaces.get(id).copied())
            .max()
            .unwrap_or(Sensitivity::Public);
        let vault_ids = ids
            .into_iter()
            .map(VaultId::new)
            .collect::<Result<_, _>>()
            .map_err(|e| HubError::Internal(format!("invalid vault id: {e}")))?;
        co_filed.push(CoFiledSpaces { vault_ids, highest });
    }
    Ok(SpaceReach {
        has_personal_memories,
        co_filed,
    })
}
