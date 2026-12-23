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

mod submit;
mod targeting;

use super::linked::Linked;
use super::overview::{person_of, with_pictures};
use crate::features::git_review::discussions::distinct;
use crate::features::git_review::repository::{self, comment_gone, discussion_gone, Select};
use crate::features::git_review::service::GitReviewService;
use lattice_core::application::contracts::git_review::{
    CommentDto, DiscussionDto, TimelineItemDto,
};
use lattice_core::application::ports::forge::{ForgePort, ForgeThreadId};
use lattice_core::domain::git_review::forge::ForgeCapabilities;
use lattice_core::domain::git_review::{
    CommentBody, CommentId, Discussion, DiscussionId, DiscussionState, Origin, PublishState,
    ReviewId,
};
use lattice_core::shared::{AppError, Result};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::Arc;
use targeting::{ensure_sendable, message_of, outgoing_of, refused_by_the_host, Targets};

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
        let pictures = self
            .pictures(forge.as_ref(), forge.kind(), &linked.cr.host, &people)
            .await;
        Ok(with_pictures(&posted, &pictures))
    }

    /// The review of a change request on a host that takes writes, with its
    /// forge and what the host lets a review do.
    pub(self) async fn publishable(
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
}
