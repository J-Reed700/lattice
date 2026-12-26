//! GitLab's recorded responses, mounted on the mock server.
//!
//! The change request is `acme/team/widgets!12`, "Add column strip". GitLab
//! names a project by its path with every `/` encoded, so the project is
//! `acme%2Fteam%2Fwidgets` in each address, and a file's path in an address
//! is one such segment too (`src%2Fa.rs`). The fixtures under
//! `tests/fixtures/gitlab/` are shaped as GitLab's REST v4 documentation shows
//! them, with the fields a real answer has beyond the ones the adapter reads.
//!
//! GitLab has no ETags the adapter relies on, so every answer here is a plain
//! one, and the same answer each time it is asked for.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use wiremock::matchers::{
    body_partial_json, header, method, path, query_param, query_param_is_missing,
};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::{fixture, Flaky, HEAD, MERGE_BASE};

/// A code thread that exists on the forge, for replies to go to: the id of
/// the first discussion in `discussions.json`.
pub const THREAD_ID: &str = "aa43bb242ff659cbd0b39e597eff865ddb6a6d1e";

const PROJECT: &str = "/api/v4/projects/acme%2Fteam%2Fwidgets";
const MR: &str = "/api/v4/projects/acme%2Fteam%2Fwidgets/merge_requests/12";
/// The id of the merge request's head pipeline in `merge_request.json`.
const PIPELINE: u32 = 9001;

fn fx(name: &str) -> Value {
    fixture("gitlab", name)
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

/// A file's path as one segment of an address.
fn encoded(file: &str) -> String {
    file.replace('/', "%2F")
}

/// The page a list request asks for; the first when it doesn't say.
fn page_of(request: &Request) -> u32 {
    request
        .url
        .query_pairs()
        .find(|(name, _)| name == "page")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(1)
}

pub async fn whoami(server: &MockServer) {
    get(server, "/api/v4/user", ok(fx("whoami.json"))).await;
}

pub async fn change_request(server: &MockServer) {
    whoami(server).await;
    get(server, MR, ok(fx("merge_request.json"))).await;
    get(server, &format!("{MR}/approvals"), ok(fx("approvals.json"))).await;
    commits(server).await;
    get(
        server,
        &format!("{PROJECT}/pipelines/{PIPELINE}/jobs"),
        ok(fx("pipeline_jobs.json")),
    )
    .await;
}

pub async fn files(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path(format!("{MR}/diffs")))
        .and(query_param_is_missing("page"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-page", "1")
                .insert_header("x-next-page", "2")
                .set_body_json(fx("diffs_page1.json")),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{MR}/diffs")))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-page", "2")
                .set_body_json(fx("diffs_page2.json")),
        )
        .mount(server)
        .await;
    // GitLab's diff names no blob ids. The directories the changed files were
    // in, listed at the commit each side is read at, give them.
    for (dir, commit, listing) in [
        ("src", MERGE_BASE, "tree_base_src.json"),
        ("lib", MERGE_BASE, "tree_base_lib.json"),
        ("src", HEAD, "tree_head_src.json"),
        ("docs", HEAD, "tree_head_docs.json"),
        ("lib", HEAD, "tree_head_lib.json"),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("{PROJECT}/repository/tree")))
            .and(query_param("path", dir))
            .and(query_param("ref", commit))
            .respond_with(ok(fx(listing)))
            .mount(server)
            .await;
    }
}

/// The directory the generated files of one page of the list are in: one
/// directory a page, so a listing can answer for exactly those files.
fn generated_dir(page: u32) -> String {
    format!("gen/d{page}")
}

/// The number of the `index`th generated file of `page`, from 1.
fn generated_number(page: u32, index: u32) -> u32 {
    page.saturating_sub(1) * 100 + index + 1
}

