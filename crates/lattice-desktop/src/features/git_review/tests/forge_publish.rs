//! Publishing to a review's code host (design §11.7): what a comment has got
//! toward the host, Comment now, replies, resolving there, submitting a
//! review, and what is never sent twice or without the person's act.
//!
//! The host is in memory (`forge_support`) and remembers every call, so each
//! test says what reached it and, as often, what did not.

use super::forge_support::{commit, said, thread_at, ForgeHarness};
use super::support::ids;
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::forge::OpenTarget;
use crate::features::git_review::repository;
use lattice_core::application::contracts::git_review::{
    AnchorDto, CommentDto, DiscussionDto, DiscussionStateDto, GitReviewDto, OriginDto,
    PublishStateDto, SideDto, TimelineItemDto,
};
use lattice_core::application::ports::forge::OutgoingTarget;
use lattice_core::domain::git_review::forge::{ForgeCapabilities, ReviewVerdict};
use lattice_core::domain::git_review::forge_position::PositionTarget;
use lattice_core::domain::git_review::{
    CommentBody, CommentId, CommentKind, ComparisonSpec, DiscussionId, PublishState, Side,
};
use lattice_core::shared::AppError;

const ADDRESS: &str = "https://github.com/o/r/pull/128";

async fn open(t: &ForgeHarness) -> GitReviewDto {
    t.h.service
        .open_change_request(OpenTarget::Url(ADDRESS.to_owned()), None)
        .await
        .unwrap()
}

/// A discussion by the person on `line` of `src/a.rs` at the head, and its
/// first comment.
async fn comment_on(
    t: &ForgeHarness,
    review: &GitReviewDto,
    line: u32,
    text: &str,
) -> (DiscussionDto, CommentId) {
    let (id, snapshot) = ids(review);
    let anchor = AnchorDto {
        snapshot_id: snapshot.as_str().to_owned(),
        side: SideDto::Head,
        path: "src/a.rs".to_owned(),
        start_line: line,
        line_count: 1,
    };
    let made =
        t.h.service
            .add_discussion(
                &id,
                anchor,
                CommentKind::Comment,
                CommentBody::parse(text).unwrap(),
                None,
                Writer::User,
            )
            .await
            .unwrap();
    let comment = CommentId::parse(&made.comments[0].id).unwrap();
    (made, comment)
}

async fn state_of(t: &ForgeHarness, review: &GitReviewDto, comment: &CommentId) -> CommentDto {
    let (id, _) = ids(review);
    t.h.service
        .discussions(&id, None)
        .await
        .unwrap()
        .into_iter()
        .flat_map(|found| found.comments)
        .find(|found| found.id == comment.as_str())
        .unwrap()
}

async fn pending(t: &ForgeHarness, comments: &[&CommentId]) {
    let owned: Vec<CommentId> = comments.iter().map(|comment| (*comment).clone()).collect();
    t.h.service
        .set_publish_mode(&owned, PublishState::Pending)
        .await
        .unwrap();
}

/// Twenty lines, changed only at the fifteenth, so the first is far from any
/// change a host shows.
fn long_file(changed: bool) -> String {
    (1..=20)
        .map(|line| {
            if line == 15 && changed {
                "fifteen CHANGED\n".to_owned()
            } else {
                format!("line {line}\n")
            }
        })
        .collect()
}

// ---- what a comment has got toward the host --------------------------------------------------------------------------------

#[tokio::test]
async fn a_comment_is_kept_here_or_put_into_the_review_and_nothing_is_sent() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 4, "Is four right?").await;
    assert_eq!(
        state_of(&t, &review, &comment).await.publish_state,
        PublishStateDto::Local
    );

    pending(&t, &[&comment]).await;
    assert_eq!(
        state_of(&t, &review, &comment).await.publish_state,
        PublishStateDto::Pending
    );
    t.h.service
        .set_publish_mode(std::slice::from_ref(&comment), PublishState::Local)
        .await
        .unwrap();
    assert_eq!(
        state_of(&t, &review, &comment).await.publish_state,
        PublishStateDto::Local
    );
    assert!(t.forge.posted().is_empty() && t.forge.reviews().is_empty());
}

