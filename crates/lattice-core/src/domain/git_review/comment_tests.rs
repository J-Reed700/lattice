//! Discussions and comments (design §4.4, §8.2, §11.7): the stored spellings,
//! the value objects, and every rule the aggregate keeps.

use super::anchor::{capture, Anchor, AnchorStatus};
use super::comment::{
    Author, Comment, CommentBody, CommentKind, CommentStatus, Discussion, DiscussionState, Origin,
    PublishState, Removed, Suggestion,
};
use super::error::GitReviewError;
use super::forge::ForgeAuthor;
use super::ids::{CommentId, DiscussionId, ReviewId, SnapshotId};
use super::lines::{LineSpan, Side};
use super::path::RepoPath;
use proptest::prelude::*;

fn cid(value: &str) -> CommentId {
    CommentId::parse(value).unwrap()
}

fn body(text: &str) -> CommentBody {
    CommentBody::parse(text).unwrap()
}

fn suggestion(text: &str) -> Suggestion {
    Suggestion::parse(text).unwrap()
}

fn anchor() -> Anchor {
    capture(
        SnapshotId::parse("snap-1").unwrap(),
        Side::Head,
        RepoPath::parse("src/a.rs").unwrap(),
        LineSpan::new(2, 2).unwrap(),
        None,
        "a\nb\nc\nd\ne\n",
    )
    .unwrap()
}

fn by_user(id: &str, now: i64) -> Comment {
    Comment::by_user(
        cid(id),
        CommentKind::Comment,
        body("looks wrong"),
        None,
        now,
    )
}

fn draft(id: &str, now: i64) -> Comment {
    Comment::draft_by_assistant(
        cid(id),
        CommentKind::Question,
        body("why is this here?"),
        None,
        "conv-1".to_owned(),
        Some("msg-1".to_owned()),
        now,
    )
}

fn from_forge(id: &str, forge_id: &str, now: i64) -> Comment {
    Comment::from_forge(
        cid(id),
        body("from the host"),
        None,
        forge_id.to_owned(),
        now,
        None,
    )
}

/// A local discussion started at 1,000 by a user's comment `c1`.
fn discussion() -> Discussion {
    Discussion::start(
        DiscussionId::parse("d1").unwrap(),
        ReviewId::parse("r1").unwrap(),
        anchor(),
        by_user("c1", 1_000),
        1_000,
    )
    .unwrap()
}

/// A discussion imported from the host: two of its comments, at 500 and 600.
fn forge_discussion() -> Discussion {
    Discussion {
        id: DiscussionId::parse("d9").unwrap(),
        review_id: ReviewId::parse("r1").unwrap(),
        anchor: anchor(),
        anchor_status: AnchorStatus::Current,
        state: DiscussionState::Open,
        origin: Origin::Forge,
        forge_thread_id: Some("PRT_1".to_owned()),
        forge_url: Some("https://github.com/o/r/pull/1#discussion_r1".to_owned()),
        comments: vec![from_forge("f1", "9001", 500), from_forge("f2", "9002", 600)],
        created_at: 500,
        updated_at: 600,
    }
}

fn ids(discussion: &Discussion) -> Vec<&str> {
    discussion.comments.iter().map(|c| c.id.as_str()).collect()
}

fn find<'d>(discussion: &'d Discussion, id: &str) -> &'d Comment {
    discussion.comment(&cid(id)).unwrap()
}

fn transition(from: &'static str, to: &'static str) -> GitReviewError {
    GitReviewError::InvalidTransition {
        entity: "comment",
        from,
        to,
    }
}

// ---- spellings ----------------------------------------------------------------------

macro_rules! spells {
    ($ty:ident, $kind:literal, [$(($variant:ident, $spelling:literal)),+ $(,)?]) => {{
        let expected = [$($ty::$variant),+];
        assert_eq!($ty::ALL, &expected[..], "{} lists its variants in order", $kind);
        $(
            assert_eq!($ty::$variant.as_str(), $spelling);
            assert_eq!($ty::parse($spelling), Ok($ty::$variant));
        )+
        assert_eq!(
            $ty::parse("bogus"),
            Err(GitReviewError::UnknownValue { kind: $kind, value: "bogus".to_owned() })
        );
        assert!($ty::parse("").is_err());
        assert!($ty::parse("DRAFT").is_err(), "spellings are exact");
    }};
}

#[test]
fn every_enum_has_the_spellings_the_tables_allow() {
    spells!(
        CommentKind,
        "comment kind",
        [
            (Comment, "comment"),
            (Question, "question"),
            (MustFix, "must_fix"),
            (Nit, "nit"),
            (Praise, "praise")
        ]
    );
    spells!(
        Author,
        "author",
        [(User, "user"), (Assistant, "assistant"), (Forge, "forge")]
    );
    spells!(
        CommentStatus,
        "comment status",
        [(Draft, "draft"), (Posted, "posted")]
    );
    spells!(
        DiscussionState,
        "discussion state",
        [(Open, "open"), (Resolved, "resolved")]
    );
    spells!(Origin, "origin", [(Local, "local"), (Forge, "forge")]);
    spells!(
        PublishState,
        "publish state",
        [
            (Local, "local"),
            (Pending, "pending"),
            (Published, "published"),
            (Failed, "failed")
        ]
    );
}

#[test]
fn kinds_have_labels_and_sort_for_a_handoff_must_fix_first() {
    let labels: Vec<&str> = CommentKind::ALL.iter().map(|k| k.label()).collect();
    assert_eq!(labels, ["Comment", "Question", "Must fix", "Nit", "Praise"]);
    let mut kinds = CommentKind::ALL.to_vec();
    kinds.sort_by_key(|kind| kind.handoff_rank());
    assert_eq!(
        kinds,
        [
            CommentKind::MustFix,
            CommentKind::Question,
            CommentKind::Comment,
            CommentKind::Nit,
            CommentKind::Praise
        ]
    );
    // No two kinds share a place.
    let mut ranks: Vec<u8> = CommentKind::ALL.iter().map(|k| k.handoff_rank()).collect();
    ranks.sort_unstable();
    ranks.dedup();
    assert_eq!(ranks.len(), CommentKind::ALL.len());
}

// ---- value objects ------------------------------------------------------------------------

#[test]
fn a_comment_body_is_trimmed_and_cannot_be_empty() {
    assert_eq!(body("  looks fine\n\n").as_str(), "looks fine");
    assert_eq!(body("a\n\nb").to_string(), "a\n\nb");
    for blank in ["", "   ", "\n\t \n"] {
        let err = CommentBody::parse(blank).unwrap_err();
        assert!(matches!(err, GitReviewError::Refused(_)), "{blank:?}");
        assert!(err.to_string().contains("empty"), "{err}");
    }
}

