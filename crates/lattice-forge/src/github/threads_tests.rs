use lattice_core::domain::git_review::forge_position::{LinePoint, PositionTarget};
use lattice_core::domain::git_review::{CommitId, ForgeHost, ProjectPath, Side};
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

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

fn threads_page(nodes: Vec<Value>, next_cursor: Option<&str>) -> Value {
    json!({ "data": { "repository": { "pullRequest": {
        "headRefOid": "c".repeat(40),
        "reviewThreads": {
            "pageInfo": {
                "hasNextPage": next_cursor.is_some(),
                "endCursor": next_cursor.map_or(Value::Null, |c| json!(c)),
            },
            "nodes": nodes,
        },
    } } } })
}

fn thread_json(id: &str, comments: Vec<Value>, total: usize) -> Value {
    thread_json_paged(id, comments, total, None)
}

fn thread_json_paged(
    id: &str,
    comments: Vec<Value>,
    total: usize,
    next_comment_cursor: Option<&str>,
) -> Value {
    json!({
        "id": id, "isResolved": false, "isOutdated": false, "path": "src/a.rs",
        "line": 7, "originalLine": 7, "diffSide": "RIGHT", "subjectType": "LINE",
        "comments": {
            "totalCount": total,
            "pageInfo": {
                "hasNextPage": next_comment_cursor.is_some(),
                "endCursor": next_comment_cursor.map_or(Value::Null, |c| json!(c)),
            },
            "nodes": comments,
        },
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
        threads_page(vec![thread_json("T1", vec![comment(1, "a")], 1)], None),
    )
    .await;
    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert_eq!(listing.items.len(), 1);
    assert!(!listing.truncated);
}

#[tokio::test]
async fn threads_across_more_than_twenty_pages_are_all_read() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(|request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let page: u32 = body["variables"]["after"]
                .as_str()
                .and_then(|c| c.strip_prefix('c'))
                .and_then(|n| n.parse::<u32>().ok())
                .map_or(1, |n| n + 1);
            let next = (page < 25).then(|| format!("c{page}"));
            ResponseTemplate::new(200).set_body_json(threads_page(
                vec![thread_json(
                    &format!("T{page}"),
                    vec![comment(u64::from(page), "a")],
                    1,
                )],
                next.as_deref(),
            ))
        })
        .mount(&server)
        .await;
    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert_eq!(listing.items.len(), 25);
    assert!(!listing.truncated);
    assert_eq!(server.received_requests().await.unwrap().len(), 25);
}

#[tokio::test]
async fn a_thread_with_more_than_a_hundred_comments_fetches_its_remaining_pages() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(|request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let query = body["query"].as_str().unwrap_or_default();
            if query.contains("node(id: $id)") {
                assert_eq!(body["variables"]["id"], "T1");
                assert_eq!(body["variables"]["after"], "cm100");
                let rest: Vec<Value> = (101..=105u64).map(|id| comment(id, "reply")).collect();
                ResponseTemplate::new(200).set_body_json(json!({
                    "data": { "node": { "comments": {
                        "totalCount": 105,
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": rest,
                    } } }
                }))
            } else {
                let first_hundred: Vec<Value> =
                    (1..=100u64).map(|id| comment(id, "reply")).collect();
                ResponseTemplate::new(200).set_body_json(threads_page(
                    vec![thread_json_paged("T1", first_hundred, 105, Some("cm100"))],
                    None,
                ))
            }
        })
        .mount(&server)
        .await;
    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert_eq!(listing.items.len(), 1);
    assert_eq!(listing.items[0].comments.len(), 105);
    assert!(!listing.truncated);
}

#[tokio::test]
async fn threads_exceeding_paginated_body_limit_are_marked_cut_not_passed_off_as_all() {
    let server = MockServer::start().await;
    let big = "x".repeat(17 * 1024 * 1024);
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(move |request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let page: u32 = body["variables"]["after"]
                .as_str()
                .and_then(|c| c.strip_prefix('c'))
                .and_then(|n| n.parse::<u32>().ok())
                .map_or(1, |n| n + 1);
            let next = format!("c{page}");
            ResponseTemplate::new(200).set_body_json(threads_page(
                vec![thread_json(
                    &format!("T{page}"),
                    vec![comment(u64::from(page), &big)],
                    1,
                )],
                Some(next.as_str()),
            ))
        })
        .mount(&server)
        .await;
    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert!(listing.truncated, "{} threads", listing.items.len());
    assert_eq!(server.received_requests().await.unwrap().len(), 4);
}

