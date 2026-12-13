//! Resolving where outgoing comments land on a code host (thread reply vs
//! new inline/file thread) and mapping outgoing comment payloads and host
//! refusal errors.

use crate::features::git_review::fingerprint::{SnapshotFingerprint, Sources};
use crate::features::git_review::forge::linked::Linked;
use crate::features::git_review::repository;
use crate::features::git_review::service::{blocking, GitReviewService};
use crate::features::git_review::session::ReviewSession;
use lattice_core::application::ports::forge::{ForgeThreadId, OutgoingComment, OutgoingTarget};
use lattice_core::application::ports::git_repository::ReadLimits;
use lattice_core::domain::git_review::forge::ForgeCapabilities;
use lattice_core::domain::git_review::forge_position::{
    position_for_anchor, DiffPosition, REANCHOR_OR_FILE_COMMENT,
};
use lattice_core::domain::git_review::{
    line_count, Author, Comment, CommentId, DiffOptions, Discussion, FileChange, GitReviewError,
    Origin, Side,
};
use lattice_core::shared::{AppError, Result};
use std::collections::HashSet;
use std::sync::Arc;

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
pub(super) struct Targets<'a> {
    linked: &'a Linked,
    caps: &'a ForgeCapabilities,
    placing: Option<Placing>,
}

impl<'a> Targets<'a> {
    pub(super) fn new(linked: &'a Linked, caps: &'a ForgeCapabilities) -> Self {
        Self {
            linked,
            caps,
            placing: None,
        }
    }
}

impl GitReviewService {
    /// Where `comment` goes on the host: a reply in a thread the host has, or
    /// a new thread at its lines (or at its file, when asked). Refused, in
    /// words for the person, when it can go nowhere. `true` for a new thread.
    pub(super) async fn target_of(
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
}

/// The comment as the host is asked to take it.
pub(super) fn outgoing_of(comment: &Comment, target: OutgoingTarget) -> OutgoingComment {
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

/// A draft is not the person's yet, and a comment from the host is the
/// host's: neither is sent.
pub(super) fn ensure_sendable(comment: &Comment) -> Result<()> {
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
pub(super) fn refused_by_the_host(error: &AppError) -> bool {
    match error {
        AppError::InvalidInput(_) | AppError::NotFound(_) => true,
        AppError::HttpStatus { status, .. } => matches!(*status, 400 | 404 | 410 | 422),
        _ => false,
    }
}

/// An error as a sentence for the person.
pub(super) fn message_of(error: &AppError) -> String {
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
pub(super) fn distinct(comments: &[CommentId]) -> Vec<CommentId> {
    let mut seen = HashSet::new();
    comments
        .iter()
        .filter(|comment| seen.insert(*comment))
        .cloned()
        .collect()
}