#[test]
fn a_comment_body_is_at_most_1_mib_of_bytes_once_trimmed() {
    assert!(CommentBody::parse(&"a".repeat(CommentBody::MAX_BYTES)).is_ok());
    let err = CommentBody::parse(&"a".repeat(CommentBody::MAX_BYTES + 1)).unwrap_err();
    assert!(err.to_string().contains("1024 KiB"), "{err}");
    // The limit is on what is kept, not on the padding around it.
    assert!(CommentBody::parse(&format!("  {}  \n", "a".repeat(CommentBody::MAX_BYTES))).is_ok());
    // Bytes, not characters: three-byte characters (349,525 * 3 = 1,048,575 <= 1 MiB).
    let fits_euros = CommentBody::MAX_BYTES / "€".len();
    assert!(CommentBody::parse(&"€".repeat(fits_euros)).is_ok());
    assert!(CommentBody::parse(&"€".repeat(fits_euros + 1)).is_err());
}

#[test]
fn a_suggestion_is_kept_as_written_and_may_be_empty() {
    assert_eq!(suggestion("  let x = 1;\n").as_str(), "  let x = 1;\n");
    let delete = suggestion("");
    assert!(delete.is_empty());
    assert!(!suggestion(" ").is_empty());
    assert_eq!(delete.to_string(), "");
}

#[test]
fn a_suggestion_is_at_most_1_mib_of_bytes() {
    assert!(Suggestion::parse(&"a".repeat(Suggestion::MAX_BYTES)).is_ok());
    let err = Suggestion::parse(&"a".repeat(Suggestion::MAX_BYTES + 1)).unwrap_err();
    assert!(err.to_string().contains("1024 KiB"), "{err}");
}

// ---- constructors ----------------------------------------------------------------------------------

#[test]
fn a_users_comment_is_posted_at_once_and_local() {
    let comment = Comment::by_user(
        cid("c1"),
        CommentKind::MustFix,
        body("fix this"),
        Some(suggestion("fixed")),
        42,
    );
    assert_eq!(comment.author, Author::User);
    assert_eq!(comment.kind, CommentKind::MustFix);
    assert_eq!(comment.status, CommentStatus::Posted);
    assert_eq!(comment.publish, PublishState::Local);
    assert_eq!(comment.suggestion, Some(suggestion("fixed")));
    assert_eq!(comment.created_at, 42);
    assert_eq!(comment.edited_at, None);
    assert_eq!(comment.sent_at, None);
    assert_eq!(comment.publish_error, None);
    assert_eq!(comment.forge_comment_id, None);
    assert_eq!(comment.conversation_id, None);
    assert_eq!(comment.message_id, None);
    assert!(!comment.is_draft());
}

#[test]
fn an_assistants_comment_is_a_draft_that_remembers_where_it_came_from() {
    let comment = draft("c2", 7);
    assert_eq!(comment.author, Author::Assistant);
    assert_eq!(comment.status, CommentStatus::Draft);
    assert!(comment.is_draft());
    assert_eq!(comment.publish, PublishState::Local);
    assert_eq!(comment.conversation_id.as_deref(), Some("conv-1"));
    assert_eq!(comment.message_id.as_deref(), Some("msg-1"));
    // The message may not be known yet.
    let unknown_message = Comment::draft_by_assistant(
        cid("c3"),
        CommentKind::Nit,
        body("nit"),
        None,
        "conv-2".to_owned(),
        None,
        8,
    );
    assert_eq!(unknown_message.message_id, None);
    assert_eq!(unknown_message.conversation_id.as_deref(), Some("conv-2"));
}

#[test]
fn a_comment_from_the_host_is_posted_published_and_has_its_id() {
    let comment = Comment::from_forge(cid("f1"), body("hi"), None, "77".to_owned(), 10, Some(20));
    assert_eq!(comment.author, Author::Forge);
    assert_eq!(comment.status, CommentStatus::Posted);
    assert_eq!(comment.publish, PublishState::Published);
    assert_eq!(comment.forge_comment_id.as_deref(), Some("77"));
    assert_eq!((comment.created_at, comment.edited_at), (10, Some(20)));
    assert_eq!(comment.kind, CommentKind::Comment);
    for made in [comment, by_user("c1", 1), draft("c2", 1)] {
        assert_eq!(made.validate(), Ok(()));
    }
}

#[test]
fn a_comment_that_contradicts_itself_does_not_validate() {
    let mut published_draft = draft("c1", 1);
    published_draft.publish = PublishState::Pending;
    assert!(published_draft.validate().is_err());

    let mut unpublished_forge = from_forge("f1", "1", 1);
    unpublished_forge.publish = PublishState::Local;
    assert!(unpublished_forge.validate().is_err());
    let mut forge_draft = from_forge("f1", "1", 1);
    forge_draft.status = CommentStatus::Draft;
    assert!(forge_draft.validate().is_err());

    let mut unidentified_forge = from_forge("f1", "1", 1);
    unidentified_forge.forge_comment_id = None;
    assert!(unidentified_forge.validate().is_err());

    let mut users_draft = by_user("c1", 1);
    users_draft.status = CommentStatus::Draft;
    assert!(
        users_draft.validate().is_err(),
        "the user's own comment is never a draft"
    );

    let mut failed_without_reason = by_user("c1", 1);
    failed_without_reason.publish = PublishState::Failed;
    assert!(failed_without_reason.validate().is_err());
    let mut reason_without_failure = by_user("c1", 1);
    reason_without_failure.publish_error = Some("boom".to_owned());
    assert!(reason_without_failure.validate().is_err());
    failed_without_reason.publish_error = Some("boom".to_owned());
    assert_eq!(failed_without_reason.validate(), Ok(()));
}

#[test]
fn only_a_comment_from_the_host_has_an_author_there() {
    let alice = ForgeAuthor::new("alice", None, None, None).unwrap();
    let imported = from_forge("f1", "9", 1)
        .with_forge_origin(alice.clone(), Some("https://host.example/c/9".to_owned()));
    assert_eq!(imported.forge_author.as_ref(), Some(&alice));
    assert_eq!(
        imported.forge_url.as_deref(),
        Some("https://host.example/c/9")
    );
    assert_eq!(imported.validate(), Ok(()));

    let mut impostor = by_user("c1", 1).with_forge_origin(alice, None);
    assert!(
        impostor.validate().is_err(),
        "the user's own comment is not someone else's"
    );
    impostor.forge_author = None;
    assert_eq!(impostor.validate(), Ok(()));
}

// ---- starting and validating a discussion ----------------------------------------------------------

#[test]
fn a_new_discussion_is_open_current_and_local_with_its_first_comment() {
    let discussion = discussion();
    assert_eq!(discussion.state, DiscussionState::Open);
    assert_eq!(discussion.anchor_status, AnchorStatus::Current);
    assert_eq!(discussion.origin, Origin::Local);
    assert_eq!(discussion.forge_thread_id, None);
    assert_eq!(discussion.forge_url, None);
    assert_eq!(ids(&discussion), ["c1"]);
    assert_eq!(discussion.validate(), Ok(()));
}

