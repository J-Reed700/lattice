//! Discussions and the comments in them (design §4.4, §8.2, §11.7).
//!
//! A discussion is a thread of comments on one anchor, and an aggregate: it
//! owns its comments, always keeps at least one, and is the way to change
//! them. So the rules about who may edit what, when an assistant's draft
//! becomes the user's record, and what may be published live here and
//! nowhere else. Its fields are public for reading and for building one from
//! storage or a forge; [`Discussion::validate`] says whether such a one holds
//! together, and every method here keeps it that way.
//!
//! Times are Unix milliseconds, given by the caller: the domain reads no
//! clock.

use super::anchor::{Anchor, AnchorStatus};
use super::error::{DomainResult, GitReviewError};
use super::forge::ForgeAuthor;
use super::ids::{CommentId, DiscussionId, ReviewId};
use std::collections::HashSet;
use std::fmt;

/// A fieldless enum with a stored spelling: `ALL`, `as_str` and `parse`. The
/// spellings are the ones the tables' `CHECK` constraints allow (design §8.1,
/// §11.9); a unit test per enum pins them.
macro_rules! spelled {
    (
        $(#[$meta:meta])*
        $name:ident, $kind:literal {
            $($(#[$variant_meta:meta])* $variant:ident => $spelling:literal,)+
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $($(#[$variant_meta])* $variant,)+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $spelling,)+
                }
            }

            pub fn parse(value: &str) -> DomainResult<Self> {
                Self::ALL
                    .iter()
                    .copied()
                    .find(|candidate| candidate.as_str() == value)
                    .ok_or_else(|| GitReviewError::UnknownValue {
                        kind: $kind,
                        value: value.to_owned(),
                    })
            }
        }
    };
}

spelled! {
    /// What a comment is, so a handoff and the model's instructions can sort
    /// by it. Few and fixed; a free-form tag adds nothing they don't give.
    CommentKind, "comment kind" {
        Comment => "comment",
        Question => "question",
        MustFix => "must_fix",
        Nit => "nit",
        Praise => "praise",
    }
}

impl CommentKind {
    /// The name the interface shows.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Comment => "Comment",
            Self::Question => "Question",
            Self::MustFix => "Must fix",
            Self::Nit => "Nit",
            Self::Praise => "Praise",
        }
    }

    /// Where the kind sorts in a handoff, lowest first: must fix, question,
    /// comment, nit, praise.
    pub const fn handoff_rank(self) -> u8 {
        match self {
            Self::MustFix => 0,
            Self::Question => 1,
            Self::Comment => 2,
            Self::Nit => 3,
            Self::Praise => 4,
        }
    }
}

spelled! {
    /// Who wrote a comment.
    Author, "author" {
        User => "user",
        /// The model, through a review tool. Its comments start as drafts.
        Assistant => "assistant",
        /// Someone on the code host of a linked change request.
        Forge => "forge",
    }
}

spelled! {
    CommentStatus, "comment status" {
        /// Written by the assistant and not yet accepted: not part of the
        /// user's record, and never sent or published.
        Draft => "draft",
        Posted => "posted",
    }
}

spelled! {
    DiscussionState, "discussion state" {
        Open => "open",
        Resolved => "resolved",
    }
}

spelled! {
    /// Where a discussion started.
    Origin, "origin" {
        Local => "local",
        /// A thread imported from the code host of a linked change request.
        Forge => "forge",
    }
}

spelled! {
    /// How far a comment has got toward the code host (design §11.7).
    PublishState, "publish state" {
        /// In Lattice only.
        Local => "local",
        /// In the review being built, to go with "Submit review".
        Pending => "pending",
        Published => "published",
        /// The code host refused it; the reason is kept with the comment.
        Failed => "failed",
    }
}

impl PublishState {
    /// The moves the rules allow: `Local ↔ Pending`, `Pending` to `Published`
    /// or `Failed`, and `Failed` back to `Pending` to retry. `Published` is
    /// final. Staying where it is is not a move.
    pub const fn can_become(self, to: Self) -> bool {
        matches!(
            (self, to),
            (Self::Local, Self::Pending)
                | (Self::Pending, Self::Local | Self::Published | Self::Failed)
                | (Self::Failed, Self::Pending)
        )
    }
}

/// A comment's text, in Markdown: trimmed, not empty, at most
/// [`Self::MAX_BYTES`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentBody(String);

impl CommentBody {
    /// External forge protocol ceiling: GitHub's REST and GraphQL review
    /// comment APIs reject bodies longer than 65,536 characters (`64 KiB`) with
    /// HTTP 422. Enforcing the same ceiling locally ensures saved comments do
    /// not fail unpredictably when published to GitHub.
    pub const MAX_BYTES: usize = 64 * 1024;

    pub fn parse(value: &str) -> DomainResult<Self> {
        let body = value.trim();
        if body.is_empty() {
            return Err(GitReviewError::Refused(
                "A comment can't be empty.".to_owned(),
            ));
        }
        if body.len() > Self::MAX_BYTES {
            return Err(GitReviewError::Refused(format!(
                "A comment can't be longer than {} KiB.",
                Self::MAX_BYTES / 1024
            )));
        }
        Ok(Self(body.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommentBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The code a comment proposes in place of the lines it is anchored to, kept
/// exactly as written: indentation matters. At most [`Self::MAX_BYTES`]. Empty
/// is allowed and means "delete these lines".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion(String);

impl Suggestion {
    /// External forge protocol ceiling (`64 KiB`, matching
    /// [`CommentBody::MAX_BYTES`] and GitHub's 65,536-character review comment
    /// limit).
    pub const MAX_BYTES: usize = 64 * 1024;

    pub fn parse(value: &str) -> DomainResult<Self> {
        if value.len() > Self::MAX_BYTES {
            return Err(GitReviewError::Refused(format!(
                "A suggestion can't be longer than {} KiB.",
                Self::MAX_BYTES / 1024
            )));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Deletes the anchored lines.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for Suggestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One entry in a discussion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub id: CommentId,
    pub author: Author,
    pub kind: CommentKind,
    pub body: CommentBody,
    pub suggestion: Option<Suggestion>,
    pub status: CommentStatus,
    pub publish: PublishState,
    /// Why publishing failed: set exactly when `publish` is `Failed`.
    pub publish_error: Option<String>,
    /// The code host's id for the comment (a GitLab draft note's, a GitHub
    /// comment's), kept as soon as the host returns it so a retry never posts
    /// twice.
    pub forge_comment_id: Option<String>,
    /// Who wrote a comment from the code host. Only such a comment has one:
    /// the user's own comments, published or not, are the user's.
    pub forge_author: Option<ForgeAuthor>,
    /// Where the comment is on the code host, when the host says.
    pub forge_url: Option<String>,
    /// The chat that drafted it.
    pub conversation_id: Option<String>,
    /// The assistant message that drafted it.
    pub message_id: Option<String>,
    /// When it was last included in a handoff.
    pub sent_at: Option<i64>,
    pub created_at: i64,
    pub edited_at: Option<i64>,
}

impl Comment {
    /// A comment the user wrote: part of their record at once.
    pub fn by_user(
        id: CommentId,
        kind: CommentKind,
        body: CommentBody,
        suggestion: Option<Suggestion>,
        now: i64,
    ) -> Self {
        Self {
            id,
            author: Author::User,
            kind,
            body,
            suggestion,
            status: CommentStatus::Posted,
            publish: PublishState::Local,
            publish_error: None,
            forge_comment_id: None,
            forge_author: None,
            forge_url: None,
            conversation_id: None,
            message_id: None,
            sent_at: None,
            created_at: now,
            edited_at: None,
        }
    }

    /// A comment the assistant proposed in `conversation_id` (in the message
    /// `message_id`, when it is known). It is a draft until the user accepts
    /// it: the model never speaks for the user unasked.
    pub fn draft_by_assistant(
        id: CommentId,
        kind: CommentKind,
        body: CommentBody,
        suggestion: Option<Suggestion>,
        conversation_id: String,
        message_id: Option<String>,
        now: i64,
    ) -> Self {
        Self {
            author: Author::Assistant,
            status: CommentStatus::Draft,
            conversation_id: Some(conversation_id),
            message_id,
            ..Self::by_user(id, kind, body, suggestion, now)
        }
    }

    /// A comment imported from the code host: already there, so already
    /// published, and the host's to change.
    pub fn from_forge(
        id: CommentId,
        body: CommentBody,
        suggestion: Option<Suggestion>,
        forge_comment_id: String,
        created_at: i64,
        edited_at: Option<i64>,
    ) -> Self {
        Self {
            author: Author::Forge,
            publish: PublishState::Published,
            forge_comment_id: Some(forge_comment_id),
            edited_at,
            ..Self::by_user(id, CommentKind::Comment, body, suggestion, created_at)
        }
    }

    /// Says who wrote a comment imported from the code host, and where it is
    /// there.
    pub fn with_forge_origin(self, author: ForgeAuthor, url: Option<String>) -> Self {
        Self {
            forge_author: Some(author),
            forge_url: url,
            ..self
        }
    }

    /// Whether the assistant's draft is still waiting for the user.
    pub fn is_draft(&self) -> bool {
        self.status == CommentStatus::Draft
    }

    /// Whether the comment holds together: only the assistant writes drafts,
    /// a draft is not published, a comment from the code host is published
    /// and has the host's id for it, and the error is there exactly when
    /// publishing failed.
    pub fn validate(&self) -> DomainResult<()> {
        let refuse = |reason: &str| Err(GitReviewError::Refused(reason.to_owned()));
        if self.is_draft() && self.publish != PublishState::Local {
            return refuse("A draft can't be published until it is accepted.");
        }
        if self.is_draft() && self.author == Author::User {
            return refuse("Only the assistant's comments are drafts.");
        }
        if self.author == Author::Forge
            && (self.status != CommentStatus::Posted || self.publish != PublishState::Published)
        {
            return refuse("A comment from the code host is on the code host already.");
        }
        if self.author == Author::Forge && self.forge_comment_id.is_none() {
            return refuse("A comment from the code host has the host's id for it.");
        }
        if (self.publish == PublishState::Failed) != self.publish_error.is_some() {
            return refuse("A comment has a publishing error exactly when publishing failed.");
        }
        if self.forge_author.is_some() && self.author != Author::Forge {
            return refuse("Only a comment from the code host has an author there.");
        }
        Ok(())
    }

    /// Refuses `action` (a past participle: "edited", "deleted") on a comment
    /// that is not Lattice's to change: the code host's own, or one already
    /// published there, since a copy changed here would no longer be the one
    /// on the host.
    fn ensure_changeable(&self, action: &str) -> DomainResult<()> {
        if self.author == Author::Forge {
            return Err(GitReviewError::Refused(format!(
                "A comment from the code host can't be {action} here."
            )));
        }
        if self.publish == PublishState::Published {
            return Err(GitReviewError::Refused(format!(
                "A comment already published to the code host can't be {action} here."
            )));
        }
        // On its way: the host holds a copy (a draft in the review being built,
        // or a comment posted before a failure), which a change here would not
        // reach, and which a retry skips for having an id.
        if self.forge_comment_id.is_some() {
            return Err(GitReviewError::Refused(format!(
                "A comment already sent to the code host can't be {action} here."
            )));
        }
        Ok(())
    }
}

/// What taking a comment out of a discussion left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removed {
    /// The comment is out of the discussion, which goes on without it.
    Comment(Box<Comment>),
    /// It was the discussion's last comment, so the whole discussion goes.
    /// The discussion itself is left as it was, for the caller to drop.
    Discussion(DiscussionId),
}

/// A thread of comments on one anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discussion {
    pub id: DiscussionId,
    pub review_id: ReviewId,
    pub anchor: Anchor,
    pub anchor_status: AnchorStatus,
    pub state: DiscussionState,
    pub origin: Origin,
    /// The code host's id for the thread. A forge discussion always has one;
    /// a local one has it once it is published.
    pub forge_thread_id: Option<String>,
    pub forge_url: Option<String>,
    /// In the order they were written; never empty.
    pub comments: Vec<Comment>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Discussion {
    /// A new local discussion on `anchor`, opened by `first`. It starts
    /// `Open` and `Current`.
    pub fn start(
        id: DiscussionId,
        review_id: ReviewId,
        anchor: Anchor,
        first: Comment,
        now: i64,
    ) -> DomainResult<Self> {
        let discussion = Self {
            id,
            review_id,
            anchor,
            anchor_status: AnchorStatus::Current,
            state: DiscussionState::Open,
            origin: Origin::Local,
            forge_thread_id: None,
            forge_url: None,
            comments: vec![first],
            created_at: now,
            updated_at: now,
        };
        discussion.validate()?;
        Ok(discussion)
    }

    /// Whether the discussion holds together: a sound anchor, at least one
    /// comment, no comment twice, sound comments, comments from the code host
    /// only in a discussion that has the host's thread (one imported from
    /// there, or one started here and published), and a code host's id for the
    /// thread of every discussion from there.
    pub fn validate(&self) -> DomainResult<()> {
        self.anchor.validate()?;
        if self.comments.is_empty() {
            return Err(refused("A discussion needs at least one comment."));
        }
        if self.origin == Origin::Forge && self.forge_thread_id.is_none() {
            return Err(refused(
                "A discussion from the code host needs the host's id for its thread.",
            ));
        }
        let mut seen = HashSet::new();
        for comment in &self.comments {
            comment.validate()?;
            if !seen.insert(&comment.id) {
                return Err(refused("A discussion can't hold the same comment twice."));
            }
            if comment.author == Author::Forge && self.forge_thread_id.is_none() {
                return Err(refused(
                    "Comments from the code host belong in a discussion that has the host's thread.",
                ));
            }
        }
        Ok(())
    }

    pub fn comment(&self, id: &CommentId) -> Option<&Comment> {
        self.comments.iter().find(|comment| &comment.id == id)
    }

    /// Adds a reply: the user's, or a draft by the assistant. Comments from
    /// the code host arrive with a synced thread, never one at a time.
    pub fn add_comment(&mut self, comment: Comment, now: i64) -> DomainResult<()> {
        comment.validate()?;
        if comment.author == Author::Forge {
            return Err(refused(
                "Comments from the code host can't be added by hand.",
            ));
        }
        if self.comment(&comment.id).is_some() {
            return Err(refused("This discussion already has that comment."));
        }
        self.comments.push(comment);
        self.touch(now);
        Ok(())
    }

    /// Changes a comment's kind, body or suggestion; what is `None` stays.
    /// For `suggestion`, `Some(None)` takes the suggestion away and
    /// `Some(Some(..))` replaces it. Allowed on the user's comments, on the
    /// assistant's drafts and on comments of the assistant's the user has
    /// accepted; not on a comment from the code host or one already
    /// published there. A change that changes nothing leaves the comment and
    /// the discussion as they were; any other sets `edited_at`.
    pub fn edit_comment(
        &mut self,
        id: &CommentId,
        kind: Option<CommentKind>,
        body: Option<CommentBody>,
        suggestion: Option<Option<Suggestion>>,
        now: i64,
    ) -> DomainResult<()> {
        let comment = self.comment_mut(id)?;
        comment.ensure_changeable("edited")?;
        let mut changed = false;
        if let Some(kind) = kind.filter(|kind| *kind != comment.kind) {
            comment.kind = kind;
            changed = true;
        }
        if let Some(body) = body.filter(|body| *body != comment.body) {
            comment.body = body;
            changed = true;
        }
        if let Some(suggestion) = suggestion.filter(|suggestion| *suggestion != comment.suggestion)
        {
            comment.suggestion = suggestion;
            changed = true;
        }
        if changed {
            comment.edited_at = Some(now);
            self.touch(now);
        }
        Ok(())
    }

    /// Takes a comment out. Not allowed on a comment from the code host or
    /// one already published there. Removing the last comment removes the
    /// discussion: see [`Removed::Discussion`].
    pub fn remove_comment(&mut self, id: &CommentId, now: i64) -> DomainResult<Removed> {
        self.comment_ref(id)?.ensure_changeable("deleted")?;
        self.take(id, now)
    }

    /// Accepts the assistant's draft: it becomes part of the user's record,
    /// and may now be sent or published.
    pub fn accept(&mut self, id: &CommentId, now: i64) -> DomainResult<()> {
        let comment = self.comment_mut(id)?;
        if !comment.is_draft() {
            return Err(GitReviewError::InvalidTransition {
                entity: "comment",
                from: comment.status.as_str(),
                to: "accepted",
            });
        }
        comment.status = CommentStatus::Posted;
        self.touch(now);
        Ok(())
    }

    /// Throws the assistant's draft away. Only drafts: a posted comment is
    /// deleted, not dismissed. Dismissing the last comment removes the
    /// discussion, as [`Self::remove_comment`] does.
    pub fn dismiss(&mut self, id: &CommentId, now: i64) -> DomainResult<Removed> {
        let status = self.comment_ref(id)?.status;
        if status != CommentStatus::Draft {
            return Err(GitReviewError::InvalidTransition {
                entity: "comment",
                from: status.as_str(),
                to: "dismissed",
            });
        }
        self.take(id, now)
    }

    /// Marks the discussion resolved. Already resolved is not an error and
    /// changes nothing.
    pub fn resolve(&mut self, now: i64) -> DomainResult<()> {
        self.set_state(DiscussionState::Resolved, now)
    }

    /// Opens a resolved discussion again. Already open is not an error and
    /// changes nothing.
    pub fn reopen(&mut self, now: i64) -> DomainResult<()> {
        self.set_state(DiscussionState::Open, now)
    }

    /// Moves a comment along the way to the code host (design §11.7): see
    /// [`PublishState::can_become`] for the moves. Only a posted comment by
    /// the user or an accepted one by the assistant can leave `Local`; a draft
    /// must be accepted first. A comment from the code host is published and
    /// final. Every refusal is an `InvalidTransition`, except that a comment
    /// the host already holds a copy of can't be taken back to `Local`
    /// (`Refused`).
    ///
    /// `error` is why publishing failed and is kept only for `Failed` (a
    /// default text stands in when none is given); it is cleared when the
    /// comment leaves `Failed`.
    pub fn set_publish(
        &mut self,
        id: &CommentId,
        to: PublishState,
        error: Option<&str>,
        now: i64,
    ) -> DomainResult<()> {
        let comment = self.comment_mut(id)?;
        let from = comment.publish;
        if comment.is_draft() {
            return Err(GitReviewError::InvalidTransition {
                entity: "comment",
                from: comment.status.as_str(),
                to: to.as_str(),
            });
        }
        if !from.can_become(to) {
            return Err(GitReviewError::InvalidTransition {
                entity: "comment",
                from: from.as_str(),
                to: to.as_str(),
            });
        }
        // Taking a comment out of the review being built is the person's
        // undoing of "Add to review". Once the host holds a copy (a draft in
        // the review, or a comment posted before a failure) that copy is
        // out of reach from here, and a review that leaves it out would
        // publish it all the same.
        if to == PublishState::Local && comment.forge_comment_id.is_some() {
            return Err(GitReviewError::Refused(
                "That comment is already on the code host, so it can't be taken out of the review."
                    .to_owned(),
            ));
        }
        comment.publish = to;
        comment.publish_error = (to == PublishState::Failed).then(|| {
            error
                .map(str::trim)
                .filter(|reason| !reason.is_empty())
                .unwrap_or("The code host didn't accept this comment.")
                .to_owned()
        });
        self.touch(now);
        Ok(())
    }

    /// [`Self::set_publish`] to `to` by the way the rules allow: a comment
    /// that is `Local` gets to `Published` or `Failed` through `Pending`
    /// (it was on its way before it got there), and a `Failed` one gets to
    /// `Local` or `Published` through `Pending` too. Already there is no
    /// move, except that a comment that fails again takes the new reason: it
    /// goes back to `Pending`, which is what a retry is, and fails once more.
    /// Every other refusal is `set_publish`'s.
    pub fn publish_via(
        &mut self,
        id: &CommentId,
        to: PublishState,
        error: Option<&str>,
        now: i64,
    ) -> DomainResult<()> {
        let from = self.comment_ref(id)?.publish;
        if from == to && to != PublishState::Failed {
            return Ok(());
        }
        if !from.can_become(to) && from.can_become(PublishState::Pending) {
            self.set_publish(id, PublishState::Pending, None, now)?;
        }
        self.set_publish(id, to, error, now)
    }

    /// Takes the code host's thread for a discussion started here whose first
    /// comment the host has taken: from here on the thread is the host's, as
    /// one imported from there is, and the host's replies can be read into
    /// it. Refused for a discussion that is the host's already.
    pub fn adopt_thread(
        &mut self,
        thread_id: String,
        url: Option<String>,
        now: i64,
    ) -> DomainResult<()> {
        if self.origin == Origin::Forge {
            return Err(refused("This discussion is on the code host already."));
        }
        self.origin = Origin::Forge;
        self.forge_thread_id = Some(thread_id);
        self.forge_url = url;
        self.touch(now);
        Ok(())
    }

    /// Keeps the code host's id for a comment, as soon as the host returns
    /// it. Not for a draft, which can't be published, nor for a comment from
    /// the host, which has its id already.
    pub fn set_forge_comment_id(
        &mut self,
        id: &CommentId,
        forge_comment_id: String,
        now: i64,
    ) -> DomainResult<()> {
        let comment = self.comment_mut(id)?;
        if comment.is_draft() || comment.author == Author::Forge {
            return Err(refused("This comment can't be published to the code host."));
        }
        if comment.forge_comment_id.as_deref() != Some(forge_comment_id.as_str()) {
            comment.forge_comment_id = Some(forge_comment_id);
            self.touch(now);
        }
        Ok(())
    }

    /// Records that the comments `ids` were included in a handoff at `at`,
    /// and returns how many of them are in this discussion (the others belong
    /// to other discussions and are left alone). A draft can't be sent: the
    /// handoff is the user's record, and a draft is not in it yet. If any of
    /// the comments is a draft, none is marked. Being sent is not a change to
    /// the conversation, so `updated_at` stays.
    pub fn mark_sent(&mut self, ids: &[CommentId], at: i64) -> DomainResult<u32> {
        let named = |comment: &Comment| ids.contains(&comment.id);
        if let Some(draft) = self.comments.iter().find(|c| named(c) && c.is_draft()) {
            return Err(GitReviewError::InvalidTransition {
                entity: "comment",
                from: draft.status.as_str(),
                to: "sent",
            });
        }
        let mut marked = 0u32;
        for comment in self.comments.iter_mut().filter(|c| named(c)) {
            comment.sent_at = Some(at);
            marked = marked.saturating_add(1);
        }
        Ok(marked)
    }

    /// The assistant's drafts waiting for the user.
    pub fn drafts(&self) -> impl Iterator<Item = &Comment> {
        self.comments.iter().filter(|comment| comment.is_draft())
    }

    /// What a handoff has not carried yet: posted comments written here (the
    /// user's, or the assistant's once accepted; a reply of the user's in a
    /// thread from the code host counts) that were never sent.
    pub fn unsent(&self) -> impl Iterator<Item = &Comment> {
        self.comments.iter().filter(|comment| {
            comment.status == CommentStatus::Posted
                && comment.author != Author::Forge
                && comment.sent_at.is_none()
        })
    }

    fn comment_ref(&self, id: &CommentId) -> DomainResult<&Comment> {
        self.comment(id).ok_or_else(|| unknown_comment(id))
    }

    fn comment_mut(&mut self, id: &CommentId) -> DomainResult<&mut Comment> {
        self.comments
            .iter_mut()
            .find(|comment| &comment.id == id)
            .ok_or_else(|| unknown_comment(id))
    }

    /// Takes the comment out, unless it is the last one.
    fn take(&mut self, id: &CommentId, now: i64) -> DomainResult<Removed> {
        let position = self
            .comments
            .iter()
            .position(|comment| &comment.id == id)
            .ok_or_else(|| unknown_comment(id))?;
        if self.comments.len() == 1 {
            return Ok(Removed::Discussion(self.id.clone()));
        }
        let comment = self.comments.remove(position);
        self.touch(now);
        Ok(Removed::Comment(Box::new(comment)))
    }

    fn set_state(&mut self, state: DiscussionState, now: i64) -> DomainResult<()> {
        if self.state != state {
            self.state = state;
            self.touch(now);
        }
        Ok(())
    }

    /// Never moves `updated_at` back, even if the clock does.
    fn touch(&mut self, now: i64) {
        self.updated_at = self.updated_at.max(now);
    }
}

fn refused(reason: &str) -> GitReviewError {
    GitReviewError::Refused(reason.to_owned())
}

fn unknown_comment(id: &CommentId) -> GitReviewError {
    GitReviewError::UnknownValue {
        kind: "comment",
        value: id.to_string(),
    }
}
