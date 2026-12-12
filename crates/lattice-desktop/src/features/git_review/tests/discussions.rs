//! Discussions: starting one on lines, replying, editing, resolving, deleting,
//! the assistant's drafts and how they are accepted or dismissed, the counts the
//! page shows after every write, and what is announced.

use super::support::{all_files, file, ids, Harness};
use super::watcher::RecordedEvents;
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::repository;
use lattice_core::application::contracts::git_review::{
    AnchorDto, AnchorStatusDto, AuthorDto, CommentKindDto, CommentStatusDto, DiscussionDto,
    DiscussionStateDto, GitReviewDto, ReviewChangedDto, SideDto,
};
use lattice_core::domain::git_review::anchor::capture;
use lattice_core::domain::git_review::{
    Comment, CommentBody, CommentId, CommentKind, CommitId, ComparisonSpec, Discussion,
    DiscussionId, DiscussionState, LineSpan, RepoPath, ReviewId, Side, SnapshotId, Suggestion,
};
use lattice_core::shared::AppError;
use std::sync::Arc;

const A_BASE: &str = "one\ntwo\nthree\nfour\nfive\n";
const A_HEAD: &str = "one\nTWO\nthree\nfour\nfive\nsix\n";

fn rev(text: &str) -> lattice_core::domain::git_review::RevSpec {
    lattice_core::domain::git_review::RevSpec::parse(text).unwrap()
}

fn body(text: &str) -> CommentBody {
    CommentBody::parse(text).unwrap()
}

fn comment_id(discussion: &DiscussionDto, at: usize) -> CommentId {
    CommentId::parse(&discussion.comments[at].id).unwrap()
}

fn discussion_id(discussion: &DiscussionDto) -> DiscussionId {
    DiscussionId::parse(&discussion.id).unwrap()
}

fn message(error: AppError) -> String {
    match error {
        AppError::InvalidInput(message)
        | AppError::InvalidState(message)
        | AppError::NotFound(message)
        | AppError::Conflict(message) => message,
        other => panic!("not a refusal: {other:?}"),
    }
}

/// A review of `feat` against `main`: a.rs changed, new.rs added, old.rs
/// deleted.
struct Scene {
    h: Harness,
    /// The commit `feat` is at in the first round.
    feat: CommitId,
    review: GitReviewDto,
    review_id: ReviewId,
    round: SnapshotId,
    events: Arc<RecordedEvents>,
}

impl Scene {
    async fn new() -> Self {
        let h = Harness::new().await;
        let base = h
            .repo
            .add_commit(None, &[("a.rs", A_BASE), ("old.rs", "o1\no2\n")]);
        let feat = h
            .repo
            .add_commit(Some(&base), &[("a.rs", A_HEAD), ("new.rs", "n1\nn2\n")]);
        h.repo.set_branch("main", &base);
        h.repo.set_branch("feat", &feat);
        let review = h
            .service
            .create(
                &h.root,
                ComparisonSpec::Branch {
                    head: rev("feat"),
                    base: None,
                },
                None,
            )
            .await
            .unwrap();
        let (review_id, round) = ids(&review);
        let events = Arc::new(RecordedEvents::default());
        h.service.set_events(events.clone());
        sqlx::query("INSERT INTO conversations (id, title) VALUES ('chat-1', 'A chat')")
            .execute(&h.pool)
            .await
            .unwrap();
        Self {
            h,
            feat,
            review,
            review_id,
            round,
            events,
        }
    }

    fn anchor(&self, side: SideDto, path: &str, start: u32, count: u32) -> AnchorDto {
        AnchorDto {
            snapshot_id: self.round.as_str().to_owned(),
            side,
            path: path.to_owned(),
            start_line: start,
            line_count: count,
        }
    }

    /// The user starts a discussion on head lines `start ..` of `path`.
    async fn say(&self, path: &str, start: u32, count: u32, text: &str) -> DiscussionDto {
        self.h
            .service
            .add_discussion(
                &self.review_id,
                self.anchor(SideDto::Head, path, start, count),
                CommentKind::Comment,
                body(text),
                None,
                Writer::User,
            )
            .await
            .unwrap()
    }

    /// The assistant drafts a discussion on head lines of `path`.
    async fn draft(&self, path: &str, start: u32, count: u32, text: &str) -> DiscussionDto {
        self.h
            .service
            .add_discussion(
                &self.review_id,
                self.anchor(SideDto::Head, path, start, count),
                CommentKind::Question,
                body(text),
                None,
                assistant(),
            )
            .await
            .unwrap()
    }

