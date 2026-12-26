//! Pure policy preview and audit query models for the Memory Hub Control Plane.
//!
//! Keeps all authorization/visibility math exclusively inside `lattice-hub` so
//! desktop UI surfaces never re-implement sensitivity dominance or grant rules.

use crate::domain::{Capability, ClientId, Grant, Sensitivity, VaultId, VaultSelector};
use crate::policy::{Action, Policy, Revise};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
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
    /// Client lacks the required capability (`Search`/`Read`/`Recall`/`Sync` to read,
    /// `Propose`/`Import`/`Revise` with `Recall` to write).
    MissingCapability,
    /// Client does not have `include_personal_memory` enabled.
    PersonalMemoryDisabled,
    /// Memory scope (`conversation`, `folder`, `course`) is never exposed over the hub.
    PrivateScope,
    /// Memory is forgotten, replaced, outside its dates, or being rebuilt.
    NotCurrent,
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
            Self::NotCurrent => "not_current",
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

/// Audience of a memory: which clients its scope admits, whatever they may do with it.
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

/// A memory's audience, and which read paths carry it now. The sync feed also
/// carries expired, scheduled and replaced memories, which recall leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryExposure {
    pub target: MemoryVisibilityTarget,
    pub recallable: bool,
    pub syncable: bool,
}

/// Whether one active external client can recall or sync a specific memory item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientMemoryVisibility {
    pub client_id: ClientId,
    pub client_name: String,
    pub can_read: bool,
    pub can_sync: bool,
    /// Set only when the client can neither recall nor sync the memory.
    pub block_reason: Option<AccessBlockReason>,
}

/// Other spaces that hold documents also filed in the space being changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoFiledSpaces {
    pub vault_ids: BTreeSet<VaultId>,
    /// Highest sensitivity among them: a document is as sensitive as the most
    /// sensitive space it is filed in.
    pub highest: Sensitivity,
}

/// What a space's sensitivity decides beyond the space itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpaceReach {
    /// Personal memories learned in the space. Clients allowed personal memory
    /// read them without being granted the space.
    pub has_personal_memories: bool,
    /// Documents filed here and elsewhere, one entry per distinct set of other
    /// spaces. A client granted any of those spaces can read the document.
    pub co_filed: Vec<CoFiledSpaces>,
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

/// Capabilities that return document content.
fn reads_documents(grant: &Grant) -> bool {
    let caps = grant.capabilities();
    caps.contains(Capability::Search)
        || caps.contains(Capability::Read)
        || caps.contains(Capability::Sync)
}

