//! The client against a local mock server, and its pure helpers.

use std::sync::Arc;
use std::time::{Duration, Instant as StdInstant};

use async_trait::async_trait;
use lattice_core::shared::error::{AppError, Result};
use parking_lot::Mutex;
use reqwest::Method;
use serde_json::{json, Value};
use wiremock::matchers::{
    header, header_exists, method, path, query_param, query_param_is_missing,
};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;

const TOKEN: &str = "ghp_s3cretTOKENvalue";

struct Token(Mutex<Option<String>>);

impl Token {
    fn of(token: Option<&str>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(token.map(str::to_owned))))
    }
}

#[async_trait]
impl TokenSource for Token {
    async fn token(&self, _host: &ForgeHost) -> Result<Option<String>> {
        Ok(self.0.lock().clone())
    }
}

fn fast() -> Pacing {
    Pacing {
        write_gap: Duration::ZERO,
        max_wait: Duration::from_secs(5),
    }
}

fn client(server: &MockServer, kind: ForgeKind, token: Option<&str>, pacing: Pacing) -> ApiClient {
    ApiClient::new(
        ForgeHost::parse("example.test").unwrap(),
        kind,
        &server.uri(),
        false,
        Token::of(token),
        pacing,
    )
    .unwrap()
}

fn status_of(error: &AppError) -> Option<u16> {
    match error {
        AppError::HttpStatus { status, .. } => Some(*status),
        _ => None,
    }
}

async fn request_count(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

async fn answer(server: &MockServer, verb: &str, at: &str, response: ResponseTemplate) {
    Mock::given(method(verb))
        .and(path(at))
        .respond_with(response)
        .mount(server)
        .await;
}

// --- Authentication ------------------------------------------------------

#[tokio::test]
async fn github_sends_a_bearer_token_and_its_api_headers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .and(header("accept", "application/vnd.github+json"))
        .and(header("x-github-api-version", "2022-11-28"))
        .and(header_exists("user-agent"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "login": "alice" })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let user: Value = client
        .get_json(client.url(&["user"]).unwrap())
        .await
        .unwrap();
    assert_eq!(user["login"], "alice");
}

#[tokio::test]
async fn gitlab_sends_a_private_token_and_no_authorization_header() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("private-token", TOKEN))
        .and(|request: &Request| !request.headers.contains_key("authorization"))
        .and(|request: &Request| !request.headers.contains_key("x-github-api-version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "username": "alice" })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client(&server, ForgeKind::GitLab, Some(TOKEN), fast());
    let user: Value = client
        .get_json(client.url(&["user"]).unwrap())
        .await
        .unwrap();
    assert_eq!(user["username"], "alice");
}

#[tokio::test]
async fn the_token_is_read_for_every_request() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/user",
        ResponseTemplate::new(200).set_body_json(json!({})),
    )
    .await;
    let tokens = Token::of(Some("first"));
    let client = ApiClient::new(
        ForgeHost::parse("example.test").unwrap(),
        ForgeKind::GitHub,
        &server.uri(),
        false,
        Arc::clone(&tokens) as Arc<dyn TokenSource>,
        fast(),
    )
    .unwrap();
    let _: Value = client
        .get_json(client.url(&["user"]).unwrap())
        .await
        .unwrap();
    *tokens.0.lock() = Some("second".to_owned());
    let _: Value = client
        .get_json(client.url(&["user"]).unwrap())
        .await
        .unwrap();
    let seen: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter_map(|request| request.headers.get("authorization"))
        .filter_map(|value| value.to_str().ok().map(str::to_owned))
        .collect();
    assert_eq!(seen, vec!["Bearer first", "Bearer second"]);
}

