//! Adapter connecting the tool loop to the core orthogonal [`LoopGuard`].
//!
//! Tracks exact and normalized near-duplicate calls, consecutive all-error
//! rounds, and consecutive all-empty searches; emits a mid-loop steering hint
//! at occurrence 2 before stopping at occurrence 3; and survives mid-loop
//! condensation without wiping streaks or history.

use super::call_labels::canonical_tool_name;
pub(super) use lattice_core::application::services::harness::loop_guard::{
    LoopAction, LoopGuard, LoopStopReason, ObservedCall, ToolOutcome,
};
use serde_json::Value;

/// How many times one call may bring back the same result before a round
/// made of nothing but such repeats ends the research.
pub(super) const SAME_RESULT_LIMIT: usize = 3;

/// One executed tool call and its observed outcome for [`StagnationGuard`].
#[derive(Debug, Clone)]
pub(super) struct RoundCallObservation {
    pub(super) tool: String,
    pub(super) arguments: Value,
    pub(super) outcome: ToolOutcome,
}

/// Thin wrapper around [`LoopGuard`] that canonicalizes provider tool-name
/// aliases before delegating to the pure core policy.
#[derive(Debug, Default)]
pub(super) struct StagnationGuard {
    inner: LoopGuard,
}

impl StagnationGuard {
    /// Record one completed round of tool observations and return the next
    /// policy action (`Continue`, `Steer`, or `Stop`).
    pub(super) fn record_round(&mut self, calls: &[RoundCallObservation]) -> LoopAction {
        let observed: Vec<ObservedCall<'_>> = calls
            .iter()
            .map(|call| ObservedCall {
                tool: canonical_tool_name(&call.tool),
                arguments: &call.arguments,
                outcome: call.outcome,
            })
            .collect();
        self.inner.record_round(&observed)
    }

    /// Notify the guard that earlier tool results were condensed into research
    /// notes.
    pub(super) fn on_condensation(&mut self) {
        self.inner.on_condensation();
    }
}
