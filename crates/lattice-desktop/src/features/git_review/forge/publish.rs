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
//! so its retry is the same submission and not a second review. A comment the
//! host refused is part of that retry (the person can leave it out, or post
//! it on its file), so a retry never drops what failed. One publication of a
//! review runs at a time, and while it runs the review's comments, its
//! threads and the review itself are left alone: a change made meanwhile
//! would be to a comment the host has already been sent.

use super::linked::Linked;
use super::overview::{person_of, with_pictures};
use super::refusals::head_moved;
use crate::features::git_review::fingerprint::{SnapshotFingerprint, Sources};
use crate::features::git_review::repository::{
    self, comment_gone, discussion_gone, PendingReview, Select,
};
use crate::features::git_review::service::{blocking, GitReviewService};
use crate::features::git_review::session::ReviewSession;
use lattice_core::application::contracts::git_review::{
    CommentDto, DiscussionDto, FailedCommentDto, SubmitOutcomeDto, TimelineItemDto,
};
use lattice_core::application::ports::forge::{
    Fetched, ForgePort, ForgeThreadId, OutgoingComment, OutgoingReview, OutgoingTarget,
    PublishProgress, Validators,
};
use lattice_core::application::ports::git_repository::ReadLimits;
use lattice_core::domain::git_review::forge::{ForgeCapabilities, ReviewVerdict};
use lattice_core::domain::git_review::forge_position::{
    position_for_anchor, DiffPosition, REANCHOR_OR_FILE_COMMENT,
};
use lattice_core::domain::git_review::{
    line_count, Author, Comment, CommentBody, CommentId, CommentStatus, DiffOptions, Discussion,
    DiscussionId, DiscussionState, FileChange, GitReviewError, Origin, PublishState, ReviewId,
    Side,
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
        self.try_begin(review).ok_or_else(being_published)
    }

    /// Takes the review's turn, or `None` when it is not free.
    pub fn try_begin(&self, review: &ReviewId) -> Option<PublishGuard<'_>> {
        self.reviews
            .lock()
            .insert(review.as_str().to_owned())
            .then(|| PublishGuard {
                publishing: self,
                review: review.as_str().to_owned(),
            })
    }

    /// Whether a publication of `review` is running.
    pub fn is_publishing(&self, review: &ReviewId) -> bool {
        self.reviews.lock().contains(review.as_str())
    }

    /// Whether any review is being published.
    fn any(&self) -> bool {
        !self.reviews.lock().is_empty()
    }
}

