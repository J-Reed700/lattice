//! GitHub's recorded responses, mounted on the mock server.
//!
//! The change request is `acme/widgets#12`, "Add column strip". The fixtures
//! under `tests/fixtures/github/` are shaped as GitHub's REST and GraphQL
//! documentation shows them, with the fields a real answer has beyond the
//! ones the adapter reads.

use serde_json::{json, Value};
use wiremock::matchers::{
    body_string_contains, header, method, path, query_param, query_param_contains,
    query_param_is_missing,
};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::{fixture, Flaky, HEAD, MERGE_BASE, START};

/// A code thread that exists on the forge, for replies to go to.
pub const THREAD_ID: &str = "PRRT_kwDOA1";

const PULL: &str = "/repos/acme/widgets/pulls/12";

fn fx(name: &str) -> Value {
    fixture("github", name)
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

fn created(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(201).set_body_json(body)
}

async fn get(server: &MockServer, at: &str, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(response)
        .mount(server)
        .await;
}

async fn post(server: &MockServer, at: &str, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path(at))
        .respond_with(response)
        .mount(server)
        .await;
}

/// A GraphQL request whose query holds `needle`.
async fn graphql(server: &MockServer, needle: &'static str, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains(needle))
        .respond_with(response)
        .mount(server)
        .await;
}

/// An endpoint with an ETag: asked with it, a 304; otherwise the body.
async fn conditional(server: &MockServer, at: &str, etag: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(at))
        .and(header("if-none-match", etag))
        .respond_with(ResponseTemplate::new(304))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", etag)
                .set_body_json(body),
        )
        .mount(server)
        .await;
}

pub async fn whoami(server: &MockServer) {
    get(server, "/user", ok(fx("whoami.json"))).await;
}

pub async fn change_request(server: &MockServer) {
    whoami(server).await;
    conditional(server, PULL, "\"pull-v1\"", fx("pull.json")).await;
    conditional(
        server,
        &format!("{PULL}/reviews"),
        "\"reviews-v1\"",
        fx("reviews.json"),
    )
    .await;
    conditional(
        server,
        &format!("/repos/acme/widgets/commits/{HEAD}/check-runs"),
        "\"checks-v1\"",
        fx("check_runs.json"),
    )
    .await;
    conditional(
        server,
        &format!("/repos/acme/widgets/commits/{HEAD}/status"),
        "\"status-v1\"",
        fx("status.json"),
    )
    .await;
    get(
        server,
        &format!("/repos/acme/widgets/compare/{START}...{HEAD}"),
        ok(fx("compare.json")),
    )
    .await;
}

pub async fn files(server: &MockServer) {
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path(format!("{PULL}/files")))
        .and(query_param_is_missing("page"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!("<{uri}{PULL}/files?per_page=100&page=2>; rel=\"next\", <{uri}{PULL}/files?per_page=100&page=2>; rel=\"last\"").as_str(),
                )
                .set_body_json(fx("files_page1.json")),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{PULL}/files")))
        .and(query_param("page", "2"))
        .respond_with(ok(fx("files_page2.json")))
        .mount(server)
        .await;
    // The directories the changed files were in give the old blob ids (at
    // the base commit) and every file's mode (at the head).
    for (dir, commit, listing) in [
        ("src", MERGE_BASE, "contents_src.json"),
        ("lib", MERGE_BASE, "contents_lib.json"),
        ("src", HEAD, "contents_head_src.json"),
        ("docs", HEAD, "contents_head_docs.json"),
        ("lib", HEAD, "contents_head_lib.json"),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/acme/widgets/contents/{dir}")))
            .and(query_param("ref", commit))
            .respond_with(ok(fx(listing)))
            .mount(server)
            .await;
    }
}

/// A list of added files that never ends, for the forge's cap.
pub async fn many_files(server: &MockServer) {
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path(format!("{PULL}/files")))
        .respond_with(move |request: &Request| {
            let page: u32 = request
                .url
                .query_pairs()
                .find(|(name, _)| name == "page")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(1);
            let files: Vec<Value> = (0..100u32)
                .map(|index| {
                    let number = (page - 1) * 100 + index + 1;
                    json!({
                        "sha": format!("{number:040x}"),
                        "filename": format!("gen/f{number}.txt"),
                        "status": "added",
                        "additions": 1, "deletions": 0, "changes": 1,
                    })
                })
                .collect();
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!(
                        "<{uri}{PULL}/files?per_page=100&page={}>; rel=\"next\"",
                        page + 1
                    )
                    .as_str(),
                )
                .set_body_json(files)
        })
        .mount(server)
        .await;
    // The head's listing of the one directory they are all in.
    let entries: Vec<Value> = (1..=3_000u32)
        .map(|number| {
            json!({
                "name": format!("f{number}.txt"),
                "path": format!("gen/f{number}.txt"),
                "sha": format!("{number:040x}"),
                "size": 1,
                "type": "file",
            })
        })
        .collect();
    get(
        server,
        "/repos/acme/widgets/contents/gen",
        ok(Value::Array(entries)),
    )
    .await;
}

pub async fn file_text(server: &MockServer, file: &str, commit: &str, bytes: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/contents/{file}")))
        .and(query_param("ref", commit))
        .and(header("accept", "application/vnd.github.raw+json"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
        .mount(server)
        .await;
}

pub async fn missing_file(server: &MockServer, file: &str, commit: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/contents/{file}")))
        .and(query_param("ref", commit))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com/rest/repos/contents#get-repository-content",
        })))
        .mount(server)
        .await;
}