#[test]
fn a_new_discussion_takes_its_time_from_the_caller() {
    let discussion = discussion();
    assert_eq!(
        (discussion.created_at, discussion.updated_at),
        (1_000, 1_000)
    );
}

#[test]
fn the_assistant_can_open_a_discussion_with_a_draft() {
    let started = Discussion::start(
        DiscussionId::parse("d2").unwrap(),
        ReviewId::parse("r1").unwrap(),
        anchor(),
        draft("c1", 5),
        5,
    )
    .unwrap();
    assert_eq!(started.drafts().count(), 1);
}

#[test]
fn a_local_discussion_cannot_open_with_a_comment_from_the_host() {
    let err = Discussion::start(
        DiscussionId::parse("d2").unwrap(),
        ReviewId::parse("r1").unwrap(),
        anchor(),
        from_forge("f1", "1", 5),
        5,
    )
    .unwrap_err();
    assert!(matches!(err, GitReviewError::Refused(_)));
}

#[test]
fn a_discussion_needs_an_anchor_on_at_least_one_line() {
    let mut bad = anchor();
    bad.lines = LineSpan::new(2, 0).unwrap();
    bad.text.clear();
    let err = Discussion::start(
        DiscussionId::parse("d2").unwrap(),
        ReviewId::parse("r1").unwrap(),
        bad,
        by_user("c1", 5),
        5,
    )
    .unwrap_err();
    assert!(matches!(err, GitReviewError::InvalidAnchor(_)));
}

#[test]
fn validate_says_what_a_discussion_must_hold() {
    assert_eq!(discussion().validate(), Ok(()));
    assert_eq!(forge_discussion().validate(), Ok(()));

    let mut empty = discussion();
    empty.comments.clear();
    assert!(empty.validate().is_err());

    let mut twice = discussion();
    twice.comments.push(by_user("c1", 2));
    assert!(twice.validate().is_err());

    let mut no_thread = forge_discussion();
    no_thread.forge_thread_id = None;
    assert!(no_thread.validate().is_err());

    let mut forge_comment_in_local = discussion();
    forge_comment_in_local
        .comments
        .push(from_forge("f1", "1", 2));
    assert!(forge_comment_in_local.validate().is_err());

    let mut broken_comment = discussion();
    broken_comment.comments[0].publish = PublishState::Failed;
    assert!(broken_comment.validate().is_err());

    let mut broken_anchor = discussion();
    broken_anchor.anchor.text.pop();
    assert!(broken_anchor.validate().is_err());

    // A local discussion that has been published has its thread's id, and the
    // host's replies in it.
    let mut published = discussion();
    published.forge_thread_id = Some("PRT_2".to_owned());
    assert_eq!(published.validate(), Ok(()));
    published.comments.push(from_forge("f1", "1", 2));
    assert_eq!(published.validate(), Ok(()));
}

// ---- add_comment -----------------------------------------------------------------------------------------

#[test]
fn a_reply_is_added_last_and_bumps_the_discussion() {
    let mut discussion = discussion();
    discussion.add_comment(by_user("c2", 2_000), 2_000).unwrap();
    discussion.add_comment(draft("c3", 3_000), 3_000).unwrap();
    assert_eq!(ids(&discussion), ["c1", "c2", "c3"]);
    assert_eq!(discussion.updated_at, 3_000);
    assert_eq!(discussion.created_at, 1_000);
    assert_eq!(discussion.validate(), Ok(()));
}

#[test]
fn a_comment_is_refused_twice_and_the_discussion_stays_as_it_was() {
    let mut discussion = discussion();
    let before = discussion.clone();
    let err = discussion
        .add_comment(by_user("c1", 2_000), 2_000)
        .unwrap_err();
    assert!(matches!(err, GitReviewError::Refused(_)));
    assert_eq!(discussion, before);
}

#[test]
fn comments_from_the_host_are_never_added_by_hand() {
    for mut target in [discussion(), forge_discussion()] {
        let before = target.clone();
        assert!(target
            .add_comment(from_forge("f9", "5", 9_000), 9_000)
            .is_err());
        assert_eq!(target, before);
    }
}

#[test]
fn a_comment_that_contradicts_itself_is_not_added() {
    let mut discussion = discussion();
    let mut published_draft = draft("c2", 2);
    published_draft.publish = PublishState::Published;
    let before = discussion.clone();
    assert!(discussion.add_comment(published_draft, 2).is_err());
    assert_eq!(discussion, before);
}

#[test]
fn updated_at_never_moves_back_even_if_the_clock_does() {
    let mut discussion = discussion();
    discussion.add_comment(by_user("c2", 500), 500).unwrap();
    assert_eq!(discussion.updated_at, 1_000);
    discussion.add_comment(by_user("c3", 5_000), 5_000).unwrap();
    discussion.add_comment(by_user("c4", 4_000), 4_000).unwrap();
    assert_eq!(discussion.updated_at, 5_000);
}

#[test]
fn a_resolved_discussion_takes_replies_and_stays_resolved() {
    let mut discussion = discussion();
    discussion.resolve(1_500).unwrap();
    discussion.add_comment(by_user("c2", 2_000), 2_000).unwrap();
    assert_eq!(discussion.state, DiscussionState::Resolved);
}

#[test]
fn a_user_can_reply_in_a_thread_from_the_host() {
    let mut discussion = forge_discussion();
    discussion.add_comment(by_user("c1", 700), 700).unwrap();
    assert_eq!(ids(&discussion), ["f1", "f2", "c1"]);
    assert_eq!(discussion.validate(), Ok(()));
    assert_eq!(discussion.updated_at, 700);
}

// ---- edit_comment -------------------------------------------------------------------------------------------

#[test]
fn an_edit_changes_only_what_it_names_and_marks_the_comment_edited() {
    let mut discussion = discussion();
    discussion.add_comment(by_user("c2", 1_100), 1_100).unwrap();
    let other = find(&discussion, "c2").clone();
    discussion
        .edit_comment(&cid("c1"), Some(CommentKind::MustFix), None, None, 2_000)
        .unwrap();
    let edited = find(&discussion, "c1");
    assert_eq!(edited.kind, CommentKind::MustFix);
    assert_eq!(edited.body, body("looks wrong"));
    assert_eq!(edited.edited_at, Some(2_000));
    assert_eq!(edited.created_at, 1_000);
    assert_eq!(discussion.updated_at, 2_000);
    assert_eq!(find(&discussion, "c2"), &other);

    discussion
        .edit_comment(&cid("c1"), None, Some(body("really wrong")), None, 3_000)
        .unwrap();
    let edited = find(&discussion, "c1");
    assert_eq!(
        (edited.kind, edited.body.as_str()),
        (CommentKind::MustFix, "really wrong")
    );
    assert_eq!(edited.edited_at, Some(3_000));
}