#[tokio::test]
async fn a_thread_that_came_with_fewer_comments_than_it_has_makes_the_list_cut() {
    let server = MockServer::start().await;
    serve_graphql(
        &server,
        threads_page(vec![thread_json("T1", vec![comment(1, "a")], 101)], None),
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
    let uri = server.uri();
    let big = "x".repeat(17 * 1024 * 1024);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/12/comments"))
        .respond_with(move |request: &Request| {
            let page: u32 = request
                .url
                .query_pairs()
                .find(|(name, _)| name == "page")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(1);
            let next = page + 1;
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!(
                        "<{uri}/repos/acme/widgets/issues/12/comments?per_page=100&page={next}>; rel=\"next\""
                    )
                    .as_str(),
                )
                .set_body_json(json!([{
                    "id": page,
                    "body": big,
                    "created_at": "2026-12-01T10:00:00Z",
                    "user": { "login": "bob" },
                }]))
        })
        .mount(&server)
        .await;
    for at in [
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
    assert!(
        timeline.truncated,
        "the comments went on past the 64 MiB paginated body guard"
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

// --- 64-bit fullDatabaseId & GHES < 3.16 fallback ----------------------------

fn comment_full_id(id: Value, body: &str) -> Value {
    json!({
        "fullDatabaseId": id,
        "url": "https://github.com/o/r/pull/12#discussion_r2500000001",
        "body": body,
        "createdAt": "2026-12-01T10:00:00Z",
        "updatedAt": "2026-12-01T10:05:00Z",
        "author": { "login": "bob", "avatarUrl": "https://avatars.example/bob", "url": "https://github.com/bob", "name": "Bob" },
        "commit": { "oid": "d".repeat(40) },
        "originalCommit": { "oid": "e".repeat(40) },
    })
}

fn query_text(request: &wiremock::Request) -> String {
    serde_json::from_slice::<Value>(&request.body)
        .ok()
        .and_then(|v| v.get("query").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default()
}

#[tokio::test]
async fn fetch_threads_and_root_comment_read_64_bit_full_database_id_strings() {
    let server = MockServer::start().await;
    let big_id = 3_000_000_001_u64;
    let big_id_str = big_id.to_string();

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|req: &wiremock::Request| {
            let q = query_text(req);
            q.contains("reviewThreads") && q.contains("fullDatabaseId") && !q.contains("databaseId")
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(threads_page(
            vec![thread_json(
                "T_BIG",
                vec![
                    comment_full_id(json!(big_id_str), "First"),
                    comment_full_id(json!(big_id + 1), "Second"),
                ],
                2,
            )],
            None,
        )))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|req: &wiremock::Request| {
            let q = query_text(req);
            q.contains("PullRequestReviewThread")
                && q.contains("fullDatabaseId")
                && !q.contains("databaseId")
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "node": {
                    "comments": { "nodes": [{ "fullDatabaseId": big_id.to_string() }] }
                }
            }
        })))
        .mount(&server)
        .await;

    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert_eq!(listing.items.len(), 1);
    assert_eq!(listing.items[0].comments[0].id, "3000000001");
    assert_eq!(listing.items[0].comments[1].id, "3000000002");

    let root = forge
        .root_comment_id(&ForgeThreadId::new("T_BIG"))
        .await
        .unwrap();
    assert_eq!(root, big_id);
}

#[tokio::test]
async fn fetch_threads_and_root_comment_fall_back_to_database_id_on_older_ghes() {
    let server = MockServer::start().await;
    let schema_err = json!({
        "errors": [{
            "message": "Field 'fullDatabaseId' doesn't exist on type 'PullRequestReviewComment'",
            "extensions": {
                "code": "undefinedField",
                "typeName": "PullRequestReviewComment",
                "fieldName": "fullDatabaseId"
            }
        }]
    });

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|req: &wiremock::Request| query_text(req).contains("fullDatabaseId"))
        .respond_with(ResponseTemplate::new(200).set_body_json(schema_err))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|req: &wiremock::Request| {
            let q = query_text(req);
            q.contains("reviewThreads") && q.contains("databaseId") && !q.contains("fullDatabaseId")
        })
        .respond_with(|req: &wiremock::Request| {
            let after = serde_json::from_slice::<Value>(&req.body)
                .ok()
                .and_then(|v| {
                    v.pointer("/variables/after")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
            if after.is_none() {
                ResponseTemplate::new(200).set_body_json(threads_page(
                    vec![thread_json("T1", vec![comment(101, "Page 1")], 1)],
                    Some("page-2"),
                ))
            } else {
                ResponseTemplate::new(200).set_body_json(threads_page(
                    vec![thread_json("T2", vec![comment(102, "Page 2")], 1)],
                    None,
                ))
            }
        })
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|req: &wiremock::Request| {
            let q = query_text(req);
            q.contains("PullRequestReviewThread")
                && q.contains("databaseId")
                && !q.contains("fullDatabaseId")
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "node": {
                    "comments": { "nodes": [{ "databaseId": 101 }] }
                }
            }
        })))
        .mount(&server)
        .await;

    let (forge, _dir) = github_for(&server);
    let listing = forge.fetch_threads(&cr()).await.unwrap();
    assert_eq!(listing.items.len(), 2);
    assert_eq!(listing.items[0].comments[0].id, "101");
    assert_eq!(listing.items[1].comments[0].id, "102");
    // Page 1 failed on fullDatabaseId, retried with databaseId; page 2 went straight to databaseId.
    assert_eq!(server.received_requests().await.unwrap().len(), 3);

    let root = forge
        .root_comment_id(&ForgeThreadId::new("T1"))
        .await
        .unwrap();
    assert_eq!(root, 101);
}

#[tokio::test]
async fn fetch_threads_does_not_fall_back_on_unrelated_graphql_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(|req: &wiremock::Request| query_text(req).contains("fullDatabaseId"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "errors": [{
                "type": "FORBIDDEN",
                "message": "Resource not accessible by integration"
            }]
        })))
        .mount(&server)
        .await;

    let (forge, _dir) = github_for(&server);
    let err = forge.fetch_threads(&cr()).await.unwrap_err();
    assert!(matches!(
        err,
        lattice_core::shared::error::AppError::HttpStatus { status: 403, .. }
    ));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}
