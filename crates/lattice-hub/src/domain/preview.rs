//! Pure policy preview and audit query models for the Memory Hub Control Plane.
//!
//! Keeps all authorization/visibility math exclusively inside `lattice-hub` so
//! desktop UI surfaces never re-implement sensitivity dominance or grant rules.

use crate::domain::{Capability, ClientId, Grant, Sensitivity, VaultId, VaultSelector};
use crate::policy::Policy;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

/// Minimal vault metadata required for pure policy access matrix evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultMeta {
    pub id: VaultId,
    pub name: String,
    pub sensitivity: Sensitivity,
}

/// Deterministic explanation of why a client cannot read or write a vault or memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessBlockReason {
    /// Vault is `Restricted` — ungrantable by design and never leaves Lattice.
    Restricted,
    /// Vault sensitivity exceeds the client's `read_ceiling`.
    AboveCeiling,
    /// Vault is outside the client's explicit `Only(...)` allowlist.
    NotInAllowlist,
    /// Client has `read_ceiling == None` (write-only spoke).
    NoReadAccess,
    /// Client has an empty `write_vaults` selector.
    NoWriteAccess,
    /// Client lacks the required capability (`Search`/`Read`/`Recall` or `Propose`/`Import`).
    MissingCapability,
    /// Client does not have `include_personal_memory` enabled.
    PersonalMemoryDisabled,
    /// Memory scope (`conversation`, `folder`, `course`) is never exposed over the hub.
    PrivateScope,
}

impl AccessBlockReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Restricted => "restricted",
            Self::AboveCeiling => "above_ceiling",
            Self::NotInAllowlist => "not_in_allowlist",
            Self::NoReadAccess => "no_read_access",
            Self::NoWriteAccess => "no_write_access",
            Self::MissingCapability => "missing_capability",
            Self::PersonalMemoryDisabled => "personal_memory_disabled",
            Self::PrivateScope => "private_scope",
        }
    }
}

/// Per-vault read/write access verdict for a given [`Grant`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultAccessVerdict {
    pub vault_id: VaultId,
    pub name: String,
    pub sensitivity: Sensitivity,
    pub can_read: bool,
    pub can_write: bool,
    pub read_block_reason: Option<AccessBlockReason>,
    pub write_block_reason: Option<AccessBlockReason>,
}

/// Target memory descriptor for evaluating which active external clients can recall it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryVisibilityTarget {
    Personal {
        source_space_sensitivity: Option<Sensitivity>,
    },
    Space {
        vault_id: VaultId,
        sensitivity: Sensitivity,
    },
    PrivateScope {
        scope_kind: String,
    },
}

/// Whether one active external client can recall a specific memory item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientMemoryVisibility {
    pub client_id: ClientId,
    pub client_name: String,
    pub can_read: bool,
    pub block_reason: Option<AccessBlockReason>,
}

/// Compact client reference used in sensitivity-change impact reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientRef {
    pub id: ClientId,
    pub name: String,
}

/// Clients gaining or losing read access when a vault's sensitivity changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SensitivityChangeImpact {
    pub gaining_read: Vec<ClientRef>,
    pub losing_read: Vec<ClientRef>,
}

/// High-level outcome filter for `hub_audit` queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcomeClass {
    #[default]
    All,
    Ok,
    Denied,
    Error,
}

impl FromStr for AuditOutcomeClass {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim() {
            "all" | "" => Ok(Self::All),
            "ok" => Ok(Self::Ok),
            "denied" => Ok(Self::Denied),
            "error" => Ok(Self::Error),
            other => Err(format!("unknown audit outcome filter '{other}'")),
        }
    }
}

fn evaluate_vault_read(
    grant: &Grant,
    vault_id: Option<&VaultId>,
    sensitivity: Sensitivity,
) -> Result<(), AccessBlockReason> {
    let has_read_cap = grant.capabilities().contains(Capability::Search)
        || grant.capabilities().contains(Capability::Read)
        || grant.capabilities().contains(Capability::Recall);
    if !has_read_cap {
        return Err(AccessBlockReason::MissingCapability);
    }
    let Some(ceiling) = grant.read_ceiling() else {
        return Err(AccessBlockReason::NoReadAccess);
    };
    if sensitivity == Sensitivity::Restricted {
        return Err(AccessBlockReason::Restricted);
    }
    if sensitivity > ceiling.as_sensitivity() {
        return Err(AccessBlockReason::AboveCeiling);
    }
    match (vault_id, grant.read_vaults()) {
        (Some(id), VaultSelector::Only(allowed)) if !allowed.contains(id) => {
            Err(AccessBlockReason::NotInAllowlist)
        }
        (None, VaultSelector::Only(_)) => Err(AccessBlockReason::NotInAllowlist),
        _ => Ok(()),
    }
}