#[tokio::test]
async fn a_comment_cannot_be_published_by_naming_that_state() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 4, "Hmm").await;
    let error =
        t.h.service
            .set_publish_mode(std::slice::from_ref(&comment), PublishState::Published)
            .await
            .unwrap_err();
    assert!(matches!(error, AppError::InvalidInput(_)));
    assert!(t.forge.posted().is_empty());
}

#[tokio::test]
async fn an_assistants_draft_is_not_put_into_the_review_or_sent_until_the_person_accepts_it() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, snapshot) = ids(&review);
    let anchor = AnchorDto {
        snapshot_id: snapshot.as_str().to_owned(),
        side: SideDto::Head,
        path: "src/a.rs".to_owned(),
        start_line: 4,
        line_count: 1,
    };
    sqlx::query("INSERT INTO conversations (id, title) VALUES ('chat-1', 'The review chat')")
        .execute(&t.h.pool)
        .await
        .unwrap();
    let drafted =
        t.h.service
            .add_discussion(
                &id,
                anchor,
                CommentKind::Nit,
                CommentBody::parse("Rename this").unwrap(),
                None,
                Writer::Assistant {
                    conversation_id: "chat-1".to_owned(),
                    message_id: None,
                },
            )
            .await
            .unwrap();
    let draft = CommentId::parse(&drafted.comments[0].id).unwrap();

    assert!(t
        .h
        .service
        .set_publish_mode(std::slice::from_ref(&draft), PublishState::Pending)
        .await
        .is_err());
    assert!(matches!(
        t.h.service.comment_now(&draft, false).await,
        Err(AppError::InvalidState(_))
    ));
    assert!(t.forge.posted().is_empty());

    t.h.service
        .accept_drafts(std::slice::from_ref(&draft))
        .await
        .unwrap();
    pending(&t, &[&draft]).await;
    assert_eq!(
        state_of(&t, &review, &draft).await.publish_state,
        PublishStateDto::Pending
    );
}

#[tokio::test]
async fn a_read_only_host_takes_nothing() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 4, "Hmm").await;
    t.forge
        .set_capabilities(ForgeCapabilities::default().on_host(true));
    let (id, _) = ids(&review);
    assert!(matches!(
        t.h.service
            .set_publish_mode(std::slice::from_ref(&comment), PublishState::Pending)
            .await,
        Err(AppError::PermissionDenied(_))
    ));
    assert!(matches!(
        t.h.service.comment_now(&comment, false).await,
        Err(AppError::PermissionDenied(_))
    ));
    assert!(t
        .h
        .service
        .submit_forge_review(&id, "x", ReviewVerdict::Comment, &[])
        .await
        .is_err());
    assert!(t.forge.posted().is_empty() && t.forge.reviews().is_empty());
}

// ---- Comment now -----------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn comment_now_posts_a_new_thread_at_its_lines_and_the_discussion_becomes_the_hosts() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 4, "Is four right?").await;

    let posted = t.h.service.comment_now(&comment, false).await.unwrap();
    assert_eq!(posted.publish_state, PublishStateDto::Published);
    assert!(posted.forge_url.is_some());

    let sent = t.forge.posted();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body, "Is four right?");
    assert_eq!(sent[0].local_id, comment.as_str());
    let OutgoingTarget::Thread { position, head } = &sent[0].target else {
        panic!("a new thread");
    };
    assert_eq!(head, &commit(2));
    assert_eq!(position.path.as_str(), "src/a.rs");
    let PositionTarget::Lines { start, end } = position.target else {
        panic!("lines");
    };
    assert_eq!(
        (start.side, start.new_line, end.new_line),
        (Side::Head, Some(4), Some(4))
    );

    let (id, _) = ids(&review);
    let found = t.h.service.discussions(&id, None).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].origin,
        OriginDto::Forge,
        "the thread is the host's now"
    );
    assert!(found[0].forge_url.is_some());

    // The thread comes back from the host and is the same one.
    let outcome = t.h.service.sync_forge(&id).await.unwrap();
    assert_eq!(outcome.new_threads, 0);
    let found = t.h.service.discussions(&id, None).await.unwrap();
    assert_eq!(found.len(), 1, "not shown twice");
    assert_eq!(found[0].comments.len(), 1);
    assert_eq!(
        found[0].comments[0].author,
        lattice_core::application::contracts::git_review::AuthorDto::User
    );

    // Asking again posts nothing again.
    t.h.service.comment_now(&comment, false).await.unwrap();
    assert_eq!(t.forge.posted().len(), 1);
}