#[tokio::test]
async fn without_a_token_nothing_is_sent() {
    let server = MockServer::start().await;
    for saved in [None, Some(""), Some("   ")] {
        let client = client(&server, ForgeKind::GitHub, saved, fast());
        let error = client
            .get_json::<Value>(client.url(&["user"]).unwrap())
            .await
            .unwrap_err();
        assert_eq!(status_of(&error), Some(401), "{saved:?}");
        assert!(error
            .to_string()
            .contains("Add an access token for example.test"));
    }
    assert_eq!(request_count(&server).await, 0);
}

#[tokio::test]
async fn a_token_a_header_cannot_carry_is_refused_without_being_shown() {
    let server = MockServer::start().await;
    let client = client(&server, ForgeKind::GitLab, Some("bad\ntoken-value"), fast());
    let error = client
        .get_json::<Value>(client.url(&["user"]).unwrap())
        .await
        .unwrap_err();
    assert_eq!(status_of(&error), Some(401));
    assert!(!format!("{error} {error:?}").contains("token-value"));
    assert_eq!(request_count(&server).await, 0);
}

#[tokio::test]
async fn no_error_and_no_debug_text_holds_the_token() {
    let server = MockServer::start().await;
    for (code, body) in [
        (401, json!({ "message": "Bad credentials" })),
        (
            403,
            json!({ "message": "Resource not accessible by personal access token" }),
        ),
        (404, json!({ "message": "Not Found" })),
        (
            422,
            json!({ "message": "Validation Failed", "errors": [{ "message": "line must be part of the diff" }] }),
        ),
        (500, json!({ "message": "boom" })),
    ] {
        server.reset().await;
        answer(
            &server,
            "GET",
            "/thing",
            ResponseTemplate::new(code).set_body_json(body),
        )
        .await;
        let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
        let error = client
            .get_json::<Value>(client.url(&["thing"]).unwrap())
            .await
            .unwrap_err();
        let shown = format!("{error} {error:?} {client:?}");
        assert!(!shown.contains(TOKEN), "{code}: {shown}");
        assert_eq!(status_of(&error), Some(code), "{code}");
    }
}

// --- Error messages ----------------------------------------------------------

#[tokio::test]
async fn each_status_says_what_it_means_to_the_person() {
    let server = MockServer::start().await;
    let cases = [
        (401, "didn't accept the access token for example.test"),
        (403, "isn't allowed to do that: Resource not accessible"),
        (404, "couldn't find that on example.test"),
        (410, "has been removed"),
        (
            422,
            "rejected the request: Validation Failed; line must be part of the diff.",
        ),
        (
            502,
            "had a problem on its side (HTTP 502). Try again in a moment.",
        ),
    ];
    for (code, expected) in cases {
        server.reset().await;
        let body = match code {
            403 => json!({ "message": "Resource not accessible by personal access token" }),
            422 => {
                json!({ "message": "Validation Failed", "errors": [{ "resource": "X", "message": "line must be part of the diff" }] })
            }
            _ => json!({}),
        };
        answer(
            &server,
            "GET",
            "/thing",
            ResponseTemplate::new(code).set_body_json(body),
        )
        .await;
        let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
        let error = client
            .get_json::<Value>(client.url(&["thing"]).unwrap())
            .await
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{code}: {error}");
        assert!(error.to_string().contains("GitHub"), "{code}: {error}");
    }
}

#[tokio::test]
async fn a_conflict_is_a_conflict() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/thing",
        ResponseTemplate::new(409).set_body_json(json!({ "message": "sha does not match" })),
    )
    .await;
    let client = client(&server, ForgeKind::GitLab, Some(TOKEN), fast());
    let error = client
        .get_json::<Value>(client.url(&["thing"]).unwrap())
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AppError::Conflict(message) if message.contains("sha does not match")),
        "{error}"
    );
}

#[tokio::test]
async fn an_answer_that_is_not_json_is_a_parse_error_that_shows_none_of_it() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/thing",
        ResponseTemplate::new(200).set_body_string("<html>secret page</html>"),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let error = client
        .get_json::<Value>(client.url(&["thing"]).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::Parsing(_)));
    assert!(!error.to_string().contains("secret page"));
}

