//! Discussions: starting one on lines, replying, editing, resolving, and the
//! assistant's drafts (design §4.4, §9.2).
//!
//! The rules are the domain's (`Discussion`, `Comment`, `anchor::capture`):
//! who may edit what, when a draft becomes the user's record, what the last
//! comment taking the discussion with it means. This reads what the rules
//! need (the text of the anchored lines, in the round the anchor names),
//! hands the discussion to them, and keeps the outcome in one unit of work
//! (`repository::edit`), so every write is all of it or none.
//!
//! Two kinds of writer reach the same use cases ([`Writer`]). The page writes
//! as the user and its comments are posted at once. A chat turn writes as the
//! assistant and its comments are drafts until the user accepts them; the
//! page did not make that write, so the use case announces it
//! (`git-review://changed`, §6.7) and the columns learn that a turn drafted
//! something without Chat knowing about Review.

use super::errors::{file_not_in_round, review_not_found, snapshot_not_found, unreadable};
use super::fingerprint::SnapshotFingerprint;
use super::repository::{
    self, comment_gone, discussion_gone, FileScope, ReviewRecord, Select, SnapshotRecord,
};
use super::service::{blocking, fresh_id, GitReviewService};
use lattice_core::application::contracts::git_review::{
    AnchorDto, AnchorPlace, DiscussionDto, ReviewChangedDto,
};
use lattice_core::application::ports::git_repository::ReadLimits;
use lattice_core::domain::git_review::{
    capture, Anchor, Comment, CommentBody, CommentId, CommentKind, DiffOptions, Discussion,
    DiscussionId, DiscussionState, Removed, RepoPath, ReviewId, Side, Suggestion,
};
use lattice_core::shared::{AppError, Result};
use std::collections::HashSet;

/// Who is writing through a discussion use case.
#[derive(Debug, Clone)]
pub enum Writer {
    /// The person, through the page: posted at once.
    User,
    /// The model, during a chat turn: a draft until the person accepts it.
    Assistant {
        conversation_id: String,
        message_id: Option<String>,
    },
}

impl Writer {
    fn comment(
        &self,
        kind: CommentKind,
        body: CommentBody,
        suggestion: Option<Suggestion>,
        now: i64,
    ) -> Result<Comment> {
        let id = fresh_id(CommentId::parse)?;
        Ok(match self {
            Self::User => Comment::by_user(id, kind, body, suggestion, now),
            Self::Assistant {
                conversation_id,
                message_id,
            } => Comment::draft_by_assistant(
                id,
                kind,
                body,
                suggestion,
                conversation_id.clone(),
                message_id.clone(),
                now,
            ),
        })
    }

    /// Whether the page must be told: it made the user's writes itself and
    /// refreshes what they changed, but it did not make the model's.
    fn needs_announcing(&self) -> bool {
        matches!(self, Self::Assistant { .. })
    }
}

