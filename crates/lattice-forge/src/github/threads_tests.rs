use lattice_core::domain::git_review::forge_position::{LinePoint, PositionTarget};
use lattice_core::domain::git_review::{CommitId, ForgeHost, ProjectPath, Side};
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::test_support::github_for;

fn head() -> CommitId {
    CommitId::parse(&"c".repeat(40)).unwrap()
}

fn comment(id: u64, body: &str) -> Value {
    json!({
        "databaseId": id,
        "url": format!("https://github.com/o/r/pull/12#discussion_r{id}"),
        "body": body,
        "createdAt": "2026-12-01T10:00:00Z",
        "updatedAt": "2026-12-01T10:05:00Z",
        "author": { "login": "bob", "avatarUrl": "https://avatars.example/bob", "url": "https://github.com/bob", "name": "Bob" },
        "commit": { "oid": "d".repeat(40) },
        "originalCommit": { "oid": "e".repeat(40) },
    })
}

fn node(extra: Value) -> GqlThread {
    let mut base = json!({
        "id": "PRRT_1",
        "isResolved": false,
        "isOutdated": false,
        "path": "src/a.rs",
        "line": 7,
        "originalLine": 7,
        "startLine": null,
        "originalStartLine": null,
        "diffSide": "RIGHT",
        "startDiffSide": null,
        "subjectType": "LINE",
        "comments": { "nodes": [comment(101, "Why?"), comment(102, "Because.")] },
    });
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    serde_json::from_value(base).unwrap()
}

fn lines_of(thread: &ForgeThread) -> (LinePoint, LinePoint) {
    match thread.position.target {
        PositionTarget::Lines { start, end } => (start, end),
        PositionTarget::File => panic!("expected lines"),
    }
}

fn added(line: u32) -> LinePoint {
    LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    }
}

#[test]
fn a_live_thread_is_at_its_current_line_on_the_head() {
    let thread = thread_from(node(json!({ "isResolved": true })), &head()).unwrap();
    assert_eq!(thread.id.as_str(), "PRRT_1");
    assert!(thread.resolved && !thread.outdated);
    assert_eq!(thread.position.path.as_str(), "src/a.rs");
    assert_eq!(lines_of(&thread), (added(7), added(7)));
    assert_eq!(thread.commit, Some(head()));
    assert_eq!(
        thread.url.as_deref(),
        Some("https://github.com/o/r/pull/12#discussion_r101")
    );
    let ids: Vec<&str> = thread.comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["101", "102"]);
    assert_eq!(thread.comments[0].author.login, "bob");
    assert_eq!(thread.comments[0].author.name.as_deref(), Some("Bob"));
}

#[test]
fn an_outdated_thread_keeps_where_and_on_what_it_was_made() {
    let thread = thread_from(
        node(
            json!({ "isOutdated": true, "line": null, "originalLine": 5, "originalStartLine": 4 }),
        ),
        &head(),
    )
    .unwrap();
    assert!(thread.outdated);
    assert_eq!(lines_of(&thread), (added(4), added(5)));
    assert_eq!(thread.commit, CommitId::parse(&"e".repeat(40)).ok());
}

#[test]
fn a_range_starts_at_its_first_line_and_sides_are_read_per_end() {
    let range = thread_from(node(json!({ "startLine": 5, "line": 7 })), &head()).unwrap();
    assert_eq!(lines_of(&range), (added(5), added(7)));
    let mixed = thread_from(
        node(json!({ "startLine": 4, "line": 6, "startDiffSide": "LEFT", "diffSide": "RIGHT" })),
        &head(),
    )
    .unwrap();
    let (start, end) = lines_of(&mixed);
    assert_eq!(
        start,
        LinePoint {
            side: Side::Base,
            old_line: Some(4),
            new_line: None
        }
    );
    assert_eq!(end, added(6));
}