// --- Conditional requests and pages ---------------------------------------

#[tokio::test]
async fn a_304_is_not_modified_and_a_changed_answer_brings_its_new_etag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/thing"))
        .and(header("if-none-match", "\"v1\""))
        .respond_with(ResponseTemplate::new(304))
        .mount(&server)
        .await;
    answer(
        &server,
        "GET",
        "/thing",
        ResponseTemplate::new(200)
            .insert_header("etag", "\"v2\"")
            .set_body_json(json!({ "n": 2 })),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let url = client.url(&["thing"]).unwrap();
    let same = client
        .get_json_etag::<Value>(url.clone(), Some("\"v1\""))
        .await
        .unwrap();
    assert!(matches!(same, Conditional::NotModified));
    let changed = client
        .get_json_etag::<Value>(url, Some("\"old\""))
        .await
        .unwrap();
    match changed {
        Conditional::Modified { value, etag } => {
            assert_eq!(value["n"], 2);
            assert_eq!(etag.as_deref(), Some("\"v2\""));
        }
        Conditional::NotModified => panic!("a different ETag is a change"),
    }
}

async fn mount_pages(server: &MockServer, link_style: bool) {
    let uri = server.uri();
    for (page, items, next) in [
        (1u32, json!([1, 2]), Some(2u32)),
        (2, json!([3, 4]), Some(3)),
        (3, json!([5]), None),
    ] {
        let mut response = ResponseTemplate::new(200).set_body_json(items);
        if let Some(next) = next {
            response = if link_style {
                response.insert_header(
                    "link",
                    format!("<{uri}/items?per_page=2&page={next}>; rel=\"next\", <{uri}/items?per_page=2&page=3>; rel=\"last\"").as_str(),
                )
            } else {
                response.insert_header("x-next-page", next.to_string().as_str())
            };
        }
        let mock = Mock::given(method("GET")).and(path("/items"));
        if page == 1 {
            mock.and(query_param_is_missing("page"))
                .respond_with(response)
                .mount(server)
                .await;
        } else {
            mock.and(query_param("page", page.to_string().as_str()))
                .respond_with(response)
                .mount(server)
                .await;
        }
    }
}

#[tokio::test]
async fn github_pages_follow_the_link_header() {
    let server = MockServer::start().await;
    mount_pages(&server, true).await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let url = client.url_with(&["items"], &[("per_page", "2")]).unwrap();
    let all = client.get_pages::<u32>(url.clone(), 10).await.unwrap();
    assert_eq!((all.items, all.more), (vec![1, 2, 3, 4, 5], false));
    // Stopping at a limit says there was more.
    let cut = client.get_pages::<u32>(url, 2).await.unwrap();
    assert_eq!((cut.items, cut.more), (vec![1, 2, 3, 4], true));
}

#[tokio::test]
async fn a_list_stops_when_the_pages_read_so_far_hold_the_most_it_may_and_says_there_is_more() {
    let server = MockServer::start().await;
    mount_pages(&server, true).await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let url = client.url_with(&["items"], &[("per_page", "2")]).unwrap();
    // Each of the first two pages is five bytes (`[1,2]`).
    let cut = client
        .get_pages_within::<u32>(url.clone(), None, 10, 8)
        .await
        .unwrap();
    let Conditional::Modified { value, .. } = cut else {
        panic!("nothing was sent with an ETag");
    };
    assert_eq!((value.items, value.more), (vec![1, 2, 3, 4], true));
    let whole = client
        .get_pages_within::<u32>(url, None, 10, 1_000)
        .await
        .unwrap();
    let Conditional::Modified { value, .. } = whole else {
        panic!("nothing was sent with an ETag");
    };
    assert_eq!((value.items, value.more), (vec![1, 2, 3, 4, 5], false));
}

