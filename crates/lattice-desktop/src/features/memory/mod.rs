//! Global Memory Workspace feature slice (`plugin:memory`).
//!
//! Owns standalone manual memory CRUD, keyset-paginated catalog browsing,
//! revision-chain inspection, and bulk lifecycle operations over Lattice's
//! canonical `conversation_memory_*` ledger. Zero cross-feature imports.

pub mod commands;
pub mod dto;
pub mod plugin;

#[cfg(test)]
mod tests;
