use lattice_core::domain::git_review::forge::ChecksState;
use lattice_core::domain::git_review::CommitId;
use serde_json::{json, Value};
use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::test_support::github_for;

fn run(status: &str, conclusion: Option<&str>) -> CheckRun {
    serde_json::from_value(json!({ "status": status, "conclusion": conclusion })).unwrap()
}

fn status(state: &str) -> StatusItem {
    serde_json::from_value(json!({ "state": state })).unwrap()
}

#[test]
fn check_runs_count_as_passed_failed_or_pending() {
    let counts = counts_of_runs(&[
        run("completed", Some("success")),
        run("completed", Some("neutral")),
        run("completed", Some("skipped")),
        run("completed", Some("failure")),
        run("completed", Some("cancelled")),
        run("in_progress", None),
        run("queued", None),
        run("completed", None),
    ]);
    assert_eq!((counts.passed, counts.failed, counts.pending), (3, 2, 3));
}

#[test]
fn commit_statuses_count_as_passed_failed_or_pending() {
    let counts = counts_of_statuses(&[
        status("success"),
        status("success"),
        status("failure"),
        status("error"),
        status("pending"),
        status("something-new"),
    ]);
    assert_eq!((counts.passed, counts.failed, counts.pending), (2, 2, 2));
}

#[test]
fn counts_make_the_worst_state_among_them_and_none_when_empty() {
    assert!(Counts::default().summary().is_none());
    let failing = Counts {
        passed: 5,
        failed: 1,
        pending: 2,
    }
    .summary()
    .unwrap();
    assert_eq!(failing.state, ChecksState::Failed);
    assert_eq!((failing.passed, failing.failed, failing.pending), (5, 1, 2));
    let waiting = Counts {
        passed: 1,
        failed: 0,
        pending: 1,
    };
    assert_eq!(waiting.summary().unwrap().state, ChecksState::Pending);
    assert_eq!(waiting.plus(waiting).pending, 2);
}

fn head() -> CommitId {
    CommitId::parse(&"3".repeat(40)).unwrap()
}

const RUNS: &str =
    "/repos/acme/widgets/commits/3333333333333333333333333333333333333333/check-runs";
const STATUS: &str = "/repos/acme/widgets/commits/3333333333333333333333333333333333333333/status";

fn runs_page(total: u32, runs: Value) -> Value {
    json!({ "total_count": total, "check_runs": runs })
}

fn success() -> Value {
    json!({ "status": "completed", "conclusion": "success" })
}

async fn serve(server: &MockServer, at: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn read(server: &MockServer, seen: (Option<&str>, Option<&str>)) -> Checks {
    let (forge, _dir) = github_for(server);
    forge
        .read_checks("acme", "widgets", &head(), seen.0, seen.1)
        .await
}

fn summary_of(checks: Checks) -> Option<(ChecksState, u32, u32, u32)> {
    match checks {
        Checks::Read {
            summary: Some(summary),
            ..
        } => Some((
            summary.state,
            summary.passed,
            summary.failed,
            summary.pending,
        )),
        _ => None,
    }
}

#[tokio::test]
async fn runs_beyond_the_first_page_are_counted_by_following_their_total() {
    let server = MockServer::start().await;
    let link = format!("<{}{RUNS}?per_page=100&page=2>; rel=\"next\"", server.uri());
    Mock::given(method("GET"))
        .and(path(RUNS))
        .and(query_param_is_missing("page"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", link.as_str())
                .set_body_json(runs_page(4, json!([success(), success()]))),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(RUNS))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(runs_page(
            4,
            json!([success(), { "status": "in_progress", "conclusion": null }]),
        )))
        .mount(&server)
        .await;
    serve(
        &server,
        STATUS,
        json!({ "state": "pending", "total_count": 0, "statuses": [] }),
    )
    .await;
    let counts = summary_of(read(&server, (None, None)).await).unwrap();
    assert_eq!(
        counts,
        (ChecksState::Pending, 3, 0, 1),
        "all four runs, not the first two"
    );
}

#[tokio::test]
async fn legacy_statuses_count_with_the_runs() {
    let server = MockServer::start().await;
    serve(&server, RUNS, runs_page(1, json!([success()]))).await;
    serve(
        &server,
        STATUS,
        json!({ "state": "failure", "total_count": 2, "statuses": [{ "state": "success" }, { "state": "failure" }] }),
    )
    .await;
    assert_eq!(
        summary_of(read(&server, (None, None)).await),
        Some((ChecksState::Failed, 2, 1, 0))
    );
}

#[tokio::test]
async fn a_pull_request_with_no_checks_has_no_summary_and_a_list_too_long_to_count_has_none() {
    let server = MockServer::start().await;
    serve(&server, RUNS, runs_page(0, json!([]))).await;
    serve(
        &server,
        STATUS,
        json!({ "state": "pending", "total_count": 0, "statuses": [] }),
    )
    .await;
    assert!(summary_of(read(&server, (None, None)).await).is_none());

    // The forge says 250 runs and gives 2: counting what came would say
    // "passed" of a request that may be failing.
    let long = MockServer::start().await;
    serve(&long, RUNS, runs_page(250, json!([success(), success()]))).await;
    serve(
        &long,
        STATUS,
        json!({ "state": "success", "total_count": 1, "statuses": [{ "state": "success" }] }),
    )
    .await;
    match read(&long, (None, None)).await {
        Checks::Read {
            summary,
            runs_etag,
            status_etag,
        } => {
            assert!(summary.is_none());
            assert!(runs_etag.is_none() && status_etag.is_none());
        }
        Checks::Unchanged => panic!("an uncountable list is not 'no change'"),
    }
}

#[tokio::test]
async fn a_list_the_token_cannot_read_leaves_the_other_to_speak() {
    let server = MockServer::start().await;
    serve(&server, RUNS, runs_page(1, json!([success()]))).await;
    Mock::given(method("GET"))
        .and(path(STATUS))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({ "message": "Resource not accessible" })),
        )
        .mount(&server)
        .await;
    assert_eq!(
        summary_of(read(&server, (None, None)).await),
        Some((ChecksState::Passed, 1, 0, 0))
    );
}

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

