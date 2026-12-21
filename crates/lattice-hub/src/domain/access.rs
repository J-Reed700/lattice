//! Access-control value objects: vaults, sensitivity lattice, capabilities,
//! grants, authenticated principals, and provenance.

use std::collections::BTreeSet;
use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Deref, Sub};
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::ids::{ClientId, InstanceId, VaultId};

/// Selects which vaults a grant permits or a query targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "vaults", rename_all = "snake_case")]
pub enum VaultSelector {
    /// Every vault (subject to sensitivity ceiling and chat-attachment rules).
    All,
    /// Only the explicitly named vaults.
    Only(BTreeSet<VaultId>),
}

impl VaultSelector {
    /// Selects all vaults.
    pub const fn all() -> Self {
        Self::All
    }

    /// Selects no vaults.
    pub const fn none() -> Self {
        Self::Only(BTreeSet::new())
    }

    /// Selects only the provided vaults.
    pub fn only(vaults: impl IntoIterator<Item = VaultId>) -> Self {
        Self::Only(vaults.into_iter().collect())
    }

    /// Returns `true` when this selector is [`VaultSelector::All`].
    pub const fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }

    /// Returns `true` when this selector permits zero vaults.
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Only(set) if set.is_empty())
    }

    /// Returns `true` if `vault` is included in this selector.
    pub fn contains(&self, vault: &VaultId) -> bool {
        match self {
            Self::All => true,
            Self::Only(set) => set.contains(vault),
        }
    }

    /// Returns the explicit vault set when narrowed to [`VaultSelector::Only`].
    pub const fn vaults(&self) -> Option<&BTreeSet<VaultId>> {
        match self {
            Self::All => None,
            Self::Only(set) => Some(set),
        }
    }
}

impl Default for VaultSelector {
    fn default() -> Self {
        Self::none()
    }
}

/// Classification level for a vault (Lattice space).
///
/// Variant declaration order defines the total ordering:
/// `Public < Personal < Sensitive < Restricted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sensitivity {
    /// Safe to share widely with any permitted client.
    Public,
    /// Ordinary personal library content (default for spaces and unfiled docs).
    Personal,
    /// Heightened sensitivity (e.g. financial, medical, private correspondence).
    Sensitive,
    /// Never leaves the app; cannot be granted to any external client.
    Restricted,
}

impl Sensitivity {
    /// Canonical lowercase representation used in persistence and logs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Personal => "personal",
            Self::Sensitive => "sensitive",
            Self::Restricted => "restricted",
        }
    }
}

impl fmt::Display for Sensitivity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown [`Sensitivity`] label.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown sensitivity level: {0}")]
pub struct ParseSensitivityError(pub String);

impl FromStr for Sensitivity {
    type Err = ParseSensitivityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "public" => Ok(Self::Public),
            "personal" => Ok(Self::Personal),
            "sensitive" => Ok(Self::Sensitive),
            "restricted" => Ok(Self::Restricted),
            other => Err(ParseSensitivityError(other.to_owned())),
        }
    }
}

/// Error returned when attempting to grant [`Sensitivity::Restricted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("restricted sensitivity cannot be granted to external clients")]
pub struct RestrictedNotGrantableError;

/// A [`Sensitivity`] proven not to be [`Sensitivity::Restricted`].
///
/// Enforces at compile time and deserialization time that no [`Grant`] can
/// ever carry a `Restricted` read ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct GrantableSensitivity(Sensitivity);

impl GrantableSensitivity {
    /// [`Sensitivity::Public`] ceiling.
    pub const PUBLIC: Self = Self(Sensitivity::Public);
    /// [`Sensitivity::Personal`] ceiling.
    pub const PERSONAL: Self = Self(Sensitivity::Personal);
    /// [`Sensitivity::Sensitive`] ceiling.
    pub const SENSITIVE: Self = Self(Sensitivity::Sensitive);

    /// Returns the underlying [`Sensitivity`].
    pub const fn as_sensitivity(self) -> Sensitivity {
        self.0
    }

    /// Canonical lowercase representation used in persistence and logs.
    pub const fn as_str(self) -> &'static str {
        self.0.as_str()
    }
}

