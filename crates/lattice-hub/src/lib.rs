// Production code denies these lints in the workspace manifest. Tests may use
// panics and unwraps as assertion failure signals.
#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![cfg_attr(test, allow(clippy::panic))]

//! Lattice Memory Hub core crate.
//!
//! Owns the hub domain types, pure authorization [`policy`], hexagonal
//! [`ports`] consumed by the hub, single-responsibility [`use_cases`], and the
//! [`Hub`] façade that routes every operation through a single guarded path
//! (authorization → deadline → audit).
//!
//! This crate performs no direct I/O and deliberately does not depend on
//! `tauri`, `sqlx`, `axum`, `hyper`, `reqwest`, or `rmcp`.

#![deny(unsafe_code)]

pub mod domain;
pub mod hub;
pub mod policy;
pub mod ports;
pub mod use_cases;

pub use hub::{
    AvailableOperations, Hub, HubBuilder, HubSettings, MemoryWritePorts, ReadPorts, SyncPorts,
    UplinkPorts,
};
pub use policy::{
    Action, EffectiveScope, Import, ImportTarget, Permit, Policy, Propose, Read, Recall, Revise,
    Search, Stage, Sync, Withdraw, WriteScope,
};

use crate::domain::{ClientId, InstanceId, ProposalId};
use crate::ports::{IdGenerator, UuidGenerator};

/// Generates a fresh random [`InstanceId`] outside the pure `domain` module.
pub fn generate_instance_id() -> InstanceId {
    UuidGenerator.next_instance_id()
}

/// Generates a fresh random [`ProposalId`] outside the pure `domain` module.
pub fn generate_proposal_id() -> ProposalId {
    UuidGenerator.next_proposal_id()
}

/// Generates a fresh random [`ClientId`] outside the pure `domain` module.
pub fn generate_client_id() -> ClientId {
    UuidGenerator.next_client_id()
}