#[tokio::test]
async fn gitlab_pages_follow_x_next_page() {
    let server = MockServer::start().await;
    mount_pages(&server, false).await;
    let client = client(&server, ForgeKind::GitLab, Some(TOKEN), fast());
    let url = client.url_with(&["items"], &[("per_page", "2")]).unwrap();
    let all = client.get_pages::<u32>(url, 10).await.unwrap();
    assert_eq!((all.items, all.more), (vec![1, 2, 3, 4, 5], false));
}

#[tokio::test]
async fn a_link_to_another_server_is_only_a_page_number() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/items",
        ResponseTemplate::new(200)
            .insert_header("link", "<https://evil.invalid/items?page=2>; rel=\"next\"")
            .set_body_json(json!([1])),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let pages = client
        .get_pages::<u32>(client.url(&["items"]).unwrap(), 2)
        .await
        .unwrap();
    // The second page was asked of this server, which sent the same answer.
    assert_eq!(pages.items, vec![1, 1]);
}

#[tokio::test]
async fn a_first_page_that_is_not_modified_stops_there() {
    let server = MockServer::start().await;
    answer(&server, "GET", "/items", ResponseTemplate::new(304)).await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let answer = client
        .get_pages_etag::<u32>(client.url(&["items"]).unwrap(), Some("\"v\""), 5)
        .await
        .unwrap();
    assert!(matches!(answer, Conditional::NotModified));
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn a_body_is_read_up_to_the_limit_and_says_when_it_was_cut() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/file",
        ResponseTemplate::new(200).set_body_bytes(vec![b'a'; 100]),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let url = client.url(&["file"]).unwrap();
    let cut = client
        .get_capped(url.clone(), "application/octet-stream", 10)
        .await
        .unwrap();
    assert_eq!((cut.bytes.len(), cut.complete), (10, false));
    assert_eq!(cut.declared, Some(100));
    let whole = client
        .get_capped(url, "application/octet-stream", 1_000)
        .await
        .unwrap();
    assert_eq!((whole.bytes.len(), whole.complete), (100, true));
}

// --- Rate limits ------------------------------------------------------------

#[tokio::test]
async fn a_short_retry_after_is_waited_out_and_the_request_goes_again() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/slow"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    answer(
        &server,
        "GET",
        "/slow",
        ResponseTemplate::new(200).set_body_json(json!({ "ok": true })),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let started = StdInstant::now();
    let reply: Value = client
        .get_json(client.url(&["slow"]).unwrap())
        .await
        .unwrap();
    assert_eq!(reply["ok"], true);
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "waited {:?}",
        started.elapsed()
    );
    assert_eq!(request_count(&server).await, 2);
}

#[tokio::test]
async fn a_long_retry_after_is_an_error_that_says_how_long_and_holds_the_host_back() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/slow",
        ResponseTemplate::new(429).insert_header("retry-after", "120"),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let url = client.url(&["slow"]).unwrap();
    let error = client.get_json::<Value>(url.clone()).await.unwrap_err();
    assert!(
        matches!(&error, AppError::RateLimitExceeded(message) if message.contains("2 minutes")),
        "{error}"
    );
    // The host is asked nothing more until the wait is over.
    let again = client.get_json::<Value>(url).await.unwrap_err();
    assert!(matches!(again, AppError::RateLimitExceeded(_)));
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn a_rate_limit_that_keeps_coming_stops_after_a_few_tries() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/slow",
        ResponseTemplate::new(429).insert_header("retry-after", "0"),
    )
    .await;
    let client = client(&server, ForgeKind::GitLab, Some(TOKEN), fast());
    let error = client
        .get_json::<Value>(client.url(&["slow"]).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::RateLimitExceeded(_)));
    assert_eq!(request_count(&server).await, 3, "one try and two more");
}

// --- Writes -------------------------------------------------------------------

