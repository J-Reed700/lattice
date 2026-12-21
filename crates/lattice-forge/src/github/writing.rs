//! Publishing to a pull request: one comment, a reply, a conversation
//! comment, resolving a thread, and a whole review.
//!
//! Four rules hold for every write here (design §11.7):
//!
//! - **The head must not have moved.** Before a comment on lines or a
//!   review is sent, the pull request is read again; if its head is not the
//!   one the lines were chosen on, nothing is sent.
//! - **Everything is checked before anything is sent.** A review's comments
//!   are each built as they will be posted (their text, their place) before
//!   the first request, so one that can't be sent as written fails the
//!   submission with nothing on GitHub.
//! - **Nothing is sent twice.** A comment that already has a forge id is
//!   skipped. A request whose answer never came back may or may not have been
//!   taken, so what Lattice posts carries a hidden marker (`markers`) and is
//!   looked for before it is posted again: a reply or a comment on a file by
//!   the marker of its local id, a review by the marker of its submission. A
//!   review found that way counts only if it still stands: not dismissed, and
//!   not followed by a later review of the same person.
//! - **A failed write is told, never retried blindly.** The client sends a
//!   write again only when GitHub said it was rate-limiting; any other
//!   failure reaches the caller, who sees which comments went and which
//!   didn't.
//!
//! GitHub's review endpoint has no field for a comment on a whole file, and
//! replies are not part of a review, so file comments and replies are posted
//! first, one at a time and public at once, each reported as it lands; only
//! if all of them land is the review itself sent, as one request GitHub takes
//! whole or not at all. A failure after the first of them leaves what landed
//! on GitHub, and the port says so.

use lattice_core::application::ports::forge::{
    FailedComment, ForgeComment, ForgeThreadId, OutgoingComment, OutgoingReview, OutgoingTarget,
    PostedComment, PublishProgress, SubmittedReview, TimelineItem,
};
use lattice_core::domain::git_review::forge::ReviewVerdict;
use lattice_core::domain::git_review::forge_position::{DiffPosition, PositionTarget};
use lattice_core::domain::git_review::{ChangeRequestRef, CommitId, ProjectPath};
use lattice_core::shared::error::{AppError, Result};
use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde_json::json;

use super::wire::{
    author, IssueComment, PullHead, ResolveData, Review, ReviewComment, SubmittedReviewReply,
};
use super::{owner_and_repo, GithubForge};
use crate::common::{millis, same_host, PER_PAGE};
use crate::markers::{comment_marker, review_marker, strip_markers, with_marker};
use crate::positions::{
    append_suggestion, github_location, github_suggestion, split_suggestion, suggestible_lines,
    GithubLocation,
};

/// What the person is told when the pull request has moved on.
const HEAD_MOVED: &str = "New commits since this round · Refresh, then submit";

const RESOLVE: &str = "
mutation($id: ID!) {
  resolveReviewThread(input: {threadId: $id}) { thread { id isResolved } }
}";

const UNRESOLVE: &str = "
mutation($id: ID!) {
  unresolveReviewThread(input: {threadId: $id}) { thread { id isResolved } }
}";

/// A comment on lines, as the single-comment endpoint takes it.
#[derive(Serialize)]
struct NewComment<'a> {
    body: &'a str,
    commit_id: &'a str,
    #[serde(flatten)]
    location: GithubLocation,
}

/// A comment inside a review, which names no commit of its own.
#[derive(Serialize)]
struct ReviewLine {
    body: String,
    #[serde(flatten)]
    location: GithubLocation,
}

/// The comments of the pull request that were already read once while
/// looking for something Lattice posted, so one submission reads them once.
type Seen = Option<Vec<ReviewComment>>;

impl GithubForge {
    pub(super) async fn post_comment(
        &self,
        cr: &ChangeRequestRef,
        comment: &OutgoingComment,
    ) -> Result<PostedComment> {
        same_host(self.client.host(), cr)?;
        if comment.forge_id.is_some() {
            return Err(AppError::InvalidState(
                "That comment is already on GitHub".into(),
            ));
        }
        check_sendable(comment)?;
        if let OutgoingTarget::Thread { head, .. } = &comment.target {
            self.guard_head(cr, head).await?;
        }
        self.post_once(cr, comment, &mut None).await
    }

    pub(super) async fn post_reply(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        body: &str,
    ) -> Result<PostedComment> {
        same_host(self.client.host(), cr)?;
        self.reply_in_thread(cr, thread, body, false).await
    }