#[test]
fn a_suggestion_can_be_set_emptied_or_taken_away() {
    let mut discussion = discussion();
    let id = cid("c1");
    // Absent leaves it alone.
    discussion
        .edit_comment(&id, None, None, None, 2_000)
        .unwrap();
    assert_eq!(find(&discussion, "c1").suggestion, None);
    // Some(Some(text)) sets it.
    discussion
        .edit_comment(&id, None, None, Some(Some(suggestion("fixed()"))), 2_000)
        .unwrap();
    assert_eq!(
        find(&discussion, "c1").suggestion,
        Some(suggestion("fixed()"))
    );
    // An empty suggestion is a suggestion: delete the lines.
    discussion
        .edit_comment(&id, None, None, Some(Some(suggestion(""))), 3_000)
        .unwrap();
    let kept = find(&discussion, "c1").suggestion.clone().unwrap();
    assert!(kept.is_empty());
    // Some(None) takes it away.
    discussion
        .edit_comment(&id, None, None, Some(None), 4_000)
        .unwrap();
    assert_eq!(find(&discussion, "c1").suggestion, None);
    assert_eq!(find(&discussion, "c1").edited_at, Some(4_000));
}

#[test]
fn an_edit_that_changes_nothing_leaves_the_comment_and_discussion_alone() {
    let mut discussion = discussion();
    let before = discussion.clone();
    let id = cid("c1");
    discussion
        .edit_comment(&id, None, None, None, 9_000)
        .unwrap();
    discussion
        .edit_comment(
            &id,
            Some(CommentKind::Comment),
            Some(body("looks wrong")),
            Some(None),
            9_000,
        )
        .unwrap();
    assert_eq!(discussion, before);
}

#[test]
fn an_assistants_draft_can_be_edited_and_stays_a_draft() {
    let mut discussion = discussion();
    discussion.add_comment(draft("c2", 1_100), 1_100).unwrap();
    discussion
        .edit_comment(&cid("c2"), None, Some(body("reworded")), None, 2_000)
        .unwrap();
    let edited = find(&discussion, "c2");
    assert!(edited.is_draft());
    assert_eq!(edited.body.as_str(), "reworded");
    assert_eq!(edited.edited_at, Some(2_000));
}

#[test]
fn an_accepted_assistant_comment_can_be_edited_like_the_users_own() {
    let mut discussion = discussion();
    discussion.add_comment(draft("c2", 1_100), 1_100).unwrap();
    discussion.accept(&cid("c2"), 1_200).unwrap();
    discussion
        .edit_comment(&cid("c2"), None, Some(body("mine now")), None, 2_000)
        .unwrap();
    assert_eq!(find(&discussion, "c2").body.as_str(), "mine now");
}

#[test]
fn a_comment_waiting_to_be_published_or_that_failed_can_still_be_edited() {
    let mut discussion = discussion();
    let id = cid("c1");
    discussion
        .set_publish(&id, PublishState::Pending, None, 1_100)
        .unwrap();
    discussion
        .edit_comment(&id, None, Some(body("before submit")), None, 1_200)
        .unwrap();
    discussion
        .set_publish(&id, PublishState::Failed, Some("422"), 1_300)
        .unwrap();
    discussion
        .edit_comment(&id, None, Some(body("fixed for retry")), None, 1_400)
        .unwrap();
    assert_eq!(find(&discussion, "c1").body.as_str(), "fixed for retry");
}

#[test]
fn a_published_comment_cannot_be_edited_here() {
    let mut discussion = discussion();
    let id = cid("c1");
    discussion
        .set_publish(&id, PublishState::Pending, None, 1_100)
        .unwrap();
    discussion
        .set_publish(&id, PublishState::Published, None, 1_200)
        .unwrap();
    let before = discussion.clone();
    let err = discussion
        .edit_comment(&id, None, Some(body("too late")), None, 2_000)
        .unwrap_err();
    assert!(matches!(err, GitReviewError::Refused(_)));
    assert!(err.to_string().contains("published"), "{err}");
    assert_eq!(discussion, before);
}

#[test]
fn the_hosts_comments_cannot_be_edited_even_by_an_edit_that_changes_nothing() {
    let mut discussion = forge_discussion();
    let before = discussion.clone();
    let err = discussion
        .edit_comment(&cid("f1"), None, Some(body("rewritten")), None, 900)
        .unwrap_err();
    assert!(err.to_string().contains("code host"), "{err}");
    assert!(discussion
        .edit_comment(&cid("f1"), None, None, None, 900)
        .is_err());
    assert_eq!(discussion, before);
}

#[test]
fn a_users_own_reply_in_a_thread_from_the_host_can_be_edited() {
    let mut discussion = forge_discussion();
    discussion.add_comment(by_user("c1", 700), 700).unwrap();
    discussion
        .edit_comment(&cid("c1"), None, Some(body("edited reply")), None, 800)
        .unwrap();
    assert_eq!(find(&discussion, "c1").body.as_str(), "edited reply");
}

#[test]
fn editing_a_comment_that_is_not_there_names_it() {
    let mut discussion = discussion();
    let err = discussion
        .edit_comment(&cid("nope"), None, Some(body("x")), None, 2_000)
        .unwrap_err();
    assert_eq!(
        err,
        GitReviewError::UnknownValue {
            kind: "comment",
            value: "nope".to_owned()
        }
    );
}

// ---- remove_comment -----------------------------------------------------------------------------------------

#[test]
fn removing_a_comment_returns_it_and_the_discussion_goes_on() {
    let mut discussion = discussion();
    discussion.add_comment(by_user("c2", 1_100), 1_100).unwrap();
    discussion.add_comment(by_user("c3", 1_200), 1_200).unwrap();
    let removed = discussion.remove_comment(&cid("c2"), 2_000).unwrap();
    assert!(matches!(&removed, Removed::Comment(comment) if comment.id == cid("c2")));
    assert_eq!(ids(&discussion), ["c1", "c3"]);
    assert_eq!(discussion.updated_at, 2_000);
    assert_eq!(discussion.validate(), Ok(()));
}

#[test]
fn the_first_comment_can_go_while_replies_remain() {
    let mut discussion = discussion();
    discussion.add_comment(by_user("c2", 1_100), 1_100).unwrap();
    let removed = discussion.remove_comment(&cid("c1"), 2_000).unwrap();
    assert!(matches!(removed, Removed::Comment(_)));
    assert_eq!(ids(&discussion), ["c2"]);
}