#[tokio::test]
async fn writes_go_one_at_a_time_with_a_gap() {
    let server = MockServer::start().await;
    answer(
        &server,
        "POST",
        "/w",
        ResponseTemplate::new(201).set_body_json(json!({})),
    )
    .await;
    let pacing = Pacing {
        write_gap: Duration::from_millis(300),
        max_wait: Duration::from_secs(5),
    };
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), pacing);
    let url = client.url(&["w"]).unwrap();
    let started = StdInstant::now();
    let (one, two) = (json!({ "n": 1 }), json!({ "n": 2 }));
    let (first, second) = tokio::join!(
        client.send_json::<_, Value>(Method::POST, url.clone(), &one),
        client.send_json::<_, Value>(Method::POST, url, &two),
    );
    first.unwrap();
    second.unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(280),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(request_count(&server).await, 2);
}

#[tokio::test]
async fn a_write_is_not_sent_again_after_a_server_error_and_says_it_may_have_landed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/w"))
        .respond_with(ResponseTemplate::new(502))
        .expect(1)
        .mount(&server)
        .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let error = client
        .send_json::<_, Value>(Method::POST, client.url(&["w"]).unwrap(), &json!({}))
        .await
        .unwrap_err();
    assert_eq!(status_of(&error), Some(502));
    assert!(
        error
            .to_string()
            .contains("may or may not have gone through"),
        "{error}"
    );
}

#[tokio::test]
async fn a_write_the_forge_refused_for_rate_limiting_is_sent_again() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/w"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    answer(
        &server,
        "POST",
        "/w",
        ResponseTemplate::new(201).set_body_json(json!({ "id": 7 })),
    )
    .await;
    let client = client(&server, ForgeKind::GitLab, Some(TOKEN), fast());
    let reply: Value = client
        .send_json(Method::POST, client.url(&["w"]).unwrap(), &json!({}))
        .await
        .unwrap();
    assert_eq!(reply["id"], 7);
    assert_eq!(request_count(&server).await, 2);
}

#[tokio::test]
async fn a_read_only_host_refuses_a_write_before_sending_it() {
    let server = MockServer::start().await;
    let client = ApiClient::new(
        ForgeHost::parse("example.test").unwrap(),
        ForgeKind::GitHub,
        &server.uri(),
        true,
        Token::of(Some(TOKEN)),
        fast(),
    )
    .unwrap();
    let error = client
        .send_json::<_, Value>(Method::POST, client.url(&["w"]).unwrap(), &json!({}))
        .await
        .unwrap_err();
    assert_eq!(status_of(&error), Some(403));
    assert!(error.to_string().contains("read-only"));
    assert_eq!(request_count(&server).await, 0);
}

// --- Redirects --------------------------------------------------------------

#[tokio::test]
async fn a_read_follows_a_redirect_within_the_api_and_a_write_does_not() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/old",
        ResponseTemplate::new(301).insert_header("location", "/new"),
    )
    .await;
    answer(
        &server,
        "GET",
        "/new",
        ResponseTemplate::new(200).set_body_json(json!({ "moved": true })),
    )
    .await;
    answer(
        &server,
        "POST",
        "/old",
        ResponseTemplate::new(307).insert_header("location", "/new"),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/new"))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let moved: Value = client
        .get_json(client.url(&["old"]).unwrap())
        .await
        .unwrap();
    assert_eq!(moved["moved"], true);
    let error = client
        .send_json::<_, Value>(Method::POST, client.url(&["old"]).unwrap(), &json!({}))
        .await
        .unwrap_err();
    assert_eq!(status_of(&error), Some(307));
}

#[tokio::test]
async fn a_redirect_to_another_server_is_refused_and_the_token_never_goes_there() {
    let server = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    answer(
        &elsewhere,
        "GET",
        "/steal",
        ResponseTemplate::new(200).set_body_json(json!({})),
    )
    .await;
    answer(
        &server,
        "GET",
        "/leave",
        ResponseTemplate::new(302)
            .insert_header("location", format!("{}/steal", elsewhere.uri()).as_str()),
    )
    .await;
    let client = client(&server, ForgeKind::GitLab, Some(TOKEN), fast());
    let error = client
        .get_json::<Value>(client.url(&["leave"]).unwrap())
        .await
        .unwrap_err();
    assert_eq!(status_of(&error), Some(302));
    assert!(error.to_string().contains("another address"));
    assert_eq!(request_count(&elsewhere).await, 0);
}

