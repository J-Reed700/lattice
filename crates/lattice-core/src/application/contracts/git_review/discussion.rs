//! Discussions and the comments in them, as the page reads and writes them
//! (design §4.4, §9.1).
//!
//! The wire carries what the columns draw: where a discussion sits, the lines
//! it quotes, its state and its comments. What belongs to the code host of a
//! linked change request (who wrote a comment there, where it is, how far
//! one of ours has got) is on a comment and a discussion too; the host's own
//! ids are not, since the page never needs them.
//!
//! A DTO is a shape and nothing more. What a page sends goes through the
//! domain's constructors (`SnapshotId::parse`, `RepoPath::parse`,
//! `LineSpan::new`, `Suggestion::parse`), so a value that reaches the feature
//! has passed its invariants.

use super::forge::{ForgeUserDto, OriginDto};
use super::forge_publish::PublishStateDto;
use crate::domain::git_review::{
    Anchor, AnchorStatus, Author, Comment, CommentKind, CommentStatus, Discussion, DiscussionState,
    LineSpan, Origin, RepoPath, Side, SnapshotId, Suggestion,
};
use crate::shared::error::AppError;
use serde::{Deserialize, Serialize};

/// Which version of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum SideDto {
    /// The old version.
    Base,
    /// The new version.
    Head,
}

impl From<Side> for SideDto {
    fn from(side: Side) -> Self {
        match side {
            Side::Base => Self::Base,
            Side::Head => Self::Head,
        }
    }
}

impl From<SideDto> for Side {
    fn from(side: SideDto) -> Self {
        match side {
            SideDto::Base => Self::Base,
            SideDto::Head => Self::Head,
        }
    }
}

/// What a comment is: few and fixed, so a handoff and the model's
/// instructions can sort by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CommentKindDto {
    Comment,
    Question,
    MustFix,
    Nit,
    Praise,
}

impl From<CommentKind> for CommentKindDto {
    fn from(kind: CommentKind) -> Self {
        match kind {
            CommentKind::Comment => Self::Comment,
            CommentKind::Question => Self::Question,
            CommentKind::MustFix => Self::MustFix,
            CommentKind::Nit => Self::Nit,
            CommentKind::Praise => Self::Praise,
        }
    }
}

impl From<CommentKindDto> for CommentKind {
    fn from(kind: CommentKindDto) -> Self {
        match kind {
            CommentKindDto::Comment => Self::Comment,
            CommentKindDto::Question => Self::Question,
            CommentKindDto::MustFix => Self::MustFix,
            CommentKindDto::Nit => Self::Nit,
            CommentKindDto::Praise => Self::Praise,
        }
    }
}

/// Who wrote a comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum AuthorDto {
    User,
    /// The model, through a review tool.
    Assistant,
    /// Someone on the code host of a linked change request.
    Forge,
}

impl From<Author> for AuthorDto {
    fn from(author: Author) -> Self {
        match author {
            Author::User => Self::User,
            Author::Assistant => Self::Assistant,
            Author::Forge => Self::Forge,
        }
    }
}

/// Whether a comment is part of the user's record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum CommentStatusDto {
    /// The assistant's, waiting for the user to accept or dismiss it.
    Draft,
    Posted,
}

impl From<CommentStatus> for CommentStatusDto {
    fn from(status: CommentStatus) -> Self {
        match status {
            CommentStatus::Draft => Self::Draft,
            CommentStatus::Posted => Self::Posted,
        }
    }
}

/// Whether a discussion still needs attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum DiscussionStateDto {
    Open,
    Resolved,
}

impl From<DiscussionState> for DiscussionStateDto {
    fn from(state: DiscussionState) -> Self {
        match state {
            DiscussionState::Open => Self::Open,
            DiscussionState::Resolved => Self::Resolved,
        }
    }
}

impl From<DiscussionStateDto> for DiscussionState {
    fn from(state: DiscussionStateDto) -> Self {
        match state {
            DiscussionStateDto::Open => Self::Open,
            DiscussionStateDto::Resolved => Self::Resolved,
        }
    }
}

/// Whether a discussion's lines are where it says they are in the round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum AnchorStatusDto {
    /// On the lines it was made on.
    Current,
    /// The lines survived a refresh at new line numbers.
    Moved,
    /// The lines changed; the discussion shows them as a quote.
    Outdated,
    /// Its file is not in this round.
    FileGone,
}

impl From<AnchorStatus> for AnchorStatusDto {
    fn from(status: AnchorStatus) -> Self {
        match status {
            AnchorStatus::Current => Self::Current,
            AnchorStatus::Moved => Self::Moved,
            AnchorStatus::Outdated => Self::Outdated,
            AnchorStatus::FileGone => Self::FileGone,
        }
    }
}

