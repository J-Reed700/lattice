//! Publishing to a merge request: one comment, a reply, a conversation
//! comment, resolving a thread, and a whole review.
//!
//! Three rules hold for every write here (design §11.7):
//!
//! - **The head must not have moved.** Before a new thread or a review is
//!   sent, the merge request is read again; if its head is not the one the
//!   lines were chosen on, nothing is sent. The positions sent are built
//!   from that same read, so they name the commits GitLab holds now.
//! - **Nothing is sent twice.** A review is built from draft notes, each
//!   created once and its id handed to the caller the moment GitLab gives
//!   it. A comment that already has a forge id is skipped, and nothing is
//!   published while a draft is missing, so a retry continues from the first
//!   comment without one.
//! - **A failed write is told, never retried blindly.** The client sends a
//!   write again only when GitLab said it was rate-limiting. The one retry
//!   made here is a comment on several lines GitLab refused, which a 4xx
//!   says it took nothing of.
//!
//! GitLab publishes every draft its user holds on a merge request at once,
//! so a review is refused while a draft exists that the review doesn't own.

use std::future::Future;
use std::sync::atomic::Ordering;

use lattice_core::application::ports::forge::{
    CrRevisions, FailedComment, ForgeThreadId, OutgoingComment, OutgoingReview, OutgoingTarget,
    PostedComment, PublishProgress, SubmittedReview, TimelineItem, REVIEW_SUMMARY_ID,
};
use lattice_core::domain::git_review::forge::ReviewVerdict;
use lattice_core::domain::git_review::forge_position::DiffPosition;
use lattice_core::domain::git_review::{ChangeRequestRef, CommitId, ForgeKind};
use lattice_core::shared::error::{AppError, Result};
use reqwest::{Method, Url};
use serde_json::{json, Map, Value};

use super::reading::revisions_of;
use super::threads::{comment_from, is_resolved, position_of, timeline_comment};
use super::wire::{Discussion, DraftNote, Note, RefsOnly};
use super::GitlabForge;
use crate::common::{same_host, unusable, LIST_PAGES, PER_PAGE};
use crate::positions::{
    append_suggestion, gitlab_position, gitlab_suggestion, last_line_only, quoted_span,
    suggestible_lines,
};

/// What the person is told when the merge request has moved on.
const HEAD_MOVED: &str = "New commits since this round · Refresh, then submit";

/// What the person is told when GitLab holds drafts this review didn't make.
/// Publishing them is what "publish" means to GitLab, so they would go out
/// with the review.
const FOREIGN_DRAFTS: &str = "You have unpublished draft comments on this merge request in GitLab. Publish or discard them there, then submit again.";

const NO_REQUEST_CHANGES: &str = "GitLab merge requests can't be marked 'request changes' through the API; choose Comment or Approve";

/// A comment's place as it will be sent: where, and what it says there. A
/// comment on several lines may be sent as one on its last line, so the two
/// travel together.
struct Placement {
    position: DiffPosition,
    text: String,
}

impl Placement {
    /// The comment on its last line only, the lines it covered said in words
    /// above what it says.
    fn single_line(position: &DiffPosition, text: &str) -> Self {
        let quote = quoted_span(position).unwrap_or_default();
        Self {
            position: last_line_only(position),
            text: format!("{quote}{text}"),
        }
    }
}

/// The drafts GitLab holds for the token's user on a merge request.
struct Drafts {
    ids: Vec<String>,
    /// There were more than were read.
    more: bool,
}

impl GitlabForge {
    pub(super) async fn post_comment(
        &self,
        cr: &ChangeRequestRef,
        comment: &OutgoingComment,
    ) -> Result<PostedComment> {
        same_host(self.client.host(), cr)?;
        if comment.forge_id.is_some() {
            return Err(AppError::InvalidState(
                "That comment is already on GitLab".into(),
            ));
        }
        match &comment.target {
            OutgoingTarget::Reply {
                thread,
                resolve_thread,
            } => {
                let text = text_of(comment, None)?;
                self.reply_in_thread(cr, thread, &text, *resolve_thread)
                    .await
            }
            OutgoingTarget::Thread { position, head } => {
                let refs = self.guard_head(cr, head).await?;
                self.post_new_thread(cr, comment, position, &refs).await
            }
        }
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
        let number = cr.number.to_string();
        let url = self.client.url(&[
            "projects",
            cr.project.as_str(),
            "merge_requests",
            &number,
            "notes",
        ])?;
        let note: Note = self
            .client
            .send_json(Method::POST, url, &json!({ "body": body }))
            .await?;
        Ok(timeline_comment(&note, &self.mr_url(cr)))
    }

