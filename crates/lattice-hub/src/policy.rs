//! Pure authorization policy, scope evaluation rules, and the [`Permit`] typestate.

use std::marker::PhantomData;

use crate::domain::{
    Capability, CapabilitySet, ClientId, Denied, Grant, GrantableSensitivity, Principal,
    Sensitivity, VaultId, VaultSelector,
};

mod sealed {
    pub trait Sealed {}
}

/// Opaque zero-sized token proving that [`Action::evaluate_scope`] was called
/// exclusively by [`Policy::permit`].
///
/// The private unit field prevents external crates from constructing this token.
#[doc(hidden)]
pub struct PolicyToken(());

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

/// Explicit write destination passed to [`Policy::permit`] for write and
/// read-write actions.
///
/// Distinguishes explicit vault writes, unfiled library imports, personal
/// memory writes, and broad write-scope operations (blob staging/checking,
/// revision target resolution, proposal withdrawal) so unauthorized unfiled or
/// personal writes are rejected inside [`Policy::permit`] before any [`Permit`]
/// is minted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteTarget {
    /// Explicit destination vault (space).
    Vault(VaultId),
    /// Unfiled library document (requires `write_vaults == VaultSelector::All`).
    Unfiled,
    /// Global `personal`-scoped memory fact (requires `write_vaults == VaultSelector::All`).
    Personal,
    /// Any granted writable vault(s) (used for blob staging/checking, `revise`
    /// prior to resolving the target memory's scope, and `withdraw_proposal`).
    AnyGranted,
}

/// Marker trait for hub operations gated by [`Policy::permit`].
///
/// Sealed so external crates cannot invent unreviewed capability checks.
pub trait Action: sealed::Sealed + 'static {
    /// Scope type carried by [`Permit<Self>`]: [`EffectiveScope`] for read
    /// actions, [`WriteScope`] for write and read-write actions.
    type Scope;
    /// Target specification passed to [`Policy::permit`]: [`VaultSelector`]
    /// for read actions, [`WriteTarget`] for write and read-write actions.
    type Target: ?Sized;
    /// Primary capability associated with this action.
    const CAPABILITY: Capability;
    /// Complete capability set required on the caller's grant.
    const REQUIRED_CAPABILITIES: CapabilitySet;
    /// Alternative capability set of which at least one must be present on the
    /// caller's grant (empty for actions requiring all of
    /// [`Self::REQUIRED_CAPABILITIES`]).
    const REQUIRED_ANY_CAPABILITIES: CapabilitySet = CapabilitySet::empty();
    /// Stable operation name recorded in audit logs.
    const OPERATION_NAME: &'static str;
    /// Whether this action reads existing data or writes/proposes data.
    const KIND: ActionKind;
    /// Whether personal-only reads (empty vault set with
    /// `include_personal_memory == true`) are permitted for this action.
    const ALLOWS_PERSONAL_ONLY_READ: bool = false;

    #[doc(hidden)]
    fn evaluate_scope(
        _token: PolicyToken,
        grant: &Grant,
        target: &Self::Target,
    ) -> Result<(Self::Scope, Option<EffectiveScope>), Denied>;
}

