//! Everything that reaches a code host (design §11.7, §13): what a comment
//! has got toward the host, Comment now, replies, resolving on the host,
//! submitting a review and commenting on the request as a whole.
//!
//! Every write here is the direct result of an act of the person in the page.
//! The model has no tool that reaches this module, and a comment it drafted
//! gets here only after the person accepted it: the domain refuses to move a
//! draft toward the host (`Discussion::set_publish`), so a draft is never in
//! a review that is submitted.
//!
//! Nothing is ever posted twice. A comment's id on the host is kept the
//! moment the host returns it (the adapter reports each one as it lands, and
//! it is written while the rest are still being sent), and a comment that has
//! one is skipped by a retry; the adapter finds what a lost answer left on the
//! host by its marks. A submission that did not finish keeps its identity,
//! so its retry is the same submission and not a second review. One
//! publication of a review runs at a time.

use super::linked::Linked;
use super::overview::{person_of, with_pictures};
use super::refusals::head_moved;
use crate::features::git_review::fingerprint::SnapshotFingerprint;
use crate::features::git_review::repository::{
    self, comment_gone, discussion_gone, PendingReview, Select,
};
use crate::features::git_review::service::{blocking, GitReviewService};
use lattice_core::application::contracts::git_review::{
    CommentDto, DiscussionDto, FailedCommentDto, SubmitOutcomeDto, TimelineItemDto,
};
use lattice_core::application::ports::forge::{
    Fetched, ForgePort, ForgeThreadId, OutgoingComment, OutgoingReview, OutgoingTarget,
    PublishProgress, Validators, REVIEW_SUMMARY_ID,
};
use lattice_core::application::ports::git_repository::ReadLimits;
use lattice_core::domain::git_review::forge::{ForgeCapabilities, ReviewVerdict};
use lattice_core::domain::git_review::forge_position::{
    position_for_anchor, DiffPosition, REANCHOR_OR_FILE_COMMENT,
};
use lattice_core::domain::git_review::{
    line_count, Author, Comment, CommentBody, CommentId, CommentStatus, DiffOptions, Discussion,
    DiscussionId, DiscussionState, GitReviewError, Origin, PublishState, ReviewId, Side,
};
use lattice_core::shared::{AppError, Result};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::mpsc;

/// The reviews being published to a host right now, so a second click, or a
/// second window, can't send what the first is sending.
#[derive(Default)]
pub struct Publishing {
    reviews: Mutex<HashSet<String>>,
}

/// Holds a review's turn to publish until it is dropped.
pub struct PublishGuard<'a> {
    publishing: &'a Publishing,
    review: String,
}

impl Publishing {
    /// Takes the review's turn, or refuses when another publication of it is
    /// running.
    pub fn begin(&self, review: &ReviewId) -> Result<PublishGuard<'_>> {
        if !self.reviews.lock().insert(review.as_str().to_owned()) {
            return Err(AppError::Conflict(
                "This review is being published already. Wait for that to finish.".to_owned(),
            ));
        }
        Ok(PublishGuard {
            publishing: self,
            review: review.as_str().to_owned(),
        })
    }
}

impl Drop for PublishGuard<'_> {
    fn drop(&mut self) {
        self.publishing.reviews.lock().remove(&self.review);
    }
}

/// What an adapter reports while a review goes out.
enum Landed {
    Comment { local: String, forge_id: String },
    Summary { forge_id: String },
}

/// Hands each id to the use case as it lands, so it is written while the
/// rest are still being sent.
struct Progress {
    landed: mpsc::UnboundedSender<Landed>,
}