#[test]
fn removing_the_last_comment_removes_the_discussion_and_leaves_it_untouched() {
    let mut discussion = discussion();
    let before = discussion.clone();
    let removed = discussion.remove_comment(&cid("c1"), 2_000).unwrap();
    assert_eq!(
        removed,
        Removed::Discussion(DiscussionId::parse("d1").unwrap())
    );
    // The discussion keeps its invariant: still one comment.
    assert_eq!(discussion, before);
}

#[test]
fn a_draft_can_be_deleted_like_any_unpublished_comment() {
    let mut discussion = discussion();
    discussion.add_comment(draft("c2", 1_100), 1_100).unwrap();
    assert!(matches!(
        discussion.remove_comment(&cid("c2"), 2_000).unwrap(),
        Removed::Comment(_)
    ));
}

#[test]
fn a_comment_published_to_the_host_or_written_there_is_not_deleted_here() {
    let mut discussion = discussion();
    discussion.add_comment(by_user("c2", 1_100), 1_100).unwrap();
    let id = cid("c2");
    discussion
        .set_publish(&id, PublishState::Pending, None, 1_200)
        .unwrap();
    discussion
        .set_publish(&id, PublishState::Published, None, 1_300)
        .unwrap();
    let before = discussion.clone();
    assert!(discussion.remove_comment(&id, 2_000).is_err());
    assert_eq!(discussion, before);

    let mut from_host = forge_discussion();
    let before = from_host.clone();
    assert!(from_host.remove_comment(&cid("f1"), 900).is_err());
    assert_eq!(from_host, before);
    // Even the last one: it is refused, not "the discussion goes".
    let mut alone = forge_discussion();
    alone.comments.pop();
    assert!(alone.remove_comment(&cid("f1"), 900).is_err());
}

#[test]
fn a_reply_to_a_thread_from_the_host_can_be_deleted_and_the_thread_stays() {
    let mut discussion = forge_discussion();
    discussion.add_comment(by_user("c1", 700), 700).unwrap();
    assert!(matches!(
        discussion.remove_comment(&cid("c1"), 800).unwrap(),
        Removed::Comment(_)
    ));
    assert_eq!(ids(&discussion), ["f1", "f2"]);
}

#[test]
fn removing_a_comment_that_is_not_there_is_an_error_even_for_the_last_one() {
    let mut discussion = discussion();
    assert!(discussion.remove_comment(&cid("nope"), 2_000).is_err());
    assert_eq!(ids(&discussion), ["c1"]);
}

// ---- accept and dismiss --------------------------------------------------------------------------------------

#[test]
fn accepting_a_draft_makes_it_posted_and_keeps_where_it_came_from() {
    let mut discussion = discussion();
    discussion.add_comment(draft("c2", 1_100), 1_100).unwrap();
    discussion.accept(&cid("c2"), 2_000).unwrap();
    let accepted = find(&discussion, "c2");
    assert_eq!(accepted.status, CommentStatus::Posted);
    assert_eq!(accepted.author, Author::Assistant);
    assert_eq!(accepted.conversation_id.as_deref(), Some("conv-1"));
    assert_eq!(discussion.updated_at, 2_000);
    assert_eq!(discussion.drafts().count(), 0);
}

#[test]
fn only_a_draft_can_be_accepted() {
    let mut discussion = discussion();
    let before = discussion.clone();
    let err = discussion.accept(&cid("c1"), 2_000).unwrap_err();
    assert_eq!(err, transition("posted", "accepted"));
    assert_eq!(
        err.to_string(),
        "A comment can't go from posted to accepted"
    );
    assert_eq!(discussion, before);

    let mut from_host = forge_discussion();
    assert_eq!(
        from_host.accept(&cid("f1"), 900).unwrap_err(),
        transition("posted", "accepted")
    );
    assert!(discussion.accept(&cid("nope"), 2_000).is_err());
}

#[test]
fn dismissing_a_draft_removes_it() {
    let mut discussion = discussion();
    discussion.add_comment(draft("c2", 1_100), 1_100).unwrap();
    let removed = discussion.dismiss(&cid("c2"), 2_000).unwrap();
    assert!(matches!(&removed, Removed::Comment(c) if c.id == cid("c2")));
    assert_eq!(ids(&discussion), ["c1"]);
    assert_eq!(discussion.updated_at, 2_000);
}

#[test]
fn dismissing_the_only_comment_removes_the_discussion() {
    let mut discussion = Discussion::start(
        DiscussionId::parse("d2").unwrap(),
        ReviewId::parse("r1").unwrap(),
        anchor(),
        draft("c1", 5),
        5,
    )
    .unwrap();
    assert_eq!(
        discussion.dismiss(&cid("c1"), 9).unwrap(),
        Removed::Discussion(DiscussionId::parse("d2").unwrap())
    );
}

#[test]
fn only_drafts_are_dismissed_a_posted_comment_is_deleted_instead() {
    let mut discussion = discussion();
    discussion.add_comment(by_user("c2", 1_100), 1_100).unwrap();
    let before = discussion.clone();
    assert_eq!(
        discussion.dismiss(&cid("c2"), 2_000).unwrap_err(),
        transition("posted", "dismissed")
    );
    assert_eq!(discussion, before);
    assert!(discussion.dismiss(&cid("nope"), 2_000).is_err());
}

// ---- resolve and reopen ------------------------------------------------------------------------------------------

#[test]
fn resolving_and_reopening_change_the_state_and_bump_the_discussion() {
    let mut discussion = discussion();
    discussion.resolve(2_000).unwrap();
    assert_eq!(discussion.state, DiscussionState::Resolved);
    assert_eq!(discussion.updated_at, 2_000);
    discussion.reopen(3_000).unwrap();
    assert_eq!(discussion.state, DiscussionState::Open);
    assert_eq!(discussion.updated_at, 3_000);
}

#[test]
fn doing_either_twice_is_not_an_error_and_changes_nothing_the_second_time() {
    let mut discussion = discussion();
    discussion.reopen(2_000).unwrap();
    assert_eq!(discussion.updated_at, 1_000);
    discussion.resolve(3_000).unwrap();
    discussion.resolve(4_000).unwrap();
    assert_eq!(discussion.updated_at, 3_000);
    assert_eq!(discussion.state, DiscussionState::Resolved);
}

#[test]
fn resolving_leaves_the_comments_alone() {
    let mut discussion = discussion();
    discussion.add_comment(draft("c2", 1_100), 1_100).unwrap();
    let comments = discussion.comments.clone();
    discussion.resolve(2_000).unwrap();
    assert_eq!(discussion.comments, comments);
}

// ---- publishing --------------------------------------------------------------------------------------------------------

/// A user's posted comment in each publish state.
fn posted_in(state: PublishState) -> Discussion {
    let mut discussion = discussion();
    let comment = &mut discussion.comments[0];
    comment.publish = state;
    if state == PublishState::Failed {
        comment.publish_error = Some("earlier failure".to_owned());
    }
    discussion
}

