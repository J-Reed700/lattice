//! Merging the host's threads into the review's discussions (design §11.6).
//!
//! Sync is an upsert keyed by the host's thread. What the host says (its
//! comments, whether the thread is resolved, where it sits) is the host's:
//! the host's comments are written as it has them and the ones it no longer
//! has go. What the person wrote here stays: their replies in a thread, and
//! their own comments the host already has (matched by the id the host gave
//! them), which are not copied back as someone else's.
//!
//! One more case is the host's own doing: GitLab publishes a review's drafts
//! as notes with ids of their own, so a comment the person published reads
//! back under another id than the one kept for it. It is found again by who
//! wrote it (the token's user, `me`) and what it says, and takes the id the
//! host knows it by; it is not shown twice.
//!
//! A thread the host no longer has is deleted here, unless it holds replies
//! of the person's that never reached the host: those stay, as a discussion
//! of their own. A list the host cut short deletes nothing: what is missing
//! from it may only be what wasn't read.
//!
//! The merge is a function of what is stored and what the host holds, so it
//! runs inside the unit of work that writes it, on the discussions as they are
//! then.

use super::place::Placed;
use crate::features::git_review::repository::{AnchorUpdate, ThreadUpdate, ThreadWrites};
use lattice_core::application::ports::forge::{ForgeComment, ForgeThread};
use lattice_core::domain::git_review::{
    Author, Comment, CommentBody, CommentId, Discussion, DiscussionId, DiscussionState,
    ForgeAuthor, Origin, PublishState, ReviewId, Suggestion,
};
use std::collections::HashSet;

/// What a comment with no text says in its place: a comment can't be empty
/// here, and a host's can.
const NO_TEXT: &str = "(no text)";
const SUGGESTION_ONLY: &str = "Suggested change";
const CUT_NOTE: &str = "\n\n(cut: the comment is longer than Lattice keeps)";

/// A thread the host holds, and where it sits in the round.
#[derive(Debug, Clone)]
pub struct Imported {
    pub thread: ForgeThread,
    pub placed: Placed,
}

/// What `imported` does to the review's `stored` discussions. `truncated`
/// says the host's list is only part of its threads; `me` is the login the
/// host's token belongs to, when known. `ids` makes a fresh record id each
/// time it is called.
pub fn merge(
    stored: &[Discussion],
    imported: &[Imported],
    truncated: bool,
    review: &ReviewId,
    me: Option<&str>,
    ids: &mut dyn FnMut() -> String,
) -> ThreadWrites {
    let mut writes = ThreadWrites::default();
    let mut matched: HashSet<&DiscussionId> = HashSet::new();
    for item in imported {
        match existing_for(stored, item, me, &matched) {
            Some(before) => {
                if !matched.insert(&before.id) {
                    continue;
                }
                if let Some(update) = updated(before, item, me, ids) {
                    writes.updates.push(update);
                }
            }
            None => {
                if let Some(created) = created(item, review, ids) {
                    writes.inserts.push(created);
                }
            }
        }
    }
    if !truncated {
        for before in stored
            .iter()
            .filter(|found| found.origin == Origin::Forge && !matched.contains(&found.id))
        {
            match without_the_host(before) {
                Some(update) => writes.updates.push(update),
                None => writes.deletes.push(before.id.clone()),
            }
        }
    }
    writes
}

/// The stored discussion `item`'s thread is: the one that has its id, or else
/// a discussion started here, published as a new thread, that has one of the
/// comments the thread holds (the host did not say which thread it made).
///
/// The second kind of match is a guess, so it is held to what rules a wrong
/// one out: the discussion is on the file the thread is on, and no other
/// thread has taken it already. Two threads that each hold the person's "Done"
/// are two threads, and each is the discussion that is on its own file.
fn existing_for<'a>(
    stored: &'a [Discussion],
    item: &Imported,
    me: Option<&str>,
    matched: &HashSet<&DiscussionId>,
) -> Option<&'a Discussion> {
    let thread = &item.thread;
    stored
        .iter()
        .find(|found| found.forge_thread_id.as_deref() == Some(thread.id.as_str()))
        .or_else(|| {
            stored.iter().find(|found| {
                found.origin == Origin::Local
                    && found.forge_thread_id.is_none()
                    && !matched.contains(&found.id)
                    && is_on_the_file_of(found, item)
                    && found.comments.iter().any(|comment| {
                        comment
                            .forge_comment_id
                            .as_deref()
                            .is_some_and(|id| thread.comments.iter().any(|theirs| theirs.id == id))
                            || thread
                                .comments
                                .iter()
                                .any(|theirs| is_ours(comment, theirs, me))
                    })
            })
        })
}

