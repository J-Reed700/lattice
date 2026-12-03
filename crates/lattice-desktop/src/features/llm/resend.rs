//! When a model request that failed on its way is sent again: one rule and
//! one HTTP/stream failure classification table for every backend. A backend
//! makes each attempt and classifies how it failed; this decides whether
//! another attempt follows, and when.
use std::sync::Arc;
use std::time::Duration;

use lattice_core::shared::error::{AppError, Result};
use reqwest::header::HeaderMap;
use tokio::time::Instant;

use crate::features::llm::backend::RetrySink;
use crate::features::llm::scheduler::{rejection, InferenceScheduler};

/// Attempts in all, the first included.
pub(crate) const MAX_ATTEMPTS: usize = 5;

/// Maximum attempts for un-asked throttle/overload responses (429/529 without
/// `Retry-After`) under a provider's adaptive congestion window.
const MAX_UNASKED_THROTTLES: usize = 2;

/// The longest wait before a resend, a server's `retry-after` included.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// Whether a failed HTTP response or streamed error event should be resent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Transient outage, timeout, or rate limit: resend up to [`MAX_ATTEMPTS`].
    Resend,
    /// Server-side processing error (e.g. HTTP 500): resend once, then treat a
    /// repeat of the same `(status, kind)` as deterministic.
    ResendOnce,
    /// Deterministic refusal or configuration error: fail immediately.
    Fail,
}

/// Shared HTTP status and streamed-error classifier used across llama.cpp,
/// Cloud, and Ollama.
pub(crate) struct HttpFailure;

impl HttpFailure {
    /// Classifies an HTTP status (or inferred stream error `kind` when
    /// `status` is `None`) into a resend [`Verdict`] and typed [`AppError`].
    pub(crate) fn classify(
        status: Option<u16>,
        kind: &str,
        description: String,
    ) -> (Verdict, AppError) {
        let status = rejection::inferred_status(status, kind);
        let verdict = Self::verdict(status);
        let error = match status {
            Some(401..=404) => AppError::InvalidConfig(description),
            Some(429) => AppError::RateLimitExceeded(description),
            Some(408 | 502 | 503 | 504 | 529) => AppError::Network(description),
            Some(500..=599) => AppError::ServiceNotAvailable(description),
            Some(400..=499) => AppError::ModelRejected(description),
            _ => AppError::InvalidState(description),
        };
        (verdict, error)
    }

    /// The resend [`Verdict`] for an already-inferred HTTP status code.
    pub(crate) fn verdict(status: Option<u16>) -> Verdict {
        match status {
            Some(408 | 429 | 502 | 503 | 504 | 529) => Verdict::Resend,
            Some(500..=599) => Verdict::ResendOnce,
            _ => Verdict::Fail,
        }
    }
}

/// Parses an integer-seconds `Retry-After` response header.
pub(crate) fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
}

pub(crate) struct Resend<'a> {
    backend: &'a str,
    deadline: Option<Instant>,
    on_retry: Option<&'a RetrySink<'a>>,
    scheduler: Option<&'a Arc<InferenceScheduler>>,
    attempt: usize,
    throttles: usize,
    seen_once: Option<(Option<u16>, String)>,
    last_throttle_error: Option<AppError>,
}

impl<'a> Resend<'a> {
    /// Attempts at one request to `backend`, all ending by `deadline`.
    /// `on_retry` hears of each resend before it goes; without it nothing is
    /// resent once part of the answer reached the caller.
    pub(crate) fn new(
        backend: &'a str,
        deadline: Option<Instant>,
        on_retry: Option<&'a RetrySink<'a>>,
    ) -> Self {
        Self {
            backend,
            deadline,
            on_retry,
            scheduler: None,
            attempt: 1,
            throttles: 0,
            seen_once: None,
            last_throttle_error: None,
        }
    }

    /// Attaches an adaptive provider scheduler so 429/529 waits close and
    /// reopen admission through it.
    pub(crate) fn with_scheduler(mut self, scheduler: &'a Arc<InferenceScheduler>) -> Self {
        self.scheduler = Some(scheduler);
        self
    }