impl GitReviewService {
    /// The review's discussions with their comments, by file and line; one
    /// file's when `path` is given (a renamed file's include those kept under
    /// the name it had).
    pub async fn discussions(
        &self,
        review: &ReviewId,
        path: Option<&RepoPath>,
    ) -> Result<Vec<DiscussionDto>> {
        let (_, latest) = repository::review_with_latest(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        let renamed_from = match path {
            Some(path) => repository::snapshot_file(&self.database, &latest.id, path)
                .await?
                .and_then(|file| file.old_path),
            None => None,
        };
        let scope = path.map(|path| FileScope {
            path,
            old_path: renamed_from.as_ref(),
        });
        let found = repository::list_discussions(&self.database, review, scope).await?;
        let mut shown: Vec<DiscussionDto> = found.iter().map(DiscussionDto::from).collect();
        // The pictures of the people on a code host's comments.
        self.with_avatars(review, &mut shown).await;
        Ok(shown)
    }

    pub async fn discussion(&self, id: &DiscussionId) -> Result<DiscussionDto> {
        let found = repository::find_discussion(&self.database, id)
            .await?
            .ok_or_else(discussion_gone)?;
        let mut shown = DiscussionDto::from(&found);
        self.with_avatars(&found.review_id, std::slice::from_mut(&mut shown))
            .await;
        Ok(shown)
    }

    /// Starts a discussion on the lines `anchor` names, opened by a comment
    /// of `kind`. The lines are read from the round the anchor names, which
    /// must be the review's latest: lines of an older round have moved, and
    /// commenting on them would put the comment where the reader is not
    /// looking.
    pub async fn add_discussion(
        &self,
        review: &ReviewId,
        anchor: AnchorDto,
        kind: CommentKind,
        body: CommentBody,
        suggestion: Option<Suggestion>,
        writer: Writer,
    ) -> Result<DiscussionDto> {
        let place = AnchorPlace::try_from(&anchor)?;
        let context = repository::snapshot_context(&self.database, review, &place.snapshot)
            .await?
            .ok_or_else(snapshot_not_found)?;
        if context.snapshot.sequence != context.latest_sequence {
            return Err(AppError::InvalidState(
                "This round has been replaced by a newer one. Open the latest round to comment on it."
                    .to_owned(),
            ));
        }
        let anchored = self
            .anchor_at(&context.review, &context.snapshot, &place)
            .await?;
        let now = self.now();
        let first = writer.comment(kind, body, suggestion, now)?;
        let discussion = Discussion::start(
            fresh_id(DiscussionId::parse)?,
            review.clone(),
            anchored,
            first,
            now,
        )?;
        repository::insert_discussion(&self.database, &discussion, now).await?;
        self.announce(review, &writer);
        Ok(DiscussionDto::from(&discussion))
    }

    /// Adds a reply to a discussion.
    pub async fn add_comment(
        &self,
        discussion: &DiscussionId,
        kind: CommentKind,
        body: CommentBody,
        suggestion: Option<Suggestion>,
        writer: Writer,
    ) -> Result<DiscussionDto> {
        let now = self.now();
        let comment = writer.comment(kind, body, suggestion, now)?;
        let kept = repository::edit(
            &self.database,
            Select::Discussion(discussion),
            now,
            |editing| {
                editing
                    .discussion(discussion)
                    .ok_or_else(discussion_gone)?
                    .add_comment(comment, now)?;
                Ok(())
            },
        )
        .await?;
        let found = remaining(kept)?;
        self.announce(&found.review_id, &writer);
        Ok(DiscussionDto::from(&found))
    }

    /// Changes a comment's kind, body or suggestion: what is `None` stays,
    /// and for `suggestion`, `Some(None)` takes it away.
    pub async fn edit_comment(
        &self,
        comment: &CommentId,
        kind: Option<CommentKind>,
        body: Option<CommentBody>,
        suggestion: Option<Option<Suggestion>>,
    ) -> Result<DiscussionDto> {
        self.ensure_comments_not_publishing(std::slice::from_ref(comment))
            .await?;
        let now = self.now();
        let kept = repository::edit(
            &self.database,
            Select::Comments(std::slice::from_ref(comment)),
            now,
            |editing| {
                editing
                    .holding(comment)
                    .ok_or_else(comment_gone)?
                    .edit_comment(comment, kind, body, suggestion, now)?;
                Ok(())
            },
        )
        .await?;
        remaining(kept).map(|found| DiscussionDto::from(&found))
    }

    /// Deletes a comment. The last comment of a discussion takes the
    /// discussion with it.
    pub async fn delete_comment(&self, comment: &CommentId) -> Result<()> {
        self.ensure_comments_not_publishing(std::slice::from_ref(comment))
            .await?;
        let now = self.now();
        repository::edit(
            &self.database,
            Select::Comments(std::slice::from_ref(comment)),
            now,
            |editing| {
                let removed = editing
                    .holding(comment)
                    .ok_or_else(comment_gone)?
                    .remove_comment(comment, now)?;
                if let Removed::Discussion(discussion) = removed {
                    editing.remove(discussion);
                }
                Ok(())
            },
        )
        .await
        .map(|_| ())
    }

    /// Resolves a discussion, or opens it again. Either, when it is already
    /// so, changes nothing.
    pub async fn set_discussion_state(
        &self,
        discussion: &DiscussionId,
        state: DiscussionState,
    ) -> Result<DiscussionDto> {
        let now = self.now();
        let kept = repository::edit(
            &self.database,
            Select::Discussion(discussion),
            now,
            |editing| {
                let found = editing.discussion(discussion).ok_or_else(discussion_gone)?;
                match state {
                    DiscussionState::Resolved => found.resolve(now)?,
                    DiscussionState::Open => found.reopen(now)?,
                }
                Ok(())
            },
        )
        .await?;
        remaining(kept).map(|found| DiscussionDto::from(&found))
    }

    /// Accepts the assistant's drafts: they become part of the user's record,
    /// and may now be sent. All of them or none: one that is not a draft, or
    /// is gone, refuses the lot.
    pub async fn accept_drafts(&self, comments: &[CommentId]) -> Result<()> {
        let comments = distinct(comments);
        if comments.is_empty() {
            return Ok(());
        }
        let now = self.now();
        repository::edit(
            &self.database,
            Select::Comments(&comments),
            now,
            |editing| {
                for comment in &comments {
                    editing
                        .holding(comment)
                        .ok_or_else(comment_gone)?
                        .accept(comment, now)?;
                }
                Ok(())
            },
        )
        .await
        .map(|_| ())
    }

    /// Throws the assistant's drafts away. A discussion left with no comment
    /// goes with them. All of them or none.
    pub async fn dismiss_drafts(&self, comments: &[CommentId]) -> Result<()> {
        let comments = distinct(comments);
        if comments.is_empty() {
            return Ok(());
        }
        let now = self.now();
        repository::edit(
            &self.database,
            Select::Comments(&comments),
            now,
            |editing| {
                for comment in &comments {
                    let removed = editing
                        .holding(comment)
                        .ok_or_else(comment_gone)?
                        .dismiss(comment, now)?;
                    if let Removed::Discussion(discussion) = removed {
                        editing.remove(discussion);
                    }
                }
                Ok(())
            },
        )
        .await
        .map(|_| ())
    }

    /// Tells the page about a write it did not make itself.
    fn announce(&self, review: &ReviewId, writer: &Writer) {
        if writer.needs_announcing() {
            self.events()
                .changed(&ReviewChangedDto::discussions(review));
        }
    }

    /// The anchor for `place` in `snapshot`: the lines as they are in that
    /// round's version of the file, with their context.
    async fn anchor_at(
        &self,
        review: &ReviewRecord,
        snapshot: &SnapshotRecord,
        place: &AnchorPlace,
    ) -> Result<Anchor> {
        let file =
            repository::snapshot_file_on(&self.database, &snapshot.id, &place.path, place.side)
                .await?
                .ok_or_else(|| file_not_in_round(&place.path))?;
        let Some(blob) = file.blob_on(place.side).map(|blob| blob.id.clone()) else {
            return Err(no_version(&place.path, place.side));
        };
        if !review.comparison.is_git() {
            if file.binary {
                return Err(AppError::InvalidInput(format!(
                    "{} is a binary file, so its lines can't be commented on.",
                    place.path
                )));
            }
            let kept =
                repository::kept_texts(&self.database, &review.id, std::slice::from_ref(&blob))
                    .await?;
            let text = kept.text(&blob).ok_or_else(|| {
                AppError::InvalidState(format!(
                    "The stored text for {} is no longer available. Refresh to reload it.",
                    place.path
                ))
            })?;
            return Ok(capture(
                snapshot.id.clone(),
                place.side,
                place.path.clone(),
                place.lines,
                Some(blob),
                text,
            )?);
        }
        let sources = SnapshotFingerprint::parse(&snapshot.fingerprint)
            .ok_or_else(|| unreadable("round", "its fingerprint"))?
            .sources();
        let session = self.session_for(review).await?;
        // The round's own version, even if the file has been edited since.
        let session = self
            .session_reading(&session, &review.id, &sources, &file)
            .await?;
        let (place, round) = (place.clone(), snapshot.id.clone());
        blocking(move || {
            let diff = session.file_diff(
                &sources,
                &file,
                &DiffOptions::default(),
                &ReadLimits::DEFAULT,
            )?;
            let version = match place.side {
                Side::Base => diff.base.as_ref(),
                Side::Head => diff.head.as_ref(),
            }
            .ok_or_else(|| no_version(&place.path, place.side))?;
            let text = version.text.as_deref().ok_or_else(|| {
                if version.binary {
                    AppError::InvalidInput(format!(
                        "{} is a binary file, so its lines can't be commented on.",
                        place.path
                    ))
                } else {
                    AppError::InvalidInput(format!(
                        "{} is too large to read, so its lines can't be commented on.",
                        place.path
                    ))
                }
            })?;
            // The file's own id for this version: for a file on disk it is
            // the hash git would give it, which is what lets a later round
            // find the anchor unchanged without reading the file.
            Ok(capture(
                round,
                place.side,
                place.path.clone(),
                place.lines,
                Some(blob),
                text,
            )?)
        })
        .await
    }
}

/// The discussion a change left, which it was made to.
fn remaining(kept: Vec<Discussion>) -> Result<Discussion> {
    kept.into_iter().next().ok_or_else(discussion_gone)
}

/// The comments named, each once, in the order given.
pub(super) fn distinct(comments: &[CommentId]) -> Vec<CommentId> {
    let mut seen = HashSet::new();
    comments
        .iter()
        .filter(|comment| seen.insert(*comment))
        .cloned()
        .collect()
}

/// A side the file has no version of: the old side of a file added in the
/// round, the new side of one deleted in it.
fn no_version(path: &RepoPath, side: Side) -> AppError {
    AppError::InvalidInput(match side {
        Side::Base => {
            format!("{path} is new in this round, so it has no earlier version to comment on.")
        }
        Side::Head => {
            format!("{path} was deleted in this round, so it has no later version to comment on.")
        }
    })
}