#[tokio::test]
async fn nothing_new_in_either_list_is_unchanged_and_news_in_one_counts_both() {
    let server = MockServer::start().await;
    conditional(&server, RUNS, "\"r1\"", runs_page(1, json!([success()]))).await;
    conditional(
        &server,
        STATUS,
        "\"s1\"",
        json!({ "state": "failure", "total_count": 1, "statuses": [{ "state": "failure" }] }),
    )
    .await;
    // Both ETags still hold: two 304s and no more.
    let before = server.received_requests().await.unwrap().len();
    assert!(matches!(
        read(&server, (Some("\"r1\""), Some("\"s1\""))).await,
        Checks::Unchanged
    ));
    assert_eq!(server.received_requests().await.unwrap().len() - before, 2);

    // The runs changed (an old ETag), the statuses didn't: the statuses are
    // read again so that the summary is of both.
    match read(&server, (Some("\"old\""), Some("\"s1\""))).await {
        Checks::Read {
            summary: Some(summary),
            runs_etag,
            status_etag,
        } => {
            assert_eq!(
                (summary.state, summary.passed, summary.failed),
                (ChecksState::Failed, 1, 1)
            );
            assert_eq!(runs_etag.as_deref(), Some("\"r1\""));
            assert_eq!(status_etag.as_deref(), Some("\"s1\""));
        }
        _ => panic!("news in one list is a read of both"),
    }
}

#[tokio::test]
async fn multi_page_checks_and_statuses_do_not_persist_page_one_etag() {
    let server = MockServer::start().await;
    let runs_link = format!("<{}{RUNS}?per_page=100&page=2>; rel=\"next\"", server.uri());
    let status_link = format!(
        "<{}{STATUS}?per_page=100&page=2>; rel=\"next\"",
        server.uri()
    );
    Mock::given(method("GET"))
        .and(path(RUNS))
        .and(query_param_is_missing("page"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"runs-p1\"")
                .insert_header("link", runs_link.as_str())
                .set_body_json(runs_page(2, json!([success()]))),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(RUNS))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(runs_page(
            2,
            json!([{ "status": "completed", "conclusion": "failure" }]),
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(STATUS))
        .and(query_param_is_missing("page"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"status-p1\"")
                .insert_header("link", status_link.as_str())
                .set_body_json(json!({ "state": "success", "total_count": 2, "statuses": [{ "state": "success" }] })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(STATUS))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "state": "failure", "total_count": 2, "statuses": [{ "state": "failure" }] }),
        ))
        .mount(&server)
        .await;

    match read(&server, (None, None)).await {
        Checks::Read {
            summary: Some(summary),
            runs_etag,
            status_etag,
        } => {
            assert_eq!(
                (summary.state, summary.passed, summary.failed),
                (ChecksState::Failed, 2, 2)
            );
            assert_eq!(
                runs_etag, None,
                "multi-page check runs must not cache page-1 ETag"
            );
            assert_eq!(
                status_etag, None,
                "multi-page commit statuses must not cache page-1 ETag"
            );
        }
        _ => panic!("expected multi-page checks read"),
    }
}