fn evaluate_vault_read(
    grant: &Grant,
    vault_id: Option<&VaultId>,
    sensitivity: Sensitivity,
) -> Result<(), AccessBlockReason> {
    if !reads_documents(grant) && !grant.capabilities().contains(Capability::Recall) {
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
    let caps = grant.capabilities();
    if !caps.contains(Capability::Propose) && !caps.contains(Capability::Import) {
        // `Policy::permit::<Revise>` also needs `Recall` and read access, so
        // `Revise` alone writes nothing.
        if !Revise::REQUIRED_CAPABILITIES.difference(caps).is_empty() {
            return Err(AccessBlockReason::MissingCapability);
        }
        if grant.read_ceiling().is_none() {
            return Err(AccessBlockReason::NoReadAccess);
        }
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
        if !reads_documents(grant) {
            return Err(AccessBlockReason::MissingCapability);
        }
        evaluate_vault_read(grant, None, default_sensitivity)
    }

    /// Evaluates which active clients can recall a memory over MCP, and which
    /// can copy it through the sync feed.
    pub fn evaluate_memory_visibility(
        &self,
        memory: &MemoryExposure,
        clients: &[(ClientId, String, Grant)],
    ) -> Vec<ClientMemoryVisibility> {
        clients
            .iter()
            .map(|(client_id, client_name, grant)| {
                let recall = memory_access(grant, memory, Capability::Recall);
                let sync = memory_access(grant, memory, Capability::Sync);
                // A missing capability says the least about this memory, so the
                // path the client does have explains the block.
                let block_reason = match (recall, sync) {
                    (Err(AccessBlockReason::MissingCapability), Err(reason)) => Some(reason),
                    (Err(reason), Err(_)) => Some(reason),
                    _ => None,
                };
                ClientMemoryVisibility {
                    client_id: client_id.clone(),
                    client_name: client_name.clone(),
                    can_read: recall.is_ok(),
                    can_sync: sync.is_ok(),
                    block_reason,
                }
            })
            .collect()
    }

    /// Computes which active clients gain or lose read access to anything the
    /// space holds if `vault_id` changes sensitivity from `current` to `next`.
    pub fn evaluate_sensitivity_change_impact(
        &self,
        vault_id: &VaultId,
        current: Sensitivity,
        next: Sensitivity,
        reach: &SpaceReach,
        clients: &[(ClientId, String, Grant)],
    ) -> SensitivityChangeImpact {
        let mut impact = SensitivityChangeImpact::default();
        for (id, name, grant) in clients {
            let before = readable_parts(grant, vault_id, current, reach);
            let after = readable_parts(grant, vault_id, next, reach);
            let client = || ClientRef {
                id: id.clone(),
                name: name.clone(),
            };
            if before.iter().zip(&after).any(|(was, is)| !was && *is) {
                impact.gaining_read.push(client());
            }
            if before.iter().zip(&after).any(|(was, is)| *was && !is) {
                impact.losing_read.push(client());
            }
        }
        impact
    }
}

/// Whether `grant` reads each part of a space whose sensitivity is
/// `sensitivity`: the space itself, its personal memories, then each group of
/// documents it shares with other spaces.
fn readable_parts(
    grant: &Grant,
    vault_id: &VaultId,
    sensitivity: Sensitivity,
    reach: &SpaceReach,
) -> Vec<bool> {
    let personal = MemoryVisibilityTarget::Personal {
        source_space_sensitivity: Some(sensitivity),
    };
    let reads_memories = grant.capabilities().contains(Capability::Recall)
        || grant.capabilities().contains(Capability::Sync);
    let mut parts = vec![
        evaluate_vault_read(grant, Some(vault_id), sensitivity).is_ok(),
        reach.has_personal_memories && reads_memories && admits_memory(grant, &personal).is_ok(),
    ];
    parts.extend(reach.co_filed.iter().map(|others| {
        let within_ceiling = grant
            .read_ceiling()
            .is_some_and(|ceiling| sensitivity.max(others.highest) <= ceiling.as_sensitivity());
        let filed_in_granted_space = grant.read_vaults().contains(vault_id)
            || others
                .vault_ids
                .iter()
                .any(|id| grant.read_vaults().contains(id));
        reads_documents(grant) && within_ceiling && filed_in_granted_space
    }));
    parts
}

/// Whether `grant` reaches `memory` through the read path `via` guards.
fn memory_access(
    grant: &Grant,
    memory: &MemoryExposure,
    via: Capability,
) -> Result<(), AccessBlockReason> {
    if !grant.capabilities().contains(via) {
        return Err(AccessBlockReason::MissingCapability);
    }
    admits_memory(grant, &memory.target)?;
    let carried = if via == Capability::Sync {
        memory.syncable
    } else {
        memory.recallable
    };
    if carried {
        Ok(())
    } else {
        Err(AccessBlockReason::NotCurrent)
    }
}

/// Whether the grant's scope admits a memory, whatever the client may do with it.
fn admits_memory(grant: &Grant, target: &MemoryVisibilityTarget) -> Result<(), AccessBlockReason> {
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

    fn client(id: &str, name: &str, grant: Grant) -> (ClientId, String, Grant) {
        (ClientId::new(id).unwrap(), name.into(), grant)
    }

    /// A memory every read path carries.
    fn current(target: MemoryVisibilityTarget) -> MemoryExposure {
        MemoryExposure {
            target,
            recallable: true,
            syncable: true,
        }
    }

    fn sync_spoke() -> Grant {
        Grant::spoke_sync(
            VaultSelector::all(),
            GrantableSensitivity::SENSITIVE,
            VaultSelector::all(),
        )
    }

    fn gaining(impact: &SensitivityChangeImpact) -> Vec<&str> {
        impact.gaining_read.iter().map(|c| c.id.as_str()).collect()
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
            &current(MemoryVisibilityTarget::Personal {
                source_space_sensitivity: Some(Sensitivity::Sensitive),
            }),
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
            &current(MemoryVisibilityTarget::Personal {
                source_space_sensitivity: Some(Sensitivity::Restricted),
            }),
            &clients,
        );
        assert_eq!(
            personal_from_res[0].block_reason,
            Some(AccessBlockReason::Restricted)
        );

        // Private conversation scope: nobody sees it
        let private = policy.evaluate_memory_visibility(
            &current(MemoryVisibilityTarget::PrivateScope {
                scope_kind: "conversation".into(),
            }),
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
            &SpaceReach::default(),
            &clients,
        );
        assert_eq!(lowered.gaining_read.len(), 2);
        assert!(lowered.losing_read.is_empty());

        let raised = policy.evaluate_sensitivity_change_impact(
            &vid,
            Sensitivity::Personal,
            Sensitivity::Sensitive,
            &SpaceReach::default(),
            &clients,
        );
        assert!(raised.gaining_read.is_empty());
        assert_eq!(raised.losing_read.len(), 1);
        assert_eq!(raised.losing_read[0].name, "Builder");
    }

    #[test]
    fn a_syncing_spoke_reads_every_space_it_can_copy() {
        let policy = Policy::new();
        let verdicts = policy.evaluate_vault_matrix(
            &sync_spoke(),
            &[
                vault("sp_sen", "Work", Sensitivity::Sensitive),
                vault("sp_res", "Health", Sensitivity::Restricted),
            ],
        );
        assert!(verdicts[0].can_read);
        assert_eq!(
            verdicts[1].read_block_reason,
            Some(AccessBlockReason::Restricted)
        );

        let impact = policy.evaluate_sensitivity_change_impact(
            &VaultId::new("sp_res").unwrap(),
            Sensitivity::Restricted,
            Sensitivity::Sensitive,
            &SpaceReach::default(),
            &[client("c_laptop", "Laptop", sync_spoke())],
        );
        assert_eq!(gaining(&impact), ["c_laptop"]);
    }

    #[test]
    fn sync_carries_memories_that_recall_leaves_out() {
        let policy = Policy::new();
        let clients = [
            client("c_agent", "Agent", Grant::owner_default()),
            client("c_laptop", "Laptop", sync_spoke()),
            client(
                "c_writer",
                "Writer",
                Grant::spoke_write_only(VaultSelector::all()),
            ),
        ];
        let expired = MemoryExposure {
            target: MemoryVisibilityTarget::Space {
                vault_id: VaultId::new("sp_work").unwrap(),
                sensitivity: Sensitivity::Personal,
            },
            recallable: false,
            syncable: true,
        };
        let seen = policy.evaluate_memory_visibility(&expired, &clients);
        assert!(!seen[0].can_read && !seen[0].can_sync);
        assert_eq!(seen[0].block_reason, Some(AccessBlockReason::NotCurrent));
        assert!(!seen[1].can_read && seen[1].can_sync);
        assert_eq!(seen[1].block_reason, None);
        assert_eq!(
            seen[2].block_reason,
            Some(AccessBlockReason::MissingCapability)
        );

        let forgotten = MemoryExposure {
            syncable: false,
            ..expired
        };
        let seen = policy.evaluate_memory_visibility(&forgotten, &clients);
        assert_eq!(seen[1].block_reason, Some(AccessBlockReason::NotCurrent));
    }

    #[test]
    fn lowering_a_space_reaches_clients_through_personal_memories_and_shared_documents() {
        let policy = Policy::new();
        let changed = VaultId::new("sp_health").unwrap();
        let elsewhere = VaultId::new("sp_work").unwrap();
        let granted_elsewhere = |include_personal, caps| {
            Grant::new(
                VaultSelector::only(BTreeSet::from([elsewhere.clone()])),
                Some(GrantableSensitivity::PERSONAL),
                include_personal,
                VaultSelector::none(),
                caps,
                false,
            )
            .unwrap()
        };
        let clients = [
            client(
                "c_personal",
                "Personal",
                granted_elsewhere(true, CapabilitySet::single(Capability::Recall)),
            ),
            client(
                "c_docs",
                "Docs",
                granted_elsewhere(false, CapabilitySet::single(Capability::Search)),
            ),
        ];
        let impact = |reach: &SpaceReach| {
            policy.evaluate_sensitivity_change_impact(
                &changed,
                Sensitivity::Restricted,
                Sensitivity::Personal,
                reach,
                &clients,
            )
        };

        assert!(impact(&SpaceReach::default()).gaining_read.is_empty());
        assert_eq!(
            gaining(&impact(&SpaceReach {
                has_personal_memories: true,
                co_filed: Vec::new(),
            })),
            ["c_personal"]
        );
        let co_filed = |highest| SpaceReach {
            has_personal_memories: false,
            co_filed: vec![CoFiledSpaces {
                vault_ids: BTreeSet::from([elsewhere.clone()]),
                highest,
            }],
        };
        assert_eq!(gaining(&impact(&co_filed(Sensitivity::Public))), ["c_docs"]);
        // A third space still keeps the documents out of reach.
        assert!(impact(&co_filed(Sensitivity::Sensitive))
            .gaining_read
            .is_empty());
    }

    #[test]
    fn revise_writes_only_together_with_recall_and_a_ceiling() {
        let policy = Policy::new();
        let can_write = |caps| {
            let grant = Grant::new(
                VaultSelector::all(),
                Some(GrantableSensitivity::PERSONAL),
                false,
                VaultSelector::all(),
                caps,
                false,
            )
            .unwrap();
            policy.evaluate_vault_matrix(&grant, &[vault("sp", "Space", Sensitivity::Personal)])[0]
                .can_write
        };
        let revise = CapabilitySet::single(Capability::Revise);
        assert!(!can_write(revise));
        assert!(can_write(revise.with(Capability::Recall)));
    }
}
