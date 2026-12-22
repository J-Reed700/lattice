//! Client registration, live grant updates, token rotation, revocation, and
//! pure `Policy` access previews (`plugin:hub`).

use crate::features::hub::commands::map_hub_err;
use crate::features::hub::dto::{
    HubAccessMatrixPreviewDto, HubClientDto, HubClientMemoryVisibilityDto, HubClientTokenResultDto,
    HubCreateClientRequestDto, HubGrantDto, HubVaultAccessVerdictDto,
};
use crate::features::hub::repository::{control_store, grant_store};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    Capability, CapabilitySet, Grant, GrantableSensitivity, VaultId, VaultSelector,
};
use lattice_hub::policy::Policy;
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;

pub fn grant_to_dto(grant: &Grant) -> HubGrantDto {
    let (read_vaults_mode, read_vault_ids) = selector_to_parts(grant.read_vaults());
    let (write_vaults_mode, write_vault_ids) = selector_to_parts(grant.write_vaults());
    let capabilities = grant
        .capabilities()
        .iter()
        .map(|c| c.as_str().to_owned())
        .collect();
    HubGrantDto {
        read_vaults_mode,
        read_vault_ids,
        read_ceiling: grant.read_ceiling().map(|s| s.as_str().to_owned()),
        include_personal_memory: grant.include_personal_memory(),
        write_vaults_mode,
        write_vault_ids,
        capabilities,
        auto_accept_pool_memory: grant.auto_accept_pool_memory(),
    }
}

pub fn dto_to_grant(dto: &HubGrantDto) -> Result<Grant> {
    let read_vaults = parse_selector(&dto.read_vaults_mode, &dto.read_vault_ids)?;
    let write_vaults = parse_selector(&dto.write_vaults_mode, &dto.write_vault_ids)?;
    let read_ceiling = match dto
        .read_ceiling
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(GrantableSensitivity::from_str(raw).map_err(|err| {
            AppError::InvalidInput(format!(
                "Invalid read ceiling '{raw}' (restricted vaults cannot be granted): {err}"
            ))
        })?),
        None => None,
    };
    let mut caps = CapabilitySet::empty();
    for raw in &dto.capabilities {
        let cap = Capability::from_str(raw)
            .map_err(|err| AppError::InvalidInput(format!("Invalid capability '{raw}': {err}")))?;
        caps.insert(cap);
    }
    Grant::new(
        read_vaults,
        read_ceiling,
        dto.include_personal_memory,
        write_vaults,
        caps,
        dto.auto_accept_pool_memory,
    )
    .map_err(|err| AppError::InvalidInput(err.to_string()))
}

fn selector_to_parts(selector: &VaultSelector) -> (String, Vec<String>) {
    match selector {
        VaultSelector::All => ("all".to_owned(), Vec::new()),
        VaultSelector::Only(ids) => (
            "only".to_owned(),
            ids.iter().map(|id| id.as_str().to_owned()).collect(),
        ),
    }
}

fn parse_selector(mode: &str, ids: &[String]) -> Result<VaultSelector> {
    match mode.trim() {
        "all" => Ok(VaultSelector::all()),
        "only" => {
            let mut set = BTreeSet::new();
            for raw in ids {
                let id = VaultId::new(raw.trim().to_owned()).map_err(|e| {
                    AppError::InvalidInput(format!("Invalid vault ID '{raw}': {e}"))
                })?;
                set.insert(id);
            }
            Ok(VaultSelector::only(set))
        }
        other => Err(AppError::InvalidInput(format!(
            "Invalid vault selector mode '{other}' (expected 'all' or 'only')"
        ))),
    }
}

fn resolve_preset_grant(preset: &str) -> Result<Grant> {
    match preset.trim() {
        "owner" => Ok(Grant::owner_default()),
        "builder" => Ok(Grant::builder_default()),
        "spoke" => Ok(Grant::spoke_write_only(VaultSelector::all())),
        "spoke-sync" => Ok(Grant::spoke_sync(
            VaultSelector::all(),
            GrantableSensitivity::SENSITIVE,
            VaultSelector::all(),
        )),
        other => Err(AppError::InvalidInput(format!(
            "Unknown client preset '{other}' (expected owner, builder, spoke, or spoke-sync)"
        ))),
    }
}

pub async fn hub_list_clients_impl(db: &Database) -> Result<Vec<HubClientDto>> {
    let clients = control_store::list_clients_detailed(db)
        .await
        .map_err(map_hub_err)?;
    Ok(clients
        .into_iter()
        .map(|c| HubClientDto {
            id: c.id,
            name: c.name,
            created_at: c.created_at,
            revoked_at: c.revoked_at,
            last_seen_at: c.last_seen_at,
            grant: grant_to_dto(&c.grant),
        })
        .collect())
}