fn evaluate_vault_write(
    grant: &Grant,
    vault_id: Option<&VaultId>,
) -> Result<(), AccessBlockReason> {
    let has_write_cap = grant.capabilities().contains(Capability::Propose)
        || grant.capabilities().contains(Capability::Revise)
        || grant.capabilities().contains(Capability::Import);
    if !has_write_cap {
        return Err(AccessBlockReason::MissingCapability);
    }
    if grant.write_vaults().is_empty() {
        return Err(AccessBlockReason::NoWriteAccess);
    }
    match (vault_id, grant.write_vaults()) {
        (Some(id), VaultSelector::Only(allowed)) if !allowed.contains(id) => {
            Err(AccessBlockReason::NotInAllowlist)
        }
        (None, VaultSelector::Only(_)) => Err(AccessBlockReason::NotInAllowlist),
        _ => Ok(()),
    }
}

impl Policy {
    /// Evaluates read/write access for `grant` against every listed space vault.
    pub fn evaluate_vault_matrix(
        &self,
        grant: &Grant,
        vaults: &[VaultMeta],
    ) -> Vec<VaultAccessVerdict> {
        vaults
            .iter()
            .map(|vault| {
                let read = evaluate_vault_read(grant, Some(&vault.id), vault.sensitivity);
                let write = evaluate_vault_write(grant, Some(&vault.id));
                VaultAccessVerdict {
                    vault_id: vault.id.clone(),
                    name: vault.name.clone(),
                    sensitivity: vault.sensitivity,
                    can_read: read.is_ok(),
                    can_write: write.is_ok(),
                    read_block_reason: read.err(),
                    write_block_reason: write.err(),
                }
            })
            .collect()
    }

    /// Evaluates whether unfiled documents (zero space memberships) are readable
    /// under `grant` given `default_sensitivity`.
    pub fn evaluate_unfiled_access(
        &self,
        grant: &Grant,
        default_sensitivity: Sensitivity,
    ) -> Result<(), AccessBlockReason> {
        evaluate_vault_read(grant, None, default_sensitivity)
    }

    /// Evaluates which active clients can recall `target` over MCP `recall`.
    pub fn evaluate_memory_visibility(
        &self,
        target: &MemoryVisibilityTarget,
        clients: &[(ClientId, String, Grant)],
    ) -> Vec<ClientMemoryVisibility> {
        clients
            .iter()
            .map(|(client_id, client_name, grant)| {
                let verdict = evaluate_single_client_memory(grant, target);
                ClientMemoryVisibility {
                    client_id: client_id.clone(),
                    client_name: client_name.clone(),
                    can_read: verdict.is_ok(),
                    block_reason: verdict.err(),
                }
            })
            .collect()
    }

    /// Computes which active clients gain or lose read access if `vault_id`
    /// changes sensitivity from `current` to `next`.
    pub fn evaluate_sensitivity_change_impact(
        &self,
        vault_id: &VaultId,
        current: Sensitivity,
        next: Sensitivity,
        clients: &[(ClientId, String, Grant)],
    ) -> SensitivityChangeImpact {
        let mut impact = SensitivityChangeImpact::default();
        for (id, name, grant) in clients {
            let before = evaluate_vault_read(grant, Some(vault_id), current).is_ok();
            let after = evaluate_vault_read(grant, Some(vault_id), next).is_ok();
            if !before && after {
                impact.gaining_read.push(ClientRef {
                    id: id.clone(),
                    name: name.clone(),
                });
            } else if before && !after {
                impact.losing_read.push(ClientRef {
                    id: id.clone(),
                    name: name.clone(),
                });
            }
        }
        impact
    }
}