    pub(super) async fn post_conversation_comment(
        &self,
        cr: &ChangeRequestRef,
        body: &str,
    ) -> Result<TimelineItem> {
        same_host(self.client.host(), cr)?;
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        let url = self
            .client
            .url(&["repos", owner, repo, "issues", &number, "comments"])?;
        let created: IssueComment = self
            .client
            .send_json(Method::POST, url, &json!({ "body": body }))
            .await?;
        Ok(TimelineItem::Comment {
            id: created.id.to_string(),
            author: author(created.user),
            body_md: strip_markers(&created.body.unwrap_or_default()),
            at: millis(Some(&created.created_at)),
            url: created.html_url,
        })
    }

    pub(super) async fn resolve_thread(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        resolved: bool,
    ) -> Result<()> {
        same_host(self.client.host(), cr)?;
        self.set_thread_resolved(thread, resolved).await
    }

    async fn set_thread_resolved(&self, thread: &ForgeThreadId, resolved: bool) -> Result<()> {
        let query = if resolved { RESOLVE } else { UNRESOLVE };
        let data: ResolveData = self
            .client
            .graphql_mutation(query, &json!({ "id": thread.as_str() }))
            .await?;
        match data.payload.and_then(|payload| payload.thread) {
            Some(thread) if thread.is_resolved == resolved => Ok(()),
            Some(_) => Err(AppError::Other(
                "GitHub didn't change the thread. You may not be allowed to resolve it.".into(),
            )),
            None => Err(self.client.status_error(StatusCode::NOT_FOUND, None, true)),
        }
    }

    // --- Pieces -----------------------------------------------------------

    /// The pull request is read again, and its head must be `expected`.
    async fn guard_head(&self, cr: &ChangeRequestRef, expected: &CommitId) -> Result<()> {
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        let url = self.client.url(&["repos", owner, repo, "pulls", &number])?;
        let pull: PullHead = self.client.get_json(url).await?;
        if pull.head.sha.eq_ignore_ascii_case(expected.as_str()) {
            Ok(())
        } else {
            Err(AppError::Conflict(HEAD_MOVED.to_owned()))
        }
    }

    /// A reply or a comment on a file or lines, unless an earlier try already
    /// posted it: its body carries the marker of its local id, and the pull
    /// request's comments are searched for that marker first. The head, for a
    /// new thread, is not checked here; the caller has.
    async fn post_once(
        &self,
        cr: &ChangeRequestRef,
        comment: &OutgoingComment,
        seen: &mut Seen,
    ) -> Result<PostedComment> {
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        let marker = comment_marker(&comment.local_id);
        let found = self
            .find_posted(owner, repo, &number, seen, &marker)
            .await?;
        match &comment.target {
            OutgoingTarget::Reply {
                thread,
                resolve_thread,
            } => {
                let Some(already) = found else {
                    let text = with_marker(&text_of(comment, None)?, &marker);
                    return self
                        .reply_in_thread(cr, thread, &text, *resolve_thread)
                        .await;
                };
                // The reply is there; the resolving after it may not have
                // been done.
                let resolve_error = if *resolve_thread {
                    self.try_resolve(thread).await
                } else {
                    None
                };
                Ok(PostedComment {
                    comment: forge_comment(already),
                    thread: Some(thread.clone()),
                    resolve_error,
                })
            }
            OutgoingTarget::Thread { position, head } => {
                let posted = match found {
                    Some(already) => already,
                    None => {
                        let text = with_marker(&text_of(comment, Some(position))?, &marker);
                        self.post_new_thread(&cr.project, &number, &text, position, head)
                            .await?
                    }
                };
                // The comment is on GitHub. Which thread it opened is a
                // lookup that may fail without the comment having failed.
                let thread = match self.thread_of_comment(cr, posted.id).await {
                    Ok(thread) => thread,
                    Err(error) => {
                        tracing::debug!(%error, "the thread of a comment could not be found");
                        None
                    }
                };
                Ok(PostedComment {
                    comment: forge_comment(posted),
                    thread,
                    resolve_error: None,
                })
            }
        }
    }

    /// A new thread: a comment on lines or a file at `position`, made on
    /// `head`.
    async fn post_new_thread(
        &self,
        project: &ProjectPath,
        number: &str,
        text: &str,
        position: &DiffPosition,
        head: &CommitId,
    ) -> Result<ReviewComment> {
        let (owner, repo) = owner_and_repo(project)?;
        let url = self
            .client
            .url(&["repos", owner, repo, "pulls", number, "comments"])?;
        let body = NewComment {
            body: text,
            commit_id: head.as_str(),
            location: github_location(position)?,
        };
        self.client.send_json(Method::POST, url, &body).await
    }