impl Deref for GrantableSensitivity {
    type Target = Sensitivity;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl TryFrom<Sensitivity> for GrantableSensitivity {
    type Error = RestrictedNotGrantableError;

    fn try_from(value: Sensitivity) -> Result<Self, Self::Error> {
        match value {
            Sensitivity::Public | Sensitivity::Personal | Sensitivity::Sensitive => Ok(Self(value)),
            Sensitivity::Restricted => Err(RestrictedNotGrantableError),
        }
    }
}

impl From<GrantableSensitivity> for Sensitivity {
    fn from(value: GrantableSensitivity) -> Self {
        value.0
    }
}

impl<'de> Deserialize<'de> for GrantableSensitivity {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = Sensitivity::deserialize(deserializer)?;
        Self::try_from(raw).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for GrantableSensitivity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing a [`GrantableSensitivity`] from text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseGrantableSensitivityError {
    /// Input was not a recognized sensitivity label.
    #[error(transparent)]
    Unknown(#[from] ParseSensitivityError),
    /// Input was `restricted`, which cannot be granted.
    #[error(transparent)]
    Restricted(#[from] RestrictedNotGrantableError),
}

impl FromStr for GrantableSensitivity {
    type Err = ParseGrantableSensitivityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let level = Sensitivity::from_str(s)?;
        Ok(Self::try_from(level)?)
    }
}

/// Orthogonal operations a client grant may enable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Capability {
    /// Hybrid passage search over granted vaults.
    Search = 1 << 0,
    /// Reading full source text by passage or document ID.
    Read = 1 << 1,
    /// Recalling remembered facts from the memory ledger.
    Recall = 1 << 2,
    /// Proposing new memory facts for review (or auto-accept if configured).
    Propose = 1 << 3,
    /// Proposing corrections, verifications, or deletions to memory facts.
    Revise = 1 << 4,
    /// Uploading and importing documents into granted write vaults.
    Import = 1 << 5,
    /// Bulk hub → local pull sync (document manifest, memory sync feed, blob download).
    Sync = 1 << 6,
}

impl Capability {
    /// All defined capabilities in canonical bit order.
    pub const ALL: [Capability; 7] = [
        Self::Search,
        Self::Read,
        Self::Recall,
        Self::Propose,
        Self::Revise,
        Self::Import,
        Self::Sync,
    ];

    /// Bitmask value for this capability.
    pub const fn bit(self) -> u8 {
        self as u8
    }

    /// Canonical lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Read => "read",
            Self::Recall => "recall",
            Self::Propose => "propose",
            Self::Revise => "revise",
            Self::Import => "import",
            Self::Sync => "sync",
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown [`Capability`] name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown capability: {0}")]
pub struct ParseCapabilityError(pub String);

impl FromStr for Capability {
    type Err = ParseCapabilityError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "search" => Ok(Self::Search),
            "read" => Ok(Self::Read),
            "recall" => Ok(Self::Recall),
            "propose" => Ok(Self::Propose),
            "revise" => Ok(Self::Revise),
            "import" => Ok(Self::Import),
            "sync" => Ok(Self::Sync),
            other => Err(ParseCapabilityError(other.to_owned())),
        }
    }
}

/// Compact `Copy` bitmask set of [`Capability`] flags.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CapabilitySet(u8);

impl CapabilitySet {
    const ALL_MASK: u8 = Capability::Search.bit()
        | Capability::Read.bit()
        | Capability::Recall.bit()
        | Capability::Propose.bit()
        | Capability::Revise.bit()
        | Capability::Import.bit()
        | Capability::Sync.bit();

    /// An empty capability set.
    pub const EMPTY: Self = Self(0);

    /// Returns an empty capability set.
    pub const fn empty() -> Self {
        Self::EMPTY
    }

    /// Returns a set containing a single capability.
    pub const fn single(cap: Capability) -> Self {
        Self(cap.bit())
    }

    /// Returns a set containing every capability.
    pub const fn all() -> Self {
        Self(Self::ALL_MASK)
    }

    /// Returns the read-only capability set (`Search | Read | Recall`).
    pub const fn read_only() -> Self {
        Self(Capability::Search.bit() | Capability::Read.bit() | Capability::Recall.bit())
    }

    /// Returns `true` when no capabilities are set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns the number of capabilities in the set.
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Returns the raw bit representation.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Constructs a set from raw bits, returning `None` if unknown bits are set.
    pub const fn from_bits(bits: u8) -> Option<Self> {
        if bits & !Self::ALL_MASK == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    /// Constructs a set from raw bits, discarding any unrecognized bits.
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & Self::ALL_MASK)
    }