impl PublishProgress for Progress {
    fn landed(&self, local_comment_id: &str, forge_id: &str) {
        let landed = if local_comment_id == REVIEW_SUMMARY_ID {
            Landed::Summary {
                forge_id: forge_id.to_owned(),
            }
        } else {
            Landed::Comment {
                local: local_comment_id.to_owned(),
                forge_id: forge_id.to_owned(),
            }
        };
        // The receiver is dropped when the submission is over; a late report
        // has no one to tell.
        let _ = self.landed.send(landed);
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
    /// Puts comments into the review being built (`Pending`: they go with
    /// "Submit review"), or keeps them here (`Local`). Nothing is sent. A
    /// draft the person hasn't accepted can't be made pending, and a comment
    /// already published can't be taken back.
    pub async fn set_publish_mode(&self, comments: &[CommentId], mode: PublishState) -> Result<()> {
        if !matches!(mode, PublishState::Local | PublishState::Pending) {
            return Err(AppError::InvalidInput(
                "A comment is kept here or put into the review; it is published by an act of its own."
                    .to_owned(),
            ));
        }
        let comments = distinct(comments);
        if comments.is_empty() {
            return Ok(());
        }
        let now = self.now();
        if mode == PublishState::Pending {
            // Only a comment of a review of a change request on a host that
            // takes writes has somewhere to go.
            let held =
                repository::edit(&self.database, Select::Comments(&comments), now, |_| Ok(()))
                    .await?;
            let mut reviews: Vec<&ReviewId> = Vec::new();
            for discussion in &held {
                if !reviews.contains(&&discussion.review_id) {
                    reviews.push(&discussion.review_id);
                }
            }
            for review in reviews {
                self.publishable(review).await?;
            }
        }
        repository::edit(
            &self.database,
            Select::Comments(&comments),
            now,
            |editing| {
                for comment in &comments {
                    editing
                        .holding(comment)
                        .ok_or_else(comment_gone)?
                        .publish_via(comment, mode, None, now)?;
                }
                Ok(())
            },
        )
        .await
        .map(|_| ())
    }

    /// Posts one comment to the host now: a new thread at its lines, or a
    /// reply. `as_file` posts a comment that can't be placed at its lines as
    /// a comment on its whole file. A comment the host refuses comes back
    /// `failed`, with the reason on it, to be retried or kept here; what is
    /// wrong with the request as a whole (no token, a rate limit, new commits)
    /// is an error and changes nothing.
    pub async fn comment_now(&self, id: &CommentId, as_file: bool) -> Result<CommentDto> {
        let discussion = self.discussion_holding(id).await?;
        let comment = discussion.comment(id).cloned().ok_or_else(comment_gone)?;
        if comment.publish == PublishState::Published {
            return Ok(CommentDto::from(&comment));
        }
        ensure_sendable(&comment)?;
        let (linked, forge, caps) = self.publishable(&discussion.review_id).await?;
        let hub = self.forge_hub()?;
        let _turn = hub.publishing().begin(&linked.review.id)?;

        let (target, new_thread) = self
            .target_of(&linked, &discussion, &comment, as_file, &caps)
            .await?;
        let outgoing = outgoing_of(&comment, target);
        match forge.comment_now(&linked.cr, &outgoing).await {
            Ok(posted) => {
                let now = self.now();
                let thread = posted.thread.clone();
                let (forge_id, url) = (posted.comment.id.clone(), posted.comment.url.clone());
                let kept = repository::edit(
                    &self.database,
                    Select::Comments(std::slice::from_ref(id)),
                    now,
                    |editing| {
                        let found = editing.holding(id).ok_or_else(comment_gone)?;
                        found.set_forge_comment_id(id, forge_id.clone(), now)?;
                        found.publish_via(id, PublishState::Published, None, now)?;
                        if let Some(published) = found.comments.iter_mut().find(|c| &c.id == id) {
                            published.forge_url = url.clone();
                        }
                        if let (true, Some(thread)) = (new_thread, thread.as_ref()) {
                            found.adopt_thread(thread.as_str().to_owned(), url.clone(), now)?;
                        }
                        Ok(())
                    },
                )
                .await?;
                if let Some(error) = &posted.resolve_error {
                    tracing::debug!(%error, "A reply that was to resolve its thread did not");
                }
                kept.iter()
                    .find_map(|found| found.comment(id))
                    .map(CommentDto::from)
                    .ok_or_else(comment_gone)
            }
            Err(error) if refused_by_the_host(&error) => {
                self.keep_failed(id, &message_of(&error)).await
            }
            Err(error) => Err(error),
        }
    }

    /// Sends the review being built: its pending comments, its summary and
    /// its verdict, in one review (design §11.7). When the request has new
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
        let pending: Vec<(&Discussion, &Comment)> = discussions
            .iter()
            .flat_map(|found| {
                found
                    .comments
                    .iter()
                    .filter(|comment| is_pending(comment))
                    .map(move |comment| (found, comment))
            })
            .collect();
        if pending.is_empty() && body.is_empty() && verdict == ReviewVerdict::Comment {
            return Err(AppError::InvalidInput(
                "Add a comment, or write a summary, before submitting.".to_owned(),
            ));
        }

        let mut outgoing = Vec::with_capacity(pending.len());
        let mut unplaceable: Vec<(CommentId, String)> = Vec::new();
        for (discussion, comment) in &pending {
            let as_file = as_file.contains(&comment.id);
            match self
                .target_of(&linked, discussion, comment, as_file, &caps)
                .await
            {
                Ok((target, _)) => outgoing.push(outgoing_of(comment, target)),
                Err(error) => unplaceable.push((comment.id.clone(), message_of(&error))),
            }
        }
        if !unplaceable.is_empty() {
            for (comment, error) in &unplaceable {
                self.keep_failed(comment, error).await?;
            }
            return Ok(SubmitOutcomeDto {
                published: 0,
                failed: unplaceable
                    .into_iter()
                    .map(|(comment, error)| FailedCommentDto {
                        comment_id: comment.as_str().to_owned(),
                        error,
                    })
                    .collect(),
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

        let (landed, mut arrivals) = mpsc::unbounded_channel();
        let progress = Progress { landed };
        let sending = forge.submit_review(&linked.cr, &review, &progress);
        tokio::pin!(sending);
        let sent = loop {
            tokio::select! {
                outcome = &mut sending => break outcome,
                Some(arrived) = arrivals.recv() => self.keep_arrival(id, &mut kept, arrived).await,
            }
        };
        while let Ok(arrived) = arrivals.try_recv() {
            self.keep_arrival(id, &mut kept, arrived).await;
        }
        let sent = sent?;

        for failure in &sent.failed {
            if let Ok(comment) = CommentId::parse(&failure.local_id) {
                self.keep_failed(&comment, &failure.error).await?;
            }
        }
        if sent.failed.is_empty() {
            // The review is on the host (with or without its verdict): its
            // comments are published, and the submission is over.
            let included: Vec<CommentId> = pending
                .iter()
                .map(|(_, comment)| comment.id.clone())
                .collect();
            self.keep_published(&included).await?;
            repository::clear_pending_review(&self.database, id).await?;
            if let Err(error) = self.sync_forge(id).await {
                tracing::debug!(%error, "A submitted review could not read its threads again");
            }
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

    /// Resolves a thread on the host, or opens it again, and here with it.
    pub async fn set_forge_resolved(
        &self,
        discussion: &DiscussionId,
        resolved: bool,
    ) -> Result<DiscussionDto> {
        let found = repository::find_discussion(&self.database, discussion)
            .await?
            .ok_or_else(discussion_gone)?;
        let (Origin::Forge, Some(thread)) = (found.origin, found.forge_thread_id.as_deref()) else {
            return Err(AppError::InvalidState(
                "Only a thread that is on the code host can be resolved there.".to_owned(),
            ));
        };
        let (linked, forge, caps) = self.publishable(&found.review_id).await?;
        if !caps.resolve_threads {
            return Err(AppError::InvalidInput(
                "This host doesn't let a thread be resolved from here.".to_owned(),
            ));
        }
        let hub = self.forge_hub()?;
        let _turn = hub.publishing().begin(&linked.review.id)?;
        forge
            .set_resolved(&linked.cr, &ForgeThreadId::new(thread), resolved)
            .await?;
        let state = if resolved {
            DiscussionState::Resolved
        } else {
            DiscussionState::Open
        };
        let mut shown = self.set_discussion_state(discussion, state).await?;
        self.with_avatars(&linked.review.id, std::slice::from_mut(&mut shown))
            .await;
        Ok(shown)
    }

    /// Comments on the change request as a whole.
    pub async fn post_timeline_comment(
        &self,
        id: &ReviewId,
        body: &str,
    ) -> Result<TimelineItemDto> {
        let body = CommentBody::parse(body)?;
        let (linked, forge, _) = self.publishable(id).await?;
        let hub = self.forge_hub()?;
        let _turn = hub.publishing().begin(id)?;
        let posted = forge
            .post_timeline_comment(&linked.cr, body.as_str())
            .await?;
        let people: Vec<_> = person_of(&posted).into_iter().collect();
        let pictures = self.pictures(&forge, &linked.cr.host, &people).await;
        Ok(with_pictures(&posted, &pictures))
    }

    /// The review of a change request on a host that takes writes, with its
    /// forge and what the host lets a review do.
    async fn publishable(
        &self,
        review: &ReviewId,
    ) -> Result<(Linked, Arc<dyn ForgePort>, ForgeCapabilities)> {
        let linked = self.linked_review(review).await?;
        let forge = self.forge_for(&linked.cr.host).await?;
        let caps = forge.capabilities();
        if !caps.can_publish() {
            return Err(AppError::PermissionDenied(format!(
                "{} is set to read-only in Settings, so nothing is published to it.",
                linked.cr.host
            )));
        }
        Ok((linked, forge, caps))
    }

    /// The discussion that holds `comment`.
    async fn discussion_holding(&self, comment: &CommentId) -> Result<Discussion> {
        let held = repository::edit(
            &self.database,
            Select::Comments(std::slice::from_ref(comment)),
            self.now(),
            |_| Ok(()),
        )
        .await?;
        held.into_iter().next().ok_or_else(comment_gone)
    }

    /// Where `comment` goes on the host: a reply in a thread the host has, or
    /// a new thread at its lines (or at its file, when asked). Refused, in
    /// words for the person, when it can go nowhere. `true` for a new thread.
    async fn target_of(
        &self,
        linked: &Linked,
        discussion: &Discussion,
        comment: &Comment,
        as_file: bool,
        caps: &ForgeCapabilities,
    ) -> Result<(OutgoingTarget, bool)> {
        if let (Origin::Forge, Some(thread)) =
            (discussion.origin, discussion.forge_thread_id.as_ref())
        {
            return Ok((
                OutgoingTarget::Reply {
                    thread: ForgeThreadId::new(thread.clone()),
                    resolve_thread: false,
                },
                false,
            ));
        }
        if discussion.comments.first().map(|first| &first.id) != Some(&comment.id) {
            return Err(AppError::InvalidState(
                "This reply is in a discussion that isn't on the code host yet. Publish the discussion's first comment first."
                    .to_owned(),
            ));
        }
        let Some(head) = linked.latest.head_commit.clone() else {
            return Err(AppError::InvalidState(
                "This review has no commit to put a comment on.".to_owned(),
            ));
        };
        let position = self.position_for(linked, discussion, as_file, caps).await?;
        Ok((OutgoingTarget::Thread { position, head }, true))
    }

    /// Where a discussion's lines are on the host: the domain's check that
    /// the host shows them, or the file's own place.
    async fn position_for(
        &self,
        linked: &Linked,
        discussion: &Discussion,
        as_file: bool,
        caps: &ForgeCapabilities,
    ) -> Result<DiffPosition> {
        let anchor = discussion.anchor.clone();
        let files = repository::snapshot_files(&self.database, &linked.latest.id).await?;
        let file = files
            .iter()
            .find(|file| file.path_on(anchor.side) == &anchor.path)
            .or_else(|| files.iter().find(|file| file.path == anchor.path))
            .cloned()
            .ok_or_else(|| {
                AppError::from(GitReviewError::Refused(
                    "This file is no longer part of the change request".to_owned(),
                ))
            })?;
        if as_file {
            if !caps.file_comments {
                return Err(AppError::InvalidInput(
                    "This host doesn't take a comment on a whole file.".to_owned(),
                ));
            }
            return Ok(DiffPosition::file(file.path.clone(), file.old_path.clone()));
        }
        if anchor.snapshot_id != linked.latest.id {
            return Err(GitReviewError::Refused(REANCHOR_OR_FILE_COMMENT.to_owned()).into());
        }
        let sources = SnapshotFingerprint::parse(&linked.latest.fingerprint)
            .ok_or_else(|| {
                AppError::InvalidData("A round's fingerprint can't be read.".to_owned())
            })?
            .sources();
        let session = self.session_for(&linked.review).await?;
        let status = discussion.anchor_status;
        blocking(move || {
            let read =
                session.file_diff(&sources, &file, &DiffOptions::EXACT, &ReadLimits::DEFAULT)?;
            let lines = |side: Side| {
                let version = match side {
                    Side::Base => read.base.as_ref(),
                    Side::Head => read.head.as_ref(),
                };
                version
                    .and_then(|version| version.text.as_deref())
                    .map_or(0, line_count)
            };
            let map = read.diff.line_map(lines(Side::Base), lines(Side::Head))?;
            Ok(position_for_anchor(
                &anchor,
                status,
                &file.path,
                file.old_path.as_ref(),
                &read.diff,
                &map,
            )?)
        })
        .await
    }

    /// Writes down that the host answered for one comment of a review being
    /// sent, the moment it did.
    async fn keep_arrival(&self, review: &ReviewId, kept: &mut PendingReview, arrived: Landed) {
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
        if let Err(error) = outcome {
            tracing::warn!(%error, "Could not write down where the host put a comment");
        }
    }

    /// Marks a comment the host did not take, with why, and gives it back.
    async fn keep_failed(&self, id: &CommentId, reason: &str) -> Result<CommentDto> {
        let now = self.now();
        let kept = repository::edit(
            &self.database,
            Select::Comments(std::slice::from_ref(id)),
            now,
            |editing| {
                editing.holding(id).ok_or_else(comment_gone)?.publish_via(
                    id,
                    PublishState::Failed,
                    Some(reason),
                    now,
                )?;
                Ok(())
            },
        )
        .await?;
        kept.iter()
            .find_map(|found| found.comment(id))
            .map(CommentDto::from)
            .ok_or_else(comment_gone)
    }

    /// Marks comments that are on the host now as published.
    async fn keep_published(&self, ids: &[CommentId]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let now = self.now();
        repository::edit(&self.database, Select::Comments(ids), now, |editing| {
            for id in ids {
                editing.holding(id).ok_or_else(comment_gone)?.publish_via(
                    id,
                    PublishState::Published,
                    None,
                    now,
                )?;
            }
            Ok(())
        })
        .await
        .map(|_| ())
    }
}

/// The comment as the host is asked to take it.
fn outgoing_of(comment: &Comment, target: OutgoingTarget) -> OutgoingComment {
    OutgoingComment {
        local_id: comment.id.as_str().to_owned(),
        body: comment.body.as_str().to_owned(),
        suggestion: comment
            .suggestion
            .as_ref()
            .map(|suggestion| suggestion.as_str().to_owned()),
        target,
        forge_id: comment.forge_comment_id.clone(),
    }
}

/// Whether a comment is in the review being built, written by the person (or
/// by the model and accepted), and not on the host.
fn is_pending(comment: &Comment) -> bool {
    comment.publish == PublishState::Pending
        && comment.status == CommentStatus::Posted
        && comment.author != Author::Forge
}

/// A draft is not the person's yet, and a comment from the host is the
/// host's: neither is sent.
fn ensure_sendable(comment: &Comment) -> Result<()> {
    if comment.is_draft() {
        return Err(AppError::InvalidState(
            "Accept the assistant's draft before publishing it.".to_owned(),
        ));
    }
    if comment.author == Author::Forge {
        return Err(AppError::InvalidState(
            "That comment is on the code host already.".to_owned(),
        ));
    }
    Ok(())
}

/// Whether the host refused this comment, as opposed to refusing everything
/// (no token, a rate limit, new commits, no network): the first is about the
/// comment and is kept on it, the second is the request's and isn't.
fn refused_by_the_host(error: &AppError) -> bool {
    match error {
        AppError::InvalidInput(_) | AppError::NotFound(_) => true,
        AppError::HttpStatus { status, .. } => matches!(*status, 400 | 404 | 410 | 422),
        _ => false,
    }
}

/// An error as a sentence for the person.
fn message_of(error: &AppError) -> String {
    match error {
        AppError::InvalidInput(message)
        | AppError::NotFound(message)
        | AppError::InvalidState(message)
        | AppError::Conflict(message)
        | AppError::PermissionDenied(message) => message.clone(),
        AppError::HttpStatus { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

/// The comments named, each once, in the order given.
fn distinct(comments: &[CommentId]) -> Vec<CommentId> {
    let mut seen = HashSet::new();
    comments
        .iter()
        .filter(|comment| seen.insert(*comment))
        .cloned()
        .collect()
}
