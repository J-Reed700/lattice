use lattice_core::application::ports::forge::{OutgoingComment, OutgoingReview, OutgoingTarget};
use lattice_core::domain::git_review::forge::ReviewVerdict;
use lattice_core::domain::git_review::forge_position::{DiffPosition, LinePoint, PositionTarget};
use lattice_core::domain::git_review::{CommitId, RepoPath, Side};

use serde_json::json;

use super::*;

fn head() -> CommitId {
    CommitId::parse(&"c".repeat(40)).unwrap()
}

fn on_lines(first: u32, last: u32) -> DiffPosition {
    let point = |line| LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    };
    DiffPosition {
        path: RepoPath::parse("src/a.rs").unwrap(),
        old_path: None,
        target: PositionTarget::Lines {
            start: point(first),
            end: point(last),
        },
    }
}

fn comment(local_id: &str, body: &str, suggestion: Option<&str>) -> OutgoingComment {
    OutgoingComment {
        local_id: local_id.into(),
        body: body.into(),
        suggestion: suggestion.map(str::to_owned),
        target: OutgoingTarget::Thread {
            position: on_lines(5, 7),
            head: head(),
        },
        forge_id: None,
    }
}

fn review(body: &str, verdict: ReviewVerdict, comments: Vec<OutgoingComment>) -> OutgoingReview {
    OutgoingReview {
        submission: "submission-1".into(),
        head: head(),
        body: body.into(),
        body_forge_id: None,
        verdict,
        comments,
    }
}

#[test]
fn a_reviews_marker_is_the_same_for_every_try_at_one_submission() {
    let first = review(
        "Looks good",
        ReviewVerdict::Approve,
        vec![comment("a", "x", None), comment("b", "y", None)],
    );
    let mut retried = first.clone();
    // A retry holds ids from the first try, and may have been edited; it is
    // still the same submission.
    retried.comments[0].forge_id = Some("77".into());
    retried.body_forge_id = Some("88".into());
    retried.body = "Looks good, with a change".into();
    assert_eq!(
        review_marker(&first.submission),
        review_marker(&retried.submission)
    );
    assert!(review_marker(&first.submission).starts_with("<!-- lattice-review:"));
    assert!(review_marker(&first.submission).ends_with(" -->"));
}

#[test]
fn a_new_submission_of_an_equal_review_is_not_mistaken_for_the_old_one() {
    // Approving again, at the same head and with the same words, after
    // changes were requested, is a new submission and sends a new review.
    let before = review("Looks good", ReviewVerdict::Approve, vec![]);
    let mut again = before.clone();
    again.submission = "submission-2".into();
    assert_eq!(
        (&before.body, before.verdict, &before.head),
        (&again.body, again.verdict, &again.head)
    );
    assert_ne!(
        review_marker(&before.submission),
        review_marker(&again.submission)
    );
}

fn posted(id: u64, login: &str, state: &str, body: &str) -> Review {
    serde_json::from_value(
        json!({ "id": id, "user": { "login": login }, "state": state, "body": body }),
    )
    .unwrap()
}

fn marked(who: &str) -> String {
    format!("Looks good\n\n{}", review_marker(who))
}

#[test]
fn the_review_of_a_submission_is_found_by_its_marker() {
    let marker = review_marker("s1");
    let reviews = vec![
        posted(1, "ana", "APPROVED", "An old one"),
        posted(2, "ana", "COMMENTED", &marked("s0")),
        posted(3, "ana", "APPROVED", &marked("s1")),
    ];
    assert_eq!(
        matching_review(reviews, &marker).map(|review| review.id),
        Some(3)
    );
    assert!(matching_review(vec![posted(1, "ana", "APPROVED", "none")], &marker).is_none());
    assert!(matching_review(vec![], &marker).is_none());
}

#[test]
fn a_dismissed_review_is_not_the_one_that_was_sent() {
    let marker = review_marker("s1");
    let reviews = vec![posted(3, "ana", "DISMISSED", &marked("s1"))];
    assert!(matching_review(reviews, &marker).is_none());
}

#[test]
fn a_review_its_author_has_since_followed_with_another_is_not_found() {
    let marker = review_marker("s1");
    let reviews = vec![
        posted(3, "ana", "CHANGES_REQUESTED", &marked("s1")),
        posted(9, "ana", "APPROVED", "Fixed, approving"),
    ];
    assert!(matching_review(reviews, &marker).is_none());
}