    /// Returns `true` if `cap` is enabled in this set.
    pub const fn contains(self, cap: Capability) -> bool {
        (self.0 & cap.bit()) != 0
    }

    /// Returns the union of two sets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the intersection of two sets.
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Returns capabilities present in `self` but not in `other`.
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Returns a copy with `cap` inserted.
    pub const fn with(self, cap: Capability) -> Self {
        Self(self.0 | cap.bit())
    }

    /// Inserts `cap` into the set.
    pub fn insert(&mut self, cap: Capability) {
        self.0 |= cap.bit();
    }

    /// Removes `cap` from the set.
    pub fn remove(&mut self, cap: Capability) {
        self.0 &= !cap.bit();
    }

    /// Iterates over enabled capabilities in canonical order.
    pub fn iter(self) -> CapabilityIter {
        CapabilityIter {
            bits: self.0,
            index: 0,
        }
    }
}

/// Iterator over the capabilities enabled in a [`CapabilitySet`].
#[derive(Debug, Clone)]
pub struct CapabilityIter {
    bits: u8,
    index: usize,
}

impl Iterator for CapabilityIter {
    type Item = Capability;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(&cap) = Capability::ALL.get(self.index) {
            self.index += 1;
            if (self.bits & cap.bit()) != 0 {
                return Some(cap);
            }
        }
        None
    }
}

impl fmt::Debug for CapabilitySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl BitOr for CapabilitySet {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for CapabilitySet {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitOr<Capability> for CapabilitySet {
    type Output = Self;

    fn bitor(self, rhs: Capability) -> Self::Output {
        self.with(rhs)
    }
}

impl BitOrAssign<Capability> for CapabilitySet {
    fn bitor_assign(&mut self, rhs: Capability) {
        self.insert(rhs);
    }
}

impl BitAnd for CapabilitySet {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        self.intersection(rhs)
    }
}

impl BitAndAssign for CapabilitySet {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl Sub for CapabilitySet {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        self.difference(rhs)
    }
}

impl From<Capability> for CapabilitySet {
    fn from(cap: Capability) -> Self {
        Self::single(cap)
    }
}

impl FromIterator<Capability> for CapabilitySet {
    fn from_iter<I: IntoIterator<Item = Capability>>(iter: I) -> Self {
        let mut set = Self::EMPTY;
        for cap in iter {
            set.insert(cap);
        }
        set
    }
}

impl IntoIterator for CapabilitySet {
    type Item = Capability;
    type IntoIter = CapabilityIter;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Serialize for CapabilitySet {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for CapabilitySet {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let caps = Vec::<Capability>::deserialize(deserializer)?;
        Ok(caps.into_iter().collect())
    }
}

/// Error returned when a [`Grant`] configuration violates an access invariant.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GrantError {
    /// Global personal memory requires a read ceiling of at least `personal`.
    #[error("include_personal_memory requires read_ceiling >= personal")]
    PersonalMemoryRequiresPersonalCeiling,
}

/// Wire/persistence shape for validating [`Grant`] on deserialization.
#[derive(Deserialize)]
struct RawGrant {
    read_vaults: VaultSelector,
    read_ceiling: Option<GrantableSensitivity>,
    include_personal_memory: bool,
    write_vaults: VaultSelector,
    capabilities: CapabilitySet,
    auto_accept_pool_memory: bool,
}

/// Persisted authorization grant attached to a single client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawGrant")]
pub struct Grant {
    read_vaults: VaultSelector,
    read_ceiling: Option<GrantableSensitivity>,
    include_personal_memory: bool,
    write_vaults: VaultSelector,
    capabilities: CapabilitySet,
    auto_accept_pool_memory: bool,
}

impl TryFrom<RawGrant> for Grant {
    type Error = GrantError;

    fn try_from(raw: RawGrant) -> Result<Self, Self::Error> {
        Self::new(
            raw.read_vaults,
            raw.read_ceiling,
            raw.include_personal_memory,
            raw.write_vaults,
            raw.capabilities,
            raw.auto_accept_pool_memory,
        )
    }
}

impl Grant {
    /// Constructs a validated [`Grant`].
    pub fn new(
        read_vaults: VaultSelector,
        read_ceiling: Option<GrantableSensitivity>,
        include_personal_memory: bool,
        write_vaults: VaultSelector,
        capabilities: CapabilitySet,
        auto_accept_pool_memory: bool,
    ) -> Result<Self, GrantError> {
        if include_personal_memory {
            let allows_personal = matches!(
                read_ceiling,
                Some(ceiling) if ceiling >= GrantableSensitivity::PERSONAL
            );
            if !allows_personal {
                return Err(GrantError::PersonalMemoryRequiresPersonalCeiling);
            }
        }
        Ok(Self {
            read_vaults,
            read_ceiling,
            include_personal_memory,
            write_vaults,
            capabilities,
            auto_accept_pool_memory,
        })
    }