#[test]
fn a_thread_on_the_left_is_on_the_base_side() {
    let thread = thread_from(node(json!({ "diffSide": "LEFT", "line": 9 })), &head()).unwrap();
    let (start, end) = lines_of(&thread);
    let removed = LinePoint {
        side: Side::Base,
        old_line: Some(9),
        new_line: None,
    };
    assert_eq!((start, end), (removed, removed));
}

#[test]
fn a_comment_on_a_whole_file_has_no_lines() {
    let thread = thread_from(
        node(json!({ "subjectType": "FILE", "line": null, "originalLine": null })),
        &head(),
    )
    .unwrap();
    assert_eq!(thread.position.target, PositionTarget::File);
    // A thread that names no line at all is on its file too.
    let lineless =
        thread_from(node(json!({ "line": null, "originalLine": null })), &head()).unwrap();
    assert_eq!(lineless.position.target, PositionTarget::File);
}

#[test]
fn a_suggestion_is_taken_out_of_the_comment() {
    let body = "Prefer this.\n\n```suggestion\nlet a = 2;\n```";
    let mut with_suggestion = node(json!({}));
    with_suggestion.comments.nodes = vec![serde_json::from_value(comment(101, body)).unwrap()];
    let thread = thread_from(with_suggestion, &head()).unwrap();
    assert_eq!(thread.comments[0].body, "Prefer this.");
    assert_eq!(
        thread.comments[0].suggestion.as_deref(),
        Some("let a = 2;\n")
    );
}

#[test]
fn a_thread_with_nothing_to_place_is_left_out() {
    let mut empty = node(json!({}));
    empty.comments.nodes = vec![None];
    assert!(thread_from(empty, &head()).is_none());
    assert!(thread_from(node(json!({ "path": "../escape" })), &head()).is_none());
    // A comment GitHub gave no id for can't be kept; a thread of only those is gone.
    let mut unnumbered = node(json!({}));
    let mut without_id = comment(1, "x");
    without_id["databaseId"] = Value::Null;
    unnumbered.comments.nodes = vec![serde_json::from_value(without_id).unwrap()];
    assert!(thread_from(unnumbered, &head()).is_none());
}

#[test]
fn a_deleted_author_is_the_ghost() {
    let mut ghosted = node(json!({}));
    let mut orphan = comment(101, "gone");
    orphan["author"] = Value::Null;
    ghosted.comments.nodes = vec![serde_json::from_value(orphan).unwrap()];
    let thread = thread_from(ghosted, &head()).unwrap();
    assert_eq!(thread.comments[0].author.login, "ghost");
}

// --- A viewer's pending review (FG-F11) --------------------------------------

fn pending(id: u64, body: &str) -> Value {
    let mut pending = comment(id, body);
    pending["state"] = json!("PENDING");
    pending
}

fn submitted(id: u64, body: &str) -> Value {
    let mut submitted = comment(id, body);
    submitted["state"] = json!("SUBMITTED");
    submitted
}

fn with_comments(nodes: Vec<Value>) -> GqlThread {
    node(json!({ "comments": { "totalCount": nodes.len(), "nodes": nodes } }))
}

#[test]
fn comments_of_the_viewers_unfinished_review_are_not_imported() {
    // A thread made only of them is nobody else's to see yet.
    let draft = with_comments(vec![pending(201, "Draft remark")]);
    assert!(thread_from(draft, &head()).is_none());

    // A pending reply is left out of a thread others can see.
    let mixed = with_comments(vec![submitted(101, "Why?"), pending(202, "Draft reply")]);
    let thread = thread_from(mixed, &head()).unwrap();
    let ids: Vec<&str> = thread.comments.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["101"]);

    // A comment with no state at all (an older server) is shown.
    let unstated = with_comments(vec![comment(101, "Why?")]);
    assert_eq!(thread_from(unstated, &head()).unwrap().comments.len(), 1);
}