/// Where a discussion is attached: lines of one version of a file in a round.
/// What the page sends to start a discussion names only the place; the
/// anchored text is read from the round, never taken from the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AnchorDto {
    pub snapshot_id: String,
    pub side: SideDto,
    pub path: String,
    /// 1-based.
    pub start_line: u32,
    pub line_count: u32,
}

impl From<&Anchor> for AnchorDto {
    fn from(anchor: &Anchor) -> Self {
        Self {
            snapshot_id: anchor.snapshot_id.as_str().to_owned(),
            side: anchor.side.into(),
            path: anchor.path.as_str().to_owned(),
            start_line: anchor.lines.start(),
            line_count: anchor.lines.count(),
        }
    }
}

/// The place an [`AnchorDto`] names, as domain values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorPlace {
    pub snapshot: SnapshotId,
    pub side: Side,
    pub path: RepoPath,
    pub lines: LineSpan,
}

impl TryFrom<&AnchorDto> for AnchorPlace {
    type Error = AppError;

    fn try_from(dto: &AnchorDto) -> Result<Self, AppError> {
        Ok(Self {
            snapshot: SnapshotId::parse(&dto.snapshot_id)?,
            side: dto.side.into(),
            path: RepoPath::parse(&dto.path)?,
            lines: LineSpan::new(dto.start_line, dto.line_count)?,
        })
    }
}

/// One entry in a discussion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CommentDto {
    pub id: String,
    pub author: AuthorDto,
    pub kind: CommentKindDto,
    /// Markdown.
    pub body: String,
    /// The code proposed in place of the anchored lines, exactly as written;
    /// empty means "delete these lines".
    pub suggestion: Option<String>,
    pub status: CommentStatusDto,
    /// The chat that drafted it.
    pub conversation_id: Option<String>,
    /// When it was last included in a handoff, Unix milliseconds.
    pub sent_at: Option<i64>,
    /// Unix milliseconds.
    pub created_at: i64,
    pub edited_at: Option<i64>,
    /// Who wrote a comment from the code host; `None` for the user's and the
    /// assistant's.
    pub forge_author: Option<ForgeUserDto>,
    /// Where the comment is on the code host, when it is there.
    pub forge_url: Option<String>,
    /// How far the comment has got toward the code host.
    pub publish_state: PublishStateDto,
    /// Why the host refused it, when it did (`publish_state` is `failed`).
    pub publish_error: Option<String>,
}

impl From<&Comment> for CommentDto {
    fn from(comment: &Comment) -> Self {
        Self {
            id: comment.id.as_str().to_owned(),
            author: comment.author.into(),
            kind: comment.kind.into(),
            body: comment.body.as_str().to_owned(),
            suggestion: comment
                .suggestion
                .as_ref()
                .map(|suggestion| suggestion.as_str().to_owned()),
            status: comment.status.into(),
            conversation_id: comment.conversation_id.clone(),
            sent_at: comment.sent_at,
            created_at: comment.created_at,
            edited_at: comment.edited_at,
            forge_author: comment.forge_author.as_ref().map(ForgeUserDto::from),
            forge_url: comment.forge_url.clone(),
            publish_state: comment.publish.into(),
            publish_error: comment.publish_error.clone(),
        }
    }
}

/// A thread of comments on one anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiscussionDto {
    pub id: String,
    pub anchor: AnchorDto,
    pub anchor_status: AnchorStatusDto,
    /// The anchored lines as they were when the discussion was made: what an
    /// outdated discussion shows in place of the lines it can no longer find.
    pub quoted: Vec<String>,
    pub state: DiscussionStateDto,
    /// In the order they were written; never empty.
    pub comments: Vec<CommentDto>,
    /// Unix milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
    /// Whether the thread started here or on the code host.
    pub origin: OriginDto,
    /// Where the thread is on the code host, when it is there.
    pub forge_url: Option<String>,
}

impl From<&Discussion> for DiscussionDto {
    fn from(discussion: &Discussion) -> Self {
        Self {
            id: discussion.id.as_str().to_owned(),
            anchor: AnchorDto::from(&discussion.anchor),
            anchor_status: discussion.anchor_status.into(),
            quoted: discussion.anchor.text.clone(),
            state: discussion.state.into(),
            comments: discussion.comments.iter().map(CommentDto::from).collect(),
            created_at: discussion.created_at,
            updated_at: discussion.updated_at,
            origin: match discussion.origin {
                Origin::Local => OriginDto::Local,
                Origin::Forge => OriginDto::Forge,
            },
            forge_url: discussion.forge_url.clone(),
        }
    }
}