/// Whether `found` is on a file the thread of `item` could be on: the one the
/// host names (as it is now, or as it was) or the one the round put it on.
fn is_on_the_file_of(found: &Discussion, item: &Imported) -> bool {
    let path = &found.anchor.path;
    let position = &item.thread.position;
    path == &item.placed.anchor.path
        || path == &position.path
        || position.old_path.as_ref() == Some(path)
}

/// Whether the host's `theirs` is the person's own published `comment`, read
/// back under another id: written by the token's user, saying the same.
fn is_ours(comment: &Comment, theirs: &ForgeComment, me: Option<&str>) -> bool {
    me.is_some_and(|me| theirs.author.login.eq_ignore_ascii_case(me))
        && comment.author != Author::Forge
        && comment.publish == PublishState::Published
        && comment.body.as_str().trim() == theirs.body.trim()
}

fn state_of(thread: &ForgeThread) -> DiscussionState {
    if thread.resolved {
        DiscussionState::Resolved
    } else {
        DiscussionState::Open
    }
}

/// A thread the review doesn't have yet.
fn created(
    item: &Imported,
    review: &ReviewId,
    ids: &mut dyn FnMut() -> String,
) -> Option<Discussion> {
    let thread = &item.thread;
    let comments: Vec<Comment> = thread
        .comments
        .iter()
        .filter_map(|theirs| imported_comment(theirs, &mut *ids))
        .collect();
    let created_at = comments.iter().map(|comment| comment.created_at).min()?;
    let updated_at = comments
        .iter()
        .map(|comment| comment.edited_at.unwrap_or(comment.created_at))
        .max()
        .unwrap_or(created_at);
    let discussion = Discussion {
        id: DiscussionId::parse(&ids()).ok()?,
        review_id: review.clone(),
        anchor: item.placed.anchor.clone(),
        anchor_status: item.placed.status,
        state: state_of(thread),
        origin: Origin::Forge,
        forge_thread_id: Some(thread.id.as_str().to_owned()),
        forge_url: thread.url.clone(),
        comments,
        created_at,
        updated_at,
    };
    keep_if_sound(discussion)
}

/// A stored discussion brought up to what the host says. `None` when nothing
/// changed, or when what the host says can't be kept.
fn updated(
    before: &Discussion,
    item: &Imported,
    me: Option<&str>,
    ids: &mut dyn FnMut() -> String,
) -> Option<ThreadUpdate> {
    let thread = &item.thread;
    let mut after = before.clone();
    after.origin = Origin::Forge;
    after.forge_thread_id = Some(thread.id.as_str().to_owned());
    if thread.url.is_some() {
        after.forge_url = thread.url.clone();
    }
    after.state = state_of(thread);

    let host_ids: HashSet<&str> = thread
        .comments
        .iter()
        .map(|theirs| theirs.id.as_str())
        .collect();
    after.comments.retain(|comment| {
        comment.author != Author::Forge
            || comment
                .forge_comment_id
                .as_deref()
                .is_some_and(|id| host_ids.contains(id))
    });
    for theirs in &thread.comments {
        let held = after
            .comments
            .iter_mut()
            .find(|comment| comment.forge_comment_id.as_deref() == Some(theirs.id.as_str()));
        match held {
            Some(comment) if comment.author == Author::Forge => as_the_host_has_it(comment, theirs),
            // The person's own comment, which the host now has: it stays as
            // they wrote it, theirs.
            Some(comment) => on_the_host(comment, theirs),
            None => {
                let ours = after.comments.iter_mut().find(|comment| {
                    is_ours(comment, theirs, me)
                        && comment
                            .forge_comment_id
                            .as_deref()
                            .is_none_or(|id| !host_ids.contains(id))
                });
                match ours {
                    Some(comment) => {
                        comment.forge_comment_id = Some(theirs.id.clone());
                        on_the_host(comment, theirs);
                    }
                    None => {
                        if let Some(comment) = imported_comment(theirs, &mut *ids) {
                            after.comments.push(comment);
                        }
                    }
                }
            }
        }
    }
    after.comments.sort_by_key(|comment| comment.created_at);

    // The host owns where a thread it started sits. One started here keeps
    // the lines it was made on.
    let anchor = (before.origin == Origin::Forge
        && (before.anchor != item.placed.anchor || before.anchor_status != item.placed.status))
        .then(|| AnchorUpdate {
            discussion: before.id.clone(),
            anchor: item.placed.anchor.clone(),
            status: item.placed.status,
        });
    if let Some(moved) = &anchor {
        after.anchor = moved.anchor.clone();
        after.anchor_status = moved.status;
    }
    if after == *before {
        return None;
    }
    if let Some(latest) = thread
        .comments
        .iter()
        .map(|theirs| theirs.updated_at.max(theirs.created_at))
        .max()
    {
        after.updated_at = after.updated_at.max(latest);
    }
    let after = keep_if_sound(after)?;
    Some(ThreadUpdate {
        before: before.clone(),
        after,
        anchor,
    })
}