#[test]
fn a_thread_with_more_comments_than_came_is_said_to_be_cut() {
    let whole = node(
        json!({ "comments": { "totalCount": 2, "nodes": [comment(1, "a"), comment(2, "b")] } }),
    );
    assert!(!has_unread_comments(&whole));
    let cut = node(
        json!({ "comments": { "totalCount": 130, "nodes": [comment(1, "a"), comment(2, "b")] } }),
    );
    assert!(has_unread_comments(&cut));
    // A server that sends no count says nothing is missing.
    let uncounted = node(json!({ "comments": { "nodes": [comment(1, "a")] } }));
    assert!(!has_unread_comments(&uncounted));
}

// --- Merged and closed (FG-F9) -------------------------------------------------

fn state(state: ChangeRequestState, at: i64) -> TimelineItem {
    TimelineItem::State {
        state,
        by: None,
        at,
    }
}

#[test]
fn a_merge_is_not_also_a_close() {
    let mut items = vec![
        state(ChangeRequestState::Closed, 1_000),
        state(ChangeRequestState::Open, 2_000),
        state(ChangeRequestState::Closed, 5_000),
        state(ChangeRequestState::Merged, 5_000),
    ];
    drop_closed_at_merge(&mut items);
    let kinds: Vec<(ChangeRequestState, i64)> = items
        .iter()
        .filter_map(|item| match item {
            TimelineItem::State { state, at, .. } => Some((*state, *at)),
            _ => None,
        })
        .collect();
    // The close beside the merge is gone; an earlier close and reopen stay.
    assert_eq!(
        kinds,
        [
            (ChangeRequestState::Closed, 1_000),
            (ChangeRequestState::Open, 2_000),
            (ChangeRequestState::Merged, 5_000),
        ]
    );
}

#[test]
fn a_close_within_a_second_of_the_merge_is_the_same_moment() {
    let mut items = vec![
        state(ChangeRequestState::Closed, 4_400),
        state(ChangeRequestState::Merged, 5_000),
        state(ChangeRequestState::Closed, 9_000),
    ];
    drop_closed_at_merge(&mut items);
    assert_eq!(items.len(), 2);
    let mut unmerged = vec![state(ChangeRequestState::Closed, 4_400)];
    drop_closed_at_merge(&mut unmerged);
    assert_eq!(unmerged.len(), 1, "a close with no merge is a close");
}

// --- Lattice's markers are not shown (FG-F2) ------------------------------------

#[test]
fn a_comment_lattice_sent_is_read_back_without_its_marker() {
    let body = "Prefer this.\n\n```suggestion\nlet n = 2;\n```\n\n<!-- lattice-comment:c1 -->";
    let mut marked = node(json!({}));
    marked.comments.nodes = vec![serde_json::from_value(comment(101, body)).unwrap()];
    let thread = thread_from(marked, &head()).unwrap();
    assert_eq!(thread.comments[0].body, "Prefer this.");
    assert_eq!(
        thread.comments[0].suggestion.as_deref(),
        Some("let n = 2;\n")
    );
    assert_eq!(thread.comments[0].suggestion_span, None);
}

// --- What a read cut short says so (FG-F5) --------------------------------------

fn cr() -> ChangeRequestRef {
    ChangeRequestRef::new(
        ForgeHost::parse("github.test").unwrap(),
        ProjectPath::parse("acme/widgets").unwrap(),
        12,
    )
    .unwrap()
}

fn threads_page(nodes: Vec<Value>, more: bool) -> Value {
    json!({ "data": { "repository": { "pullRequest": {
        "headRefOid": "c".repeat(40),
        "reviewThreads": {
            "pageInfo": { "hasNextPage": more, "endCursor": if more { json!("next") } else { Value::Null } },
            "nodes": nodes,
        },
    } } } })
}

fn thread_json(id: &str, comments: Vec<Value>, total: usize) -> Value {
    json!({
        "id": id, "isResolved": false, "isOutdated": false, "path": "src/a.rs",
        "line": 7, "originalLine": 7, "diffSide": "RIGHT", "subjectType": "LINE",
        "comments": { "totalCount": total, "nodes": comments },
    })
}