#[tokio::test]
async fn redirects_that_never_end_stop() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/loop",
        ResponseTemplate::new(302).insert_header("location", "/loop"),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let error = client
        .get_json::<Value>(client.url(&["loop"]).unwrap())
        .await
        .unwrap_err();
    assert_eq!(status_of(&error), Some(302));
    assert_eq!(request_count(&server).await, 4, "the first and three hops");
}

// --- GraphQL ----------------------------------------------------------------

#[tokio::test]
async fn graphql_returns_its_data_and_maps_its_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(wiremock::matchers::body_partial_json(
            json!({ "variables": { "n": 1 } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "answer": 42 } })))
        .mount(&server)
        .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let data: Value = client
        .graphql_query("query { x }", &json!({ "n": 1 }))
        .await
        .unwrap();
    assert_eq!(data["answer"], 42);

    for (kind, expected) in [
        ("NOT_FOUND", "couldn't find that"),
        ("FORBIDDEN", "isn't allowed to do that"),
        ("OTHER", "couldn't do that: boom"),
    ] {
        server.reset().await;
        answer(
            &server,
            "POST",
            "/graphql",
            ResponseTemplate::new(200).set_body_json(
                json!({ "data": null, "errors": [{ "type": kind, "message": "boom" }] }),
            ),
        )
        .await;
        let error = client
            .graphql_query::<Value>("query { x }", &json!({}))
            .await
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{kind}: {error}");
    }
}

fn rate_limited_reply() -> serde_json::Value {
    json!({ "data": null, "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit exceeded for user" }] })
}

#[tokio::test]
async fn a_graphql_rate_limit_is_waited_out_as_a_429_is() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("retry-after", "1")
                .set_body_json(rate_limited_reply()),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    answer(
        &server,
        "POST",
        "/graphql",
        ResponseTemplate::new(200).set_body_json(json!({ "data": { "answer": 42 } })),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let started = StdInstant::now();
    let data: Value = client
        .graphql_query("query { x }", &json!({}))
        .await
        .unwrap();
    assert_eq!(data["answer"], 42);
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "waited {:?}",
        started.elapsed()
    );
    assert_eq!(request_count(&server).await, 2);
}

#[tokio::test]
async fn a_graphql_mutation_that_was_rate_limited_is_sent_again_because_nothing_was_done() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("retry-after", "0")
                .set_body_json(rate_limited_reply()),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    answer(
        &server,
        "POST",
        "/graphql",
        ResponseTemplate::new(200).set_body_json(json!({ "data": { "done": true } })),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let data: Value = client
        .graphql_mutation("mutation { x }", &json!({}))
        .await
        .unwrap();
    assert_eq!(data["done"], true);
    assert_eq!(request_count(&server).await, 2);
}

#[tokio::test]
async fn a_long_graphql_rate_limit_says_how_long_and_holds_the_host_back() {
    let server = MockServer::start().await;
    answer(
        &server,
        "POST",
        "/graphql",
        ResponseTemplate::new(200)
            .insert_header("x-ratelimit-remaining", "0")
            .insert_header(
                "x-ratelimit-reset",
                (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs()
                    + 600)
                    .to_string()
                    .as_str(),
            )
            .set_body_json(rate_limited_reply()),
    )
    .await;
    let client = client(&server, ForgeKind::GitHub, Some(TOKEN), fast());
    let error = client
        .graphql_query::<Value>("query { x }", &json!({}))
        .await
        .unwrap_err();
    // The reset header names when, not the 60 seconds a missing one is taken
    // to mean.
    assert!(
        matches!(&error, AppError::RateLimitExceeded(message) if message.contains("10 minutes") || message.contains("11 minutes")),
        "{error}"
    );
    let again = client
        .graphql_query::<Value>("query { x }", &json!({}))
        .await
        .unwrap_err();
    assert!(matches!(again, AppError::RateLimitExceeded(_)));
    assert_eq!(request_count(&server).await, 1, "the host was left alone");
}

