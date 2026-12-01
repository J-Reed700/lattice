//! Remembers, for a while, that the server refuses `logprobs` on replies longer
//! than one token.
//!
//! llama-server run with `--parallel > 1` allows `logprobs` only when
//! `max_tokens == 1`. Once it has said so, asking again on every multi-token
//! request only costs a rejected round trip, so those requests skip `logprobs`
//! for [`REFUSAL_MEMORY`]. The memory lapses because logprobs feed the
//! claim-verification confidence gate, and a server that was restarted with
//! other settings should get them back without waiting for a new client.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long one refusal keeps multi-token requests from asking for `logprobs`.
pub(super) const REFUSAL_MEMORY: Duration = Duration::from_secs(10 * 60);

/// Whether a refusal recorded at `armed_at` still holds at `now`.
pub(super) fn still_refused(armed_at: Option<Instant>, now: Instant) -> bool {
    armed_at.is_some_and(|armed| now.saturating_duration_since(armed) < REFUSAL_MEMORY)
}

/// When the server last refused `logprobs` on a multi-token request.
#[derive(Debug, Default)]
pub(super) struct MultiTokenLogprobsRefusal {
    armed_at: Mutex<Option<Instant>>,
}

impl MultiTokenLogprobsRefusal {
    /// Records a fresh refusal, restarting the interval.
    pub fn arm(&self, now: Instant) {
        *self.armed_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    }

    /// Whether a multi-token request may ask for `logprobs` at `now`. A lapsed
    /// refusal is forgotten, so the next request asks again.
    pub fn allows(&self, now: Instant) -> bool {
        let mut armed_at = self.armed_at.lock().unwrap_or_else(|e| e.into_inner());
        if still_refused(*armed_at, now) {
            return false;
        }
        if armed_at.take().is_some() {
            tracing::info!(
                "llama.cpp logprobs refusal lapsed; multi-token requests ask for logprobs again"
            );
        }
        true
    }
}