#[tokio::test]
async fn a_comment_on_lines_the_host_does_not_show_is_refused_before_anything_is_sent_or_posted_on_its_file(
) {
    let t = ForgeHarness::new().await;
    let (base, head) = (long_file(false), long_file(true));
    t.forge.set_files(
        &[("src/a.rs", base.as_str())],
        &[("src/a.rs", head.as_str())],
    );
    let review = open(&t).await;
    let (_, far) = comment_on(&t, &review, 1, "Why this line?").await;

    let error = t.h.service.comment_now(&far, false).await.unwrap_err();
    assert!(
        error.to_string().contains("post as a file comment"),
        "{error}"
    );
    assert!(t.forge.posted().is_empty());
    assert_eq!(
        state_of(&t, &review, &far).await.publish_state,
        PublishStateDto::Local
    );

    let posted = t.h.service.comment_now(&far, true).await.unwrap();
    assert_eq!(posted.publish_state, PublishStateDto::Published);
    let sent = t.forge.posted();
    let OutgoingTarget::Thread { position, .. } = &sent[0].target else {
        panic!("a new thread");
    };
    assert_eq!(position.target, PositionTarget::File);
}

#[tokio::test]
async fn a_reply_in_a_thread_from_the_host_goes_to_that_thread() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    t.forge.set_threads(vec![thread_at(
        "T1",
        3,
        vec![said("c1", "bob", "Clamp?", 10)],
    )]);
    let (id, _) = ids(&review);
    t.h.service.sync_forge(&id).await.unwrap();
    let found = t.h.service.discussions(&id, None).await.unwrap();
    let discussion = DiscussionId::parse(&found[0].id).unwrap();

    let reply =
        t.h.service
            .add_comment(
                &discussion,
                CommentKind::Comment,
                CommentBody::parse("Yes, it should").unwrap(),
                None,
                Writer::User,
            )
            .await
            .unwrap();
    let reply = CommentId::parse(&reply.comments[1].id).unwrap();
    let posted = t.h.service.comment_now(&reply, false).await.unwrap();
    assert_eq!(posted.publish_state, PublishStateDto::Published);
    let sent = t.forge.posted();
    assert!(matches!(
        &sent[0].target,
        OutgoingTarget::Reply { thread, resolve_thread: false } if thread.as_str() == "T1"
    ));

    t.h.service.sync_forge(&id).await.unwrap();
    let found = t.h.service.discussions(&id, None).await.unwrap();
    assert_eq!(found[0].comments.len(), 2, "the reply is not shown twice");
}

#[tokio::test]
async fn a_reply_in_a_discussion_that_is_not_on_the_host_waits_for_its_first_comment() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (made, _) = comment_on(&t, &review, 4, "First").await;
    let reply =
        t.h.service
            .add_comment(
                &DiscussionId::parse(&made.id).unwrap(),
                CommentKind::Comment,
                CommentBody::parse("Second").unwrap(),
                None,
                Writer::User,
            )
            .await
            .unwrap();
    let reply = CommentId::parse(&reply.comments[1].id).unwrap();
    let error = t.h.service.comment_now(&reply, false).await.unwrap_err();
    assert!(error.to_string().contains("first comment"), "{error}");
    assert!(t.forge.posted().is_empty());
}

#[tokio::test]
async fn a_comment_the_host_refuses_comes_back_failed_with_the_reason_and_can_be_sent_again() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 4, "Is four right?").await;
    t.forge
        .refuse_comments(422, "Line 4 isn't part of the diff.");

    let failed = t.h.service.comment_now(&comment, false).await.unwrap();
    assert_eq!(failed.publish_state, PublishStateDto::Failed);
    assert!(failed
        .publish_error
        .as_deref()
        .is_some_and(|reason| reason.contains("isn't part of the diff")));
    assert!(t.forge.threads_now().is_empty());

    t.forge.allow_comments();
    pending(&t, &[&comment]).await;
    let sent = t.h.service.comment_now(&comment, false).await.unwrap();
    assert_eq!(sent.publish_state, PublishStateDto::Published);
    assert_eq!(sent.publish_error, None);
    assert_eq!(t.forge.threads_now().len(), 1);
}

