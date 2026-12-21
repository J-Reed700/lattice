//! Pure, orthogonal AI agent harness policies.
//!
//! Each submodule is a deterministic, side-effect-free policy state machine
//! operating over typed domain values so every harness invariant (KV-cache
//! prefix stability, observation masking, stagnation/loop steering, read
//! deduplication, tool-call argument repair, and cross-turn working-state
//! continuity) can be verified without a live LLM or desktop shell.

pub mod json_repair;
pub mod loop_guard;
pub mod observation_masking;
pub mod read_dedup;
pub mod turn_work_summary;