    async fn reply(&self, discussion: &DiscussionDto, text: &str, writer: Writer) -> DiscussionDto {
        self.h
            .service
            .add_comment(
                &discussion_id(discussion),
                CommentKind::Comment,
                body(text),
                None,
                writer,
            )
            .await
            .unwrap()
    }

    async fn review_now(&self) -> GitReviewDto {
        self.h.service.get(&self.review_id).await.unwrap()
    }

    /// What the page's counts say: open discussions, drafts, unsent comments.
    async fn tally(&self) -> (u32, u32, u32) {
        let review = self.review_now().await;
        (
            review.open_discussions,
            review.draft_comments,
            review.unsent_comments,
        )
    }

    /// Open discussions in `path`, as the file list shows them.
    async fn open_in(&self, path: &str) -> u32 {
        let list = all_files(&self.h, &self.review).await;
        file(&list, path).open_discussions
    }
}

fn assistant() -> Writer {
    Writer::Assistant {
        conversation_id: "chat-1".to_owned(),
        message_id: Some("m-1".to_owned()),
    }
}

#[tokio::test]
async fn a_discussion_is_anchored_to_the_lines_as_the_round_has_them() {
    let s = Scene::new().await;

    let started =
        s.h.service
            .add_discussion(
                &s.review_id,
                s.anchor(SideDto::Head, "a.rs", 2, 2),
                CommentKind::MustFix,
                body("  Why upper case?  "),
                Some(Suggestion::parse("two\nthree").unwrap()),
                Writer::User,
            )
            .await
            .unwrap();

    assert_eq!(started.anchor, s.anchor(SideDto::Head, "a.rs", 2, 2));
    assert_eq!(started.quoted, vec!["TWO", "three"]);
    assert_eq!(started.anchor_status, AnchorStatusDto::Current);
    assert_eq!(started.state, DiscussionStateDto::Open);
    assert_eq!(started.comments.len(), 1);
    let first = &started.comments[0];
    assert_eq!(first.author, AuthorDto::User);
    assert_eq!(first.kind, CommentKindDto::MustFix);
    assert_eq!(first.status, CommentStatusDto::Posted);
    assert_eq!(first.body, "Why upper case?", "the body is trimmed");
    assert_eq!(first.suggestion.as_deref(), Some("two\nthree"));
    assert_eq!(first.conversation_id, None);
    assert_eq!(first.sent_at, None);
    let listed = s.h.service.discussions(&s.review_id, None).await.unwrap();
    assert_eq!(
        listed,
        vec![started.clone()],
        "what is stored reads back the same"
    );
    assert_eq!(
        s.h.service
            .discussion(&discussion_id(&started))
            .await
            .unwrap(),
        started
    );
}

#[tokio::test]
async fn the_base_side_is_read_from_the_old_version_of_the_file() {
    let s = Scene::new().await;

    let started =
        s.h.service
            .add_discussion(
                &s.review_id,
                s.anchor(SideDto::Base, "a.rs", 2, 1),
                CommentKind::Nit,
                body("This was fine"),
                None,
                Writer::User,
            )
            .await
            .unwrap();

    assert_eq!(started.quoted, vec!["two"]);
    assert_eq!(started.anchor.side, SideDto::Base);
}