#[tokio::test]
async fn with_new_commits_on_the_host_comment_now_sends_nothing_and_changes_nothing() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 4, "Is four right?").await;
    t.forge.move_head(commit(8), &[("src/a.rs", "x\n")]);
    let error = t.h.service.comment_now(&comment, false).await.unwrap_err();
    assert!(matches!(error, AppError::Conflict(_)), "{error}");
    assert!(t.forge.threads_now().is_empty());
    assert_eq!(
        state_of(&t, &review, &comment).await.publish_state,
        PublishStateDto::Local
    );
}

// ---- submitting a review ---------------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_review_goes_with_its_summary_verdict_and_pending_comments_and_nothing_else() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, first) = comment_on(&t, &review, 3, "Why THREE?").await;
    let (_, second) = comment_on(&t, &review, 5, "And five?").await;
    let (_, kept_local) = comment_on(&t, &review, 4, "A note to myself").await;
    pending(&t, &[&first, &second]).await;
    let (id, _) = ids(&review);

    let outcome =
        t.h.service
            .submit_forge_review(&id, "Mostly fine", ReviewVerdict::Approve, &[])
            .await
            .unwrap();
    assert_eq!(outcome.published, 2);
    assert!(outcome.failed.is_empty() && outcome.verdict_applied);
    assert_eq!(
        outcome.web_url.as_deref(),
        Some("https://github.com/o/r/pull/128#review-1")
    );

    let sent = t.forge.reviews();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body, "Mostly fine");
    assert_eq!(sent[0].verdict, ReviewVerdict::Approve);
    assert_eq!(sent[0].head, commit(2));
    assert!(!sent[0].submission.is_empty());
    let bodies: Vec<&str> = sent[0].comments.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(
        bodies,
        ["Why THREE?", "And five?"],
        "the note kept here stayed here"
    );

    assert_eq!(
        state_of(&t, &review, &first).await.publish_state,
        PublishStateDto::Published
    );
    assert_eq!(
        state_of(&t, &review, &second).await.publish_state,
        PublishStateDto::Published
    );
    assert_eq!(
        state_of(&t, &review, &kept_local).await.publish_state,
        PublishStateDto::Local
    );

    let record = repository::review_with_latest(&t.h.database, &id)
        .await
        .unwrap()
        .unwrap()
        .0;
    let ComparisonSpec::ChangeRequest(cr) = record.comparison else {
        panic!("a change request review");
    };
    let link = repository::link(&t.h.database, &id, &cr)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.pending, None, "the submission is over");
}

#[tokio::test]
async fn a_review_that_stops_half_way_is_continued_and_nothing_is_posted_twice() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, first) = comment_on(&t, &review, 3, "Why THREE?").await;
    let (_, second) = comment_on(&t, &review, 5, "And five?").await;
    pending(&t, &[&first, &second]).await;
    t.forge.fail_once(second.as_str());
    let (id, _) = ids(&review);

    let outcome =
        t.h.service
            .submit_forge_review(&id, "Looks good", ReviewVerdict::Comment, &[])
            .await
            .unwrap();
    assert_eq!(outcome.published, 1);
    assert!(!outcome.verdict_applied);
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].comment_id, second.as_str());
    assert_eq!(
        state_of(&t, &review, &first).await.publish_state,
        PublishStateDto::Pending
    );
    let failed = state_of(&t, &review, &second).await;
    assert_eq!(failed.publish_state, PublishStateDto::Failed);
    assert!(failed
        .publish_error
        .as_deref()
        .is_some_and(|e| e.contains("isn't in the diff")));
    assert!(
        t.forge.threads_now().is_empty(),
        "no review reached the host"
    );

    // The person tries again: what failed goes with the retry, with no need to
    // put it back into the review first.
    let outcome =
        t.h.service
            .submit_forge_review(&id, "Looks good", ReviewVerdict::Comment, &[])
            .await
            .unwrap();
    assert!(outcome.verdict_applied && outcome.failed.is_empty());
    assert_eq!(outcome.published, 2);

    let sent = t.forge.reviews();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[0].submission, sent[1].submission,
        "the retry is the same submission, not a second review"
    );
    let ids_of =
        |review: &lattice_core::application::ports::forge::OutgoingReview| -> Vec<Option<String>> {
            review.comments.iter().map(|c| c.forge_id.clone()).collect()
        };
    assert_eq!(ids_of(&sent[0]), [None, None]);
    let retried = ids_of(&sent[1]);
    assert!(
        retried[0].is_some(),
        "the first one is known to be on the host"
    );
    assert_eq!(retried[1], None);
    assert_eq!(
        t.forge.threads_now().len(),
        2,
        "each comment is on the host once"
    );
    assert_eq!(
        state_of(&t, &review, &first).await.publish_state,
        PublishStateDto::Published
    );
    assert_eq!(
        state_of(&t, &review, &second).await.publish_state,
        PublishStateDto::Published
    );
}

