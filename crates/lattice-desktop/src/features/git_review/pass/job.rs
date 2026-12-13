//! The `git_review.pass` job (design §10.9).
//!
//! One job is one pass over one round of one review. It saves a checkpoint
//! after each call (the files that call finished, and what it did), so a pass
//! that stops (the app quits, the machine sleeps) starts again after the files
//! it finished, with the counts it had. A model that is out of reach defers the
//! job and it tries again, as the other durable jobs do; a pass the person
//! cancels ends where it is, and the drafts it wrote stay.

use super::run::{PassParams, PassRun, UnitOutcome};
use super::summary::{message, PassSummary};
use super::PassModelLoader;
use crate::features::git_review::service::GitReviewService;
use async_trait::async_trait;
use lattice_core::domain::git_review::{ReviewId, ReviewLens, SnapshotId};
use lattice_core::shared::runtime::jobs::{
    Backoff, JobContext, JobHandler, JobKindConfig, JobOutcome, RecoveryPolicy,
};
use lattice_core::shared::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Arc, Weak};

/// The job kind.
pub const KIND: &str = "git_review.pass";

/// The prefix of the checkpoint a finished call is saved under.
const UNIT_PREFIX: &str = "unit-";

/// One pass at a time: the model serves one request after another anyway, and
/// a second pass on a review waits for the first. A pass that stops resumes
/// after the files it finished.
pub fn job_config() -> JobKindConfig {
    JobKindConfig::new(RecoveryPolicy::Requeue)
        .concurrency(1)
        .exclusive_per_subject()
        .backoff(Backoff::default())
}

/// What a pass is asked to do, saved with its job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassRequest {
    pub review_id: String,
    pub review_title: String,
    pub snapshot_id: String,
    /// The chat the drafts are written for.
    pub conversation_id: String,
    /// The files to read, in order: at most `PASS_MAX_FILES`.
    pub files: Vec<String>,
    pub verify: bool,
    /// Files the filter showed that the pass does not read.
    pub left_out: u32,
    /// Review lens active when the pass was queued (defaults to `Auto` for
    /// backwards compatibility with jobs queued before lenses existed).
    #[serde(default)]
    pub lens: ReviewLens,
}

/// A finished call, as its checkpoint keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedUnit {
    paths: Vec<String>,
    delta: PassSummary,
}

/// Runs passes for the job runtime.
pub struct PassJob {
    /// Weak, since the service holds the job runtime that holds this.
    service: Weak<GitReviewService>,
    load_llm: PassModelLoader,
}

impl PassJob {
    pub fn new(service: &Arc<GitReviewService>, load_llm: PassModelLoader) -> Self {
        Self {
            service: Arc::downgrade(service),
            load_llm,
        }
    }
}

/// How many of the pass's files are finished.
fn finished_count(request: &PassRequest, done: &HashSet<String>) -> u32 {
    let finished = request
        .files
        .iter()
        .filter(|path| done.contains(*path))
        .count();
    u32::try_from(finished).unwrap_or(u32::MAX)
}

#[async_trait]
impl JobHandler for PassJob {
    async fn run(&self, context: &JobContext) -> Result<JobOutcome> {
        let request: PassRequest = serde_json::from_value(context.job().requested.clone())
            .map_err(|_| AppError::InvalidInput("This pass names no review to read.".into()))?;
        // The app is closing: the job stays as it is and resumes next time.
        let Some(service) = self.service.upgrade() else {
            return Ok(JobOutcome::Stopped);
        };
        let review = ReviewId::parse(&request.review_id)?;
        let snapshot = SnapshotId::parse(&request.snapshot_id)?;

        // What an earlier attempt finished.
        let saved = context
            .store()
            .checkpoints_with_prefix(context.id(), UNIT_PREFIX)
            .await?;
        let mut units = u32::try_from(saved.len()).unwrap_or(u32::MAX);
        let mut done: HashSet<String> = HashSet::new();
        let mut resumed = PassSummary::default();
        for value in saved {
            if let Ok(unit) = serde_json::from_value::<SavedUnit>(value) {
                done.extend(unit.paths);
                resumed.absorb(&unit.delta);
            }
        }
        let total = u32::try_from(request.files.len()).unwrap_or(u32::MAX);
        let remaining: Vec<String> = request
            .files
            .iter()
            .filter(|path| !done.contains(*path))
            .cloned()
            .collect();
        if remaining.is_empty() {
            return Ok(JobOutcome::Completed {
                result_ref: request.review_id.clone(),
                message: message(&resumed, request.left_out, None),
            });
        }

        let Some(pinned) = context
            .until_cancelled((self.load_llm)(request.conversation_id.clone()))
            .await
        else {
            return Ok(JobOutcome::Stopped);
        };
        let pinned = pinned?;
        let mut run = PassRun::open(
            service,
            Arc::clone(&pinned.llm),
            PassParams {
                review,
                snapshot,
                conversation_id: request.conversation_id.clone(),
                paths: remaining,
                verify: request.verify,
                lens: Some(request.lens.clone()),
            },
            context.cancellation().clone(),
            resumed,
        )
        .await?;

        let mut finished = finished_count(&request, &done);
        if !context
            .progress(finished, &format!("Read {finished} of {total} files"), None)
            .await?
        {
            return Ok(JobOutcome::Stopped);
        }
        loop {
            // The run drops the model's calls itself when the job is cancelled,
            // and writes what the model has answered whole, so a step is not
            // wrapped in `until_cancelled`, which could drop it mid-write.
            let outcome = match run.next_unit().await {
                Ok(Some(outcome)) => outcome,
                Ok(None) => break,
                Err(_) if context.is_cancelled() => return Ok(JobOutcome::Stopped),
                Err(error) => return Err(error),
            };
            units = units.saturating_add(1);
            if !save(context, units, &outcome).await? {
                return Ok(JobOutcome::Stopped);
            }
            done.extend(outcome.finished);
            finished = finished_count(&request, &done);
            if !context
                .progress(finished, &format!("Read {finished} of {total} files"), None)
                .await?
            {
                return Ok(JobOutcome::Stopped);
            }
        }
        let rest = run.rest();
        if !rest.finished.is_empty() {
            units = units.saturating_add(1);
            if !save(context, units, &rest).await? {
                return Ok(JobOutcome::Stopped);
            }
            done.extend(rest.finished);
            finished = finished_count(&request, &done);
            if !context
                .progress(finished, &format!("Read {finished} of {total} files"), None)
                .await?
            {
                return Ok(JobOutcome::Stopped);
            }
        }
        Ok(JobOutcome::Completed {
            result_ref: request.review_id.clone(),
            message: message(run.summary(), request.left_out, run.stop()),
        })
    }
}

/// Saves a finished call's checkpoint. False when the job is no longer running.
async fn save(context: &JobContext, number: u32, outcome: &UnitOutcome) -> Result<bool> {
    let unit = SavedUnit {
        paths: outcome.finished.clone(),
        delta: outcome.delta.clone(),
    };
    let data = serde_json::to_value(&unit).map_err(|error| {
        AppError::InternalError(format!("Could not save a pass's place: {error}"))
    })?;
    context
        .put_checkpoint(&format!("{UNIT_PREFIX}{number:06}"), &data)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_is_one_at_a_time_and_resumes() {
        let config = job_config();
        assert_eq!(config.concurrency, 1);
        assert!(config.exclusive_per_subject);
        assert_eq!(config.recovery, RecoveryPolicy::Requeue);
    }
}