fn evaluate_single_client_memory(
    grant: &Grant,
    target: &MemoryVisibilityTarget,
) -> Result<(), AccessBlockReason> {
    if !grant.capabilities().contains(Capability::Recall) {
        return Err(AccessBlockReason::MissingCapability);
    }
    let Some(ceiling) = grant.read_ceiling() else {
        return Err(AccessBlockReason::NoReadAccess);
    };
    match target {
        MemoryVisibilityTarget::PrivateScope { .. } => Err(AccessBlockReason::PrivateScope),
        MemoryVisibilityTarget::Space {
            vault_id,
            sensitivity,
        } => {
            if *sensitivity == Sensitivity::Restricted {
                return Err(AccessBlockReason::Restricted);
            }
            if *sensitivity > ceiling.as_sensitivity() {
                return Err(AccessBlockReason::AboveCeiling);
            }
            if !grant.read_vaults().contains(vault_id) {
                return Err(AccessBlockReason::NotInAllowlist);
            }
            Ok(())
        }
        MemoryVisibilityTarget::Personal {
            source_space_sensitivity,
        } => {
            if !grant.include_personal_memory() {
                return Err(AccessBlockReason::PersonalMemoryDisabled);
            }
            if Sensitivity::Personal > ceiling.as_sensitivity() {
                return Err(AccessBlockReason::AboveCeiling);
            }
            if let Some(source) = source_space_sensitivity {
                if *source == Sensitivity::Restricted {
                    return Err(AccessBlockReason::Restricted);
                }
                if *source > ceiling.as_sensitivity() {
                    return Err(AccessBlockReason::AboveCeiling);
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{CapabilitySet, GrantableSensitivity};
    use std::collections::BTreeSet;

    fn vault(id: &str, name: &str, sensitivity: Sensitivity) -> VaultMeta {
        VaultMeta {
            id: VaultId::new(id).unwrap(),
            name: name.into(),
            sensitivity,
        }
    }

    #[test]
    fn vault_matrix_blocks_restricted_and_above_ceiling() {
        let policy = Policy::new();
        let builder = Grant::builder_default();
        let verdicts = policy.evaluate_vault_matrix(
            &builder,
            &[
                vault("sp_pub", "Public", Sensitivity::Public),
                vault("sp_per", "Personal", Sensitivity::Personal),
                vault("sp_sen", "Work", Sensitivity::Sensitive),
                vault("sp_res", "Health", Sensitivity::Restricted),
            ],
        );

        assert!(verdicts[0].can_read && verdicts[0].can_write);
        assert!(verdicts[1].can_read && verdicts[1].can_write);
        assert!(!verdicts[2].can_read);
        assert_eq!(
            verdicts[2].read_block_reason,
            Some(AccessBlockReason::AboveCeiling)
        );
        assert!(verdicts[2].can_write);
        assert!(!verdicts[3].can_read);
        assert_eq!(
            verdicts[3].read_block_reason,
            Some(AccessBlockReason::Restricted)
        );
    }

    #[test]
    fn spoke_is_write_only_and_never_reads() {
        let policy = Policy::new();
        let spoke = Grant::spoke_write_only(VaultSelector::all());
        let verdicts = policy.evaluate_vault_matrix(
            &spoke,
            &[vault("sp_per", "Personal", Sensitivity::Personal)],
        );
        assert!(!verdicts[0].can_read);
        assert_eq!(
            verdicts[0].read_block_reason,
            Some(AccessBlockReason::MissingCapability)
        );
        assert!(verdicts[0].can_write);
    }

    #[test]
    fn memory_visibility_enforces_personal_space_and_private_rules() {
        let policy = Policy::new();
        let owner = (
            ClientId::new("c_owner").unwrap(),
            "Claude Code".into(),
            Grant::owner_default(),
        );
        let builder = (
            ClientId::new("c_builder").unwrap(),
            "Builder".into(),
            Grant::builder_default(),
        );
        let restricted_vault = Grant::new(
            VaultSelector::only(BTreeSet::from([VaultId::new("sp_work").unwrap()])),
            Some(GrantableSensitivity::PERSONAL),
            false,
            VaultSelector::none(),
            CapabilitySet::single(Capability::Recall),
            false,
        )
        .unwrap();
        let narrow = (
            ClientId::new("c_narrow").unwrap(),
            "Narrow".into(),
            restricted_vault,
        );
        let clients = vec![owner, builder, narrow];

        // Personal memory from a Sensitive space: owner sees it, builder blocked by AboveCeiling, narrow by PersonalMemoryDisabled
        let personal_from_sen = policy.evaluate_memory_visibility(
            &MemoryVisibilityTarget::Personal {
                source_space_sensitivity: Some(Sensitivity::Sensitive),
            },
            &clients,
        );
        assert!(personal_from_sen[0].can_read);
        assert_eq!(
            personal_from_sen[1].block_reason,
            Some(AccessBlockReason::AboveCeiling)
        );
        assert_eq!(
            personal_from_sen[2].block_reason,
            Some(AccessBlockReason::PersonalMemoryDisabled)
        );

        // Personal memory from a Restricted space: nobody sees it
        let personal_from_res = policy.evaluate_memory_visibility(
            &MemoryVisibilityTarget::Personal {
                source_space_sensitivity: Some(Sensitivity::Restricted),
            },
            &clients,
        );
        assert_eq!(
            personal_from_res[0].block_reason,
            Some(AccessBlockReason::Restricted)
        );

        // Private conversation scope: nobody sees it
        let private = policy.evaluate_memory_visibility(
            &MemoryVisibilityTarget::PrivateScope {
                scope_kind: "conversation".into(),
            },
            &clients,
        );
        assert!(private
            .iter()
            .all(|v| v.block_reason == Some(AccessBlockReason::PrivateScope)));
    }

    #[test]
    fn sensitivity_change_impact_reports_gaining_and_losing_clients() {
        let policy = Policy::new();
        let clients = vec![
            (
                ClientId::new("c_owner").unwrap(),
                "Claude Code".into(),
                Grant::owner_default(),
            ),
            (
                ClientId::new("c_builder").unwrap(),
                "Builder".into(),
                Grant::builder_default(),
            ),
        ];
        let vid = VaultId::new("sp_work").unwrap();

        let lowered = policy.evaluate_sensitivity_change_impact(
            &vid,
            Sensitivity::Restricted,
            Sensitivity::Personal,
            &clients,
        );
        assert_eq!(lowered.gaining_read.len(), 2);
        assert!(lowered.losing_read.is_empty());

        let raised = policy.evaluate_sensitivity_change_impact(
            &vid,
            Sensitivity::Personal,
            Sensitivity::Sensitive,
            &clients,
        );
        assert!(raised.gaining_read.is_empty());
        assert_eq!(raised.losing_read.len(), 1);
        assert_eq!(raised.losing_read[0].name, "Builder");
    }
}