#[tokio::test]
async fn with_new_commits_a_review_is_not_sent_and_the_person_is_told_to_refresh() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 3, "Why THREE?").await;
    pending(&t, &[&comment]).await;
    t.forge.move_head(commit(8), &[("src/a.rs", "x\n")]);
    let (id, _) = ids(&review);
    let error =
        t.h.service
            .submit_forge_review(&id, "", ReviewVerdict::Comment, &[])
            .await
            .unwrap_err();
    assert!(
        matches!(error, AppError::ConcurrentModification { .. }),
        "the page offers a refresh for this and for nothing else: {error}"
    );
    assert!(error.to_string().contains("Refresh"), "{error}");
    assert!(t.forge.reviews().is_empty());
    assert_eq!(
        state_of(&t, &review, &comment).await.publish_state,
        PublishStateDto::Pending
    );
}

#[tokio::test]
async fn a_verdict_the_host_does_not_take_and_an_empty_review_are_refused() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    assert!(matches!(
        t.h.service
            .submit_forge_review(&id, "", ReviewVerdict::Comment, &[])
            .await,
        Err(AppError::InvalidInput(_))
    ));
    t.forge.set_capabilities(ForgeCapabilities {
        approve: false,
        request_changes: false,
        ..ForgeCapabilities::default()
    });
    for verdict in [ReviewVerdict::Approve, ReviewVerdict::RequestChanges] {
        assert!(matches!(
            t.h.service
                .submit_forge_review(&id, "x", verdict, &[])
                .await,
            Err(AppError::InvalidInput(_))
        ));
    }
    assert!(t.forge.reviews().is_empty());

    // A summary alone is a review.
    let outcome =
        t.h.service
            .submit_forge_review(&id, "Thanks", ReviewVerdict::Comment, &[])
            .await
            .unwrap();
    assert!(outcome.verdict_applied);
    assert_eq!(outcome.published, 0);
}

#[tokio::test]
async fn a_comment_that_cannot_be_placed_fails_the_review_with_nothing_sent_until_it_is_made_a_file_comment(
) {
    let t = ForgeHarness::new().await;
    let (base, head) = (long_file(false), long_file(true));
    t.forge.set_files(
        &[("src/a.rs", base.as_str())],
        &[("src/a.rs", head.as_str())],
    );
    let review = open(&t).await;
    let (_, far) = comment_on(&t, &review, 1, "Why this line?").await;
    let (_, near) = comment_on(&t, &review, 15, "Why CHANGED?").await;
    pending(&t, &[&far, &near]).await;
    let (id, _) = ids(&review);

    let outcome =
        t.h.service
            .submit_forge_review(&id, "", ReviewVerdict::Comment, &[])
            .await
            .unwrap();
    assert_eq!(outcome.published, 0);
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].comment_id, far.as_str());
    assert!(
        t.forge.reviews().is_empty(),
        "nothing is sent while one can't be"
    );
    assert_eq!(
        state_of(&t, &review, &far).await.publish_state,
        PublishStateDto::Failed
    );
    assert_eq!(
        state_of(&t, &review, &near).await.publish_state,
        PublishStateDto::Pending
    );

    // "Post as file comment": the one that failed goes again, with the other.
    let outcome =
        t.h.service
            .submit_forge_review(&id, "", ReviewVerdict::Comment, std::slice::from_ref(&far))
            .await
            .unwrap();
    assert!(outcome.verdict_applied && outcome.failed.is_empty());
    let sent = t.forge.reviews();
    assert_eq!(sent[0].comments.len(), 2);
    let OutgoingTarget::Thread { position, .. } = &sent[0].comments[0].target else {
        panic!("a new thread");
    };
    assert_eq!(position.target, PositionTarget::File);
}