pub async fn hub_create_client_impl(
    db: &Database,
    request: HubCreateClientRequestDto,
) -> Result<HubClientTokenResultDto> {
    let grant = if let Some(custom) = &request.grant {
        dto_to_grant(custom)?
    } else if let Some(preset) = request.preset.as_deref() {
        resolve_preset_grant(preset)?
    } else {
        Grant::builder_default()
    };

    let created = grant_store::create_client(db, &request.name, &grant)
        .await
        .map_err(map_hub_err)?;
    let host_settings = control_store::load_host_settings(db)
        .await
        .map_err(map_hub_err)?;

    Ok(HubClientTokenResultDto {
        client_id: created.id.as_str().to_owned(),
        name: created.name,
        token: created.token,
        mcp_endpoint: mcp_endpoint(&host_settings.bind_addr),
    })
}

pub async fn hub_update_client_grant_impl(
    db: &Database,
    client_id: String,
    grant_dto: HubGrantDto,
) -> Result<()> {
    let grant = dto_to_grant(&grant_dto)?;
    control_store::update_client_grant(db, client_id.trim(), &grant)
        .await
        .map_err(map_hub_err)
}

/// The address a client on this computer connects to. A server that listens on
/// every network (`0.0.0.0`, `[::]`) is reached here through loopback.
fn mcp_endpoint(bind_addr: &str) -> String {
    let reachable = match bind_addr.parse::<SocketAddr>() {
        Ok(addr) if addr.ip().is_unspecified() => {
            let loopback: IpAddr = match addr {
                SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            };
            SocketAddr::new(loopback, addr.port()).to_string()
        }
        _ => bind_addr.to_owned(),
    };
    format!("http://{reachable}/mcp")
}

pub async fn hub_rotate_client_token_impl(
    db: &Database,
    client_id: String,
) -> Result<HubClientTokenResultDto> {
    let trimmed = client_id.trim();
    let (name, token) = control_store::rotate_client_token(db, trimmed)
        .await
        .map_err(map_hub_err)?;
    let host_settings = control_store::load_host_settings(db)
        .await
        .map_err(map_hub_err)?;

    Ok(HubClientTokenResultDto {
        client_id: trimmed.to_owned(),
        name,
        token,
        mcp_endpoint: mcp_endpoint(&host_settings.bind_addr),
    })
}

pub async fn hub_revoke_client_impl(db: &Database, client_id: String) -> Result<bool> {
    grant_store::revoke_client(db, client_id.trim())
        .await
        .map_err(map_hub_err)
}

pub async fn hub_preview_client_access_impl(
    db: &Database,
    grant_dto: HubGrantDto,
) -> Result<HubAccessMatrixPreviewDto> {
    let grant = dto_to_grant(&grant_dto)?;
    let vaults = control_store::list_vaults(db).await.map_err(map_hub_err)?;
    let meta = control_store::vaults_to_meta(&vaults).map_err(map_hub_err)?;
    let host_settings = control_store::load_host_settings(db)
        .await
        .map_err(map_hub_err)?;

    let policy = Policy::new();
    let verdicts = policy.evaluate_vault_matrix(&grant, &meta);
    let unfiled = policy.evaluate_unfiled_access(&grant, host_settings.default_vault_sensitivity);

    Ok(HubAccessMatrixPreviewDto {
        vaults: verdicts
            .into_iter()
            .map(|v| HubVaultAccessVerdictDto {
                vault_id: v.vault_id.as_str().to_owned(),
                name: v.name,
                sensitivity: v.sensitivity.as_str().to_owned(),
                can_read: v.can_read,
                can_write: v.can_write,
                read_block_reason: v.read_block_reason.map(|r| r.as_str().to_owned()),
                write_block_reason: v.write_block_reason.map(|r| r.as_str().to_owned()),
            })
            .collect(),
        unfiled_can_read: unfiled.is_ok(),
        unfiled_block_reason: unfiled.err().map(|r| r.as_str().to_owned()),
        default_vault_sensitivity: host_settings.default_vault_sensitivity.as_str().to_owned(),
    })
}

pub async fn hub_preview_memory_access_impl(
    db: &Database,
    memory_id: String,
) -> Result<Vec<HubClientMemoryVisibilityDto>> {
    let memory = control_store::load_memory_exposure(db, memory_id.trim())
        .await
        .map_err(map_hub_err)?;
    let clients = control_store::list_active_client_grants(db)
        .await
        .map_err(map_hub_err)?;
    let policy = Policy::new();
    let visibility = policy.evaluate_memory_visibility(&memory, &clients);

    Ok(visibility
        .into_iter()
        .map(|v| HubClientMemoryVisibilityDto {
            client_id: v.client_id.as_str().to_owned(),
            client_name: v.client_name,
            can_read: v.can_read,
            can_sync: v.can_sync,
            block_reason: v.block_reason.map(|r| r.as_str().to_owned()),
        })
        .collect())
}
