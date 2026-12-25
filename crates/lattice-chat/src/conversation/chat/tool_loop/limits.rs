//! A round cut short by one of the turn's limits, and the round that answers
//! in its place: a round that fails at the deadline, or with a prompt the
//! window cannot hold, is asked again as the answering round from what the
//! turn has gathered.

use super::calls::ToolCalls;
use super::clock::TurnClock;
use super::final_round::{self, LastRound};
use super::room::{self, Window};
use lattice_core::application::ports::llm_port::CompletionInput;
use lattice_core::application::services::model_contract::conversation::Conversation;
use lattice_core::shared::error::{AppError, Result};
use std::collections::HashSet;
use tokio_util::sync::CancellationToken;
use tracing::warn;

/// Whether a call that failed did so at the turn's deadline: the deadline has
/// passed, and Stop was not pressed.
pub(super) fn ran_out(clock: &TurnClock, cancel: &CancellationToken) -> bool {
    clock.expired() && !cancel.is_cancelled()
}

/// What a round that failed with `error` is asked again as, once the prompt is
/// made to fit; `error` back when no round would fare better. Shedding frees
/// something or fails, so a round is asked again for its size a bounded number
/// of times.
pub(super) fn recover(
    error: AppError,
    last_round: Option<LastRound>,
    conversation: &mut Conversation,
    loop_start: usize,
    sent_chars: usize,
    window: &mut Window,
    calls: &mut ToolCalls<'_>,
    clock: &TurnClock,
    cancel: &CancellationToken,
) -> Result<LastRound> {
    let out_of_time = last_round == Some(LastRound::OutOfTime);
    // The round asked again says only what holds for it. Its instruction can
    // sit at the end of the newest result, which shedding replaces.
    if let Some(last_round) = last_round {
        final_round::take_back(conversation, last_round);
    }
    let next = match &error {
        _ if !out_of_time && ran_out(clock, cancel) => Some(LastRound::OutOfTime),
        AppError::PromptExceedsWindow {
            prompt_tokens,
            counted_exactly,
            ..
        } => {
            let excess = if *counted_exactly {
                window.measured(sent_chars, *prompt_tokens);
                calls.set_window_chars(window.chars());
                window.chars_in(prompt_tokens.saturating_sub(window.tokens()))
            } else {
                sent_chars.saturating_sub(window.chars())
            };
            shed(conversation.transcript_mut(), loop_start, excess, calls)
                .is_some()
                .then_some(if out_of_time {
                    LastRound::OutOfTime
                } else {
                    LastRound::WindowFull
                })
        }
        _ => None,
    };
    let Some(next) = next else {
        return Err(error);
    };
    warn!(%error, ?next, "A round failed at a limit; asking for the answer instead");
    Ok(next)
}

/// Shed the newest results first (and older preserved reasoning traces if
/// needed) to free about `excess` characters while keeping the warm KV-cache
/// prefix and earliest-cited evidence intact, and forget the shed IDs so a
/// repeat request for one is read again. Returns `Some(shed_result_ids)` when
/// anything was reclaimed, or `None` when nothing could be shed.
pub(super) fn shed(
    input: &mut [CompletionInput],
    loop_start: usize,
    excess: usize,
    calls: &mut ToolCalls<'_>,
) -> Option<HashSet<String>> {
    let outcome = room::shed_newest_results(input, loop_start, excess);
    if outcome.is_empty() {
        return None;
    }
    warn!(
        results = outcome.shed_result_ids.len(),
        stripped_reasoning = outcome.stripped_reasoning_messages,
        chars_freed = outcome.chars_freed,
        excess,
        "The prompt no longer fit the window; shed its newest results/older reasoning to answer"
    );
    if !outcome.shed_result_ids.is_empty() {
        calls.results_condensed(&outcome.shed_result_ids);
    }
    Some(outcome.shed_result_ids)
}