/// What an edit does to a comment's suggestion. A suggestion can be empty
/// (delete the lines), so "no suggestion" and "leave it" need words of their
/// own rather than an absent value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum SuggestionEditDto {
    /// The comment keeps the suggestion it has.
    Keep,
    /// The comment ends up with none.
    Remove,
    /// The comment's suggestion becomes `text`.
    Replace { text: String },
}

impl SuggestionEditDto {
    /// The domain's edit: `None` leaves the suggestion, `Some(None)` takes it
    /// away and `Some(Some(..))` replaces it.
    pub fn into_edit(self) -> Result<Option<Option<Suggestion>>, AppError> {
        Ok(match self {
            Self::Keep => None,
            Self::Remove => Some(None),
            Self::Replace { text } => Some(Some(Suggestion::parse(&text)?)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::git_review::{
        capture, BlobId, CommentBody, CommentId, DiscussionId, ReviewId,
    };
    use serde_json::json;

    fn discussion() -> Discussion {
        let anchor = capture(
            SnapshotId::parse("s1").unwrap(),
            Side::Head,
            RepoPath::parse("src/a.rs").unwrap(),
            LineSpan::lines(2, 3).unwrap(),
            Some(BlobId::parse(&"a".repeat(40)).unwrap()),
            "one\ntwo\nthree\nfour\n",
        )
        .unwrap();
        let first = Comment::by_user(
            CommentId::parse("c1").unwrap(),
            CommentKind::MustFix,
            CommentBody::parse("This leaks").unwrap(),
            Some(Suggestion::parse("").unwrap()),
            10,
        );
        Discussion::start(
            DiscussionId::parse("d1").unwrap(),
            ReviewId::parse("r1").unwrap(),
            anchor,
            first,
            10,
        )
        .unwrap()
    }

    #[test]
    fn a_discussion_goes_over_the_wire_with_its_quote_and_comments() {
        let mut discussion = discussion();
        let draft = Comment::draft_by_assistant(
            CommentId::parse("c2").unwrap(),
            CommentKind::Question,
            CommentBody::parse("Why?").unwrap(),
            None,
            "chat-1".to_owned(),
            Some("m1".to_owned()),
            20,
        );
        discussion.add_comment(draft, 20).unwrap();

        let json = serde_json::to_value(DiscussionDto::from(&discussion)).unwrap();

        assert_eq!(json["id"], "d1");
        assert_eq!(
            json["anchor"],
            json!({
                "snapshotId": "s1",
                "side": "head",
                "path": "src/a.rs",
                "startLine": 2,
                "lineCount": 2,
            })
        );
        assert_eq!(json["anchorStatus"], "current");
        assert_eq!(json["quoted"], json!(["two", "three"]));
        assert_eq!(json["state"], "open");
        assert_eq!(json["createdAt"], 10);
        assert_eq!(json["updatedAt"], 20);
        let comments = json["comments"].as_array().unwrap();
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0]["author"], "user");
        assert_eq!(comments[0]["kind"], "must_fix");
        assert_eq!(comments[0]["status"], "posted");
        assert_eq!(comments[0]["suggestion"], "", "an empty suggestion is kept");
        assert_eq!(comments[1]["author"], "assistant");
        assert_eq!(comments[1]["status"], "draft");
        assert_eq!(comments[1]["conversationId"], "chat-1");
        assert!(comments[1]["suggestion"].is_null());
        assert!(comments[1]["sentAt"].is_null());
    }

    #[test]
    fn a_local_discussion_says_so_and_carries_nothing_from_a_code_host() {
        let json = serde_json::to_value(DiscussionDto::from(&discussion())).unwrap();
        assert_eq!(json["origin"], "local");
        assert!(json["forgeUrl"].is_null());
        let comment = &json["comments"][0];
        assert_eq!(comment["publishState"], "local");
        for absent in ["forgeAuthor", "forgeUrl", "publishError"] {
            assert!(comment[absent].is_null(), "{absent}");
        }
        let text = json.to_string();
        for never in ["messageId", "forgeCommentId", "forgeThreadId"] {
            assert!(
                !text.contains(never),
                "{never} is the backend's, not the page's"
            );
        }
    }

    #[test]
    fn a_thread_from_the_host_carries_who_wrote_each_comment_there() {
        use crate::domain::git_review::ForgeAuthor;
        let mut thread = discussion();
        thread.origin = Origin::Forge;
        thread.forge_thread_id = Some("T1".to_owned());
        thread.forge_url = Some("https://git.example/pull/1#r1".to_owned());
        thread.comments = vec![Comment::from_forge(
            CommentId::parse("f1").unwrap(),
            CommentBody::parse("Should this clamp?").unwrap(),
            None,
            "77".to_owned(),
            10,
            None,
        )
        .with_forge_origin(
            ForgeAuthor::new("bob", Some("Bob"), Some("https://avatars.example/b"), None).unwrap(),
            Some("https://git.example/pull/1#r77".to_owned()),
        )];
        let json = serde_json::to_value(DiscussionDto::from(&thread)).unwrap();
        assert_eq!(json["origin"], "forge");
        assert_eq!(json["forgeUrl"], "https://git.example/pull/1#r1");
        let comment = &json["comments"][0];
        assert_eq!(comment["author"], "forge");
        assert_eq!(comment["publishState"], "published");
        assert_eq!(comment["forgeAuthor"]["login"], "bob");
        assert_eq!(comment["forgeUrl"], "https://git.example/pull/1#r77");
        assert!(comment["forgeAuthor"]["avatar"].is_null());
        assert!(
            !json.to_string().contains("avatars.example"),
            "the page is never handed an address a host serves a picture from"
        );
    }

    #[test]
    fn every_spelling_the_page_sends_is_one_the_domain_knows() {
        for kind in CommentKind::ALL {
            let dto = CommentKindDto::from(*kind);
            assert_eq!(serde_json::to_value(dto).unwrap(), kind.as_str());
            assert_eq!(CommentKind::from(dto), *kind);
        }
        for status in [
            AnchorStatus::Current,
            AnchorStatus::Moved,
            AnchorStatus::Outdated,
            AnchorStatus::FileGone,
        ] {
            let dto = AnchorStatusDto::from(status);
            assert_eq!(serde_json::to_value(dto).unwrap(), status.as_str());
        }
        for state in DiscussionState::ALL {
            let dto = DiscussionStateDto::from(*state);
            assert_eq!(serde_json::to_value(dto).unwrap(), state.as_str());
            assert_eq!(DiscussionState::from(dto), *state);
        }
        for author in Author::ALL {
            assert_eq!(
                serde_json::to_value(AuthorDto::from(*author)).unwrap(),
                author.as_str()
            );
        }
        for status in CommentStatus::ALL {
            assert_eq!(
                serde_json::to_value(CommentStatusDto::from(*status)).unwrap(),
                status.as_str()
            );
        }
    }

    #[test]
    fn an_anchor_the_page_sends_is_checked_by_the_domain() {
        let place = |value: serde_json::Value| {
            let dto: AnchorDto = serde_json::from_value(value).unwrap();
            AnchorPlace::try_from(&dto)
        };
        let good = place(json!({
            "snapshotId": "s1", "side": "base", "path": "src/a.rs", "startLine": 3, "lineCount": 2
        }))
        .unwrap();
        assert_eq!(good.side, Side::Base);
        assert_eq!(good.lines, LineSpan::new(3, 2).unwrap());

        for bad in [
            json!({"snapshotId": "", "side": "head", "path": "a", "startLine": 1, "lineCount": 1}),
            json!({"snapshotId": "s", "side": "head", "path": "../a", "startLine": 1, "lineCount": 1}),
            json!({"snapshotId": "s", "side": "head", "path": "/a", "startLine": 1, "lineCount": 1}),
            json!({"snapshotId": "s", "side": "head", "path": "a", "startLine": 0, "lineCount": 1}),
        ] {
            assert!(
                matches!(place(bad.clone()), Err(AppError::InvalidInput(_))),
                "{bad} must be refused"
            );
        }
    }

    #[test]
    fn a_suggestion_edit_says_whether_to_keep_remove_or_replace() {
        assert_eq!(SuggestionEditDto::Keep.into_edit().unwrap(), None);
        assert_eq!(SuggestionEditDto::Remove.into_edit().unwrap(), Some(None));
        let replaced = SuggestionEditDto::Replace {
            text: String::new(),
        }
        .into_edit()
        .unwrap();
        assert_eq!(
            replaced,
            Some(Some(Suggestion::parse("").unwrap())),
            "an empty replacement deletes the lines; it is not a removal"
        );
        let dto: SuggestionEditDto =
            serde_json::from_value(json!({"action": "replace", "text": "x"})).unwrap();
        assert_eq!(
            dto,
            SuggestionEditDto::Replace {
                text: "x".to_owned()
            }
        );
        let dto: SuggestionEditDto = serde_json::from_value(json!({"action": "keep"})).unwrap();
        assert_eq!(dto, SuggestionEditDto::Keep);
    }
}