    async fn reply_in_thread(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        body: &str,
        resolve: bool,
    ) -> Result<PostedComment> {
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        let root = self.root_comment_id(thread).await?.to_string();
        let url = self.client.url(&[
            "repos", owner, repo, "pulls", &number, "comments", &root, "replies",
        ])?;
        let created: ReviewComment = self
            .client
            .send_json(Method::POST, url, &json!({ "body": body }))
            .await?;
        // The reply is on GitHub whatever happens next, so a thread that
        // won't resolve is told apart from a reply that failed.
        let resolve_error = if resolve {
            self.try_resolve(thread).await
        } else {
            None
        };
        Ok(PostedComment {
            comment: forge_comment(created),
            thread: Some(thread.clone()),
            resolve_error,
        })
    }

    /// Resolves `thread`; why it couldn't be, if it couldn't.
    async fn try_resolve(&self, thread: &ForgeThreadId) -> Option<String> {
        match self.set_thread_resolved(thread, true).await {
            Ok(()) => None,
            Err(error) => {
                tracing::warn!(%error, "a thread could not be resolved after its reply");
                Some(error.to_string())
            }
        }
    }

    /// The comment of the pull request whose body holds `marker`, newest
    /// first. The list is read once into `seen` and kept for the next look.
    async fn find_posted(
        &self,
        owner: &str,
        repo: &str,
        number: &str,
        seen: &mut Seen,
        marker: &str,
    ) -> Result<Option<ReviewComment>> {
        if seen.is_none() {
            let url = self.client.url_with(
                &["repos", owner, repo, "pulls", number, "comments"],
                &[
                    ("per_page", PER_PAGE),
                    ("sort", "created"),
                    ("direction", "desc"),
                ],
            )?;
            let comments = self
                .client
                .get_pages::<ReviewComment>(url, usize::MAX)
                .await?;
            *seen = Some(comments.items);
        }
        Ok(seen.as_ref().and_then(|comments| {
            comments
                .iter()
                .find(|comment| {
                    comment
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains(marker))
                })
                .cloned()
        }))
    }

    // --- A review ---------------------------------------------------------

    pub(super) async fn submit(
        &self,
        cr: &ChangeRequestRef,
        review: &OutgoingReview,
        progress: &dyn PublishProgress,
    ) -> Result<SubmittedReview> {
        same_host(self.client.host(), cr)?;
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        if review.submission.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "A review needs the identity of its submission".into(),
            ));
        }
        self.guard_head(cr, &review.head).await?;

        let mut published: u32 = 0;
        let mut failed: Vec<FailedComment> = Vec::new();
        let mut resolve_errors: Vec<FailedComment> = Vec::new();

        // Before anything is sent, every comment is built as it will be
        // sent. One that can't be refuses the submission whole.
        let mut immediate: Vec<&OutgoingComment> = Vec::new();
        let mut on_lines: Vec<(&OutgoingComment, ReviewLine)> = Vec::new();
        for comment in &review.comments {
            if comment.forge_id.is_some() {
                published = published.saturating_add(1);
                continue;
            }
            match &comment.target {
                OutgoingTarget::Thread { position, .. }
                    if !matches!(position.target, PositionTarget::File) =>
                {
                    match review_line(comment, position) {
                        Ok(line) => on_lines.push((comment, line)),
                        Err(error) => record_failure(comment, &error, progress, &mut failed),
                    }
                }
                _ => match check_sendable(comment) {
                    Ok(()) => immediate.push(comment),
                    Err(error) => record_failure(comment, &error, progress, &mut failed),
                },
            }
        }
        if !failed.is_empty() {
            return Ok(SubmittedReview {
                published,
                failed,
                resolve_errors,
                summary_error: None,
                verdict_applied: false,
                verdict_error: None,
                url: None,
            });
        }

        // Replies and comments on files go one at a time, each as it is,
        // and are public as soon as they land.
        let mut seen: Seen = None;
        for comment in immediate {
            match self.post_once(cr, comment, &mut seen).await {
                Ok(posted) => {
                    progress.landed(&comment.local_id, &posted.comment.id);
                    published = published.saturating_add(1);
                    if let Some(error) = posted.resolve_error {
                        resolve_errors.push(FailedComment {
                            local_id: comment.local_id.clone(),
                            error,
                        });
                    }
                }
                Err(error) => record_failure(comment, &error, progress, &mut failed),
            }
        }
        if !failed.is_empty() {
            // The review is not sent while a part of it is missing; the retry
            // continues from here.
            return Ok(SubmittedReview {
                published,
                failed,
                resolve_errors,
                summary_error: None,
                verdict_applied: false,
                verdict_error: None,
                url: None,
            });
        }

        let wants_review = !on_lines.is_empty()
            || !review.body.trim().is_empty()
            || review.verdict != ReviewVerdict::Comment;
        if !wants_review {
            return Ok(SubmittedReview {
                published,
                failed,
                resolve_errors,
                summary_error: None,
                verdict_applied: true,
                verdict_error: None,
                url: None,
            });
        }

        let marker = review_marker(&review.submission);
        let posted_lines = u32::try_from(on_lines.len()).unwrap_or(u32::MAX);
        let waiting: Vec<&OutgoingComment> = on_lines.iter().map(|(comment, _)| *comment).collect();

        let target = PullTarget {
            owner,
            repo,
            number: &number,
        };

        // A review of this very submission already on the pull request means
        // an earlier try got through and its answer was lost.
        if let Some(existing) = self.find_review(target, &marker).await? {
            let id = existing.id.to_string();
            self.report_review(target, &id, &waiting, review, progress)
                .await;
            return Ok(SubmittedReview {
                published: published.saturating_add(posted_lines),
                failed,
                resolve_errors,
                summary_error: None,
                verdict_applied: true,
                verdict_error: None,
                url: existing.html_url,
            });
        }

        let body = with_marker(&review.body, &marker);
        let lines: Vec<&ReviewLine> = on_lines.iter().map(|(_, line)| line).collect();
        let payload = json!({
            "commit_id": review.head.as_str(),
            "body": body,
            "event": event_of(review.verdict),
            "comments": lines,
        });
        let url = self.client.url(&[
            "repos",
            target.owner,
            target.repo,
            "pulls",
            target.number,
            "reviews",
        ])?;
        match self
            .client
            .send_json::<_, SubmittedReviewReply>(Method::POST, url, &payload)
            .await
        {
            Ok(reply) => {
                let id = reply.id.to_string();
                self.report_review(target, &id, &waiting, review, progress)
                    .await;
                Ok(SubmittedReview {
                    published: published.saturating_add(posted_lines),
                    failed,
                    resolve_errors,
                    summary_error: None,
                    verdict_applied: true,
                    verdict_error: None,
                    url: reply.html_url,
                })
            }
            Err(error) => {
                // The review is one request: none of its comments went, and
                // neither did its summary or its verdict.
                for comment in &waiting {
                    record_failure(comment, &error, progress, &mut failed);
                }
                // With no comment to list as failed, nothing would tell the
                // caller the review is unfinished. A submission that has
                // posted nothing is refused; one that has posted replies or
                // file comments says the review's own words didn't go, so it
                // is retried and not ended.
                if waiting.is_empty() && published == 0 {
                    return Err(error);
                }
                let summary_error = waiting.is_empty().then(|| error.to_string());
                Ok(SubmittedReview {
                    published,
                    failed,
                    resolve_errors,
                    summary_error,
                    verdict_applied: false,
                    verdict_error: Some(error.to_string()),
                    url: None,
                })
            }
        }
    }

    /// The review of this submission that is on the pull request, if one is.
    async fn find_review(&self, target: PullTarget<'_>, marker: &str) -> Result<Option<Review>> {
        let url = self.client.url_with(
            &[
                "repos",
                target.owner,
                target.repo,
                "pulls",
                target.number,
                "reviews",
            ],
            &[("per_page", PER_PAGE)],
        )?;
        let reviews = self.client.get_pages::<Review>(url, usize::MAX).await?;
        Ok(matching_review(reviews.items, marker))
    }

    /// Tells `progress` where each of a posted review's comments landed, and
    /// the summary. The review is on GitHub whether or not its comments can be
    /// listed, so a failure to list them reports each under the review's own
    /// id rather than reporting a failure.
    async fn report_review(
        &self,
        target: PullTarget<'_>,
        review_id: &str,
        waiting: &[&OutgoingComment],
        review: &OutgoingReview,
        progress: &dyn PublishProgress,
    ) {
        let listed = match self.client.url_with(
            &[
                "repos",
                target.owner,
                target.repo,
                "pulls",
                target.number,
                "reviews",
                review_id,
                "comments",
            ],
            &[("per_page", PER_PAGE)],
        ) {
            Ok(url) => self
                .client
                .get_pages::<ReviewComment>(url, usize::MAX)
                .await
                .map(|pages| pages.items)
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        // GitHub lists a review's comments in the order they were sent.
        for (index, comment) in waiting.iter().enumerate() {
            let id = listed.get(index).map_or_else(
                || format!("review-{review_id}"),
                |posted| posted.id.to_string(),
            );
            progress.landed(&comment.local_id, &id);
        }
        if !review.body.trim().is_empty() {
            progress.summary_landed(&format!("review-{review_id}"));
        }
    }
}

