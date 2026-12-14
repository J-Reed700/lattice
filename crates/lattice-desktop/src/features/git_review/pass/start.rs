//! Asking for a review with AI, and cancelling it (design §10.9).
//!
//! The question is whether the change fits one chat turn. If it does, nothing
//! starts here: the page sends the message `compose_ai_pass` composes, and the
//! chat reviews it as it always has. If it does not, a pass is queued on the
//! job runtime, and the page follows it on `jobs://status`.

use super::job::{job_config, PassJob, PassRequest, KIND};
use super::plan;
use super::PassModelLoader;
use crate::features::git_review::binding_repository;
use crate::features::git_review::errors::review_not_found;
use crate::features::git_review::repository;
use crate::features::git_review::service::GitReviewService;
use lattice_core::application::contracts::git_review::{AiPassDto, AiPassModeDto};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::ReviewId;
use lattice_core::shared::runtime::jobs::{JobKindRegistration, JobRuntime, NewJob};
use lattice_core::shared::{AppError, Result};
use sha2::{Digest, Sha256};
use std::sync::Arc;

impl GitReviewService {
    /// Gives the service what a pass needs from the running app: the job runtime
    /// to queue it on and the model to read with. Returns the job kind to
    /// register with that runtime, which settles passes the last run left
    /// unfinished and starts delivering saved work. Until this is called, a
    /// change too large for one turn is refused with a sentence that says so.
    pub fn enable_pass(
        self: &Arc<Self>,
        jobs: Arc<JobRuntime>,
        load_llm: PassModelLoader,
    ) -> JobKindRegistration {
        self.pass.set(jobs);
        JobKindRegistration {
            kind: KIND.to_owned(),
            handler: Arc::new(PassJob::new(self, load_llm)),
            config: job_config(),
        }
    }

    /// "Review with AI" for the files `filter` shows in the review's latest
    /// round. A change that fits one turn starts nothing and is answered as a
    /// turn; a larger one is queued as a pass writing drafts for `conversation`,
    /// which must be a chat about this review. `verify` has each draft checked
    /// by a second model call before it is written.
    pub async fn start_ai_pass(
        &self,
        review: &ReviewId,
        filter: &Filter,
        conversation: &str,
        verify: bool,
    ) -> Result<AiPassDto> {
        let summary = repository::review_summary(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        let list = self.files(review, &summary.snapshot.id, filter).await?;
        if list.files.is_empty() {
            return Err(AppError::InvalidInput(
                "The filter shows no files, so there is nothing to review. Widen it and try again."
                    .to_owned(),
            ));
        }
        if plan::fits_one_turn(&list.files) {
            return Ok(AiPassDto {
                mode: AiPassModeDto::Turn,
                files: count(list.files.len()),
                not_covered: 0,
                job_id: None,
                verify: false,
            });
        }
        let Some(jobs) = self.pass.jobs() else {
            return Err(AppError::InvalidState(
                "This change is too large to review in one chat turn, and the background review isn't available right now."
                    .to_owned(),
            ));
        };
        let covered = plan::coverage(&list.files);
        if covered.paths.is_empty() {
            return Err(AppError::InvalidInput(
                "Every file the filter shows is binary, generated or a submodule, so there is no text for the model to read. Widen the filter and try again."
                    .to_owned(),
            ));
        }
        let bound = binding_repository::conversation_review(&self.database, conversation).await?;
        if bound.as_ref() != Some(review) {
            return Err(AppError::InvalidInput(
                "That chat isn't about this review, so the drafts have nowhere to go.".to_owned(),
            ));
        }
        let files = count(covered.paths.len());
        let request = PassRequest {
            review_id: review.as_str().to_owned(),
            review_title: summary.review.title.clone(),
            snapshot_id: summary.snapshot.id.as_str().to_owned(),
            conversation_id: conversation.to_owned(),
            files: covered.paths.clone(),
            verify,
            left_out: covered.left_out(),
            lens: summary.review.lens.clone(),
        };
        let requested = serde_json::to_value(&request).map_err(|error| {
            AppError::InternalError(format!("Could not describe the pass to queue: {error}"))
        })?;
        // Whether a pass is already reading the review, and saving this one,
        // are one unit of work: a second ask at the same moment finds the first.
        let job = NewJob {
            kind: KIND.to_owned(),
            subject_id: Some(review.as_str().to_owned()),
            operation_id: format!(
                "git-review-pass:{}:{}",
                review.as_str(),
                uuid::Uuid::new_v4()
            ),
            payload_hash: hex::encode(Sha256::digest(requested.to_string().as_bytes())),
            requested,
            progress_total: files,
            message: "Waiting for its turn".to_owned(),
        };
        let Some(admitted) = repository::queue_pass(&self.database, review, &job).await? else {
            return Err(AppError::InvalidState(
                "Review with AI is already reading this review. Let it finish, or cancel it, and ask again."
                    .to_owned(),
            ));
        };
        jobs.submitted(&admitted.id).await;
        Ok(AiPassDto {
            mode: AiPassModeDto::Job,
            files,
            not_covered: covered.left_out(),
            job_id: Some(admitted.id),
            verify,
        })
    }

    /// Cancels a pass. The drafts it has written stay; a pass that has already
    /// ended is left as it is.
    pub async fn cancel_ai_pass(&self, job: &str) -> Result<()> {
        let Some(jobs) = self.pass.jobs() else {
            return Err(AppError::InvalidState(
                "There is no background review to cancel.".to_owned(),
            ));
        };
        let saved = jobs.store().get(job).await?;
        if saved.kind != KIND {
            return Err(AppError::InvalidState(
                "That isn't a review with AI.".to_owned(),
            ));
        }
        match jobs.cancel(job).await {
            Ok(_) | Err(AppError::InvalidState(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Cancels the passes still queued or reading `review`, which is gone: they
    /// would only go on asking the model about files nothing can hold drafts
    /// for. The review is already deleted, so a pass that cannot be cancelled
    /// is logged, not an error of the delete (it ends at its next call, saying
    /// the review was deleted).
    pub(in crate::features::git_review) async fn cancel_passes_of(&self, review: &ReviewId) {
        let Some(jobs) = self.pass.jobs() else {
            return;
        };
        let live = match jobs.store().live(KIND).await {
            Ok(live) => live,
            Err(error) => {
                tracing::warn!(%error, "Could not look for the passes of a deleted review");
                return;
            }
        };
        for job in live
            .iter()
            .filter(|job| job.subject_id.as_deref() == Some(review.as_str()))
        {
            if let Err(error) = jobs.cancel(&job.id).await {
                tracing::warn!(%error, job = %job.id, "Could not cancel the pass of a deleted review");
            }
        }
    }
}

fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}