#[tokio::test]
async fn only_one_publication_of_a_review_runs_at_a_time() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 4, "Hmm").await;
    let (id, _) = ids(&review);
    let hub = t.h.service.forge_hub().unwrap();
    let _first = hub.publishing().begin(&id).unwrap();
    assert!(matches!(
        t.h.service.comment_now(&comment, false).await,
        Err(AppError::Conflict(_))
    ));
    assert!(matches!(
        t.h.service
            .submit_forge_review(&id, "x", ReviewVerdict::Comment, &[])
            .await,
        Err(AppError::Conflict(_))
    ));
    assert!(t.forge.posted().is_empty() && t.forge.reviews().is_empty());
    drop(_first);
    t.h.service.comment_now(&comment, false).await.unwrap();
}

#[tokio::test]
async fn while_a_review_is_being_published_its_comments_its_threads_and_the_review_are_left_alone()
{
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 4, "Hmm").await;
    pending(&t, &[&comment]).await;
    let (id, _) = ids(&review);
    t.forge.set_threads(vec![thread_at(
        "T1",
        3,
        vec![said("c1", "bob", "Clamp?", 10)],
    )]);
    let hub = t.h.service.forge_hub().unwrap();
    let turn = hub.publishing().begin(&id).unwrap();

    let busy = |result: Result<(), AppError>| assert!(matches!(result, Err(AppError::Conflict(_))));
    busy(
        t.h.service
            .set_publish_mode(std::slice::from_ref(&comment), PublishState::Local)
            .await,
    );
    busy(
        t.h.service
            .edit_comment(
                &comment,
                None,
                Some(CommentBody::parse("Changed").unwrap()),
                None,
            )
            .await
            .map(|_| ()),
    );
    busy(t.h.service.delete_comment(&comment).await);
    busy(
        t.h.service
            .delete(&super::support::RecordedThreads::default(), &id, false)
            .await,
    );
    assert_eq!(
        state_of(&t, &review, &comment).await.publish_state,
        PublishStateDto::Pending,
        "nothing of it moved"
    );

    // A sync reads the threads the host has; while a publication runs those
    // include comments it has not written down yet, so none is made.
    let before = t.forge.called("threads");
    let skipped = t.h.service.sync_forge(&id).await.unwrap();
    assert!(!skipped.changed);
    assert_eq!(t.forge.called("threads"), before);

    drop(turn);
    t.h.service.sync_forge(&id).await.unwrap();
    assert_eq!(t.forge.called("threads"), before + 1);
    t.h.service
        .set_publish_mode(std::slice::from_ref(&comment), PublishState::Local)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_summary_the_host_refuses_is_not_a_comment_and_a_retry_sends_it_again() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, comment) = comment_on(&t, &review, 3, "Why THREE?").await;
    pending(&t, &[&comment]).await;
    t.forge.fail_summary_once();
    let (id, _) = ids(&review);

    let outcome =
        t.h.service
            .submit_forge_review(&id, "Looks good", ReviewVerdict::Comment, &[])
            .await
            .unwrap();
    assert!(
        outcome.failed.is_empty(),
        "the summary is not one of the comments"
    );
    assert_eq!(
        outcome.summary_error.as_deref(),
        Some("The summary was refused.")
    );
    assert!(!outcome.verdict_applied);
    assert_eq!(
        state_of(&t, &review, &comment).await.publish_state,
        PublishStateDto::Pending,
        "the comment did nothing wrong"
    );

    let outcome =
        t.h.service
            .submit_forge_review(&id, "Looks good", ReviewVerdict::Comment, &[])
            .await
            .unwrap();
    assert_eq!(outcome.summary_error, None);
    assert!(outcome.verdict_applied && outcome.failed.is_empty());
    assert_eq!(
        state_of(&t, &review, &comment).await.publish_state,
        PublishStateDto::Published
    );
}