/// Repository and pull-request coordinates on GitHub.
#[derive(Clone, Copy)]
struct PullTarget<'a> {
    owner: &'a str,
    repo: &'a str,
    number: &'a str,
}

/// The review among `reviews` that is the one a submission sent, by the
/// marker in its summary, and still stands: a dismissed one is gone from the
/// conversation, and one the same person has since followed with another says
/// something else now. Neither is found, so the submission is sent again.
pub(super) fn matching_review(reviews: Vec<Review>, marker: &str) -> Option<Review> {
    let hit = reviews.iter().rposition(|review| {
        review.state != "DISMISSED"
            && review.state != "PENDING"
            && review
                .body
                .as_deref()
                .is_some_and(|body| body.contains(marker))
    })?;
    let found = reviews.get(hit)?;
    let by = found.user.as_ref().map(|user| user.login.as_str());
    let followed = by.is_some_and(|by| {
        reviews.iter().any(|later| {
            later.id > found.id
                && later.state != "PENDING"
                && later.user.as_ref().map(|user| user.login.as_str()) == Some(by)
        })
    });
    if followed {
        return None;
    }
    reviews.into_iter().nth(hit)
}

/// A comment's text with its suggestion in GitHub's fence. A suggestion
/// needs lines of the new version to replace, so a reply can't have one.
fn text_of(comment: &OutgoingComment, position: Option<&DiffPosition>) -> Result<String> {
    let Some(replacement) = comment.suggestion.as_deref() else {
        return Ok(comment.body.clone());
    };
    let position = position
        .ok_or_else(|| AppError::InvalidInput("A reply can't carry a suggestion".into()))?;
    suggestible_lines(position)?;
    Ok(append_suggestion(
        &comment.body,
        &github_suggestion(replacement),
    ))
}

