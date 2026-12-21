//! Dunning retry scheduling and dead-letter transition policy.

use crate::config::LedgerConfig;

pub const MAX_DEAD_LETTER_REASON_BYTES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryDecision {
    Schedule {
        next_attempt: u32,
        delay_secs: u64,
        run_after_epoch: u64,
    },
    DeadLetter {
        reason: String,
    },
}

/// Decides whether a failing job should move to dead-letter status.
pub fn should_dead_letter(attempt: u32, max_attempts: u32) -> bool {
    attempt > max_attempts
}

/// Computes the next retry schedule or dead-letter transition for a dunning job.
pub fn next_retry_at(attempt: u32, now_epoch: u64, config: &LedgerConfig) -> RetryDecision {
    if should_dead_letter(attempt, config.max_retry_attempts) {
        let mut reason = format!(
            "exceeded max_retry_attempts={} at attempt={attempt}",
            config.max_retry_attempts
        );
        reason.truncate(MAX_DEAD_LETTER_REASON_BYTES);
        return RetryDecision::DeadLetter { reason };
    }
    let delay_secs = config.retry_backoff_secs(attempt);
    RetryDecision::Schedule {
        next_attempt: attempt + 1,
        delay_secs,
        run_after_epoch: now_epoch.saturating_add(delay_secs),
    }
}