/// A list of added files that never ends, bounded by the client's 64 MiB
/// paginated-body OOM guard (`PAGES_BODY_LIMIT`).
pub async fn many_files(server: &MockServer) {
    let diff = format!("@@ -0,0 +1 @@\n+{}\n", "x".repeat(12 * 1024));
    Mock::given(method("GET"))
        .and(path(format!("{MR}/diffs")))
        .respond_with(move |request: &Request| {
            let page = page_of(request);
            let files: Vec<Value> = (0..100u32)
                .map(|index| {
                    let number = generated_number(page, index);
                    let name = format!("{}/f{number}.txt", generated_dir(page));
                    json!({
                        "old_path": name,
                        "new_path": name,
                        "a_mode": "0",
                        "b_mode": "100644",
                        "diff": diff,
                        "new_file": true,
                        "renamed_file": false,
                        "deleted_file": false,
                        "generated_file": false,
                    })
                })
                .collect();
            let next = (page + 1).to_string();
            ResponseTemplate::new(200)
                .insert_header("x-page", page.to_string().as_str())
                .insert_header("x-next-page", next.as_str())
                .set_body_json(files)
        })
        .mount(server)
        .await;
    // Each directory lists the hundred files of its page, as they are at the
    // head.
    Mock::given(method("GET"))
        .and(path(format!("{PROJECT}/repository/tree")))
        .and(query_param("ref", HEAD))
        .respond_with(|request: &Request| {
            let dir = request
                .url
                .query_pairs()
                .find(|(name, _)| name == "path")
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default();
            let page: u32 = dir
                .rsplit_once("/d")
                .and_then(|(_, number)| number.parse().ok())
                .unwrap_or(0);
            let entries: Vec<Value> = (0..100u32)
                .map(|index| {
                    let number = generated_number(page, index);
                    json!({
                        "id": format!("{number:040x}"),
                        "name": format!("f{number}.txt"),
                        "type": "blob",
                        "path": format!("{dir}/f{number}.txt"),
                        "mode": "100644",
                    })
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(entries)
        })
        .mount(server)
        .await;
}

pub async fn file_text(server: &MockServer, file: &str, commit: &str, bytes: Vec<u8>) {
    Mock::given(method("GET"))
        .and(path(format!(
            "{PROJECT}/repository/files/{}/raw",
            encoded(file)
        )))
        .and(query_param("ref", commit))
        .and(header("accept", "application/octet-stream"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
        .mount(server)
        .await;
}

pub async fn missing_file(server: &MockServer, file: &str, commit: &str) {
    Mock::given(method("GET"))
        .and(path(format!(
            "{PROJECT}/repository/files/{}/raw",
            encoded(file)
        )))
        .and(query_param("ref", commit))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({ "message": "404 File Not Found" })),
        )
        .mount(server)
        .await;
}

pub async fn commits(server: &MockServer) {
    get(server, &format!("{MR}/commits"), ok(fx("commits.json"))).await;
}

pub async fn threads(server: &MockServer) {
    get(
        server,
        &format!("{MR}/discussions"),
        ok(fx("discussions.json")),
    )
    .await;
}

/// The conversation is the same discussions the code threads come from, and
/// the commits.
pub async fn timeline(server: &MockServer) {
    threads(server).await;
    commits(server).await;
}

pub async fn head(server: &MockServer, sha: &str) {
    let mut request = fx("merge_request.json");
    request["diff_refs"]["head_sha"] = json!(sha);
    request["sha"] = json!(sha);
    request["head_pipeline"]["sha"] = json!(sha);
    get(server, MR, ok(request)).await;
}

/// The draft notes the token's user holds on the merge request, as the
/// publishing scenarios build them.
#[derive(Default)]
struct Drafts {
    /// The id the next draft note gets.
    next: u64,
    /// Created and not yet published, oldest first.
    held: Vec<Value>,
    /// The reply that is refused once has been refused.
    refused: bool,
}

/// What else goes wrong on GitLab's side of a publishing scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quirk {
    /// Nothing.
    None,
    /// Somebody discards this draft note on GitLab's own page after it was
    /// made: it is no longer listed.
    Discarded(u64),
    /// A draft note that isn't the review's turns up after the first look at
    /// the list.
    ForeignDraftLate,
}

pub async fn publishing(server: &MockServer, flaky: Flaky) {
    publishing_with(server, flaky, Quirk::None).await;
}

pub async fn publishing_with(server: &MockServer, flaky: Flaky, quirk: Quirk) {
    head(server, HEAD).await;
    // Nobody, the token's user included, has approved yet.
    get(
        server,
        &format!("{MR}/approvals"),
        ok(fx("approvals_none.json")),
    )
    .await;

    let state = Arc::new(Mutex::new(Drafts {
        next: 801,
        ..Drafts::default()
    }));

    let listed = Arc::clone(&state);
    let lists = Arc::new(Mutex::new(0u32));
    Mock::given(method("GET"))
        .and(path(format!("{MR}/draft_notes")))
        .respond_with(move |_: &Request| {
            let mut held = listed.lock().unwrap().held.clone();
            let mut lists = lists.lock().unwrap();
            *lists += 1;
            match quirk {
                Quirk::None => {}
                Quirk::Discarded(id) => held.retain(|draft| draft["id"] != json!(id)),
                Quirk::ForeignDraftLate if *lists >= 2 => {
                    let mut foreign = fx("draft_note.json");
                    foreign["id"] = json!(5000);
                    foreign["note"] = json!("Somebody else's draft");
                    held.push(foreign);
                }
                Quirk::ForeignDraftLate => {}
            }
            ok(Value::Array(held))
        })
        .mount(server)
        .await;

    let creating = Arc::clone(&state);
    Mock::given(method("POST"))
        .and(path(format!("{MR}/draft_notes")))
        .respond_with(move |request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let note = body["note"].as_str().unwrap_or_default().to_owned();
            let mut drafts = creating.lock().unwrap();
            let refused_once = match flaky {
                Flaky::ReplyOnce => note.contains("Reply one"),
                Flaky::SummaryOnce => note.contains("Overall: good."),
                Flaky::Never => false,
            };
            if refused_once && !drafts.refused {
                drafts.refused = true;
                return ResponseTemplate::new(500)
                    .set_body_json(json!({ "message": "500 Internal Server Error" }));
            }
            let id = drafts.next;
            drafts.next += 1;
            let mut draft = fx("draft_note.json");
            draft["id"] = json!(id);
            draft["note"] = json!(note);
            draft["position"] = body["position"].clone();
            draft["discussion_id"] = body["in_reply_to_discussion_id"].clone();
            if let Some(resolve) = body.get("resolve_discussion") {
                draft["resolve_discussion"] = resolve.clone();
            }
            drafts.held.push(draft.clone());
            created(draft)
        })
        .mount(server)
        .await;

    // Publishing sends every draft out at once, and none is left to publish.
    let publishing = Arc::clone(&state);
    Mock::given(method("POST"))
        .and(path(format!("{MR}/draft_notes/bulk_publish")))
        .respond_with(move |_: &Request| {
            publishing.lock().unwrap().held.clear();
            ResponseTemplate::new(204)
        })
        .mount(server)
        .await;

    post(
        server,
        &format!("{MR}/approve"),
        created(fx("approvals_mine.json")),
    )
    .await;
}