#[test]
fn the_publish_states_move_exactly_as_the_design_says() {
    use PublishState::{Failed, Local, Pending, Published};
    let allowed = [
        (Local, Pending),
        (Pending, Local),
        (Pending, Published),
        (Pending, Failed),
        (Failed, Pending),
    ];
    for from in PublishState::ALL {
        for to in PublishState::ALL {
            let mut discussion = posted_in(*from);
            let before = discussion.clone();
            let result = discussion.set_publish(&cid("c1"), *to, Some("boom"), 2_000);
            if allowed.contains(&(*from, *to)) {
                assert_eq!(result, Ok(()), "{from:?} -> {to:?}");
                assert_eq!(find(&discussion, "c1").publish, *to);
                assert_eq!(discussion.updated_at, 2_000);
                assert_eq!(discussion.validate(), Ok(()), "{from:?} -> {to:?}");
            } else {
                assert_eq!(
                    result,
                    Err(transition(from.as_str(), to.as_str())),
                    "{from:?} -> {to:?}"
                );
                assert_eq!(discussion, before, "a refusal changes nothing");
            }
            assert_eq!(from.can_become(*to), allowed.contains(&(*from, *to)));
        }
    }
}

#[test]
fn published_is_final_and_staying_put_is_not_a_move() {
    for to in PublishState::ALL {
        assert!(!PublishState::Published.can_become(*to), "{to:?}");
    }
    for state in PublishState::ALL {
        assert!(!state.can_become(*state), "{state:?}");
    }
}

#[test]
fn a_draft_must_be_accepted_before_it_can_be_pending() {
    let mut discussion = discussion();
    discussion.add_comment(draft("c2", 1_100), 1_100).unwrap();
    let before = discussion.clone();
    let err = discussion
        .set_publish(&cid("c2"), PublishState::Pending, None, 2_000)
        .unwrap_err();
    assert_eq!(err, transition("draft", "pending"));
    assert_eq!(
        err.to_string(),
        "A draft must be accepted before it can be pending"
    );
    assert_eq!(discussion, before);

    // And it can go nowhere else either.
    for to in PublishState::ALL {
        assert!(matches!(
            discussion.set_publish(&cid("c2"), *to, Some("x"), 2_000),
            Err(GitReviewError::InvalidTransition { .. })
        ));
    }
    // Once accepted, it can.
    discussion.accept(&cid("c2"), 2_100).unwrap();
    discussion
        .set_publish(&cid("c2"), PublishState::Pending, None, 2_200)
        .unwrap();
    discussion
        .set_publish(&cid("c2"), PublishState::Published, None, 2_300)
        .unwrap();
}

#[test]
fn a_comment_from_the_host_cannot_be_published() {
    let mut discussion = forge_discussion();
    let before = discussion.clone();
    for to in PublishState::ALL {
        assert_eq!(
            discussion.set_publish(&cid("f1"), *to, None, 900),
            Err(transition("published", to.as_str()))
        );
    }
    assert_eq!(discussion, before);
}

#[test]
fn a_users_reply_in_a_thread_from_the_host_can_be_published() {
    let mut discussion = forge_discussion();
    discussion.add_comment(by_user("c1", 700), 700).unwrap();
    discussion
        .set_publish(&cid("c1"), PublishState::Pending, None, 800)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish, PublishState::Pending);
}

#[test]
fn a_failure_keeps_its_reason_and_leaving_failed_clears_it() {
    let mut discussion = discussion();
    let id = cid("c1");
    discussion
        .set_publish(&id, PublishState::Pending, None, 2_000)
        .unwrap();
    discussion
        .set_publish(
            &id,
            PublishState::Failed,
            Some("  422: line not in the diff \n"),
            2_100,
        )
        .unwrap();
    let failed = find(&discussion, "c1");
    assert_eq!(failed.publish, PublishState::Failed);
    assert_eq!(
        failed.publish_error.as_deref(),
        Some("422: line not in the diff")
    );
    // Retry.
    discussion
        .set_publish(&id, PublishState::Pending, None, 2_200)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish_error, None);
    discussion
        .set_publish(&id, PublishState::Published, None, 2_300)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish_error, None);
}

#[test]
fn a_failure_without_a_reason_gets_a_plain_one() {
    for reason in [None, Some(""), Some("   ")] {
        let mut discussion = posted_in(PublishState::Pending);
        discussion
            .set_publish(&cid("c1"), PublishState::Failed, reason, 2_000)
            .unwrap();
        let kept = find(&discussion, "c1").publish_error.clone().unwrap();
        assert!(!kept.is_empty());
        assert_eq!(discussion.validate(), Ok(()));
    }
}

#[test]
fn a_reason_is_kept_only_for_a_failure() {
    let mut discussion = discussion();
    let id = cid("c1");
    discussion
        .set_publish(&id, PublishState::Pending, Some("ignored"), 2_000)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish_error, None);
    discussion
        .set_publish(&id, PublishState::Local, Some("ignored"), 2_100)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish_error, None);
}

#[test]
fn publishing_an_unknown_comment_is_an_error() {
    let mut discussion = discussion();
    assert!(discussion
        .set_publish(&cid("nope"), PublishState::Pending, None, 2_000)
        .is_err());
}

#[test]
fn the_hosts_id_is_kept_as_soon_as_it_is_known_and_can_be_corrected() {
    let mut discussion = discussion();
    let id = cid("c1");
    discussion
        .set_publish(&id, PublishState::Pending, None, 2_000)
        .unwrap();
    discussion
        .set_forge_comment_id(&id, "draft-note-5".to_owned(), 2_100)
        .unwrap();
    assert_eq!(
        find(&discussion, "c1").forge_comment_id.as_deref(),
        Some("draft-note-5")
    );
    assert_eq!(discussion.updated_at, 2_100);
    // The same id again is no change.
    discussion
        .set_forge_comment_id(&id, "draft-note-5".to_owned(), 9_000)
        .unwrap();
    assert_eq!(discussion.updated_at, 2_100);
    // GitLab's draft note id gives way to the published note's.
    discussion
        .set_forge_comment_id(&id, "note-77".to_owned(), 2_200)
        .unwrap();
    assert_eq!(
        find(&discussion, "c1").forge_comment_id.as_deref(),
        Some("note-77")
    );
}

#[test]
fn a_draft_or_a_comment_from_the_host_takes_no_id_of_the_hosts() {
    let mut discussion = discussion();
    discussion.add_comment(draft("c2", 1_100), 1_100).unwrap();
    assert!(discussion
        .set_forge_comment_id(&cid("c2"), "1".to_owned(), 2_000)
        .is_err());
    let mut from_host = forge_discussion();
    assert!(from_host
        .set_forge_comment_id(&cid("f1"), "1".to_owned(), 900)
        .is_err());
    assert!(discussion
        .set_forge_comment_id(&cid("nope"), "1".to_owned(), 2_000)
        .is_err());
}

