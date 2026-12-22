//! Vault sensitivity, sensitivity-change impact previews, and spoke auto-push
//! toggles (`plugin:hub`).

use crate::features::hub::commands::map_hub_err;
use crate::features::hub::dto::{
    HubClientRefDto, HubSensitivityImpactDto, HubVaultDto, HubVaultsOverviewDto,
};
use crate::features::hub::repository::{control_store, spoke_store};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{Sensitivity, VaultId};
use lattice_hub::policy::Policy;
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
            })
            .collect(),
    })
}

pub async fn hub_preview_sensitivity_change_impl(
    db: &Database,
    space_id: String,
    next_sensitivity: String,
) -> Result<HubSensitivityImpactDto> {
    let trimmed = space_id.trim();
    let next = Sensitivity::from_str(&next_sensitivity).map_err(|e| {
        AppError::InvalidInput(format!("Invalid sensitivity '{next_sensitivity}': {e}"))
    })?;
    let vaults = control_store::list_vaults(db).await.map_err(map_hub_err)?;
    let current = vaults
        .into_iter()
        .find(|v| v.space_id == trimmed)
        .map(|v| v.sensitivity)
        .ok_or_else(|| AppError::NotFound("Space not found".into()))?;
    let vault_id = VaultId::new(trimmed.to_owned())
        .map_err(|e| AppError::InvalidInput(format!("Invalid space ID: {e}")))?;
    let clients = control_store::list_active_client_grants(db)
        .await
        .map_err(map_hub_err)?;
    let impact =
        Policy::new().evaluate_sensitivity_change_impact(&vault_id, current, next, &clients);

    Ok(HubSensitivityImpactDto {
        space_id: trimmed.to_owned(),
        current_sensitivity: current.as_str().to_owned(),
        next_sensitivity: next.as_str().to_owned(),
        gaining_read: impact
            .gaining_read
            .into_iter()
            .map(|c| HubClientRefDto {
                id: c.id.as_str().to_owned(),
                name: c.name,
            })
            .collect(),
        losing_read: impact
            .losing_read
            .into_iter()
            .map(|c| HubClientRefDto {
                id: c.id.as_str().to_owned(),
                name: c.name,
            })
            .collect(),
    })
}

pub async fn hub_set_space_sensitivity_impl(
    db: &Database,
    space_id: String,
    sensitivity: String,
) -> Result<HubSensitivityImpactDto> {
    let trimmed = space_id.trim();
    let next = Sensitivity::from_str(&sensitivity)
        .map_err(|e| AppError::InvalidInput(format!("Invalid sensitivity '{sensitivity}': {e}")))?;
    let previous = control_store::set_space_sensitivity(db, trimmed, next)
        .await
        .map_err(map_hub_err)?;
    let vault_id = VaultId::new(trimmed.to_owned())
        .map_err(|e| AppError::InvalidInput(format!("Invalid space ID: {e}")))?;
    let clients = control_store::list_active_client_grants(db)
        .await
        .map_err(map_hub_err)?;
    let impact =
        Policy::new().evaluate_sensitivity_change_impact(&vault_id, previous, next, &clients);

    Ok(HubSensitivityImpactDto {
        space_id: trimmed.to_owned(),
        current_sensitivity: previous.as_str().to_owned(),
        next_sensitivity: next.as_str().to_owned(),
        gaining_read: impact
            .gaining_read
            .into_iter()
            .map(|c| HubClientRefDto {
                id: c.id.as_str().to_owned(),
                name: c.name,
            })
            .collect(),
        losing_read: impact
            .losing_read
            .into_iter()
            .map(|c| HubClientRefDto {
                id: c.id.as_str().to_owned(),
                name: c.name,
            })
            .collect(),
    })
}

pub async fn hub_set_default_vault_sensitivity_impl(
    db: &Database,
    sensitivity: String,
) -> Result<()> {
    let parsed = Sensitivity::from_str(&sensitivity)
        .map_err(|e| AppError::InvalidInput(format!("Invalid sensitivity '{sensitivity}': {e}")))?;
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
    spoke_store::set_uplink_space_enabled(db, trimmed, enabled).await
}