/// A thread the host no longer has. The person's replies that never reached
/// the host keep it, as a discussion of their own; without any it goes
/// (`None`).
fn without_the_host(before: &Discussion) -> Option<ThreadUpdate> {
    let ours: Vec<Comment> = before
        .comments
        .iter()
        .filter(|comment| {
            comment.author != Author::Forge && comment.publish != PublishState::Published
        })
        .cloned()
        .collect();
    if ours.is_empty() {
        return None;
    }
    let mut after = before.clone();
    after.comments = ours;
    after.origin = Origin::Local;
    after.forge_thread_id = None;
    after.forge_url = None;
    let after = keep_if_sound(after)?;
    Some(ThreadUpdate {
        before: before.clone(),
        after,
        anchor: None,
    })
}

fn keep_if_sound(discussion: Discussion) -> Option<Discussion> {
    match discussion.validate() {
        Ok(()) => Some(discussion),
        Err(error) => {
            tracing::warn!(%error, "A thread from the code host can't be kept as it came");
            None
        }
    }
}

/// A comment of the host's as one of the review's.
fn imported_comment(theirs: &ForgeComment, ids: &mut dyn FnMut() -> String) -> Option<Comment> {
    let comment = Comment::from_forge(
        CommentId::parse(&ids()).ok()?,
        body_of(theirs)?,
        suggestion_of(theirs),
        theirs.id.clone(),
        theirs.created_at,
        edited_at(theirs),
    );
    Some(comment.with_forge_origin(author_of(theirs)?, theirs.url.clone()))
}

/// A comment of the person's own that the host holds as a comment now: it is
/// published, whatever it was before (a review whose answer was lost leaves
/// its comments pending, though the host has them), and it is where the host
/// says it is.
fn on_the_host(comment: &mut Comment, theirs: &ForgeComment) {
    if theirs.url.is_some() {
        comment.forge_url = theirs.url.clone();
    }
    if matches!(
        comment.publish,
        PublishState::Pending | PublishState::Failed
    ) {
        comment.publish = PublishState::Published;
        comment.publish_error = None;
    }
}

/// What the host says now about a comment it already had.
fn as_the_host_has_it(comment: &mut Comment, theirs: &ForgeComment) {
    if let Some(body) = body_of(theirs) {
        comment.body = body;
    }
    comment.suggestion = suggestion_of(theirs);
    comment.edited_at = edited_at(theirs);
    if let Some(author) = author_of(theirs) {
        comment.forge_author = Some(author);
    }
    if theirs.url.is_some() {
        comment.forge_url = theirs.url.clone();
    }
}

fn edited_at(theirs: &ForgeComment) -> Option<i64> {
    (theirs.updated_at > theirs.created_at).then_some(theirs.updated_at)
}

/// The author, or "ghost" (as the hosts call a deleted account) when the host
/// sent none that can be kept.
fn author_of(theirs: &ForgeComment) -> Option<ForgeAuthor> {
    ForgeAuthor::new(
        &theirs.author.login,
        theirs.author.name.as_deref(),
        theirs.author.avatar_url.as_deref(),
        theirs.author.web_url.as_deref(),
    )
    .or_else(|_| ForgeAuthor::new("ghost", None, None, None))
    .ok()
}

fn suggestion_of(theirs: &ForgeComment) -> Option<Suggestion> {
    theirs
        .suggestion
        .as_deref()
        .and_then(|suggestion| Suggestion::parse(suggestion).ok())
}

/// The comment's text. A comment that is only a suggestion, or only a
/// picture, or nothing, still has to say something; one longer than Lattice
/// keeps is cut, and says so.
fn body_of(theirs: &ForgeComment) -> Option<CommentBody> {
    let text = theirs.body.trim();
    if text.is_empty() {
        let said = if theirs.suggestion.is_some() {
            SUGGESTION_ONLY
        } else {
            NO_TEXT
        };
        return CommentBody::parse(said).ok();
    }
    CommentBody::parse(text).ok().or_else(|| {
        let room = CommentBody::MAX_BYTES.saturating_sub(CUT_NOTE.len());
        let mut end = room.min(text.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        let kept = text.get(..end).unwrap_or_default();
        CommentBody::parse(&format!("{kept}{CUT_NOTE}")).ok()
    })
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