#[test]
fn other_peoples_reviews_and_unfinished_ones_do_not_supersede() {
    let marker = review_marker("s1");
    let by_someone_else = vec![
        posted(3, "ana", "APPROVED", &marked("s1")),
        posted(9, "bo", "CHANGES_REQUESTED", "No"),
    ];
    assert_eq!(
        matching_review(by_someone_else, &marker).map(|r| r.id),
        Some(3)
    );
    let unfinished = vec![
        posted(3, "ana", "APPROVED", &marked("s1")),
        posted(9, "ana", "PENDING", "Half a thought"),
    ];
    assert_eq!(matching_review(unfinished, &marker).map(|r| r.id), Some(3));
}

#[test]
fn a_comment_that_cannot_be_sent_as_written_is_found_before_anything_is_sent() {
    let reply = |suggestion: Option<&str>| OutgoingComment {
        local_id: "r".into(),
        body: "Agreed".into(),
        suggestion: suggestion.map(str::to_owned),
        target: OutgoingTarget::Reply {
            thread: ForgeThreadId::new("PRRT_1"),
            resolve_thread: false,
        },
        forge_id: None,
    };
    assert!(check_sendable(&reply(None)).is_ok());
    assert!(
        check_sendable(&reply(Some("x\n"))).is_err(),
        "a reply can't carry a suggestion"
    );

    let on_file = |suggestion: Option<&str>| OutgoingComment {
        local_id: "f".into(),
        body: "Needs a title".into(),
        suggestion: suggestion.map(str::to_owned),
        target: OutgoingTarget::Thread {
            position: DiffPosition::file(RepoPath::parse("docs/new.md").unwrap(), None),
            head: head(),
        },
        forge_id: None,
    };
    assert!(check_sendable(&on_file(None)).is_ok());
    assert!(
        check_sendable(&on_file(Some("x\n"))).is_err(),
        "nor can a file comment"
    );

    // A place GitHub can't name: a line with no number.
    let nowhere = LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: None,
    };
    let mut lost = comment("l", "x", None);
    lost.target = OutgoingTarget::Thread {
        position: DiffPosition {
            path: RepoPath::parse("src/a.rs").unwrap(),
            old_path: None,
            target: PositionTarget::Lines {
                start: nowhere,
                end: nowhere,
            },
        },
        head: head(),
    };
    assert!(check_sendable(&lost).is_err());
}

#[test]
fn a_verdict_is_the_event_github_names() {
    assert_eq!(event_of(ReviewVerdict::Comment), "COMMENT");
    assert_eq!(event_of(ReviewVerdict::Approve), "APPROVE");
    assert_eq!(event_of(ReviewVerdict::RequestChanges), "REQUEST_CHANGES");
}

#[test]
fn a_suggestion_is_written_in_githubs_fence_after_the_comment() {
    let with = comment("a", "Use two.", Some("let a = 2;\n"));
    let text = text_of(&with, Some(&on_lines(5, 5))).unwrap();
    assert_eq!(text, "Use two.\n\n```suggestion\nlet a = 2;\n```");
    let without = comment("a", "Use two.", None);
    assert_eq!(
        text_of(&without, Some(&on_lines(5, 5))).unwrap(),
        "Use two."
    );
}

#[test]
fn a_suggestion_needs_new_lines_and_a_reply_cannot_carry_one() {
    let with = comment("a", "x", Some("y\n"));
    assert!(text_of(&with, None).is_err());
    let file = DiffPosition::file(RepoPath::parse("src/a.rs").unwrap(), None);
    assert!(text_of(&with, Some(&file)).is_err());
    let removed = DiffPosition {
        path: RepoPath::parse("src/a.rs").unwrap(),
        old_path: None,
        target: PositionTarget::Lines {
            start: LinePoint {
                side: Side::Base,
                old_line: Some(3),
                new_line: None,
            },
            end: LinePoint {
                side: Side::Base,
                old_line: Some(3),
                new_line: None,
            },
        },
    };
    assert!(text_of(&with, Some(&removed)).is_err());
}

#[test]
fn a_comment_inside_a_review_names_no_commit() {
    let line = review_line(&comment("a", "x", None), &on_lines(5, 7)).unwrap();
    let value = serde_json::to_value(&line).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "body": "x", "path": "src/a.rs", "line": 7, "side": "RIGHT", "start_line": 5, "start_side": "RIGHT" })
    );
}