    /// Computes the default value for `include_personal_memory`: `true` only
    /// when `read_vaults` is [`VaultSelector::All`] and `read_ceiling >= Personal`.
    pub fn default_include_personal_memory(
        read_vaults: &VaultSelector,
        read_ceiling: Option<GrantableSensitivity>,
    ) -> bool {
        read_vaults.is_all()
            && matches!(
                read_ceiling,
                Some(ceiling) if ceiling >= GrantableSensitivity::PERSONAL
            )
    }

    /// Starts building a custom [`Grant`] (defaults to deny-all).
    pub fn builder() -> GrantBuilder {
        GrantBuilder::default()
    }

    /// Preset for a read-only client (`Search | Read | Recall`).
    pub fn read_only(vaults: VaultSelector, ceiling: GrantableSensitivity) -> Self {
        let include_personal_memory = Self::default_include_personal_memory(&vaults, Some(ceiling));
        Self {
            read_vaults: vaults,
            read_ceiling: Some(ceiling),
            include_personal_memory,
            write_vaults: VaultSelector::none(),
            capabilities: CapabilitySet::read_only(),
            auto_accept_pool_memory: false,
        }
    }

    /// Default grant for the owner's primary coding agent (e.g. Claude Code).
    pub fn owner_default() -> Self {
        Self {
            read_vaults: VaultSelector::all(),
            read_ceiling: Some(GrantableSensitivity::SENSITIVE),
            include_personal_memory: true,
            write_vaults: VaultSelector::all(),
            capabilities: CapabilitySet::read_only()
                .with(Capability::Propose)
                .with(Capability::Revise),
            auto_accept_pool_memory: false,
        }
    }

    /// Default grant for Builder.
    pub fn builder_default() -> Self {
        Self {
            read_vaults: VaultSelector::all(),
            read_ceiling: Some(GrantableSensitivity::PERSONAL),
            include_personal_memory: true,
            write_vaults: VaultSelector::all(),
            capabilities: CapabilitySet::read_only().with(Capability::Propose),
            auto_accept_pool_memory: false,
        }
    }

    /// Preset for a write-only spoke that blind-pushes blobs and proposals
    /// without reading back from the hub.
    pub fn spoke_write_only(write_vaults: VaultSelector) -> Self {
        Self {
            read_vaults: VaultSelector::none(),
            read_ceiling: None,
            include_personal_memory: false,
            write_vaults,
            capabilities: CapabilitySet::single(Capability::Import).with(Capability::Propose),
            auto_accept_pool_memory: false,
        }
    }

    /// Preset for a spoke that can push blobs/proposals and perform bulk pull
    /// sync (`Import | Propose | Sync`) without exposing interactive agent
    /// search/read/recall/revise capabilities.
    pub fn spoke_sync(
        read_vaults: VaultSelector,
        read_ceiling: GrantableSensitivity,
        write_vaults: VaultSelector,
    ) -> Self {
        let include_personal_memory =
            Self::default_include_personal_memory(&read_vaults, Some(read_ceiling));
        Self {
            read_vaults,
            read_ceiling: Some(read_ceiling),
            include_personal_memory,
            write_vaults,
            capabilities: CapabilitySet::single(Capability::Import)
                .with(Capability::Propose)
                .with(Capability::Sync),
            auto_accept_pool_memory: false,
        }
    }

    /// Vaults this client may read.
    pub fn read_vaults(&self) -> &VaultSelector {
        &self.read_vaults
    }

    /// Highest sensitivity this client may read, or `None` for write-only clients.
    pub fn read_ceiling(&self) -> Option<GrantableSensitivity> {
        self.read_ceiling
    }

    /// Whether global `personal`-scoped memory facts are readable by this client.
    pub fn include_personal_memory(&self) -> bool {
        self.include_personal_memory
    }

    /// Vaults this client may write/import/propose into.
    pub fn write_vaults(&self) -> &VaultSelector {
        &self.write_vaults
    }

    /// Enabled capabilities for this client.
    pub fn capabilities(&self) -> CapabilitySet {
        self.capabilities
    }