async fn serve_graphql(server: &MockServer, body: Value) {
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

#[tokio::test]
async fn threads_that_were_all_read_are_not_marked_cut() {
    let server = MockServer::start().await;
    serve_graphql(
        &server,
        threads_page(vec![thread_json("T1", vec![comment(1, "a")], 1)], false),
    )
    .await;
    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert_eq!(listing.items.len(), 1);
    assert!(!listing.truncated);
}

#[tokio::test]
async fn threads_the_forge_has_more_of_are_marked_cut_not_passed_off_as_all() {
    let server = MockServer::start().await;
    // Every page says another follows: the twenty pages read are not all.
    serve_graphql(
        &server,
        threads_page(vec![thread_json("T1", vec![comment(1, "a")], 1)], true),
    )
    .await;
    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert!(listing.truncated, "{} threads", listing.items.len());
    assert_eq!(server.received_requests().await.unwrap().len(), 20);
}

#[tokio::test]
async fn a_thread_that_came_with_fewer_comments_than_it_has_makes_the_list_cut() {
    let server = MockServer::start().await;
    serve_graphql(
        &server,
        threads_page(vec![thread_json("T1", vec![comment(1, "a")], 101)], false),
    )
    .await;
    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert_eq!(listing.items.len(), 1);
    assert!(listing.truncated);
}

#[tokio::test]
async fn a_conversation_with_more_than_was_read_is_marked_cut() {
    let server = MockServer::start().await;
    let list = |at: &str, body: Value, next: bool| {
        let mut response = ResponseTemplate::new(200).set_body_json(body);
        if next {
            response = response.insert_header(
                "link",
                format!("<{}{at}?per_page=100&page=2>; rel=\"next\"", server.uri()).as_str(),
            );
        }
        (at.to_owned(), response)
    };
    for (at, response) in [
        list("/repos/acme/widgets/issues/12/comments", json!([]), true),
        list("/repos/acme/widgets/pulls/12/reviews", json!([]), false),
        list("/repos/acme/widgets/issues/12/events", json!([]), false),
        list("/repos/acme/widgets/pulls/12/commits", json!([]), false),
    ] {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(response)
            .mount(&server)
            .await;
    }
    let (forge, _dir) = github_for(&server);
    let timeline = forge.read_timeline(&cr()).await.unwrap();
    assert!(
        timeline.truncated,
        "the comments went on past what was read"
    );
}

#[tokio::test]
async fn a_conversation_that_was_all_read_is_not_marked_cut() {
    let server = MockServer::start().await;
    for at in [
        "/repos/acme/widgets/issues/12/comments",
        "/repos/acme/widgets/pulls/12/reviews",
        "/repos/acme/widgets/issues/12/events",
        "/repos/acme/widgets/pulls/12/commits",
    ] {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
    }
    let (forge, _dir) = github_for(&server);
    let timeline = forge.read_timeline(&cr()).await.unwrap();
    assert!(!timeline.truncated);
    assert!(timeline.items.is_empty());
}

#[tokio::test]
async fn a_pull_requests_250_commits_are_the_most_github_lists_and_say_so() {
    let server = MockServer::start().await;
    let commits: Vec<Value> = (0..250u32)
        .map(|n| {
            json!({
                "sha": format!("{n:040x}"),
                "commit": { "message": format!("commit {n}"), "author": null },
                "parents": [],
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/12/commits"))
        .respond_with(ResponseTemplate::new(200).set_body_json(commits))
        .mount(&server)
        .await;
    let (forge, _dir) = github_for(&server);
    let listing = forge.list_commits(&cr()).await.unwrap();
    assert_eq!(listing.items.len(), 250);
    assert!(listing.truncated, "GitHub stops at 250 without saying so");
}