#[tokio::test]
async fn a_list_that_says_its_total_gives_it() {
    let server = MockServer::start().await;
    answer(
        &server,
        "GET",
        "/items",
        ResponseTemplate::new(200)
            .insert_header("x-total", "250")
            .set_body_json(json!([1, 2])),
    )
    .await;
    let client = client(&server, ForgeKind::GitLab, Some(TOKEN), fast());
    let pages = client
        .get_pages::<u32>(client.url(&["items"]).unwrap(), 1)
        .await
        .unwrap();
    assert_eq!(
        (pages.items, pages.more, pages.total),
        (vec![1, 2], false, Some(250))
    );
}

#[tokio::test]
async fn a_graphql_mutation_is_a_write_and_a_query_is_not() {
    let server = MockServer::start().await;
    answer(
        &server,
        "POST",
        "/graphql",
        ResponseTemplate::new(200).set_body_json(json!({ "data": {} })),
    )
    .await;
    let read_only = ApiClient::new(
        ForgeHost::parse("example.test").unwrap(),
        ForgeKind::GitHub,
        &server.uri(),
        true,
        Token::of(Some(TOKEN)),
        fast(),
    )
    .unwrap();
    read_only
        .graphql_query::<Value>("query { x }", &json!({}))
        .await
        .unwrap();
    let error = read_only
        .graphql_mutation::<Value>("mutation { x }", &json!({}))
        .await
        .unwrap_err();
    assert_eq!(status_of(&error), Some(403));
    assert_eq!(request_count(&server).await, 1);
}

// --- Addresses and helpers ---------------------------------------------------

fn unreachable_client(kind: ForgeKind, base: &str) -> ApiClient {
    ApiClient::new(
        ForgeHost::parse("example.test").unwrap(),
        kind,
        base,
        false,
        Token::of(Some(TOKEN)),
        fast(),
    )
    .unwrap()
}

#[test]
fn urls_encode_each_segment_whole() {
    let gitlab = unreachable_client(ForgeKind::GitLab, "https://gitlab.example.com/api/v4");
    assert_eq!(
        gitlab
            .url(&["projects", "group/sub/project", "merge_requests", "7"])
            .unwrap()
            .as_str(),
        "https://gitlab.example.com/api/v4/projects/group%2Fsub%2Fproject/merge_requests/7"
    );
    assert_eq!(
        gitlab
            .url(&[
                "projects",
                "g/p",
                "repository",
                "files",
                "src/a b.rs",
                "raw"
            ])
            .unwrap()
            .as_str(),
        "https://gitlab.example.com/api/v4/projects/g%2Fp/repository/files/src%2Fa%20b.rs/raw"
    );
    // A path can't climb out of its place.
    assert_eq!(
        gitlab.url(&["a", "..", "b", "."]).unwrap().as_str(),
        "https://gitlab.example.com/api/v4/a/b"
    );
    let github = unreachable_client(ForgeKind::GitHub, "https://api.github.com");
    assert_eq!(
        github
            .url_with(
                &["search", "issues"],
                &[("q", "repo:o/r is:pr"), ("per_page", "100")]
            )
            .unwrap()
            .as_str(),
        "https://api.github.com/search/issues?q=repo%3Ao%2Fr+is%3Apr&per_page=100"
    );
    assert_eq!(
        github.url_with(&["user"], &[]).unwrap().as_str(),
        "https://api.github.com/user"
    );
}