    /// The attempt being made, counted from 1.
    pub(crate) fn attempt(&self) -> usize {
        self.attempt
    }

    /// The last throttle error that waited on the scheduler, if the request
    /// deadline subsequently expired before the retry could start.
    pub(crate) fn take_throttle_error(&mut self) -> Option<AppError> {
        self.last_throttle_error.take()
    }

    fn past_deadline(&self, delay: Duration) -> bool {
        self.deadline
            .is_some_and(|deadline| deadline.saturating_duration_since(Instant::now()) <= delay)
    }

    /// Handles a classified HTTP or stream failure according to `verdict`.
    pub(crate) async fn after_classified(
        &mut self,
        verdict: Verdict,
        status: Option<u16>,
        kind: &str,
        error: AppError,
        asked: Option<Duration>,
        delivered: bool,
    ) -> Result<()> {
        match verdict {
            Verdict::Fail => Err(error),
            Verdict::ResendOnce => {
                let status = rejection::inferred_status(status, kind);
                if self
                    .seen_once
                    .as_ref()
                    .is_some_and(|last| last.0 == status && last.1 == kind)
                {
                    return Err(error);
                }
                self.seen_once = Some((status, kind.to_owned()));
                self.after(error, asked, delivered).await
            }
            Verdict::Resend => {
                let throttled = matches!(status, Some(429 | 529))
                    || matches!(error, AppError::RateLimitExceeded(_));
                if throttled {
                    if let Some(scheduler) = self.scheduler {
                        let asked_to_wait =
                            matches!(error, AppError::RateLimitExceeded(_)) && asked.is_some();
                        if self.throttles >= MAX_UNASKED_THROTTLES && !asked_to_wait {
                            return Err(error);
                        }
                        if delivered && self.on_retry.is_none() {
                            return Err(error);
                        }
                        let delay = scheduler.throttled(asked);
                        // Sleeping past the deadline would report a budget expiry
                        // instead of the provider's own reason for refusing.
                        if self.past_deadline(delay) {
                            return Err(error);
                        }
                        if let Some(reset) = self.on_retry {
                            reset(self.attempt + 1)?;
                        }
                        tracing::warn!(
                            backend = self.backend,
                            attempt = self.attempt,
                            throttles = self.throttles,
                            error = %error,
                            "Retrying throttled model request when admission reopens"
                        );
                        self.last_throttle_error = Some(error);
                        scheduler.until_open().await;
                        self.throttles = self.throttles.saturating_add(1);
                        self.attempt += 1;
                        return Ok(());
                    }
                }
                self.after(error, asked, delivered).await
            }
        }
    }

    /// After the current attempt failed with `error`: waits and returns for
    /// the next attempt, or gives `error` back when none follows. `asked` is
    /// the wait the server asked for; `delivered` says part of the answer
    /// already reached the caller.
    pub(crate) async fn after(
        &mut self,
        error: AppError,
        asked: Option<Duration>,
        delivered: bool,
    ) -> Result<()> {
        if self.attempt >= MAX_ATTEMPTS || (delivered && self.on_retry.is_none()) {
            return Err(error);
        }
        let delay = wait(self.attempt, asked);
        // A wait the budget cannot pay for would be reported as an expiry,
        // hiding the cause the server already gave.
        if self.past_deadline(delay) {
            return Err(error);
        }
        if let Some(reset) = self.on_retry {
            reset(self.attempt + 1)?;
        }
        tracing::warn!(
            backend = self.backend,
            attempt = self.attempt,
            max_attempts = MAX_ATTEMPTS,
            error = %error,
            "Retrying model request"
        );
        tokio::time::sleep(delay).await;
        self.attempt += 1;
        Ok(())
    }
}

/// Exponential backoff with half jitter, unless the server asked for a wait.
fn wait(attempt: usize, asked: Option<Duration>) -> Duration {
    let ceiling_ms = 500u64 << (attempt - 1);
    let jitter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos() as u64;
    asked
        .unwrap_or_else(|| Duration::from_millis(ceiling_ms / 2 + jitter % (ceiling_ms / 2 + 1)))
        .min(LONGEST_WAIT)
}