#[test]
fn a_comment_gets_to_published_or_failed_by_way_of_pending() {
    let mut discussion = discussion();
    let id = cid("c1");
    discussion
        .publish_via(&id, PublishState::Failed, Some("line gone"), 2_000)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish, PublishState::Failed);
    assert_eq!(
        find(&discussion, "c1").publish_error.as_deref(),
        Some("line gone")
    );
    discussion
        .publish_via(&id, PublishState::Published, None, 2_100)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish, PublishState::Published);
    assert_eq!(find(&discussion, "c1").publish_error, None);
    // Published is final, by whatever way.
    assert!(discussion
        .publish_via(&id, PublishState::Local, None, 2_200)
        .is_err());
    assert!(discussion
        .publish_via(&id, PublishState::Failed, None, 2_200)
        .is_err());
    assert_eq!(find(&discussion, "c1").publish, PublishState::Published);
    // Already there is no move.
    discussion
        .publish_via(&id, PublishState::Published, None, 2_300)
        .unwrap();
    assert_eq!(discussion.updated_at, 2_100);
}

#[test]
fn a_failed_comment_can_be_kept_local_and_a_draft_cannot_go_anywhere() {
    let mut discussion = discussion();
    discussion
        .publish_via(&cid("c1"), PublishState::Failed, None, 2_000)
        .unwrap();
    discussion
        .publish_via(&cid("c1"), PublishState::Local, None, 2_100)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish, PublishState::Local);
    assert_eq!(find(&discussion, "c1").publish_error, None);
    discussion.add_comment(draft("c2", 2_200), 2_200).unwrap();
    assert!(discussion
        .publish_via(&cid("c2"), PublishState::Pending, None, 2_300)
        .is_err());
    assert_eq!(find(&discussion, "c2").publish, PublishState::Local);
}

#[test]
fn a_comment_the_host_holds_a_copy_of_cannot_be_changed_here() {
    let mut discussion = discussion();
    let id = cid("c1");
    discussion
        .set_publish(&id, PublishState::Pending, None, 2_000)
        .unwrap();
    discussion
        .edit_comment(&id, None, Some(body("before the id")), None, 2_050)
        .unwrap();
    discussion
        .set_forge_comment_id(&id, "draft-note-5".to_owned(), 2_100)
        .unwrap();
    assert!(discussion
        .edit_comment(&id, None, Some(body("after")), None, 2_200)
        .is_err());
    assert!(discussion.remove_comment(&id, 2_200).is_err());
    assert_eq!(find(&discussion, "c1").body, body("before the id"));
    // Nor taken out of the review: the host's copy would be published with it.
    assert!(discussion
        .publish_via(&id, PublishState::Local, None, 2_300)
        .is_err());
    assert_eq!(find(&discussion, "c1").publish, PublishState::Pending);
}

#[test]
fn a_comment_that_fails_again_takes_the_new_reason() {
    let mut discussion = discussion();
    let id = cid("c1");
    discussion
        .publish_via(&id, PublishState::Failed, Some("line gone"), 2_000)
        .unwrap();
    discussion
        .publish_via(&id, PublishState::Failed, Some("host is down"), 2_100)
        .unwrap();
    assert_eq!(find(&discussion, "c1").publish, PublishState::Failed);
    assert_eq!(
        find(&discussion, "c1").publish_error.as_deref(),
        Some("host is down")
    );
    assert_eq!(discussion.validate(), Ok(()));
}

#[test]
fn a_discussion_started_here_becomes_the_hosts_thread_once_the_host_has_its_first_comment() {
    let mut discussion = discussion();
    assert_eq!(discussion.origin, Origin::Local);
    discussion
        .adopt_thread(
            "T9".to_owned(),
            Some("https://host.example/t/9".to_owned()),
            2_000,
        )
        .unwrap();
    assert_eq!(discussion.origin, Origin::Forge);
    assert_eq!(discussion.forge_thread_id.as_deref(), Some("T9"));
    assert_eq!(
        discussion.forge_url.as_deref(),
        Some("https://host.example/t/9")
    );
    assert_eq!(discussion.updated_at, 2_000);
    assert_eq!(discussion.validate(), Ok(()));
    assert!(
        discussion
            .adopt_thread("T10".to_owned(), None, 3_000)
            .is_err(),
        "a thread is adopted once"
    );
    assert_eq!(discussion.forge_thread_id.as_deref(), Some("T9"));
    let mut from_host = forge_discussion();
    assert!(from_host
        .adopt_thread("T1".to_owned(), None, 3_000)
        .is_err());
}

// ---- sending, drafts and unsent ---------------------------------------------------------------------------------------------

/// `c1` posted (sent), `c2` posted, `c3` draft, `c4` accepted assistant.
fn mixed() -> Discussion {
    let mut discussion = discussion();
    discussion.add_comment(by_user("c2", 1_100), 1_100).unwrap();
    discussion.add_comment(draft("c3", 1_200), 1_200).unwrap();
    discussion.add_comment(draft("c4", 1_300), 1_300).unwrap();
    discussion.accept(&cid("c4"), 1_400).unwrap();
    discussion.mark_sent(&[cid("c1")], 1_500).unwrap();
    discussion
}

fn names<'d>(comments: impl Iterator<Item = &'d Comment>) -> Vec<&'d str> {
    comments.map(|c| c.id.as_str()).collect()
}

#[test]
fn drafts_are_the_assistants_comments_the_user_has_not_accepted() {
    assert_eq!(names(mixed().drafts()), ["c3"]);
}

#[test]
fn unsent_is_what_is_posted_and_has_not_gone_in_a_handoff() {
    let discussion = mixed();
    // c1 was sent; c3 is a draft.
    assert_eq!(names(discussion.unsent()), ["c2", "c4"]);
}

#[test]
fn unsent_leaves_out_the_hosts_comments_but_keeps_a_users_reply_to_them() {
    let mut discussion = forge_discussion();
    assert_eq!(discussion.unsent().count(), 0);
    discussion.add_comment(by_user("c1", 700), 700).unwrap();
    assert_eq!(names(discussion.unsent()), ["c1"]);
}

#[test]
fn marking_sent_records_when_and_takes_the_comment_out_of_unsent() {
    let mut discussion = mixed();
    let marked = discussion
        .mark_sent(&[cid("c2"), cid("c4")], 2_000)
        .unwrap();
    assert_eq!(marked, 2);
    assert_eq!(find(&discussion, "c2").sent_at, Some(2_000));
    assert_eq!(find(&discussion, "c4").sent_at, Some(2_000));
    assert_eq!(discussion.unsent().count(), 0);
    // Included in a later handoff again: the last time wins.
    discussion.mark_sent(&[cid("c2")], 3_000).unwrap();
    assert_eq!(find(&discussion, "c2").sent_at, Some(3_000));
    assert_eq!(find(&discussion, "c4").sent_at, Some(2_000));
}