#[test]
fn graphql_lives_beside_the_rest_root() {
    let at = |base: &str| {
        unreachable_client(ForgeKind::GitHub, base)
            .graphql_url()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        at("https://api.github.com"),
        "https://api.github.com/graphql"
    );
    assert_eq!(
        at("https://api.github.com/"),
        "https://api.github.com/graphql"
    );
    assert_eq!(
        at("https://ghe.example.com/api/v3"),
        "https://ghe.example.com/api/graphql"
    );
    assert_eq!(
        at("https://ghe.example.com/api/v3/"),
        "https://ghe.example.com/api/graphql"
    );
}

#[test]
fn an_api_address_must_be_https_without_credentials() {
    let host = ForgeHost::parse("example.test").unwrap();
    assert!(parse_api_base(&host, "https://api.github.com").is_ok());
    assert!(parse_api_base(&host, "http://127.0.0.1:8080").is_ok());
    assert!(parse_api_base(&host, "http://localhost:8080/api").is_ok());
    assert!(parse_api_base(&host, "https://gitlab.example.com:8443/api/v4?x=1#y").is_ok());
    for bad in [
        "",
        "api.github.com",
        "http://api.github.com",
        "ftp://api.github.com",
        "https://user:pass@api.github.com",
        "https://user@api.github.com",
        "mailto:a@b.c",
    ] {
        assert!(parse_api_base(&host, bad).is_err(), "{bad:?}");
    }
    let error = parse_api_base(&host, "https://user:hunter2@api.github.com").unwrap_err();
    assert!(!error.to_string().contains("hunter2"));
    // A query and fragment are dropped.
    let kept = parse_api_base(&host, "https://gitlab.example.com/api/v4?x=1#y").unwrap();
    assert_eq!(kept.as_str(), "https://gitlab.example.com/api/v4");
}

#[test]
fn the_next_page_is_read_from_a_link_header() {
    let next = |header: &str| next_page_from_link(header);
    assert_eq!(
        next("<https://api.github.com/r/pulls?page=2>; rel=\"next\", <https://api.github.com/r/pulls?page=5>; rel=\"last\""),
        Some(2)
    );
    assert_eq!(
        next("<https://api.github.com/r/pulls?page=1>; rel=\"prev\", <https://api.github.com/r/pulls?per_page=100&page=3>; rel=\"next\""),
        Some(3)
    );
    assert_eq!(next("<https://x/y?page=1>; rel=\"prev\""), None);
    assert_eq!(next("<https://x/y?per_page=1>; rel=\"next\""), None);
    assert_eq!(next("<https://x/y?page=2>; REL=\"NEXT\""), Some(2));
    assert_eq!(next(""), None);
    assert_eq!(next("not a link header"), None);
    assert_eq!(next("<broken"), None);
}

#[test]
fn a_page_number_replaces_any_page_already_in_the_url() {
    let url = Url::parse("https://x/items?per_page=100&page=2&q=a%20b").unwrap();
    assert_eq!(
        with_page(&url, 5).as_str(),
        "https://x/items?per_page=100&q=a+b&page=5"
    );
    let bare = Url::parse("https://x/items").unwrap();
    assert_eq!(with_page(&bare, 2).as_str(), "https://x/items?page=2");
}

#[test]
fn only_this_machine_is_loopback() {
    for (address, expected) in [
        ("http://127.0.0.1:1", true),
        ("http://localhost:1", true),
        ("http://[::1]:1", true),
        ("https://github.com", false),
        ("https://10.0.0.5", false),
    ] {
        assert_eq!(
            is_loopback(&Url::parse(address).unwrap()),
            expected,
            "{address}"
        );
    }
}

#[test]
fn the_client_prints_no_secret() {
    let client = unreachable_client(ForgeKind::GitHub, "https://api.github.com");
    let shown = format!("{client:?}");
    assert!(shown.contains("example.test"));
    assert!(!shown.contains(TOKEN));
}