/// What a change to a review is told while the review is being sent.
fn being_published() -> AppError {
    AppError::Conflict(
        "This review is being published to its code host. Wait for that to finish.".to_owned(),
    )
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
        // The receiver is dropped when the submission is over; a late report
        // has no one to tell.
        let _ = self.landed.send(Landed::Comment {
            local: local_comment_id.to_owned(),
            forge_id: forge_id.to_owned(),
        });
    }

    fn summary_landed(&self, forge_id: &str) {
        let _ = self.landed.send(Landed::Summary {
            forge_id: forge_id.to_owned(),
        });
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
    /// draft the person hasn't accepted can't be made pending, a comment
    /// already published (or already on the host as part of a review being
    /// sent) can't be taken back, and nothing is changed while its review is
    /// being published.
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
        let held = repository::discussions_holding(&self.database, &comments).await?;
        let mut reviews: Vec<&ReviewId> = Vec::new();
        for discussion in &held {
            if !reviews.contains(&&discussion.review_id) {
                reviews.push(&discussion.review_id);
            }
        }
        for review in reviews {
            self.ensure_not_publishing(review)?;
            if mode == PublishState::Pending {
                // Only a comment of a review of a change request on a host
                // that takes writes has somewhere to go.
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
        let hub = self.forge_hub()?;
        // The review's turn comes before the comment is read: what is read
        // before it, a second click's comment included, may be posted by the
        // time the turn is free.
        let review = self.discussion_holding(id).await?.review_id;
        let _turn = hub.publishing().begin(&review)?;
        let discussion = self.discussion_holding(id).await?;
        let comment = discussion.comment(id).cloned().ok_or_else(comment_gone)?;
        if comment.publish == PublishState::Published {
            return Ok(CommentDto::from(&comment));
        }
        ensure_sendable(&comment)?;
        let (linked, forge, caps) = self.publishable(&discussion.review_id).await?;

        let mut targets = Targets::new(&linked, &caps);
        let (target, new_thread) = self
            .target_of(&mut targets, &discussion, &comment, as_file)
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
                let kept = self
                    .keep_failed(&[(id.clone(), message_of(&error))])
                    .await?;
                kept.iter()
                    .find_map(|found| found.comment(id))
                    .map(CommentDto::from)
                    .ok_or_else(comment_gone)
            }
            Err(error) => Err(error),
        }
    }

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

        let (landed, mut arrivals) = mpsc::unbounded_channel();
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
        repository::discussions_holding(&self.database, std::slice::from_ref(comment))
            .await?
            .into_iter()
            .next()
            .ok_or_else(comment_gone)
    }

    /// Refuses a change to a review's comments while the review is being
    /// published: a comment edited, taken out or moved between the review and
    /// here after it was sent would no longer be the one the host has.
    pub(in crate::features::git_review) fn ensure_not_publishing(
        &self,
        review: &ReviewId,
    ) -> Result<()> {
        match self.forge_hub() {
            Ok(hub) if hub.publishing().is_publishing(review) => Err(being_published()),
            _ => Ok(()),
        }
    }

    /// [`Self::ensure_not_publishing`] for the reviews that hold `comments`.
    pub(in crate::features::git_review) async fn ensure_comments_not_publishing(
        &self,
        comments: &[CommentId],
    ) -> Result<()> {
        let Ok(hub) = self.forge_hub() else {
            return Ok(());
        };
        // Nothing is being published, which is nearly always: no lookup.
        if !hub.publishing().any() {
            return Ok(());
        }
        for held in repository::discussions_holding(&self.database, comments).await? {
            self.ensure_not_publishing(&held.review_id)?;
        }
        Ok(())
    }

    /// Where `comment` goes on the host: a reply in a thread the host has, or
    /// a new thread at its lines (or at its file, when asked). Refused, in
    /// words for the person, when it can go nowhere. `true` for a new thread.
    async fn target_of(
        &self,
        targets: &mut Targets<'_>,
        discussion: &Discussion,
        comment: &Comment,
        as_file: bool,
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
        let Some(head) = targets.linked.latest.head_commit.clone() else {
            return Err(AppError::InvalidState(
                "This review has no commit to put a comment on.".to_owned(),
            ));
        };
        let position = self.position_for(targets, discussion, as_file).await?;
        Ok((OutgoingTarget::Thread { position, head }, true))
    }

    /// Where a discussion's lines are on the host: the domain's check that
    /// the host shows them, or the file's own place.
    async fn position_for(
        &self,
        targets: &mut Targets<'_>,
        discussion: &Discussion,
        as_file: bool,
    ) -> Result<DiffPosition> {
        let anchor = discussion.anchor.clone();
        if targets.placing.is_none() {
            let loaded = self.placing_for(targets.linked).await?;
            targets.placing = Some(loaded);
        }
        let placing = targets.placing.as_ref().ok_or_else(|| {
            AppError::InternalError("A round's files were not read for its comments.".to_owned())
        })?;
        let file = placing
            .files
            .iter()
            .find(|file| file.path_on(anchor.side) == &anchor.path)
            .or_else(|| placing.files.iter().find(|file| file.path == anchor.path))
            .cloned()
            .ok_or_else(|| {
                AppError::from(GitReviewError::Refused(
                    "This file is no longer part of the change request".to_owned(),
                ))
            })?;
        if as_file {
            if !targets.caps.file_comments {
                return Err(AppError::InvalidInput(
                    "This host doesn't take a comment on a whole file.".to_owned(),
                ));
            }
            return Ok(DiffPosition::file(file.path.clone(), file.old_path.clone()));
        }
        if anchor.snapshot_id != targets.linked.latest.id {
            return Err(GitReviewError::Refused(REANCHOR_OR_FILE_COMMENT.to_owned()).into());
        }
        let (session, sources) = (Arc::clone(&placing.session), placing.sources.clone());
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

    /// What placing the latest round's comments reads: its files, where they
    /// are read from, and the session that reads them.
    async fn placing_for(&self, linked: &Linked) -> Result<Placing> {
        let files = repository::snapshot_files(&self.database, &linked.latest.id).await?;
        let sources = SnapshotFingerprint::parse(&linked.latest.fingerprint)
            .ok_or_else(|| {
                AppError::InvalidData("A round's fingerprint can't be read.".to_owned())
            })?
            .sources();
        let session = self.session_for(&linked.review).await?;
        Ok(Placing {
            files,
            sources,
            session,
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
    async fn keep_failed(&self, failures: &[(CommentId, String)]) -> Result<Vec<Discussion>> {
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

/// What a review's comments are placed from, read once for all of them: the
/// round's files, where each side of the round is read from, and the session
/// that reads it.
struct Placing {
    files: Vec<FileChange>,
    sources: Sources,
    session: Arc<ReviewSession>,
}

/// What working out where comments go reads: the review as linked, what the
/// host allows and, from the first comment that needs it, [`Placing`].
struct Targets<'a> {
    linked: &'a Linked,
    caps: &'a ForgeCapabilities,
    placing: Option<Placing>,
}

impl<'a> Targets<'a> {
    fn new(linked: &'a Linked, caps: &'a ForgeCapabilities) -> Self {
        Self {
            linked,
            caps,
            placing: None,
        }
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
