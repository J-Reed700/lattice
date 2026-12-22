//! Vault sensitivity, sensitivity-change impact previews, and spoke auto-push
//! toggles (`plugin:hub`).

use crate::features::hub::commands::map_hub_err;
use crate::features::hub::dto::{
    HubClientRefDto, HubSensitivityImpactDto, HubVaultDto, HubVaultsOverviewDto,
};
use crate::features::hub::repository::sensitivity::{
    self, SensitivityChange, SensitivityChangeOutcome,
};
use crate::features::hub::repository::{control_store, spoke_store};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{ClientRef, Sensitivity, VaultId};
use std::str::FromStr;

pub async fn hub_list_vaults_impl(db: &Database) -> Result<HubVaultsOverviewDto> {
    let host_settings = control_store::load_host_settings(db)
        .await
        .map_err(map_hub_err)?;
    let vaults = control_store::list_vaults(db).await.map_err(map_hub_err)?;
    Ok(HubVaultsOverviewDto {
        default_vault_sensitivity: host_settings.default_vault_sensitivity.as_str().to_owned(),
        vaults: vaults
            .into_iter()
            .map(|v| HubVaultDto {
                space_id: v.space_id,
                name: v.name,
                icon: v.icon,
                accent_color: v.accent_color,
                sensitivity: v.sensitivity.as_str().to_owned(),
                document_count: v.document_count,
                memory_count: v.memory_count,
                auto_push_enabled: v.auto_push_enabled,
                is_archived: v.is_archived,
            })
            .collect(),
    })
}

pub async fn hub_preview_sensitivity_change_impl(
    db: &Database,
    space_id: String,
    next_sensitivity: String,
) -> Result<HubSensitivityImpactDto> {
    let vault_id = parse_space_id(&space_id)?;
    let next = parse_sensitivity(&next_sensitivity)?;
    let change = sensitivity::preview_sensitivity_change(db, &vault_id, next)
        .await
        .map_err(map_hub_err)?;
    Ok(impact_dto(&vault_id, change))
}

/// Sets a space's sensitivity. Refuses, changing nothing, when a client missing
/// from `confirmed_gaining_client_ids` would gain access.
pub async fn hub_set_space_sensitivity_impl(
    db: &Database,
    space_id: String,
    sensitivity: String,
    confirmed_gaining_client_ids: Vec<String>,
) -> Result<HubSensitivityImpactDto> {
    let vault_id = parse_space_id(&space_id)?;
    let next = parse_sensitivity(&sensitivity)?;
    let outcome =
        sensitivity::set_space_sensitivity(db, &vault_id, next, &confirmed_gaining_client_ids)
            .await
            .map_err(map_hub_err)?;
    match outcome {
        SensitivityChangeOutcome::Applied(change) => Ok(impact_dto(&vault_id, change)),
        SensitivityChangeOutcome::Unconfirmed(clients) => {
            let names: Vec<&str> = clients.iter().map(|client| client.name.as_str()).collect();
            Err(AppError::InvalidInput(format!(
                "Nothing was changed, because this would also give access to {}. \
                 Choose the sensitivity again to review who can read this space.",
                names.join(", ")
            )))
        }
    }
}

fn parse_space_id(raw: &str) -> Result<VaultId> {
    VaultId::new(raw.trim().to_owned())
        .map_err(|e| AppError::InvalidInput(format!("Invalid space ID: {e}")))
}

fn parse_sensitivity(raw: &str) -> Result<Sensitivity> {
    Sensitivity::from_str(raw)
        .map_err(|e| AppError::InvalidInput(format!("Invalid sensitivity '{raw}': {e}")))
}

fn impact_dto(vault_id: &VaultId, change: SensitivityChange) -> HubSensitivityImpactDto {
    let refs = |clients: Vec<ClientRef>| {
        clients
            .into_iter()
            .map(|client| HubClientRefDto {
                id: client.id.as_str().to_owned(),
                name: client.name,
            })
            .collect()
    };
    HubSensitivityImpactDto {
        space_id: vault_id.as_str().to_owned(),
        current_sensitivity: change.current.as_str().to_owned(),
        next_sensitivity: change.next.as_str().to_owned(),
        gaining_read: refs(change.impact.gaining_read),
        losing_read: refs(change.impact.losing_read),
    }
}

pub async fn hub_set_default_vault_sensitivity_impl(
    db: &Database,
    sensitivity: String,
) -> Result<()> {
    let parsed = parse_sensitivity(&sensitivity)?;
    control_store::set_default_vault_sensitivity(db, parsed)
        .await
        .map_err(map_hub_err)
}

pub async fn hub_set_uplink_space_impl(
    db: &Database,
    space_id: String,
    enabled: bool,
) -> Result<()> {
    let trimmed = space_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Space ID is required".into()));
    }
    if enabled && spoke_store::is_restricted_space(db, trimmed).await? {
        return Err(AppError::InvalidInput(
            "Nothing from a Restricted space is sent to a Hub. Lower its sensitivity first.".into(),
        ));
    }
    spoke_store::set_uplink_space_enabled(db, trimmed, enabled).await
}