    pub(super) async fn resolve_thread(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        resolved: bool,
    ) -> Result<()> {
        same_host(self.client.host(), cr)?;
        let discussion = self.put_resolved(cr, thread, resolved).await?;
        if is_resolved(&discussion.notes) == resolved {
            return Ok(());
        }
        let verb = if resolved { "resolve" } else { "reopen" };
        Err(AppError::Other(format!(
            "GitLab didn't change the thread. You may not be allowed to {verb} it."
        )))
    }

    // --- Pieces -----------------------------------------------------------

    /// Sets a discussion resolved or not. GitLab documents `resolved` as a
    /// parameter of the request and reads it from the query string or a JSON
    /// body, so it is sent as both.
    async fn put_resolved(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        resolved: bool,
    ) -> Result<Discussion> {
        let number = cr.number.to_string();
        let url = self.client.url_with(
            &[
                "projects",
                cr.project.as_str(),
                "merge_requests",
                &number,
                "discussions",
                thread.as_str(),
            ],
            &[("resolved", if resolved { "true" } else { "false" })],
        )?;
        self.client
            .send_json(Method::PUT, url, &json!({ "resolved": resolved }))
            .await
    }

    /// The merge request is read again, and its head must be `expected`. The
    /// commits it names are what a position is built from.
    async fn guard_head(&self, cr: &ChangeRequestRef, expected: &CommitId) -> Result<CrRevisions> {
        let number = cr.number.to_string();
        let url = self
            .client
            .url(&["projects", cr.project.as_str(), "merge_requests", &number])?;
        let request: RefsOnly = self.client.get_json(url).await?;
        let refs = revisions_of(request.diff_refs.as_ref())?;
        if refs.head == *expected {
            Ok(refs)
        } else {
            Err(AppError::Conflict(HEAD_MOVED.to_owned()))
        }
    }

    /// A new thread: a comment on lines or a file at `position`. The head is
    /// not checked here; the caller has, and `refs` came from that check.
    async fn post_new_thread(
        &self,
        cr: &ChangeRequestRef,
        comment: &OutgoingComment,
        position: &DiffPosition,
        refs: &CrRevisions,
    ) -> Result<PostedComment> {
        let text = text_of(comment, Some(position))?;
        let number = cr.number.to_string();
        let url = self.client.url(&[
            "projects",
            cr.project.as_str(),
            "merge_requests",
            &number,
            "discussions",
        ])?;
        let page = self.mr_url(cr);
        let page = page.as_str();
        self.send_placed(position, &text, |placement| {
            let url = url.clone();
            async move {
                let body = thread_body("body", &placement, refs)?;
                let discussion: Discussion =
                    self.client.send_json(Method::POST, url, &body).await?;
                posted_from(&discussion, page)
            }
        })
        .await
    }

    async fn reply_in_thread(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        body: &str,
        resolve: bool,
    ) -> Result<PostedComment> {
        let number = cr.number.to_string();
        let url = self.client.url(&[
            "projects",
            cr.project.as_str(),
            "merge_requests",
            &number,
            "discussions",
            thread.as_str(),
            "notes",
        ])?;
        let note: Note = self
            .client
            .send_json(Method::POST, url, &json!({ "body": body }))
            .await?;
        // The reply is on GitLab whatever happens next, so a thread that won't
        // resolve is told apart from a reply that failed.
        let resolve_error = if resolve {
            match self.put_resolved(cr, thread, true).await {
                Ok(_) => None,
                Err(error) => {
                    tracing::warn!(%error, "a thread could not be resolved after its reply");
                    Some(error.to_string())
                }
            }
        } else {
            None
        };
        Ok(PostedComment {
            comment: comment_from(&note, None, &self.mr_url(cr)),
            thread: Some(thread.clone()),
            resolve_error,
        })
    }