pub async fn commits(server: &MockServer) {
    get(server, &format!("{PULL}/commits"), ok(fx("commits.json"))).await;
}

pub async fn threads(server: &MockServer) {
    graphql(server, "reviewThreads", ok(fx("graphql_threads.json"))).await;
}

pub async fn timeline(server: &MockServer) {
    get(
        server,
        "/repos/acme/widgets/issues/12/comments",
        ok(fx("issue_comments.json")),
    )
    .await;
    get(server, &format!("{PULL}/reviews"), ok(fx("reviews.json"))).await;
    get(
        server,
        "/repos/acme/widgets/issues/12/events",
        ok(fx("issue_events.json")),
    )
    .await;
    commits(server).await;
}

pub async fn head(server: &MockServer, sha: &str) {
    let mut pull = fx("pull.json");
    pull["head"]["sha"] = json!(sha);
    get(server, PULL, ok(pull)).await;
}

pub async fn publishing(server: &MockServer, flaky: Flaky) {
    head(server, HEAD).await;
    // A reply goes to its thread's first comment.
    graphql(
        server,
        "PullRequestReviewThread",
        ok(fx("graphql_root_comment.json")),
    )
    .await;
    let replies = format!("{PULL}/comments/101/replies");
    if flaky == Flaky::ReplyOnce {
        Mock::given(method("POST"))
            .and(path(replies.as_str()))
            .respond_with(
                ResponseTemplate::new(500).set_body_json(json!({ "message": "Server Error" })),
            )
            .up_to_n_times(1)
            .mount(server)
            .await;
    }
    post(server, &replies, created(fx("review_comment_reply.json"))).await;
    post(
        server,
        &format!("{PULL}/comments"),
        created(fx("review_comment_file.json")),
    )
    .await;
    graphql(server, "reviewThreads", ok(fx("graphql_threads.json"))).await;
    // Nothing of this review has been posted yet: the look for the markers of
    // an earlier try finds nothing.
    get(server, &format!("{PULL}/comments"), ok(json!([]))).await;
    get(server, &format!("{PULL}/reviews"), ok(json!([]))).await;
    post(
        server,
        &format!("{PULL}/reviews"),
        ok(fx("review_submitted.json")),
    )
    .await;
    get(
        server,
        &format!("{PULL}/reviews/555/comments"),
        ok(fx("review_comments_555.json")),
    )
    .await;
}

pub async fn published_already(server: &MockServer, body: &str) {
    head(server, HEAD).await;
    let mut earlier = fx("review_submitted.json");
    earlier["body"] = json!(body);
    get(server, &format!("{PULL}/reviews"), ok(json!([earlier]))).await;
    get(
        server,
        &format!("{PULL}/reviews/555/comments"),
        ok(fx("review_comments_555.json")),
    )
    .await;
    Mock::given(method("POST"))
        .and(path(format!("{PULL}/reviews")))
        .respond_with(ok(fx("review_submitted.json")))
        .expect(0)
        .mount(server)
        .await;
}

/// A review the same user made on the pull request before, whose summary
/// carries `marker`: another submission's.
pub async fn earlier_review(server: &MockServer, marker: &str) {
    let mut earlier = fx("review_submitted.json");
    earlier["body"] = json!(format!("Overall: good.\n\n{marker}"));
    get(server, &format!("{PULL}/reviews"), ok(json!([earlier]))).await;
}

/// The reply "Reply one" is already on the pull request, posted by an earlier
/// try whose answer was lost, and marked as the comment `local_id`.
pub async fn reply_already_there(server: &MockServer, local_id: &str) {
    let mut reply = fx("review_comment_reply.json");
    reply["body"] = json!(format!("Reply one\n\n<!-- lattice-comment:{local_id} -->"));
    get(server, &format!("{PULL}/comments"), ok(json!([reply]))).await;
}

pub async fn comment_now(server: &MockServer) {
    head(server, HEAD).await;
    get(server, &format!("{PULL}/comments"), ok(json!([]))).await;
    post(
        server,
        &format!("{PULL}/comments"),
        created(fx("review_comment_new_thread.json")),
    )
    .await;
    graphql(server, "reviewThreads", ok(fx("graphql_threads.json"))).await;
    graphql(
        server,
        "PullRequestReviewThread",
        ok(fx("graphql_root_comment.json")),
    )
    .await;
    post(
        server,
        &format!("{PULL}/comments/101/replies"),
        created(fx("review_comment_reply.json")),
    )
    .await;
}

pub async fn resolution(server: &MockServer) {
    // The reopening query holds the resolving query's name, so it goes first.
    graphql(
        server,
        "unresolveReviewThread",
        ok(fx("graphql_reopened.json")),
    )
    .await;
    graphql(
        server,
        "resolveReviewThread",
        ok(fx("graphql_resolved.json")),
    )
    .await;
}

pub async fn conversation_comment(server: &MockServer) {
    post(
        server,
        "/repos/acme/widgets/issues/12/comments",
        created(fx("issue_comment_created.json")),
    )
    .await;
}

pub async fn list(server: &MockServer) {
    // Which of them wait on the token's user is its own search.
    let mut waiting = fx("search_pulls.json");
    waiting["items"] = json!([waiting["items"][0].clone()]);
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .and(query_param_contains("q", "review-requested:@me"))
        .respond_with(ok(waiting))
        .mount(server)
        .await;
    get(server, "/search/issues", ok(fx("search_pulls.json"))).await;
    whoami(server).await;
}