#[tokio::test]
async fn a_comment_that_is_on_the_host_is_not_taken_out_of_the_review() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (_, first) = comment_on(&t, &review, 3, "Why THREE?").await;
    let (_, second) = comment_on(&t, &review, 5, "And five?").await;
    pending(&t, &[&first, &second]).await;
    t.forge.fail_once(second.as_str());
    let (id, _) = ids(&review);
    t.h.service
        .submit_forge_review(&id, "", ReviewVerdict::Comment, &[])
        .await
        .unwrap();

    // The first has landed on the host and waits there for the review.
    assert!(matches!(
        t.h.service
            .set_publish_mode(std::slice::from_ref(&first), PublishState::Local)
            .await,
        Err(AppError::InvalidInput(_))
    ));
    // The second failed, never reached it, and can be left out.
    t.h.service
        .set_publish_mode(std::slice::from_ref(&second), PublishState::Local)
        .await
        .unwrap();
    assert_eq!(
        state_of(&t, &review, &second).await.publish_state,
        PublishStateDto::Local
    );
}

// ---- resolving and the conversation ----------------------------------------------------------------------------------------

#[tokio::test]
async fn a_thread_on_the_host_is_resolved_and_reopened_there_and_here() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    t.forge.set_threads(vec![thread_at(
        "T1",
        3,
        vec![said("c1", "bob", "Clamp?", 10)],
    )]);
    let (id, _) = ids(&review);
    t.h.service.sync_forge(&id).await.unwrap();
    let found = t.h.service.discussions(&id, None).await.unwrap();
    let discussion = DiscussionId::parse(&found[0].id).unwrap();

    let resolved =
        t.h.service
            .set_forge_resolved(&discussion, true)
            .await
            .unwrap();
    assert_eq!(resolved.state, DiscussionStateDto::Resolved);
    assert!(t.forge.threads_now()[0].resolved);
    let reopened =
        t.h.service
            .set_forge_resolved(&discussion, false)
            .await
            .unwrap();
    assert_eq!(reopened.state, DiscussionStateDto::Open);
    assert!(!t.forge.threads_now()[0].resolved);
}

#[tokio::test]
async fn a_discussion_that_is_not_on_the_host_is_not_resolved_there() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (made, _) = comment_on(&t, &review, 4, "Local").await;
    let discussion = DiscussionId::parse(&made.id).unwrap();
    assert!(matches!(
        t.h.service.set_forge_resolved(&discussion, true).await,
        Err(AppError::InvalidState(_))
    ));
    assert_eq!(t.forge.called("set_resolved"), 0);

    t.forge.set_threads(vec![thread_at(
        "T1",
        3,
        vec![said("c1", "bob", "Clamp?", 10)],
    )]);
    let (id, _) = ids(&review);
    t.h.service.sync_forge(&id).await.unwrap();
    t.forge.set_capabilities(ForgeCapabilities {
        resolve_threads: false,
        ..ForgeCapabilities::default()
    });
    let found = t.h.service.discussions(&id, None).await.unwrap();
    let theirs = found
        .iter()
        .find(|found| found.origin == OriginDto::Forge)
        .unwrap();
    assert!(t
        .h
        .service
        .set_forge_resolved(&DiscussionId::parse(&theirs.id).unwrap(), true)
        .await
        .is_err());
    assert_eq!(t.forge.called("set_resolved"), 0);
}

#[tokio::test]
async fn a_comment_on_the_whole_request_goes_to_its_conversation() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let posted =
        t.h.service
            .post_timeline_comment(&id, "  Thanks, everyone  ")
            .await
            .unwrap();
    let TimelineItemDto::Comment {
        body_md, author, ..
    } = posted
    else {
        panic!("a comment");
    };
    assert_eq!(body_md, "Thanks, everyone");
    assert_eq!(author.login, "me");
    assert!(matches!(
        t.h.service.post_timeline_comment(&id, "   ").await,
        Err(AppError::InvalidInput(_))
    ));
    assert_eq!(t.forge.called("post_timeline_comment"), 1);
}