#[test]
fn being_sent_is_not_a_change_to_the_conversation() {
    let mut discussion = mixed();
    let updated = discussion.updated_at;
    discussion
        .mark_sent(&[cid("c2")], updated + 10_000)
        .unwrap();
    assert_eq!(discussion.updated_at, updated);
}

#[test]
fn ids_from_other_discussions_are_left_alone_and_not_counted() {
    let mut discussion = mixed();
    let before = discussion.clone();
    let marked = discussion
        .mark_sent(&[cid("elsewhere-1"), cid("elsewhere-2")], 2_000)
        .unwrap();
    assert_eq!(marked, 0);
    assert_eq!(discussion, before);
    assert_eq!(discussion.mark_sent(&[], 2_000), Ok(0));
    let marked = discussion
        .mark_sent(&[cid("elsewhere-1"), cid("c2")], 2_000)
        .unwrap();
    assert_eq!(marked, 1);
}

#[test]
fn a_draft_cannot_be_marked_sent_and_then_nothing_is() {
    let mut discussion = mixed();
    let before = discussion.clone();
    let err = discussion
        .mark_sent(&[cid("c2"), cid("c3")], 2_000)
        .unwrap_err();
    assert_eq!(err, transition("draft", "sent"));
    assert_eq!(discussion, before, "c2 was not marked either");
}

#[test]
fn the_hosts_comments_can_be_marked_sent_for_a_handoff_of_everything() {
    let mut discussion = forge_discussion();
    assert_eq!(discussion.mark_sent(&[cid("f1"), cid("f2")], 2_000), Ok(2));
    assert_eq!(find(&discussion, "f1").sent_at, Some(2_000));
}

// ---- properties --------------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Op {
    AddUser,
    AddDraft,
    AddFromHost,
    Accept(usize),
    Dismiss(usize),
    Remove(usize),
    Edit(usize),
    Publish(usize, usize),
    ForgeId(usize),
    Sent(usize),
    Resolve,
    Reopen,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        Just(Op::AddUser),
        Just(Op::AddDraft),
        Just(Op::AddFromHost),
        any::<usize>().prop_map(Op::Accept),
        any::<usize>().prop_map(Op::Dismiss),
        any::<usize>().prop_map(Op::Remove),
        any::<usize>().prop_map(Op::Edit),
        (any::<usize>(), 0usize..4).prop_map(|(i, to)| Op::Publish(i, to)),
        any::<usize>().prop_map(Op::ForgeId),
        any::<usize>().prop_map(Op::Sent),
        Just(Op::Resolve),
        Just(Op::Reopen),
    ]
}

/// Whether the discussion was removed (its last comment went).
fn run(
    op: &Op,
    discussion: &mut Discussion,
    next: &mut u32,
    now: i64,
) -> Result<bool, GitReviewError> {
    let pick = |discussion: &Discussion, i: usize| {
        discussion.comments[i % discussion.comments.len()]
            .id
            .clone()
    };
    *next += 1;
    let fresh = cid(&format!("n{next}"));
    match op {
        Op::AddUser => discussion.add_comment(
            Comment::by_user(fresh, CommentKind::Nit, body("reply"), None, now),
            now,
        )?,
        Op::AddDraft => discussion.add_comment(
            Comment::draft_by_assistant(
                fresh,
                CommentKind::Question,
                body("draft"),
                None,
                "conv".to_owned(),
                None,
                now,
            ),
            now,
        )?,
        Op::AddFromHost => discussion.add_comment(
            Comment::from_forge(fresh, body("host"), None, "1".to_owned(), now, None),
            now,
        )?,
        Op::Accept(i) => {
            let id = pick(discussion, *i);
            discussion.accept(&id, now)?;
        }
        Op::Dismiss(i) => {
            let id = pick(discussion, *i);
            return Ok(matches!(
                discussion.dismiss(&id, now)?,
                Removed::Discussion(_)
            ));
        }
        Op::Remove(i) => {
            let id = pick(discussion, *i);
            return Ok(matches!(
                discussion.remove_comment(&id, now)?,
                Removed::Discussion(_)
            ));
        }
        Op::Edit(i) => {
            let id = pick(discussion, *i);
            discussion.edit_comment(
                &id,
                Some(CommentKind::MustFix),
                Some(body("edited")),
                Some(None),
                now,
            )?;
        }
        Op::Publish(i, to) => {
            let id = pick(discussion, *i);
            discussion.set_publish(&id, PublishState::ALL[*to], Some("boom"), now)?;
        }
        Op::ForgeId(i) => {
            let id = pick(discussion, *i);
            discussion.set_forge_comment_id(&id, "77".to_owned(), now)?;
        }
        Op::Sent(i) => {
            let id = pick(discussion, *i);
            discussion.mark_sent(&[id], now)?;
        }
        Op::Resolve => discussion.resolve(now)?,
        Op::Reopen => discussion.reopen(now)?,
    }
    Ok(false)
}

proptest! {
    /// Whatever is done to a discussion, in whatever order, it stays valid:
    /// at least one comment, no comment twice, no draft published, the
    /// publishing error where publishing failed. A refused operation changes
    /// nothing, and `updated_at` never goes back.
    #[test]
    fn a_discussion_stays_valid_whatever_is_done_to_it(
        from_host in any::<bool>(),
        steps in prop::collection::vec((op(), 0i64..10_000), 0..40),
    ) {
        let mut discussion = if from_host { forge_discussion() } else { discussion() };
        let mut next = 0;
        for (op, now) in steps {
            let before = discussion.clone();
            match run(&op, &mut discussion, &mut next, now) {
                Err(_) => prop_assert_eq!(&discussion, &before),
                Ok(true) => {
                    // The discussion goes; it is as it was.
                    prop_assert_eq!(&discussion, &before);
                    break;
                }
                Ok(false) => {
                    prop_assert_eq!(discussion.validate(), Ok(()));
                    prop_assert!(discussion.updated_at >= before.updated_at);
                    prop_assert_eq!(discussion.created_at, before.created_at);
                    prop_assert!(!discussion.comments.is_empty());
                }
            }
            // Comments from the host are never changed here (a handoff may
            // note that it carried them, which is not a change to them).
            let as_hosted = |comment: &Comment| Comment { sent_at: None, ..comment.clone() };
            for host_comment in before.comments.iter().filter(|c| c.author == Author::Forge) {
                prop_assert_eq!(
                    discussion.comment(&host_comment.id).map(as_hosted),
                    Some(as_hosted(host_comment))
                );
            }
        }
    }
}