    /// Sends a comment at `position` through `send`. A comment on several
    /// lines goes as it is, unless this host has already refused one, in
    /// which case it goes on its last line with the lines quoted. When the
    /// host answers 400 or 422 to a range, it is sent once more that way: a
    /// 4xx means GitLab took nothing, so the second try can't post twice.
    /// The host stops being offered ranges only once the second try works,
    /// which shows the range was what it refused.
    async fn send_placed<T, F, Fut>(
        &self,
        position: &DiffPosition,
        text: &str,
        send: F,
    ) -> Result<T>
    where
        F: Fn(Placement) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let is_range = quoted_span(position).is_some();
        if is_range && !self.multi_line.load(Ordering::Relaxed) {
            return send(Placement::single_line(position, text)).await;
        }
        let as_given = Placement {
            position: position.clone(),
            text: text.to_owned(),
        };
        match send(as_given).await {
            Err(error) if is_range && is_range_refusal(&error) => {
                tracing::debug!(%error, "GitLab refused a comment on several lines; sending it on the last line");
                let posted = send(Placement::single_line(position, text)).await?;
                self.multi_line.store(false, Ordering::Relaxed);
                Ok(posted)
            }
            outcome => outcome,
        }
    }

    // --- A review ---------------------------------------------------------

    pub(super) async fn submit(
        &self,
        cr: &ChangeRequestRef,
        review: &OutgoingReview,
        progress: &dyn PublishProgress,
    ) -> Result<SubmittedReview> {
        same_host(self.client.host(), cr)?;
        // Refused before anything is read or sent: no draft is worth making
        // for a verdict GitLab can't take.
        if review.verdict == ReviewVerdict::RequestChanges {
            return Err(AppError::InvalidInput(NO_REQUEST_CHANGES.to_owned()));
        }
        let refs = self.guard_head(cr, &review.head).await?;

        let held = self.read_drafts(cr).await?;
        let owned: Vec<&str> = review
            .comments
            .iter()
            .filter_map(|comment| comment.forge_id.as_deref())
            .chain(review.body_forge_id.as_deref())
            .collect();
        if held.more || holds_foreign_draft(&held.ids, &owned) {
            return Err(AppError::Conflict(FOREIGN_DRAFTS.to_owned()));
        }
        // Drafts the review made and somebody discarded on GitLab are made
        // again; they are not "published" for being gone.
        let discarded = discarded_drafts(&owned, &held.ids);
        let still_held = |id: &str| !discarded.contains(&id);

        let drafts_url = self.drafts_url(cr)?;
        let mut published = u32::try_from(
            review
                .comments
                .iter()
                .filter(|comment| comment.forge_id.as_deref().is_some_and(still_held))
                .count(),
        )
        .unwrap_or(u32::MAX);
        let mut created: Vec<String> = Vec::new();
        let mut failed: Vec<FailedComment> = Vec::new();

        let summary_made = review.body_forge_id.as_deref().is_some_and(still_held);
        if !summary_made && !review.body.trim().is_empty() {
            let body = json!({ "note": review.body.trim_end() });
            match self.post_draft(drafts_url.clone(), &body).await {
                Ok(id) => {
                    progress.landed(REVIEW_SUMMARY_ID, &id);
                    created.push(id);
                }
                Err(error) => record_failure(REVIEW_SUMMARY_ID, &error, progress, &mut failed),
            }
        }
        for comment in &review.comments {
            if comment.forge_id.as_deref().is_some_and(still_held) {
                continue;
            }
            match self.create_comment_draft(&drafts_url, comment, &refs).await {
                Ok(id) => {
                    progress.landed(&comment.local_id, &id);
                    published = published.saturating_add(1);
                    created.push(id);
                }
                Err(error) => record_failure(&comment.local_id, &error, progress, &mut failed),
            }
        }
        if !failed.is_empty() {
            // Nothing a reader sees as a review goes out while a part of it
            // is missing; the retry creates what is missing and publishes.
            return Ok(SubmittedReview {
                published,
                failed,
                resolve_errors: Vec::new(),
                verdict_applied: false,
                verdict_error: None,
                url: None,
            });
        }

        // Publishing sends every draft there is, and the paced creation of a
        // long review is long enough for one to have appeared since the first
        // look: look again, and refuse if one that isn't the review's is
        // there. Everything the review made stays a private draft.
        let held_now = self.read_drafts(cr).await?;
        let ours: Vec<&str> = owned
            .iter()
            .copied()
            .filter(|id| still_held(id))
            .chain(created.iter().map(String::as_str))
            .collect();
        if held_now.more || holds_foreign_draft(&held_now.ids, &ours) {
            return Err(AppError::Conflict(FOREIGN_DRAFTS.to_owned()));
        }
        // Drafts that were all published by an earlier try leave the list
        // empty, and with nothing new made there is nothing to publish; so a
        // retry after a lost answer doesn't ask GitLab to publish nothing.
        if !held_now.ids.is_empty() {
            self.publish_drafts(cr).await?;
        }
        let (verdict_applied, verdict_error) =
            self.apply_verdict(cr, review.verdict, &refs.head).await;
        Ok(SubmittedReview {
            published,
            failed,
            resolve_errors: Vec::new(),
            verdict_applied,
            verdict_error,
            url: Some(self.mr_url(cr)),
        })
    }

    fn drafts_url(&self, cr: &ChangeRequestRef) -> Result<Url> {
        let number = cr.number.to_string();
        self.client.url(&[
            "projects",
            cr.project.as_str(),
            "merge_requests",
            &number,
            "draft_notes",
        ])
    }

    async fn read_drafts(&self, cr: &ChangeRequestRef) -> Result<Drafts> {
        let number = cr.number.to_string();
        let url = self.client.url_with(
            &[
                "projects",
                cr.project.as_str(),
                "merge_requests",
                &number,
                "draft_notes",
            ],
            &[("per_page", PER_PAGE)],
        )?;
        let pages = self.client.get_pages::<DraftNote>(url, LIST_PAGES).await?;
        Ok(Drafts {
            ids: pages
                .items
                .iter()
                .map(|draft| draft.id.to_string())
                .collect(),
            more: pages.more,
        })
    }

    /// One draft note, and its id.
    async fn post_draft(&self, url: Url, body: &Value) -> Result<String> {
        let draft: DraftNote = self.client.send_json(Method::POST, url, body).await?;
        Ok(draft.id.to_string())
    }

    /// A draft for one comment of a review: a reply in a thread, or a new
    /// thread at a position.
    async fn create_comment_draft(
        &self,
        drafts_url: &Url,
        comment: &OutgoingComment,
        refs: &CrRevisions,
    ) -> Result<String> {
        match &comment.target {
            OutgoingTarget::Reply {
                thread,
                resolve_thread,
            } => {
                let text = text_of(comment, None)?;
                let body = reply_draft_body(&text, thread, *resolve_thread);
                self.post_draft(drafts_url.clone(), &body).await
            }
            OutgoingTarget::Thread { position, .. } => {
                let text = text_of(comment, Some(position))?;
                self.send_placed(position, &text, |placement| {
                    let url = drafts_url.clone();
                    async move {
                        let body = thread_body("note", &placement, refs)?;
                        self.post_draft(url, &body).await
                    }
                })
                .await
            }
        }
    }

    /// Publishes every draft the token's user holds on the merge request.
    async fn publish_drafts(&self, cr: &ChangeRequestRef) -> Result<()> {
        let number = cr.number.to_string();
        let url = self.client.url(&[
            "projects",
            cr.project.as_str(),
            "merge_requests",
            &number,
            "draft_notes",
            "bulk_publish",
        ])?;
        self.client
            .send_json_ignoring_reply(Method::POST, url, &json!({}))
            .await
    }

    /// The review's verdict, after its comments are published. A verdict that
    /// can't be given (approving one's own merge request, a head that moved
    /// since, a token that may not approve) is told to the caller, not
    /// raised: the comments are on GitLab either way.
    async fn apply_verdict(
        &self,
        cr: &ChangeRequestRef,
        verdict: ReviewVerdict,
        head: &CommitId,
    ) -> (bool, Option<String>) {
        match verdict {
            ReviewVerdict::Comment => (true, None),
            ReviewVerdict::RequestChanges => (false, Some(NO_REQUEST_CHANGES.to_owned())),
            ReviewVerdict::Approve => match self.approve(cr, head).await {
                Ok(()) => (true, None),
                Err(error) => {
                    tracing::debug!(%error, "a review was published but its approval was not given");
                    (false, Some(error.to_string()))
                }
            },
        }
    }

    /// Approves at `head`, unless the token's user already has: a retry after
    /// a lost answer would otherwise ask GitLab to approve a second time.
    async fn approve(&self, cr: &ChangeRequestRef, head: &CommitId) -> Result<()> {
        if self.approved_by_me(cr).await {
            return Ok(());
        }
        let number = cr.number.to_string();
        let url = self.client.url(&[
            "projects",
            cr.project.as_str(),
            "merge_requests",
            &number,
            "approve",
        ])?;
        self.client
            .send_json_ignoring_reply(Method::POST, url, &json!({ "sha": head.as_str() }))
            .await
    }

    /// Whether the token's user is among the approvers. Anything that stops
    /// this from being known is "no": the approval is then tried, and GitLab
    /// says what it thinks.
    async fn approved_by_me(&self, cr: &ChangeRequestRef) -> bool {
        let number = cr.number.to_string();
        let approvals = match self.read_approvals(cr.project.as_str(), &number).await {
            Ok(approvals) => approvals,
            Err(error) => {
                tracing::debug!(%error, "approvals could not be read before approving");
                return false;
            }
        };
        // Who the token belongs to is only worth asking when somebody has
        // approved.
        if approvals.approved_by.is_empty() {
            return false;
        }
        let Ok(me) = self.me().await else {
            return false;
        };
        approvals
            .approved_by
            .iter()
            .filter_map(|approver| approver.user.as_ref())
            .any(|user| user.username == me.user.login)
    }
}

