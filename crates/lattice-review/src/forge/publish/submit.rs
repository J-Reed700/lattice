//! Batch review submission, progress persistence, and retry bookkeeping
//! (design §11.7).

use super::targeting::{message_of, outgoing_of, Targets};
use crate::forge::refusals::head_moved;
use crate::repository::{self, comment_gone, PendingReview, Select};
use crate::service::GitReviewService;
use lattice_core::application::contracts::git_review::{FailedCommentDto, SubmitOutcomeDto};
use lattice_core::application::ports::forge::{
    Fetched, OutgoingReview, PublishProgress, Validators,
};
use lattice_core::domain::git_review::forge::ReviewVerdict;
use lattice_core::domain::git_review::{
    Author, Comment, CommentId, CommentStatus, Discussion, PublishState, ReviewId,
};
use lattice_core::shared::{AppError, Result};
use tokio::sync::mpsc;

/// What an adapter reports while a review goes out.
enum Landed {
    Comment { local: String, forge_id: String },
    Summary { forge_id: String },
}

/// Hands each id to the use case as it lands, so it is written while the
/// rest are still being sent.
struct Progress {
    landed: mpsc::Sender<Landed>,
}

impl PublishProgress for Progress {
    fn landed(&self, local_comment_id: &str, forge_id: &str) {
        // The receiver is dropped when the submission is over; a late report
        // has no one to tell. Capacity is sized to `comments.len() + 1` so
        // this never fills under normal operation.
        if let Err(mpsc::error::TrySendError::Full(_)) = self.landed.try_send(Landed::Comment {
            local: local_comment_id.to_owned(),
            forge_id: forge_id.to_owned(),
        }) {
            tracing::warn!(
                comment = local_comment_id,
                "Review progress channel full; landed comment id dropped"
            );
        }
    }

    fn summary_landed(&self, forge_id: &str) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.landed.try_send(Landed::Summary {
            forge_id: forge_id.to_owned(),
        }) {
            tracing::warn!("Review progress channel full; landed summary id dropped");
        }
    }

    fn failed(&self, local_comment_id: &str, error: &str) {
        tracing::debug!(
            comment = local_comment_id,
            error,
            "A comment did not reach the host"
        );
    }
}

