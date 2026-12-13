//! Discussions and the comments in them (design §4.4, §8.1, §8.2): what a
//! refresh moves, what the page lists, and every way a discussion changes.
//!
//! A discussion is an aggregate (`domain::git_review::Discussion`): the rules
//! about who may edit what, when a draft becomes the user's record and when
//! the last comment takes the discussion with it are the domain's. This
//! module only keeps what the domain decided. Every change is one unit of
//! work: [`edit`] reads the discussions a change names, lets the use case
//! apply domain rules to them, and writes what differs, in the same
//! transaction, so a refused rule or a failed write leaves nothing half done.
//!
//! The columns the file list and the columns read (`path`, `side`,
//! `start_line`, `line_count`) are written beside the anchor's JSON, which is
//! what is read back.

mod reads;
#[cfg(test)]
mod test_support;
mod writes;

pub(super) use reads::{counts_in, discussion_in};
pub use reads::{discussions_holding, find_discussion, list_discussions, review_discussions};
#[cfg(test)]
pub use test_support::{insert_test_discussion, TestDiscussion};
pub(super) use writes::{
    delete_discussion_in, edit_in, ensure_latest_round_in, ensure_unchanged_in,
    insert_discussion_in, save_discussion_in, update_anchor_in,
};
pub use writes::{edit, insert_discussion, mark_sent};

use crate::features::git_review::errors::unreadable;
use lattice_core::domain::git_review::{
    Anchor, AnchorStatus, CommentId, Discussion, DiscussionId, RepoPath,
};
use lattice_core::shared::AppError;

/// A discussion's anchor as stored and whether it still holds.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredDiscussion {
    pub id: DiscussionId,
    pub anchor: Anchor,
    pub status: AnchorStatus,
}

/// Where a refresh moved a discussion's anchor, and the status that went
/// with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorUpdate {
    pub discussion: DiscussionId,
    pub anchor: Anchor,
    pub status: AnchorStatus,
}

/// How many discussions a file holds, and how many of those are open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiscussionCount {
    pub total: u32,
    pub open: u32,
}

/// The paths a file's discussions are kept under: the one it has now and, for
/// a renamed or copied file, the one it had.
#[derive(Debug, Clone, Copy)]
pub struct FileScope<'a> {
    pub path: &'a RepoPath,
    pub old_path: Option<&'a RepoPath>,
}

/// Which discussions a change reads.
#[derive(Debug, Clone, Copy)]
pub enum Select<'a> {
    Discussion(&'a DiscussionId),
    /// The discussions that hold these comments.
    Comments(&'a [CommentId]),
}

/// The discussions a change has loaded, for the use case to apply domain
/// rules to. Taking a discussion out ([`Editing::remove`]) deletes it with the
/// rest of what the change writes.
#[derive(Debug)]
pub struct Editing {
    pub(super) loaded: Vec<Discussion>,
    pub(super) removed: Vec<DiscussionId>,
}

impl Editing {
    /// The loaded discussion `id`, unless the change took it out.
    pub fn discussion(&mut self, id: &DiscussionId) -> Option<&mut Discussion> {
        let removed = &self.removed;
        self.loaded
            .iter_mut()
            .find(|discussion| &discussion.id == id && !removed.contains(&discussion.id))
    }

    /// The loaded discussion that holds `comment`.
    pub fn holding(&mut self, comment: &CommentId) -> Option<&mut Discussion> {
        let removed = &self.removed;
        self.loaded.iter_mut().find(|discussion| {
            discussion.comment(comment).is_some() && !removed.contains(&discussion.id)
        })
    }

    /// Deletes the discussion with its comments when the change is written.
    pub fn remove(&mut self, id: DiscussionId) {
        if !self.removed.contains(&id) {
            self.removed.push(id);
        }
    }
}

pub fn comment_gone() -> AppError {
    AppError::NotFound("That comment no longer exists.".to_owned())
}

pub fn discussion_gone() -> AppError {
    AppError::NotFound("That discussion no longer exists.".to_owned())
}

pub(super) fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("Failed to save the discussion: {error}"))
}

pub(super) fn bad_discussion(error: impl std::fmt::Display) -> AppError {
    unreadable("discussion", error)
}