macro_rules! read_action_marker {
    ($(#[$meta:meta])* $name:ident, $cap:expr, $required:expr, $op:literal, $allow_personal_only:expr) => {
        $(#[$meta])*
        pub enum $name {}

        impl sealed::Sealed for $name {}

        impl Action for $name {
            type Scope = EffectiveScope;
            type Target = VaultSelector;
            const CAPABILITY: Capability = $cap;
            const REQUIRED_CAPABILITIES: CapabilitySet = $required;
            const OPERATION_NAME: &'static str = $op;
            const KIND: ActionKind = ActionKind::Read;
            const ALLOWS_PERSONAL_ONLY_READ: bool = $allow_personal_only;

            fn evaluate_scope(
                _token: PolicyToken,
                grant: &Grant,
                target: &Self::Target,
            ) -> Result<(Self::Scope, Option<EffectiveScope>), Denied> {
                evaluate_read_scope(grant, target, Self::ALLOWS_PERSONAL_ONLY_READ)
            }
        }
    };
}

macro_rules! write_action_marker {
    ($(#[$meta:meta])* $name:ident, $cap:expr, $required:expr, $required_any:expr, $op:literal) => {
        $(#[$meta])*
        pub enum $name {}

        impl sealed::Sealed for $name {}

        impl Action for $name {
            type Scope = WriteScope;
            type Target = WriteTarget;
            const CAPABILITY: Capability = $cap;
            const REQUIRED_CAPABILITIES: CapabilitySet = $required;
            const REQUIRED_ANY_CAPABILITIES: CapabilitySet = $required_any;
            const OPERATION_NAME: &'static str = $op;
            const KIND: ActionKind = ActionKind::Write;

            fn evaluate_scope(
                _token: PolicyToken,
                grant: &Grant,
                target: &Self::Target,
            ) -> Result<(Self::Scope, Option<EffectiveScope>), Denied> {
                evaluate_write_scope(grant, target)
            }
        }
    };
}

read_action_marker!(
    /// Hybrid passage search.
    Search,
    Capability::Search,
    CapabilitySet::single(Capability::Search),
    "search",
    false
);
read_action_marker!(
    /// Source reading by passage or document ID.
    Read,
    Capability::Read,
    CapabilitySet::single(Capability::Read),
    "read",
    false
);
read_action_marker!(
    /// Deterministic memory ledger recall.
    Recall,
    Capability::Recall,
    CapabilitySet::single(Capability::Recall),
    "recall",
    true
);
read_action_marker!(
    /// Bulk hub → local pull sync (document manifest, memory sync feed, blob download).
    Sync,
    Capability::Sync,
    CapabilitySet::single(Capability::Sync),
    "sync",
    true
);
write_action_marker!(
    /// Proposing new memory facts for review.
    Propose,
    Capability::Propose,
    CapabilitySet::single(Capability::Propose),
    CapabilitySet::empty(),
    "propose"
);
write_action_marker!(
    /// Importing documents into granted write vaults.
    Import,
    Capability::Import,
    CapabilitySet::single(Capability::Import),
    CapabilitySet::empty(),
    "import"
);
write_action_marker!(
    /// Withdrawing a caller-owned pending proposal (requires either `Propose`
    /// or `Revise`).
    Withdraw,
    Capability::Propose,
    CapabilitySet::empty(),
    CapabilitySet::single(Capability::Propose).with(Capability::Revise),
    "withdraw_proposal"
);

/// Revising existing memory facts (requires both `Recall` and `Revise`
/// plus read scope to avoid ID oracles and non-empty write scope).
pub enum Revise {}

impl sealed::Sealed for Revise {}

impl Action for Revise {
    type Scope = WriteScope;
    type Target = WriteTarget;
    const CAPABILITY: Capability = Capability::Revise;
    const REQUIRED_CAPABILITIES: CapabilitySet =
        CapabilitySet::single(Capability::Recall).with(Capability::Revise);
    const OPERATION_NAME: &'static str = "revise";
    const KIND: ActionKind = ActionKind::ReadWrite;

    fn evaluate_scope(
        _token: PolicyToken,
        grant: &Grant,
        target: &Self::Target,
    ) -> Result<(Self::Scope, Option<EffectiveScope>), Denied> {
        evaluate_read_write_scope(grant, target)
    }
}

/// Alias emphasizing that [`EffectiveScope`] is strictly a read scope,
/// compile-time separated from [`WriteScope`].
pub type ReadScope = EffectiveScope;

/// Effective read vault and sensitivity scope minted by [`Policy::permit`].
///
/// Fields are private so callers cannot widen a permitted scope after policy
/// evaluation. Distinct from [`WriteScope`] with no `Deref` or implicit
/// conversion between them, preventing read scopes from ever being passed to
/// write ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveScope {
    vaults: VaultSelector,
    read_ceiling: GrantableSensitivity,
    include_personal_memory: bool,
}

impl EffectiveScope {
    /// Permitted vaults after intersecting the grant with the request.
    pub fn vaults(&self) -> &VaultSelector {
        &self.vaults
    }

    /// Maximum sensitivity permitted for reads.
    pub fn read_ceiling(&self) -> Option<GrantableSensitivity> {
        Some(self.read_ceiling)
    }

    /// Whether global `personal`-scoped memory facts are visible in this scope.
    pub fn include_personal_memory(&self) -> bool {
        self.include_personal_memory
    }

    /// Returns `true` if `sensitivity` is readable within this scope.
    ///
    /// Always returns `false` for [`Sensitivity::Restricted`].
    pub fn allows_sensitivity(&self, sensitivity: Sensitivity) -> bool {
        sensitivity != Sensitivity::Restricted && sensitivity <= self.read_ceiling.as_sensitivity()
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

/// Effective writable vault scope minted exclusively by [`Policy::permit`]
/// for write and read-write actions (`Import`, `Propose`, `Revise`, `Withdraw`).
///
/// Distinct from [`EffectiveScope`] (read scope) with no `Deref` or implicit
/// conversion between them, making it a compile-time error to pass a read scope
/// to a write port (or a write scope to a read port).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteScope {
    vaults: VaultSelector,
}

impl WriteScope {
    /// Permitted writable vaults after intersecting the grant with the request.
    pub fn vaults(&self) -> &VaultSelector {
        &self.vaults
    }
}

/// Proof that [`Policy::permit`] authorized this principal for action `A`
/// within its action-specific scope (`EffectiveScope` for reads, `WriteScope`
/// for writes).
///
/// Fields are private with no public constructor, making it impossible to call
/// a hub use case without passing through [`Policy`].
pub struct Permit<A: Action> {
    principal: Principal,
    scope: A::Scope,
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

    /// Effective scope enforced for this permitted operation (`&EffectiveScope`
    /// for read actions, `&WriteScope` for write and read-write actions).
    pub fn scope(&self) -> &A::Scope {
        &self.scope
    }

    /// Principal's read scope minted exclusively by [`Policy::permit`].
    ///
    /// - For read actions (`Search`, `Read`, `Recall`, `Sync`), mirrors [`Self::scope`].
    /// - For `Revise`, always `Some(read_scope)` built from `read_vaults`,
    ///   `read_ceiling`, and `include_personal_memory`.
    /// - For write actions (`Propose`, `Import`, `Withdraw`), `Some(read_scope)`
    ///   when the grant carries a `read_ceiling`, or `None` for write-only spokes.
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

    /// Evaluates whether `who` may perform action `A` against `wanted`.
    ///
    /// Enforces deny-by-default with **no silent narrowing**: if `wanted`
    /// explicitly names any vault outside the caller's grant, this returns
    /// [`Denied::ForbiddenVault`] naming the first disallowed vault (in
    /// deterministic `BTreeSet` order). Unauthorized unfiled/personal writes
    /// and empty effective read scopes are rejected before any [`Permit`] is
    /// minted.
    pub fn permit<A: Action>(
        &self,
        who: &Principal,
        wanted: &A::Target,
    ) -> Result<Permit<A>, Denied> {
        let grant = who.grant();
        let missing = A::REQUIRED_CAPABILITIES.difference(grant.capabilities());
        if let Some(cap) = missing.iter().next() {
            return Err(Denied::MissingCapability(cap));
        }
        if !A::REQUIRED_ANY_CAPABILITIES.is_empty()
            && grant
                .capabilities()
                .intersection(A::REQUIRED_ANY_CAPABILITIES)
                .is_empty()
        {
            return Err(Denied::MissingCapability(A::CAPABILITY));
        }

        let (scope, read_scope) = A::evaluate_scope(PolicyToken(()), grant, wanted)?;

        Ok(Permit {
            principal: who.clone(),
            scope,
            read_scope,
            _action: PhantomData,
        })
    }
}

fn evaluate_read_scope(
    grant: &Grant,
    wanted: &VaultSelector,
    allow_personal_only: bool,
) -> Result<(EffectiveScope, Option<EffectiveScope>), Denied> {
    let ceiling = grant.read_ceiling().ok_or(Denied::NoReadAccess)?;
    let vaults = intersect_no_narrow(grant.read_vaults(), wanted)?;
    let include_personal_memory = grant.include_personal_memory()
        && wanted.is_all()
        && ceiling >= GrantableSensitivity::PERSONAL;
    if vaults.is_empty() && !(allow_personal_only && include_personal_memory) {
        return Err(Denied::NoReadAccess);
    }
    let scope = EffectiveScope {
        vaults,
        read_ceiling: ceiling,
        include_personal_memory,
    };
    let read_scope = Some(scope.clone());
    Ok((scope, read_scope))
}

fn evaluate_write_scope(
    grant: &Grant,
    wanted: &WriteTarget,
) -> Result<(WriteScope, Option<EffectiveScope>), Denied> {
    let vaults = evaluate_write_target(grant.write_vaults(), wanted)?;
    let scope = WriteScope { vaults };
    let read_scope = grant.read_ceiling().map(|ceiling| EffectiveScope {
        vaults: grant.read_vaults().clone(),
        read_ceiling: ceiling,
        include_personal_memory: grant.include_personal_memory()
            && ceiling >= GrantableSensitivity::PERSONAL,
    });
    Ok((scope, read_scope))
}

fn evaluate_read_write_scope(
    grant: &Grant,
    wanted: &WriteTarget,
) -> Result<(WriteScope, Option<EffectiveScope>), Denied> {
    let ceiling = grant.read_ceiling().ok_or(Denied::NoReadAccess)?;
    let include_personal_memory =
        grant.include_personal_memory() && ceiling >= GrantableSensitivity::PERSONAL;
    if grant.read_vaults().is_empty() && !include_personal_memory {
        return Err(Denied::NoReadAccess);
    }
    let vaults = evaluate_write_target(grant.write_vaults(), wanted)?;
    // Keep write scope pure; callers resolve readable targets and provenance via `read_scope()`.
    let scope = WriteScope { vaults };
    let read_scope = Some(EffectiveScope {
        vaults: grant.read_vaults().clone(),
        read_ceiling: ceiling,
        include_personal_memory,
    });
    Ok((scope, read_scope))
}

fn evaluate_write_target(
    granted: &VaultSelector,
    wanted: &WriteTarget,
) -> Result<VaultSelector, Denied> {
    match wanted {
        WriteTarget::Vault(vault) => {
            if granted.contains(vault) {
                Ok(VaultSelector::only([vault.clone()]))
            } else {
                Err(Denied::ForbiddenVault(vault.clone()))
            }
        }
        WriteTarget::Unfiled | WriteTarget::Personal => {
            if granted.is_all() {
                Ok(VaultSelector::All)
            } else {
                Err(Denied::NoWriteAccess)
            }
        }
        WriteTarget::AnyGranted => {
            if granted.is_empty() {
                Err(Denied::NoWriteAccess)
            } else {
                Ok(granted.clone())
            }
        }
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