impl GitReviewService {
    /// Sends the review being built: its pending comments, its summary and
    /// its verdict, in one review (design §11.7). A comment that failed on an
    /// earlier try goes with it again: a retry that left out what failed would
    /// publish a review the person has not seen. When the request has new
    /// commits since the round, or a comment can't be placed where it is
    /// anchored, nothing is sent: the first is an error, the second comes
    /// back in `failed` with each comment marked failed, to be posted as a
    /// file comment (`as_file`) or left out. A submission that stops half way
    /// is continued by submitting again.
    pub async fn submit_forge_review(
        &self,
        id: &ReviewId,
        body: &str,
        verdict: ReviewVerdict,
        as_file: &[CommentId],
    ) -> Result<SubmitOutcomeDto> {
        let (linked, forge, caps) = self.publishable(id).await?;
        if !caps.allows(verdict) {
            return Err(AppError::InvalidInput(match verdict {
                ReviewVerdict::Approve => "This host doesn't take an approval from here.",
                ReviewVerdict::RequestChanges => {
                    "This host doesn't take a request for changes from here. Comment or approve instead."
                }
                ReviewVerdict::Comment => "Nothing can be published to this host.",
            }
            .to_owned()));
        }
        let hub = self.forge_hub()?;
        let _turn = hub.publishing().begin(id)?;

        // Comments anchored to the round's head land on the wrong lines when
        // the head has moved.
        let Fetched::Fresh(seen, _) = forge.get(&linked.cr, &Validators::new()).await? else {
            return Err(AppError::InternalError(
                "A code host answered 'not modified' to a request that asked nothing of the kind."
                    .to_owned(),
            ));
        };
        if linked.latest.head_commit.as_ref() != Some(&seen.revisions.head) {
            return Err(head_moved());
        }

        let body = body.trim();
        let discussions = repository::list_discussions(&self.database, id, None).await?;
        let queued: Vec<(&Discussion, &Comment)> = discussions
            .iter()
            .flat_map(|found| {
                found
                    .comments
                    .iter()
                    .filter(|comment| is_queued(comment))
                    .map(move |comment| (found, comment))
            })
            .collect();
        if queued.is_empty() && body.is_empty() && verdict == ReviewVerdict::Comment {
            return Err(AppError::InvalidInput(
                "Add a comment, or write a summary, before submitting.".to_owned(),
            ));
        }

        let mut targets = Targets::new(&linked, &caps);
        let mut outgoing = Vec::with_capacity(queued.len());
        let mut unplaceable: Vec<(CommentId, String)> = Vec::new();
        for (discussion, comment) in &queued {
            let as_file = as_file.contains(&comment.id);
            match self
                .target_of(&mut targets, discussion, comment, as_file)
                .await
            {
                Ok((target, _)) => outgoing.push(outgoing_of(comment, target)),
                Err(error) => unplaceable.push((comment.id.clone(), message_of(&error))),
            }
        }
        if !unplaceable.is_empty() {
            self.keep_failed(&unplaceable).await?;
            return Ok(SubmitOutcomeDto {
                published: 0,
                failed: unplaceable
                    .into_iter()
                    .map(|(comment, error)| FailedCommentDto {
                        comment_id: comment.as_str().to_owned(),
                        error,
                    })
                    .collect(),
                summary_error: None,
                resolve_errors: Vec::new(),
                verdict_applied: false,
                verdict_error: None,
                web_url: None,
            });
        }

        // The identity of this submission is kept before anything is sent, so
        // that a retry after a lost answer is the same submission.
        let head = seen.revisions.head.as_str().to_owned();
        let mut kept = linked
            .link
            .pending
            .clone()
            .filter(|earlier| earlier.head.as_deref() == Some(head.as_str()))
            .unwrap_or_else(|| PendingReview {
                submission: uuid::Uuid::new_v4().to_string(),
                body_forge_id: None,
                head: Some(head),
            });
        repository::save_pending_review(&self.database, id, &kept).await?;
        let review = OutgoingReview {
            submission: kept.submission.clone(),
            head: seen.revisions.head.clone(),
            body: body.to_owned(),
            body_forge_id: kept.body_forge_id.clone(),
            verdict,
            comments: outgoing,
        };

        let channel_capacity = review.comments.len().saturating_add(1).max(16);
        let (landed, mut arrivals) = mpsc::channel(channel_capacity);
        let progress = Progress { landed };
        let sending = forge.submit_review(&linked.cr, &review, &progress);
        tokio::pin!(sending);
        // What the host answered but could not be written down: a retry
        // would not know those comments are there.
        let mut unwritten = 0u32;
        let sent = loop {
            tokio::select! {
                outcome = &mut sending => break outcome,
                Some(arrived) = arrivals.recv() => {
                    if self.keep_arrival(id, &mut kept, arrived).await.is_err() {
                        unwritten = unwritten.saturating_add(1);
                    }
                }
            }
        };
        while let Ok(arrived) = arrivals.try_recv() {
            if self.keep_arrival(id, &mut kept, arrived).await.is_err() {
                unwritten = unwritten.saturating_add(1);
            }
        }
        let sent = sent?;

        // The summary is not a comment: the adapter reports its failure on its
        // own, and every failure listed is one of the review's comments.
        let comment_failures: Vec<(CommentId, String)> = sent
            .failed
            .iter()
            .filter_map(|failure| {
                CommentId::parse(&failure.local_id)
                    .ok()
                    .map(|comment| (comment, failure.error.clone()))
            })
            .collect();
        self.keep_failed(&comment_failures).await?;
        // A summary that didn't go stops the review as a comment does (a
        // GitLab draft note, or a GitHub review that failed with no comment
        // of it to say so): the retry makes it again.
        if sent.failed.is_empty() && sent.summary_error.is_none() {
            // The review is on the host (with or without its verdict): its
            // comments are published, and the submission is over.
            let included: Vec<CommentId> = queued
                .iter()
                .map(|(_, comment)| comment.id.clone())
                .collect();
            self.keep_published(id, &included).await?;
            // Held through the read: it finds the comments that just went.
            if let Err(error) = self.read_forge(id).await {
                tracing::debug!(%error, "A submitted review could not read its threads again");
            }
        } else if unwritten > 0 {
            return Err(AppError::InternalError(format!(
                "Part of the review reached {host}, but Lattice could not write down where. Look at {host} before submitting again, so nothing is posted twice.",
                host = linked.cr.host
            )));
        }
        Ok(SubmitOutcomeDto {
            published: sent.published,
            failed: sent
                .failed
                .iter()
                .map(|failed| FailedCommentDto {
                    comment_id: failed.local_id.clone(),
                    error: failed.error.clone(),
                })
                .collect(),
            summary_error: sent.summary_error.clone(),
            resolve_errors: sent
                .resolve_errors
                .iter()
                .map(|failed| FailedCommentDto {
                    comment_id: failed.local_id.clone(),
                    error: failed.error.clone(),
                })
                .collect(),
            verdict_applied: sent.verdict_applied,
            verdict_error: sent.verdict_error,
            web_url: sent.url,
        })
    }