#[tokio::test]
async fn a_version_the_file_does_not_have_is_refused_in_words() {
    let s = Scene::new().await;
    let ask = |side: SideDto, path: &str| {
        let anchor = s.anchor(side, path, 1, 1);
        let service = Arc::clone(&s.h.service);
        let review = s.review_id.clone();
        async move {
            service
                .add_discussion(
                    &review,
                    anchor,
                    CommentKind::Comment,
                    body("Hm"),
                    None,
                    Writer::User,
                )
                .await
                .unwrap_err()
        }
    };

    let added = message(ask(SideDto::Base, "new.rs").await);
    assert!(added.contains("new.rs is new in this round"), "{added}");
    let deleted = message(ask(SideDto::Head, "old.rs").await);
    assert!(
        deleted.contains("old.rs was deleted in this round"),
        "{deleted}"
    );
    let elsewhere = ask(SideDto::Head, "missing.rs").await;
    assert!(
        matches!(&elsewhere, AppError::NotFound(text) if text.contains("missing.rs isn't one of")),
        "{elsewhere:?}"
    );
    assert!(s
        .h
        .service
        .discussions(&s.review_id, None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn lines_that_are_not_in_the_file_are_refused() {
    let s = Scene::new().await;
    let ask = |start: u32, count: u32| {
        let anchor = s.anchor(SideDto::Head, "a.rs", start, count);
        let service = Arc::clone(&s.h.service);
        let review = s.review_id.clone();
        async move {
            service
                .add_discussion(
                    &review,
                    anchor,
                    CommentKind::Comment,
                    body("Hm"),
                    None,
                    Writer::User,
                )
                .await
                .unwrap_err()
        }
    };

    let past_the_end = message(ask(6, 2).await);
    assert!(past_the_end.contains("a.rs has 6 lines"), "{past_the_end}");
    assert!(past_the_end.contains("can't be anchored"), "{past_the_end}");
    let none = message(ask(2, 0).await);
    assert!(none.contains("at least one line"), "{none}");
    assert!(matches!(ask(0, 1).await, AppError::InvalidInput(_)));
    assert!(s
        .h
        .service
        .discussions(&s.review_id, None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_binary_file_and_one_too_large_to_read_cannot_be_anchored_to() {
    let h = Harness::new().await;
    let base = h.repo.add_commit(None, &[("keep.rs", "k\n")]);
    let big = "a\n".repeat(1_100_000);
    let feat = h.repo.add_commit(
        Some(&base),
        &[
            ("keep.rs", "k\n"),
            ("image.bin", "x\0y\n"),
            ("big.txt", big.as_str()),
        ],
    );
    h.repo.set_branch("main", &base);
    h.repo.set_branch("feat", &feat);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: rev("feat"),
                base: None,
            },
            None,
        )
        .await
        .unwrap();
    let (review_id, round) = ids(&review);
    let ask = |path: &str| {
        let anchor = AnchorDto {
            snapshot_id: round.as_str().to_owned(),
            side: SideDto::Head,
            path: path.to_owned(),
            start_line: 1,
            line_count: 1,
        };
        let service = Arc::clone(&h.service);
        let review_id = review_id.clone();
        async move {
            service
                .add_discussion(
                    &review_id,
                    anchor,
                    CommentKind::Comment,
                    body("Hm"),
                    None,
                    Writer::User,
                )
                .await
                .unwrap_err()
        }
    };

    let binary = message(ask("image.bin").await);
    assert!(binary.contains("image.bin is a binary file"), "{binary}");
    let large = message(ask("big.txt").await);
    assert!(large.contains("big.txt is too large to read"), "{large}");
}

#[tokio::test]
async fn an_older_round_is_refused_and_so_is_one_that_is_not_the_reviews() {
    let s = Scene::new().await;
    let feat = s.h.repo.add_commit(
        Some(&s.feat),
        &[("a.rs", "one\nTWO\nthree\nfour\nfive\nsix\nseven\n")],
    );
    s.h.repo.set_branch("feat", &feat);
    let refreshed = s.h.service.refresh(&s.review_id).await.unwrap();
    assert_eq!(refreshed.review.latest_sequence, 2);

    let stale =
        s.h.service
            .add_discussion(
                &s.review_id,
                s.anchor(SideDto::Head, "a.rs", 2, 1),
                CommentKind::Comment,
                body("On the old round"),
                None,
                Writer::User,
            )
            .await
            .unwrap_err();
    assert!(
        matches!(&stale, AppError::InvalidState(text) if text.contains("replaced by a newer one")),
        "{stale:?}"
    );

    let mut unknown = s.anchor(SideDto::Head, "a.rs", 2, 1);
    unknown.snapshot_id = "not-a-round-of-this-review".to_owned();
    let unknown =
        s.h.service
            .add_discussion(
                &s.review_id,
                unknown,
                CommentKind::Comment,
                body("Nowhere"),
                None,
                Writer::User,
            )
            .await
            .unwrap_err();
    assert!(matches!(unknown, AppError::NotFound(_)), "{unknown:?}");
    assert!(s
        .h
        .service
        .discussions(&s.review_id, None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_round_replaced_while_the_comment_was_written_is_refused_at_the_write() {
    let s = Scene::new().await;
    let anchor = capture(
        s.round.clone(),
        Side::Head,
        RepoPath::parse("a.rs").unwrap(),
        LineSpan::lines(2, 2).unwrap(),
        None,
        A_HEAD,
    )
    .unwrap();
    let first = Comment::by_user(
        CommentId::parse("c-late").unwrap(),
        CommentKind::Comment,
        body("Late"),
        None,
        10,
    );
    let late = Discussion::start(
        DiscussionId::parse("d-late").unwrap(),
        s.review_id.clone(),
        anchor,
        first,
        10,
    )
    .unwrap();
    let feat = s.h.repo.add_commit(Some(&s.feat), &[("a.rs", "one\n")]);
    s.h.repo.set_branch("feat", &feat);
    s.h.service.refresh(&s.review_id).await.unwrap();

    let refused = repository::insert_discussion(&s.h.database, &late, 20).await;

    assert!(matches!(refused, Err(AppError::Conflict(_))), "{refused:?}");
    assert!(s
        .h
        .service
        .discussions(&s.review_id, None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn the_counts_are_right_after_every_write() {
    let s = Scene::new().await;
    assert_eq!(s.tally().await, (0, 0, 0));

    let mine = s.say("a.rs", 2, 1, "Mine").await;
    assert_eq!(s.tally().await, (1, 0, 1));
    assert_eq!(s.open_in("a.rs").await, 1);

    let drafted = s.draft("new.rs", 1, 1, "Drafted").await;
    assert_eq!(
        s.tally().await,
        (2, 1, 1),
        "a draft is not unsent: it is not the user's yet"
    );
    assert_eq!(s.open_in("new.rs").await, 1);

    let replied = s.reply(&mine, "Draft reply", assistant()).await;
    assert_eq!(s.tally().await, (2, 2, 1));

    s.h.service
        .accept_drafts(&[comment_id(&drafted, 0)])
        .await
        .unwrap();
    assert_eq!(s.tally().await, (2, 1, 2));

    s.h.service
        .set_discussion_state(&discussion_id(&mine), DiscussionState::Resolved)
        .await
        .unwrap();
    assert_eq!(s.tally().await, (1, 1, 2));
    assert_eq!(s.open_in("a.rs").await, 0);
    s.h.service
        .set_discussion_state(&discussion_id(&mine), DiscussionState::Open)
        .await
        .unwrap();
    assert_eq!(s.tally().await, (2, 1, 2));

    s.h.service
        .dismiss_drafts(&[comment_id(&replied, 1)])
        .await
        .unwrap();
    assert_eq!(s.tally().await, (2, 0, 2));

    repository::mark_sent(&s.h.database, &[comment_id(&mine, 0)], 5_000)
        .await
        .unwrap();
    assert_eq!(s.tally().await, (2, 0, 1));

    s.h.service
        .delete_comment(&comment_id(&drafted, 0))
        .await
        .unwrap();
    assert_eq!(
        s.tally().await,
        (1, 0, 0),
        "its discussion went with its only comment"
    );
    assert_eq!(s.open_in("new.rs").await, 0);
}

#[tokio::test]
async fn every_write_touches_the_review_and_a_change_that_changes_nothing_does_not() {
    let s = Scene::new().await;
    let at = |s: &Scene| {
        let service = Arc::clone(&s.h.service);
        let review = s.review_id.clone();
        async move { service.get(&review).await.unwrap().updated_at }
    };
    let started = at(&s).await;

    let mine = s.say("a.rs", 2, 1, "Mine").await;
    let after_add = at(&s).await;
    assert!(after_add > started);

    let reply = s.reply(&mine, "More", Writer::User).await;
    let after_reply = at(&s).await;
    assert!(after_reply > after_add);

    s.h.service
        .edit_comment(
            &comment_id(&reply, 1),
            Some(CommentKind::Comment),
            Some(body("More")),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        at(&s).await,
        after_reply,
        "the same kind and body is no edit"
    );

    s.h.service
        .set_discussion_state(&discussion_id(&mine), DiscussionState::Open)
        .await
        .unwrap();
    assert_eq!(at(&s).await, after_reply, "already open");

    s.h.service
        .set_discussion_state(&discussion_id(&mine), DiscussionState::Resolved)
        .await
        .unwrap();
    assert!(at(&s).await > after_reply);
}

#[tokio::test]
async fn the_assistant_writes_drafts_and_the_page_is_told_but_not_of_its_own_writes() {
    let s = Scene::new().await;

    let mine = s.say("a.rs", 2, 1, "Mine").await;
    s.reply(&mine, "Mine again", Writer::User).await;
    assert_eq!(
        s.events.seen(),
        Vec::<ReviewChangedDto>::new(),
        "the user's own writes"
    );

    let drafted = s.draft("a.rs", 4, 2, "Is this right?").await;
    let comment = &drafted.comments[0];
    assert_eq!(comment.author, AuthorDto::Assistant);
    assert_eq!(comment.status, CommentStatusDto::Draft);
    assert_eq!(comment.kind, CommentKindDto::Question);
    assert_eq!(comment.conversation_id.as_deref(), Some("chat-1"));
    let message_id: Option<String> =
        sqlx::query_scalar("SELECT message_id FROM git_review_comments WHERE id = ?")
            .bind(&comment.id)
            .fetch_one(&s.h.pool)
            .await
            .unwrap();
    assert_eq!(message_id.as_deref(), Some("m-1"));
    let only_discussions = ReviewChangedDto::discussions(&s.review_id);
    assert_eq!(s.events.seen(), vec![only_discussions.clone()]);

    let replied = s.reply(&mine, "A draft reply", assistant()).await;
    assert_eq!(
        replied.comments.last().unwrap().status,
        CommentStatusDto::Draft
    );
    assert_eq!(
        s.events.seen(),
        vec![only_discussions.clone(), only_discussions.clone()]
    );

    // Everything the user does with what the assistant wrote is the page's own.
    s.h.service
        .accept_drafts(&[comment_id(&drafted, 0)])
        .await
        .unwrap();
    s.h.service
        .dismiss_drafts(&[comment_id(&replied, 2)])
        .await
        .unwrap();
    s.h.service
        .set_discussion_state(&discussion_id(&mine), DiscussionState::Resolved)
        .await
        .unwrap();
    assert_eq!(s.events.seen().len(), 2);
}

#[tokio::test]
async fn accepting_makes_a_draft_the_users_and_a_comment_that_is_not_a_draft_refuses_them_all() {
    let s = Scene::new().await;
    let mine = s.say("a.rs", 2, 1, "Mine").await;
    let first = s.draft("new.rs", 1, 1, "First").await;
    let second = s.draft("new.rs", 2, 1, "Second").await;

    let refused =
        s.h.service
            .accept_drafts(&[comment_id(&first, 0), comment_id(&mine, 0)])
            .await
            .unwrap_err();
    assert!(
        matches!(refused, AppError::InvalidInput(_)),
        "a posted comment can't be accepted: {refused:?}"
    );
    let listed =
        s.h.service
            .discussions(&s.review_id, Some(&RepoPath::parse("new.rs").unwrap()))
            .await
            .unwrap();
    assert!(
        listed
            .iter()
            .flat_map(|discussion| &discussion.comments)
            .all(|comment| comment.status == CommentStatusDto::Draft),
        "nothing was accepted"
    );

    let gone =
        s.h.service
            .accept_drafts(&[comment_id(&first, 0), CommentId::parse("nope").unwrap()])
            .await
            .unwrap_err();
    assert!(matches!(gone, AppError::NotFound(_)), "{gone:?}");

    s.h.service
        .accept_drafts(&[
            comment_id(&first, 0),
            comment_id(&second, 0),
            comment_id(&first, 0),
        ])
        .await
        .unwrap();
    let listed =
        s.h.service
            .discussions(&s.review_id, Some(&RepoPath::parse("new.rs").unwrap()))
            .await
            .unwrap();
    assert_eq!(listed.len(), 2);
    for discussion in &listed {
        assert_eq!(discussion.comments[0].status, CommentStatusDto::Posted);
        assert_eq!(
            discussion.comments[0].author,
            AuthorDto::Assistant,
            "accepted, still the assistant's words"
        );
    }
    assert_eq!(s.tally().await, (3, 0, 3));
    s.h.service.accept_drafts(&[]).await.unwrap();
}

#[tokio::test]
async fn dismissing_throws_drafts_away_and_a_discussion_left_empty_goes() {
    let s = Scene::new().await;
    let mine = s.say("a.rs", 2, 1, "Mine").await;
    let reply = s.reply(&mine, "Reply draft", assistant()).await;
    let lone = s.draft("new.rs", 1, 1, "Lone draft").await;

    let refused =
        s.h.service
            .dismiss_drafts(&[comment_id(&reply, 1), comment_id(&mine, 0)])
            .await
            .unwrap_err();
    assert!(matches!(refused, AppError::InvalidInput(_)), "{refused:?}");
    assert_eq!(s.tally().await, (2, 2, 1), "nothing was dismissed");

    s.h.service
        .dismiss_drafts(&[comment_id(&reply, 1), comment_id(&lone, 0)])
        .await
        .unwrap();

    let left = s.h.service.discussions(&s.review_id, None).await.unwrap();
    assert_eq!(left.len(), 1, "the discussion with only a draft is gone");
    assert_eq!(left[0].comments.len(), 1, "the user's comment stays");
    assert_eq!(s.tally().await, (1, 0, 1));
}

#[tokio::test]
async fn a_comment_can_be_edited_and_its_suggestion_kept_changed_or_taken_away() {
    let s = Scene::new().await;
    let started =
        s.h.service
            .add_discussion(
                &s.review_id,
                s.anchor(SideDto::Head, "a.rs", 2, 1),
                CommentKind::Comment,
                body("Original"),
                Some(Suggestion::parse("TWO!").unwrap()),
                Writer::User,
            )
            .await
            .unwrap();
    let id = comment_id(&started, 0);
    assert_eq!(started.comments[0].edited_at, None);

    let reworded =
        s.h.service
            .edit_comment(
                &id,
                Some(CommentKind::MustFix),
                Some(body("Reworded")),
                None,
            )
            .await
            .unwrap();
    let comment = &reworded.comments[0];
    assert_eq!(comment.body, "Reworded");
    assert_eq!(comment.kind, CommentKindDto::MustFix);
    assert_eq!(comment.suggestion.as_deref(), Some("TWO!"), "left alone");
    assert!(comment.edited_at.is_some());
    assert!(reworded.updated_at > started.updated_at);

    let replaced =
        s.h.service
            .edit_comment(&id, None, None, Some(Some(Suggestion::parse("").unwrap())))
            .await
            .unwrap();
    assert_eq!(
        replaced.comments[0].suggestion.as_deref(),
        Some(""),
        "an empty suggestion deletes the lines; it is not no suggestion"
    );
    let removed =
        s.h.service
            .edit_comment(&id, None, None, Some(None))
            .await
            .unwrap();
    assert_eq!(removed.comments[0].suggestion, None);
    assert_eq!(removed.comments[0].body, "Reworded");

    let unknown =
        s.h.service
            .edit_comment(
                &CommentId::parse("nope").unwrap(),
                None,
                Some(body("x")),
                None,
            )
            .await
            .unwrap_err();
    assert!(matches!(unknown, AppError::NotFound(_)), "{unknown:?}");
}

#[tokio::test]
async fn replies_come_back_in_the_order_they_were_written() {
    let s = Scene::new().await;
    let started = s.say("a.rs", 2, 1, "First").await;
    s.reply(&started, "Second", Writer::User).await;
    let third = s.reply(&started, "Third", Writer::User).await;

    let bodies: Vec<&str> = third
        .comments
        .iter()
        .map(|comment| comment.body.as_str())
        .collect();
    assert_eq!(bodies, vec!["First", "Second", "Third"]);
    let stored =
        s.h.service
            .discussion(&discussion_id(&started))
            .await
            .unwrap();
    assert_eq!(stored, third);

    let unknown =
        s.h.service
            .add_comment(
                &DiscussionId::parse("nope").unwrap(),
                CommentKind::Comment,
                body("Nowhere"),
                None,
                Writer::User,
            )
            .await
            .unwrap_err();
    assert!(matches!(unknown, AppError::NotFound(_)), "{unknown:?}");
}

#[tokio::test]
async fn deleting_a_reply_leaves_the_discussion_and_deleting_the_last_comment_takes_it_away() {
    let s = Scene::new().await;
    let started = s.say("a.rs", 2, 1, "First").await;
    let both = s.reply(&started, "Reply", Writer::User).await;

    s.h.service
        .delete_comment(&comment_id(&both, 1))
        .await
        .unwrap();
    let left =
        s.h.service
            .discussion(&discussion_id(&started))
            .await
            .unwrap();
    assert_eq!(left.comments.len(), 1);
    assert_eq!(left.comments[0].body, "First");

    s.h.service
        .delete_comment(&comment_id(&both, 0))
        .await
        .unwrap();
    let gone =
        s.h.service
            .discussion(&discussion_id(&started))
            .await
            .unwrap_err();
    assert!(matches!(gone, AppError::NotFound(_)), "{gone:?}");
    assert!(s
        .h
        .service
        .discussions(&s.review_id, None)
        .await
        .unwrap()
        .is_empty());
    let comments: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM git_review_comments")
        .fetch_one(&s.h.pool)
        .await
        .unwrap();
    assert_eq!(comments, 0, "no comment is left behind");
    let again =
        s.h.service
            .delete_comment(&comment_id(&both, 0))
            .await
            .unwrap_err();
    assert!(matches!(again, AppError::NotFound(_)), "{again:?}");
}

#[tokio::test]
async fn a_discussion_resolves_and_opens_again() {
    let s = Scene::new().await;
    let started = s.say("a.rs", 2, 1, "First").await;
    let id = discussion_id(&started);

    let resolved =
        s.h.service
            .set_discussion_state(&id, DiscussionState::Resolved)
            .await
            .unwrap();
    assert_eq!(resolved.state, DiscussionStateDto::Resolved);
    let again =
        s.h.service
            .set_discussion_state(&id, DiscussionState::Resolved)
            .await
            .unwrap();
    assert_eq!(again, resolved, "resolving twice changes nothing");

    let reopened =
        s.h.service
            .set_discussion_state(&id, DiscussionState::Open)
            .await
            .unwrap();
    assert_eq!(reopened.state, DiscussionStateDto::Open);
    let unknown =
        s.h.service
            .set_discussion_state(&DiscussionId::parse("nope").unwrap(), DiscussionState::Open)
            .await
            .unwrap_err();
    assert!(matches!(unknown, AppError::NotFound(_)), "{unknown:?}");
}

#[tokio::test]
async fn discussions_are_listed_by_file_then_line_and_can_be_narrowed_to_one_file() {
    let s = Scene::new().await;
    s.say("a.rs", 5, 1, "Late line").await;
    s.say("new.rs", 1, 1, "Other file").await;
    s.say("a.rs", 2, 1, "Early line").await;

    let all = s.h.service.discussions(&s.review_id, None).await.unwrap();
    let order: Vec<(&str, u32)> = all
        .iter()
        .map(|discussion| {
            (
                discussion.anchor.path.as_str(),
                discussion.anchor.start_line,
            )
        })
        .collect();
    assert_eq!(order, vec![("a.rs", 2), ("a.rs", 5), ("new.rs", 1)]);

    let only =
        s.h.service
            .discussions(&s.review_id, Some(&RepoPath::parse("a.rs").unwrap()))
            .await
            .unwrap();
    assert_eq!(only.len(), 2);
    let none =
        s.h.service
            .discussions(&s.review_id, Some(&RepoPath::parse("old.rs").unwrap()))
            .await
            .unwrap();
    assert!(none.is_empty());
    let unknown =
        s.h.service
            .discussions(&ReviewId::parse("nope").unwrap(), None)
            .await
            .unwrap_err();
    assert!(matches!(unknown, AppError::NotFound(_)), "{unknown:?}");
}

#[tokio::test]
async fn a_renamed_files_column_holds_the_discussions_kept_under_its_old_name() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n2\n3\n")]);
    h.repo.set_branch("main", &c1);
    // a.rs is renamed to b.rs on disk.
    h.repo.set_worktree(&[("b.rs", "1\n2\n3\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    let (review_id, round) = ids(&review);

    let started = h
        .service
        .add_discussion(
            &review_id,
            AnchorDto {
                snapshot_id: round.as_str().to_owned(),
                side: SideDto::Base,
                path: "a.rs".to_owned(),
                start_line: 2,
                line_count: 1,
            },
            CommentKind::Comment,
            body("The old name"),
            None,
            Writer::User,
        )
        .await
        .unwrap();

    assert_eq!(started.quoted, vec!["2"]);
    let column = h
        .service
        .discussions(&review_id, Some(&RepoPath::parse("b.rs").unwrap()))
        .await
        .unwrap();
    assert_eq!(column, vec![started]);
    let list = all_files(&h, &review).await;
    assert_eq!(file(&list, "b.rs").open_discussions, 1);
}

/// A review of the files on disk whose `a.rs` is `1 2 3`, edited to `1 2 3 4`
/// after the round was made.
async fn an_edited_working_folder_file() -> (Harness, ReviewId, SnapshotId) {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    let (review_id, round) = ids(&review);
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n4\n")]);
    (h, review_id, round)
}

async fn comment_on_line_three(
    h: &Harness,
    review: &ReviewId,
    round: &SnapshotId,
) -> Result<DiscussionDto, AppError> {
    h.service
        .add_discussion(
            review,
            AnchorDto {
                snapshot_id: round.as_str().to_owned(),
                side: SideDto::Head,
                path: "a.rs".to_owned(),
                start_line: 3,
                line_count: 1,
            },
            CommentKind::Comment,
            body("Which version?"),
            None,
            Writer::User,
        )
        .await
}

#[tokio::test]
async fn a_version_on_disk_that_changed_since_the_round_is_commented_on_as_the_round_kept_it() {
    let (h, review_id, round) = an_edited_working_folder_file().await;

    let started = comment_on_line_three(&h, &review_id, &round).await.unwrap();

    assert_eq!(
        started.quoted,
        ["3"],
        "the round is pinned: the lines the person sees are the round's"
    );
}

#[tokio::test]
async fn a_version_on_disk_that_changed_since_the_round_cannot_be_commented_on_when_it_was_not_kept(
) {
    let (h, review_id, round) = an_edited_working_folder_file().await;
    sqlx::query("DELETE FROM git_review_kept_blobs")
        .execute(&h.pool)
        .await
        .unwrap();

    let refused = comment_on_line_three(&h, &review_id, &round)
        .await
        .unwrap_err();

    assert!(
        message(refused).contains("a.rs changed after this round"),
        "the round is pinned: the lines the person sees are the round's"
    );
}

#[tokio::test]
async fn a_discussion_on_a_file_that_is_new_in_every_round_follows_it_to_its_new_name() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("keep.rs", "k\n")]);
    h.repo.set_branch("main", &c1);
    h.repo
        .set_worktree(&[("keep.rs", "k\n"), ("draft.rs", "l1\nl2\nl3\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    let (review_id, round_one) = ids(&review);
    let started = h
        .service
        .add_discussion(
            &review_id,
            AnchorDto {
                snapshot_id: round_one.as_str().to_owned(),
                side: SideDto::Head,
                path: "draft.rs".to_owned(),
                start_line: 2,
                line_count: 2,
            },
            CommentKind::Comment,
            body("Rename me"),
            None,
            Writer::User,
        )
        .await
        .unwrap();

    // The file is moved: git shows it as new under each name, with nothing to
    // say they are one file but its content.
    h.repo
        .set_worktree(&[("keep.rs", "k\n"), ("final.rs", "l1\nl2\nl3\n")]);
    let outcome = h.service.refresh(&review_id).await.unwrap();

    assert_eq!(
        (outcome.moved, outcome.outdated, outcome.file_gone),
        (0, 0, 0)
    );
    let found = h
        .service
        .discussion(&discussion_id(&started))
        .await
        .unwrap();
    assert_eq!(found.anchor.path, "final.rs");
    assert_eq!(found.anchor.snapshot_id, outcome.review.snapshot.id);
    assert_eq!(found.anchor_status, AnchorStatusDto::Current);
    assert_eq!(found.quoted, vec!["l2", "l3"]);

    // Two files holding the same text leave it ambiguous: the discussion says
    // its file is gone rather than guess which one it moved to.
    h.repo.set_worktree(&[
        ("keep.rs", "k\n"),
        ("copy1.rs", "l1\nl2\nl3\n"),
        ("copy2.rs", "l1\nl2\nl3\n"),
    ]);
    let second = h.service.refresh(&review_id).await.unwrap();
    assert_eq!((second.moved, second.outdated, second.file_gone), (0, 0, 1));
    let found = h
        .service
        .discussion(&discussion_id(&started))
        .await
        .unwrap();
    assert_eq!(found.anchor_status, AnchorStatusDto::FileGone);
    assert_eq!(found.anchor.path, "final.rs", "kept as it was, as a quote");
}

#[tokio::test]
async fn a_comment_that_names_no_chat_the_database_knows_is_refused_whole() {
    let s = Scene::new().await;

    let refused =
        s.h.service
            .add_discussion(
                &s.review_id,
                s.anchor(SideDto::Head, "a.rs", 2, 1),
                CommentKind::Comment,
                body("From nowhere"),
                None,
                Writer::Assistant {
                    conversation_id: "no-such-chat".to_owned(),
                    message_id: None,
                },
            )
            .await;

    assert!(refused.is_err());
    assert!(s
        .h
        .service
        .discussions(&s.review_id, None)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        s.events.seen(),
        Vec::<ReviewChangedDto>::new(),
        "nothing was written, so nothing is announced"
    );
    assert_eq!(s.tally().await, (0, 0, 0));
}