    /// Whether trusted, evidenced space-scoped proposals may auto-accept.
    pub fn auto_accept_pool_memory(&self) -> bool {
        self.auto_accept_pool_memory
    }
}

/// Builder for constructing a validated [`Grant`].
#[derive(Debug, Clone)]
pub struct GrantBuilder {
    read_vaults: VaultSelector,
    read_ceiling: Option<GrantableSensitivity>,
    include_personal_memory: Option<bool>,
    write_vaults: VaultSelector,
    capabilities: CapabilitySet,
    auto_accept_pool_memory: bool,
}

impl Default for GrantBuilder {
    fn default() -> Self {
        Self {
            read_vaults: VaultSelector::none(),
            read_ceiling: None,
            include_personal_memory: None,
            write_vaults: VaultSelector::none(),
            capabilities: CapabilitySet::empty(),
            auto_accept_pool_memory: false,
        }
    }
}

impl GrantBuilder {
    /// Sets `read_vaults`.
    pub fn read_vaults(mut self, vaults: VaultSelector) -> Self {
        self.read_vaults = vaults;
        self
    }

    /// Sets `read_ceiling`.
    pub fn read_ceiling(mut self, ceiling: Option<GrantableSensitivity>) -> Self {
        self.read_ceiling = ceiling;
        self
    }

    /// Overrides `include_personal_memory`; when unset, uses
    /// [`Grant::default_include_personal_memory`].
    pub fn include_personal_memory(mut self, include: bool) -> Self {
        self.include_personal_memory = Some(include);
        self
    }

    /// Sets `write_vaults`.
    pub fn write_vaults(mut self, vaults: VaultSelector) -> Self {
        self.write_vaults = vaults;
        self
    }

    /// Sets `capabilities`.
    pub fn capabilities(mut self, capabilities: CapabilitySet) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Sets `auto_accept_pool_memory`.
    pub fn auto_accept_pool_memory(mut self, auto_accept: bool) -> Self {
        self.auto_accept_pool_memory = auto_accept;
        self
    }

    /// Validates and builds the [`Grant`].
    pub fn build(self) -> Result<Grant, GrantError> {
        let include_personal_memory = self.include_personal_memory.unwrap_or_else(|| {
            Grant::default_include_personal_memory(&self.read_vaults, self.read_ceiling)
        });
        Grant::new(
            self.read_vaults,
            self.read_ceiling,
            include_personal_memory,
            self.write_vaults,
            self.capabilities,
            self.auto_accept_pool_memory,
        )
    }
}

/// Authenticated caller identity and active grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    client: ClientId,
    grant: Grant,
}

impl Principal {
    /// Constructs an authenticated [`Principal`].
    ///
    /// # Security contract
    /// Must only be called by an authenticator (or test setup) after verifying
    /// the caller's credentials and loading the current [`Grant`] from
    /// `GrantStore` — never from untrusted request bodies.
    pub fn from_authenticated(client: ClientId, grant: Grant) -> Self {
        Self { client, grant }
    }

    /// Authenticated client identifier.
    pub fn client(&self) -> &ClientId {
        &self.client
    }

    /// Active grant evaluated for this request.
    pub fn grant(&self) -> &Grant {
        &self.grant
    }
}

/// Trust level assigned to provenance at ingest or proposal time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// Originated directly from the library owner or an owner-controlled spoke.
    Owner,
    /// Originated from an authenticated external agent client.
    Client,
    /// Third-party content (web pages, emails, external attachments).
    Untrusted,
}

impl Trust {
    /// Canonical lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Client => "client",
            Self::Untrusted => "untrusted",
        }
    }
}

impl fmt::Display for Trust {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unknown [`Trust`] label.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown trust level: {0}")]
pub struct ParseTrustError(pub String);

impl FromStr for Trust {
    type Err = ParseTrustError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "owner" => Ok(Self::Owner),
            "client" => Ok(Self::Client),
            "untrusted" => Ok(Self::Untrusted),
            other => Err(ParseTrustError(other.to_owned())),
        }
    }
}

/// Where a document or memory fact came from, stamped once at ingest or proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    /// Which Lattice installation first held this item.
    pub instance: InstanceId,
    /// Which external client proposed/imported it, if any.
    pub client: Option<ClientId>,
    /// Trust classification of the origin.
    pub trust: Trust,
    /// When the hub or spoke first observed this item.
    pub observed_at: DateTime<Utc>,
}