// --- Pure pieces --------------------------------------------------------------

/// A comment's text with its suggestion in GitLab's fence. A suggestion
/// replaces lines of the new version, so a reply can't have one.
fn text_of(comment: &OutgoingComment, position: Option<&DiffPosition>) -> Result<String> {
    let Some(replacement) = comment.suggestion.as_deref() else {
        return Ok(comment.body.clone());
    };
    let position = position
        .ok_or_else(|| AppError::InvalidInput("A reply can't carry a suggestion".into()))?;
    let lines = suggestible_lines(position)?;
    Ok(append_suggestion(
        &comment.body,
        &gitlab_suggestion(replacement, lines),
    ))
}

/// The JSON of a comment at a position. `text_key` is the field the text
/// goes in: `body` for a discussion, `note` for a draft note.
fn thread_body(text_key: &str, placement: &Placement, refs: &CrRevisions) -> Result<Value> {
    let position = gitlab_position(&placement.position, refs)?;
    let mut body = Map::new();
    body.insert(text_key.to_owned(), Value::String(placement.text.clone()));
    body.insert("position".to_owned(), position);
    Ok(Value::Object(body))
}

/// The JSON of a draft that replies in a thread, resolving it on publish
/// when asked.
fn reply_draft_body(text: &str, thread: &ForgeThreadId, resolve: bool) -> Value {
    json!({
        "note": text,
        "in_reply_to_discussion_id": thread.as_str(),
        "resolve_discussion": resolve,
    })
}

