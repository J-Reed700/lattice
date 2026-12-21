//! Pure authorization policy, scope evaluation rules, and the [`Permit`] typestate.

use std::marker::PhantomData;

use crate::domain::{
    Capability, CapabilitySet, ClientId, Denied, GrantableSensitivity, Principal, Sensitivity,
    VaultId, VaultSelector,
};

mod sealed {
    pub trait Sealed {}
}

/// Distinguishes read actions (governed by `read_vaults` + `read_ceiling`),
/// write actions (governed by `write_vaults`), and read-write actions such as
/// `Revise` (which must resolve targets within read scope to prevent ID oracles
/// before checking write authorization).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Read,
    Write,
    ReadWrite,
}

/// Marker trait for hub operations gated by [`Policy::permit`].
///
/// Sealed so external crates cannot invent unreviewed capability checks.
pub trait Action: sealed::Sealed + 'static {
    /// Primary capability associated with this action.
    const CAPABILITY: Capability;
    /// Complete capability set required on the caller's grant.
    const REQUIRED_CAPABILITIES: CapabilitySet;
    /// Stable operation name recorded in audit logs.
    const OPERATION_NAME: &'static str;
    /// Whether this action reads existing data or writes/proposes data.
    const KIND: ActionKind;
}

macro_rules! action_marker {
    ($(#[$meta:meta])* $name:ident, $cap:expr, $required:expr, $op:literal, $kind:expr) => {
        $(#[$meta])*
        pub enum $name {}

        impl sealed::Sealed for $name {}

        impl Action for $name {
            const CAPABILITY: Capability = $cap;
            const REQUIRED_CAPABILITIES: CapabilitySet = $required;
            const OPERATION_NAME: &'static str = $op;
            const KIND: ActionKind = $kind;
        }
    };
}

action_marker!(
    /// Hybrid passage search.
    Search,
    Capability::Search,
    CapabilitySet::single(Capability::Search),
    "search",
    ActionKind::Read
);
action_marker!(
    /// Source reading by passage or document ID.
    Read,
    Capability::Read,
    CapabilitySet::single(Capability::Read),
    "read",
    ActionKind::Read
);
action_marker!(
    /// Deterministic memory ledger recall.
    Recall,
    Capability::Recall,
    CapabilitySet::single(Capability::Recall),
    "recall",
    ActionKind::Read
);
action_marker!(
    /// Proposing new memory facts for review.
    Propose,
    Capability::Propose,
    CapabilitySet::single(Capability::Propose),
    "propose",
    ActionKind::Write
);
action_marker!(
    /// Revising existing memory facts (requires both `Recall` and `Revise`
    /// plus read scope to avoid ID oracles and non-empty write scope).
    Revise,
    Capability::Revise,
    CapabilitySet::single(Capability::Recall).with(Capability::Revise),
    "revise",
    ActionKind::ReadWrite
);
action_marker!(
    /// Importing documents into granted write vaults.
    Import,
    Capability::Import,
    CapabilitySet::single(Capability::Import),
    "import",
    ActionKind::Write
);
action_marker!(
    /// Bulk hub → local pull sync (document manifest, memory sync feed, blob download).
    Sync,
    Capability::Sync,
    CapabilitySet::single(Capability::Sync),
    "sync",
    ActionKind::Read
);

/// Effective vault and sensitivity scope minted by [`Policy::permit`].
///
/// Fields are private so callers cannot widen a permitted scope after policy
/// evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveScope {
    vaults: VaultSelector,
    read_ceiling: Option<GrantableSensitivity>,
    include_personal_memory: bool,
}

impl EffectiveScope {
    /// Permitted vaults after intersecting the grant with the request.
    pub fn vaults(&self) -> &VaultSelector {
        &self.vaults
    }

    /// Maximum sensitivity permitted for reads, or `None` for write permits.
    pub fn read_ceiling(&self) -> Option<GrantableSensitivity> {
        self.read_ceiling
    }

    /// Whether global `personal`-scoped memory facts are visible in this scope.
    pub fn include_personal_memory(&self) -> bool {
        self.include_personal_memory
    }

    /// Returns `true` if `sensitivity` is readable within this scope.
    ///
    /// Always returns `false` for [`Sensitivity::Restricted`] and whenever
    /// `read_ceiling` is `None`.
    pub fn allows_sensitivity(&self, sensitivity: Sensitivity) -> bool {
        let Some(ceiling) = self.read_ceiling else {
            return false;
        };
        sensitivity != Sensitivity::Restricted && sensitivity <= ceiling.as_sensitivity()
    }

    /// Evaluates whether a document is visible under this scope.
    ///
    /// Enforces the mandatory hub invariants:
    /// 1. Private chat attachments (`is_chat_attachment == true`) never leak.
    /// 2. Multi-space documents obey **max-sensitivity dominance**: effective
    ///    sensitivity is `MAX(sensitivity)` across *every* space the document
    ///    belongs to, or `default_sensitivity` when the document is unfiled.
    ///    If *any* space is `Restricted` or exceeds `read_ceiling`, the
    ///    document is excluded even if it also sits in a granted space.
    /// 3. When `vaults` is [`VaultSelector::Only`], the document must belong
    ///    to at least one granted space (unfiled documents are excluded).
    pub fn allows_document(
        &self,
        default_sensitivity: Sensitivity,
        doc_space_sensitivities: &[(VaultId, Sensitivity)],
        is_chat_attachment: bool,
    ) -> bool {
        if is_chat_attachment {
            return false;
        }

        let effective_sensitivity = doc_space_sensitivities
            .iter()
            .map(|(_, sensitivity)| *sensitivity)
            .max()
            .unwrap_or(default_sensitivity);

        if !self.allows_sensitivity(effective_sensitivity) {
            return false;
        }

        match &self.vaults {
            VaultSelector::All => true,
            VaultSelector::Only(allowed) => doc_space_sensitivities
                .iter()
                .any(|(vault_id, _)| allowed.contains(vault_id)),
        }
    }

    /// Returns only the vault IDs from `doc_space_sensitivities` that are
    /// included in this scope, ensuring ungranted vault IDs never leak in
    /// returned citations.
    pub fn visible_vaults(
        &self,
        doc_space_sensitivities: &[(VaultId, Sensitivity)],
    ) -> Vec<VaultId> {
        doc_space_sensitivities
            .iter()
            .filter(|(vault_id, _)| self.vaults.contains(vault_id))
            .map(|(vault_id, _)| vault_id.clone())
            .collect()
    }

    /// Returns `true` if a `personal`-scoped memory fact originating from a
    /// conversation in a space of `source_space_sensitivity` is visible.
    ///
    /// Requires `include_personal_memory == true`, a ceiling of at least
    /// [`Sensitivity::Personal`], and (when the source conversation belonged to
    /// a space) that space's sensitivity being permitted by this scope.
    pub fn allows_personal_memory(&self, source_space_sensitivity: Option<Sensitivity>) -> bool {
        if !self.include_personal_memory || !self.allows_sensitivity(Sensitivity::Personal) {
            return false;
        }
        match source_space_sensitivity {
            Some(sensitivity) => self.allows_sensitivity(sensitivity),
            None => true,
        }
    }

    /// Returns `true` if a `space`-scoped memory fact in `vault_id` with
    /// `space_sensitivity` is visible within this scope.
    pub fn allows_space_memory(&self, vault_id: &VaultId, space_sensitivity: Sensitivity) -> bool {
        self.vaults.contains(vault_id) && self.allows_sensitivity(space_sensitivity)
    }
}

/// Proof that [`Policy::permit`] authorized this principal for action `A`
/// within [`EffectiveScope`].
///
/// Fields are private with no public constructor, making it impossible to call
/// a hub use case without passing through [`Policy`].
pub struct Permit<A: Action> {
    principal: Principal,
    scope: EffectiveScope,
    read_scope: Option<EffectiveScope>,
    _action: PhantomData<A>,
}

impl<A: Action> Permit<A> {
    /// Authenticated principal authorized by this permit.
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// Authenticated client identifier authorized by this permit.
    pub fn client(&self) -> &ClientId {
        self.principal.client()
    }

    /// Effective scope enforced for this permitted operation.
    pub fn scope(&self) -> &EffectiveScope {
        &self.scope
    }

    /// Principal's read scope minted exclusively by [`Policy::permit`].
    ///
    /// - For read actions (`Search`, `Read`, `Recall`), mirrors [`Self::scope`].
    /// - For `Revise`, always `Some(read_scope)` built from `read_vaults`,
    ///   `read_ceiling`, and `include_personal_memory`.
    /// - For write actions (`Propose`, `Import`), `Some(read_scope)` when the
    ///   grant carries a `read_ceiling`, or `None` for write-only spokes.
    pub fn read_scope(&self) -> Option<&EffectiveScope> {
        self.read_scope.as_ref()
    }
}

/// Pure, stateless authorization engine.
#[derive(Debug, Clone, Copy, Default)]
pub struct Policy;

impl Policy {
    /// Creates a policy evaluator.
    pub const fn new() -> Self {
        Self
    }

    /// Evaluates whether `who` may perform action `A` across `wanted` vaults.
    ///
    /// Enforces deny-by-default with **no silent narrowing**: if `wanted`
    /// explicitly names any vault outside the caller's grant, this returns
    /// [`Denied::ForbiddenVault`] naming the first disallowed vault (in
    /// deterministic `BTreeSet` order).
    pub fn permit<A: Action>(
        &self,
        who: &Principal,
        wanted: &VaultSelector,
    ) -> Result<Permit<A>, Denied> {
        let grant = who.grant();
        let missing = A::REQUIRED_CAPABILITIES.difference(grant.capabilities());
        if let Some(cap) = missing.iter().next() {
            return Err(Denied::MissingCapability(cap));
        }

        let (scope, read_scope) = match A::KIND {
            ActionKind::Read => {
                let ceiling = grant.read_ceiling().ok_or(Denied::NoReadAccess)?;
                let vaults = intersect_no_narrow(grant.read_vaults(), wanted)?;
                let include_personal_memory = grant.include_personal_memory()
                    && wanted.is_all()
                    && ceiling >= GrantableSensitivity::PERSONAL;
                let scope = EffectiveScope {
                    vaults,
                    read_ceiling: Some(ceiling),
                    include_personal_memory,
                };
                let read_scope = Some(scope.clone());
                (scope, read_scope)
            }
            ActionKind::Write => {
                let vaults = intersect_no_narrow(grant.write_vaults(), wanted)?;
                if vaults.is_empty() {
                    return Err(Denied::NoWriteAccess);
                }
                let scope = EffectiveScope {
                    vaults,
                    read_ceiling: None,
                    include_personal_memory: false,
                };
                let read_scope = grant.read_ceiling().map(|ceiling| EffectiveScope {
                    vaults: grant.read_vaults().clone(),
                    read_ceiling: Some(ceiling),
                    include_personal_memory: grant.include_personal_memory()
                        && ceiling >= GrantableSensitivity::PERSONAL,
                });
                (scope, read_scope)
            }
            ActionKind::ReadWrite => {
                let ceiling = grant.read_ceiling().ok_or(Denied::NoReadAccess)?;
                let vaults = intersect_no_narrow(grant.write_vaults(), wanted)?;
                if vaults.is_empty() {
                    return Err(Denied::NoWriteAccess);
                }
                let include_personal_memory =
                    grant.include_personal_memory() && ceiling >= GrantableSensitivity::PERSONAL;
                // Keep write scope pure (never pair write vaults with read_ceiling);
                // callers resolve readable targets and provenance via `read_scope()`.
                let scope = EffectiveScope {
                    vaults,
                    read_ceiling: None,
                    include_personal_memory: false,
                };
                let read_scope = Some(EffectiveScope {
                    vaults: grant.read_vaults().clone(),
                    read_ceiling: Some(ceiling),
                    include_personal_memory,
                });
                (scope, read_scope)
            }
        };

        Ok(Permit {
            principal: who.clone(),
            scope,
            read_scope,
            _action: PhantomData,
        })
    }
}

fn intersect_no_narrow(
    granted: &VaultSelector,
    wanted: &VaultSelector,
) -> Result<VaultSelector, Denied> {
    match (granted, wanted) {
        (VaultSelector::All, VaultSelector::All) => Ok(VaultSelector::All),
        (VaultSelector::All, VaultSelector::Only(requested)) => {
            Ok(VaultSelector::Only(requested.clone()))
        }
        (VaultSelector::Only(allowed), VaultSelector::All) => {
            Ok(VaultSelector::Only(allowed.clone()))
        }
        (VaultSelector::Only(allowed), VaultSelector::Only(requested)) => {
            if let Some(forbidden) = requested.iter().find(|vault| !allowed.contains(*vault)) {
                return Err(Denied::ForbiddenVault(forbidden.clone()));
            }
            Ok(VaultSelector::Only(requested.clone()))
        }
    }
}