/// The first try's drafts were all published, so GitLab holds none, and the
/// token's user has approved. Nothing may be written.
pub async fn published_already(server: &MockServer, _body: &str) {
    head(server, HEAD).await;
    // Who has approved is read by name, so who the token belongs to is asked.
    whoami(server).await;
    get(server, &format!("{MR}/draft_notes"), ok(json!([]))).await;
    get(
        server,
        &format!("{MR}/approvals"),
        ok(fx("approvals_mine.json")),
    )
    .await;
    for (at, response) in [
        (format!("{MR}/draft_notes"), created(fx("draft_note.json"))),
        (
            format!("{MR}/draft_notes/bulk_publish"),
            ResponseTemplate::new(204),
        ),
        (format!("{MR}/approve"), created(fx("approvals_mine.json"))),
    ] {
        Mock::given(method("POST"))
            .and(path(at))
            .respond_with(response)
            .expect(0)
            .mount(server)
            .await;
    }
}

pub async fn comment_now(server: &MockServer) {
    head(server, HEAD).await;
    get(server, &format!("{MR}/discussions"), ok(json!([]))).await;
    post(
        server,
        &format!("{MR}/discussions"),
        created(fx("discussion_created.json")),
    )
    .await;
    post(
        server,
        &format!("{MR}/discussions/{THREAD_ID}/notes"),
        created(fx("note_reply.json")),
    )
    .await;
}

pub async fn resolution(server: &MockServer) {
    let at = format!("{MR}/discussions/{THREAD_ID}");
    for (resolved, answer) in [
        (true, "discussion_resolved.json"),
        (false, "discussion_reopened.json"),
    ] {
        Mock::given(method("PUT"))
            .and(path(at.as_str()))
            .and(body_partial_json(json!({ "resolved": resolved })))
            .respond_with(ok(fx(answer)))
            .mount(server)
            .await;
    }
}

pub async fn conversation_comment(server: &MockServer) {
    post(
        server,
        &format!("{MR}/notes"),
        created(fx("note_conversation.json")),
    )
    .await;
}

pub async fn list(server: &MockServer) {
    get(
        server,
        &format!("{PROJECT}/merge_requests"),
        ok(fx("merge_requests_list.json")),
    )
    .await;
    // Which of them wait on the token's user is told by who that is.
    whoami(server).await;
}