/// A discussion GitLab answered with, as the comment it opened and its
/// thread.
fn posted_from(discussion: &Discussion, mr_url: &str) -> Result<PostedComment> {
    let first = discussion
        .notes
        .first()
        .ok_or_else(|| unusable(ForgeKind::GitLab, "a discussion with no comments"))?;
    let position = first
        .position
        .as_ref()
        .and_then(position_of)
        .map(|(position, _)| position);
    Ok(PostedComment {
        comment: comment_from(first, position.as_ref(), mr_url),
        thread: Some(ForgeThreadId::new(discussion.id.clone())),
        resolve_error: None,
    })
}

/// Whether GitLab holds a draft that is not one of `owned`. Publishing sends
/// every draft the user has, so one that isn't the review's would go out
/// with it.
fn holds_foreign_draft(held: &[String], owned: &[&str]) -> bool {
    held.iter().any(|id| !owned.contains(&id.as_str()))
}

/// Which of the drafts a review holds ids for were discarded on GitLab.
///
/// Publishing takes every draft at once. So when some of the review's drafts
/// are still there, the ones that aren't were thrown away, not published.
/// When none is there, they were all published (a retry after the answer to
/// the publish was lost), or all thrown away; GitLab doesn't say which, and
/// the first is far the more likely, so none is called discarded.
fn discarded_drafts<'a>(owned: &[&'a str], held: &[String]) -> Vec<&'a str> {
    let is_held = |id: &str| held.iter().any(|held| held == id);
    if !owned.iter().any(|id| is_held(id)) {
        return Vec::new();
    }
    owned.iter().copied().filter(|id| !is_held(id)).collect()
}

/// GitLab turning away what was asked, which for a comment on several lines
/// may be the lines.
fn is_range_refusal(error: &AppError) -> bool {
    matches!(
        error,
        AppError::HttpStatus {
            status: 400 | 422,
            ..
        }
    )
}

fn record_failure(
    local_id: &str,
    error: &AppError,
    progress: &dyn PublishProgress,
    failed: &mut Vec<FailedComment>,
) {
    let message = error.to_string();
    progress.failed(local_id, &message);
    failed.push(FailedComment {
        local_id: local_id.to_owned(),
        error: message,
    });
}

#[cfg(test)]
#[path = "writing_tests.rs"]
mod tests;