    /// Writes down that the host answered for one comment of a review being
    /// sent, the moment it did. A write that fails is reported to the caller
    /// as well as logged: the comment is on the host and Lattice doesn't know.
    async fn keep_arrival(
        &self,
        review: &ReviewId,
        kept: &mut PendingReview,
        arrived: Landed,
    ) -> Result<()> {
        let outcome = match arrived {
            Landed::Summary { forge_id } => {
                kept.body_forge_id = Some(forge_id);
                repository::save_pending_review(&self.database, review, kept).await
            }
            Landed::Comment { local, forge_id } => match CommentId::parse(&local) {
                Ok(comment) => {
                    let now = self.now();
                    repository::edit(
                        &self.database,
                        Select::Comments(std::slice::from_ref(&comment)),
                        now,
                        |editing| {
                            editing
                                .holding(&comment)
                                .ok_or_else(comment_gone)?
                                .set_forge_comment_id(&comment, forge_id, now)?;
                            Ok(())
                        },
                    )
                    .await
                    .map(|_| ())
                }
                Err(error) => Err(error.into()),
            },
        };
        if let Err(error) = &outcome {
            tracing::warn!(%error, "Could not write down where the host put a comment");
        }
        outcome
    }

    /// Marks comments the host did not take, each with why, and gives the
    /// discussions back: one unit of work for all of them. A comment that
    /// fails again takes the new reason.
    pub(super) async fn keep_failed(
        &self,
        failures: &[(CommentId, String)],
    ) -> Result<Vec<Discussion>> {
        if failures.is_empty() {
            return Ok(Vec::new());
        }
        let now = self.now();
        let ids: Vec<CommentId> = failures.iter().map(|(id, _)| id.clone()).collect();
        repository::edit(&self.database, Select::Comments(&ids), now, |editing| {
            for (id, reason) in failures {
                editing.holding(id).ok_or_else(comment_gone)?.publish_via(
                    id,
                    PublishState::Failed,
                    Some(reason),
                    now,
                )?;
            }
            Ok(())
        })
        .await
    }

    /// Marks comments that are on the host now as published, and ends the
    /// review's unfinished submission with them, as one unit of work.
    async fn keep_published(&self, review: &ReviewId, ids: &[CommentId]) -> Result<()> {
        let now = self.now();
        repository::finish_submission(
            &self.database,
            review,
            Select::Comments(ids),
            now,
            |editing| {
                for id in ids {
                    editing.holding(id).ok_or_else(comment_gone)?.publish_via(
                        id,
                        PublishState::Published,
                        None,
                        now,
                    )?;
                }
                Ok(())
            },
        )
        .await
        .map(|_| ())
    }
}

/// Whether a comment goes with the next submission: it is in the review being
/// built, or the host refused it the last time and a retry sends it again. It
/// is written by the person (or by the model and accepted), and not on the
/// host.
fn is_queued(comment: &Comment) -> bool {
    matches!(
        comment.publish,
        PublishState::Pending | PublishState::Failed
    ) && comment.status == CommentStatus::Posted
        && comment.author != Author::Forge
}