/// Whether a reply or a comment on a file can be sent as written, without
/// sending it: its text builds and its place is one GitHub can name.
fn check_sendable(comment: &OutgoingComment) -> Result<()> {
    match &comment.target {
        OutgoingTarget::Reply { .. } => text_of(comment, None).map(|_| ()),
        OutgoingTarget::Thread { position, .. } => {
            text_of(comment, Some(position))?;
            github_location(position).map(|_| ())
        }
    }
}

fn review_line(comment: &OutgoingComment, position: &DiffPosition) -> Result<ReviewLine> {
    Ok(ReviewLine {
        body: text_of(comment, Some(position))?,
        location: github_location(position)?,
    })
}

fn record_failure(
    comment: &OutgoingComment,
    error: &AppError,
    progress: &dyn PublishProgress,
    failed: &mut Vec<FailedComment>,
) {
    let message = error.to_string();
    progress.failed(&comment.local_id, &message);
    failed.push(FailedComment {
        local_id: comment.local_id.clone(),
        error: message,
    });
}

fn event_of(verdict: ReviewVerdict) -> &'static str {
    match verdict {
        ReviewVerdict::Comment => "COMMENT",
        ReviewVerdict::Approve => "APPROVE",
        ReviewVerdict::RequestChanges => "REQUEST_CHANGES",
    }
}

/// A comment GitHub answered with, as the comment it is. Lattice's hidden
/// marker is not part of what a person said.
fn forge_comment(created: ReviewComment) -> ForgeComment {
    let (body, suggestion) = split_suggestion(&strip_markers(&created.body.unwrap_or_default()));
    ForgeComment {
        id: created.id.to_string(),
        author: author(created.user),
        body,
        suggestion,
        suggestion_span: None,
        created_at: millis(Some(&created.created_at)),
        updated_at: millis(Some(&created.updated_at)),
        url: created.html_url,
    }
}

#[cfg(test)]
#[path = "writing_tests.rs"]
mod tests;
