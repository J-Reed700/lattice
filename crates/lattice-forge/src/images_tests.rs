//! Pictures: which addresses are refused, which answers are, what comes back,
//! and that no token ever goes with the request. Served by a mock server on
//! this machine, which is also what lets the plain-http address through.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use lattice_core::application::ports::forge::ForgePort;
use lattice_core::domain::git_review::{ForgeHost, ForgeKind};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::github::GithubForge;
use crate::gitlab::GitlabForge;
use crate::test_support::{cache, client_for, quick, TOKEN};
use crate::TokenSource;

const LIMIT: u64 = 64 * 1024;

const REFUSED_ADDRESS: &str = "That image address can't be loaded.";
const NOT_A_PICTURE: &str = "That address isn't a picture Lattice can show.";

// --- Pictures and the servers that serve them -----------------------------------

fn png() -> Vec<u8> {
    let mut bytes = PNG.to_vec();
    bytes.extend_from_slice(b"\0\0\0\rIHDR and the rest of the picture");
    bytes
}

fn jpeg() -> Vec<u8> {
    let mut bytes = JPEG.to_vec();
    bytes.extend_from_slice(b"\xE0\0\x10JFIF and the rest of the picture");
    bytes
}

fn gif(version: &[u8]) -> Vec<u8> {
    let mut bytes = version.to_vec();
    bytes.extend_from_slice(b"\x01\0\x01\0 and the rest of the picture");
    bytes
}

fn webp() -> Vec<u8> {
    let mut bytes = RIFF.to_vec();
    bytes.extend_from_slice(&[0x24, 0, 0, 0]);
    bytes.extend_from_slice(WEBP);
    bytes.extend_from_slice(b"VP8 and the rest of the picture");
    bytes
}

/// `bytes` grown with zeros to `size`, which must not be less than they are.
fn padded(mut bytes: Vec<u8>, size: usize) -> Vec<u8> {
    bytes.resize(size, 0);
    bytes
}

fn answer(bytes: Vec<u8>, content_type: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(bytes, content_type)
}

/// An answer that names no `Content-Type` at all.
fn answer_unnamed(bytes: Vec<u8>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_bytes(bytes)
}

fn moved_to(location: &str) -> ResponseTemplate {
    ResponseTemplate::new(302).insert_header("location", location)
}

async fn serve(server: &MockServer, at: &str, template: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(template)
        .mount(server)
        .await;
}

/// A server that answers `/pic` with `template`, a client for a forge whose
/// API is that server, and the address of the picture.
async fn serving(template: ResponseTemplate) -> (MockServer, Arc<ApiClient>, String) {
    let server = MockServer::start().await;
    serve(&server, "/pic", template).await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    let address = format!("{}/pic", server.uri());
    (server, client, address)
}

/// A client for a forge whose API is a real host's, so that nothing on this
/// machine is its to serve. It never connects: every address used with it is
/// refused before a request goes out.
fn client_of_a_real_host() -> ApiClient {
    ApiClient::new(
        ForgeHost::parse("github.test").unwrap(),
        ForgeKind::GitHub,
        "https://api.github.test",
        false,
        Arc::new(crate::test_support::Fixed(Some(TOKEN))),
        quick(),
    )
    .unwrap()
}

fn invalid(error: &AppError) -> &str {
    match error {
        AppError::InvalidInput(message) => message,
        other => panic!("expected a refusal of the input, got {other:?}"),
    }
}

async fn requests_to(server: &MockServer) -> Vec<Request> {
    server.received_requests().await.unwrap()
}

/// Whether anything of `request` (address, header names and values, body)
/// holds `needle`.
fn carries(request: &Request, needle: &str) -> bool {
    request.url.as_str().contains(needle)
        || request.headers.iter().any(|(name, value)| {
            name.as_str().contains(needle)
                || String::from_utf8_lossy(value.as_bytes()).contains(needle)
        })
        || String::from_utf8_lossy(&request.body).contains(needle)
}

/// Fails unless every request in `requests` is one that no token went with.
fn assert_no_token_in(requests: &[Request]) {
    for request in requests {
        assert!(
            !request.headers.contains_key("authorization"),
            "{request:?}"
        );
        assert!(
            !request.headers.contains_key("private-token"),
            "{request:?}"
        );
        assert!(!carries(request, TOKEN), "{request:?}");
    }
}

// --- The address -----------------------------------------------------------------

#[tokio::test]
async fn an_address_that_cannot_be_read_is_refused() {
    let server = MockServer::start().await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    for address in [
        "",
        "not a url",
        "/pic.png",
        "//example.test/pic.png",
        "https://",
        "https://exa mple.test/pic.png",
    ] {
        let error = fetch(&client, address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{address:?}");
    }
    assert!(requests_to(&server).await.is_empty());
}

#[tokio::test]
async fn only_https_is_loaded_and_plain_http_only_to_this_machine() {
    let server = MockServer::start().await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    for address in [
        "http://example.test/pic.png",
        "http://cdn.example.test:8080/pic.png",
        "ftp://example.test/pic.png",
        "ws://example.test/pic.png",
        "javascript:alert(1)",
    ] {
        let error = fetch(&client, address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{address:?}");
    }
    assert!(requests_to(&server).await.is_empty());
}

#[tokio::test]
async fn an_address_with_no_host_is_refused() {
    let server = MockServer::start().await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    for address in [
        "mailto:alice@example.test",
        "data:image/png;base64,iVBORw0KGgo=",
        "file:///etc/hosts",
    ] {
        let error = fetch(&client, address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{address:?}");
    }
    assert!(requests_to(&server).await.is_empty());
}

#[tokio::test]
async fn an_address_with_a_user_name_or_password_is_refused() {
    let server = MockServer::start().await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    // Even to this machine, which is otherwise allowed.
    let on_this_machine = server.uri().replacen("http://", "http://alice:secret@", 1);
    for address in [
        "https://alice@example.test/pic.png",
        "https://alice:secret@example.test/pic.png",
        "https://:secret@example.test/pic.png",
        on_this_machine.as_str(),
    ] {
        let error = fetch(&client, address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{address:?}");
    }
    assert!(requests_to(&server).await.is_empty());
}

#[tokio::test]
async fn a_host_named_by_number_is_refused() {
    let server = MockServer::start().await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    for address in [
        "https://10.0.0.5/pic.png",
        "https://192.168.1.20/pic.png",
        "https://169.254.169.254/latest/meta-data",
        "https://8.8.8.8/pic.png",
        "https://0.0.0.0/pic.png",
        "https://[2001:db8::1]/pic.png",
        "https://[fe80::1]/pic.png",
        "https://[::]/pic.png",
        "https://[::ffff:10.0.0.5]/pic.png",
    ] {
        let error = fetch(&client, address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{address:?}");
    }
    assert!(requests_to(&server).await.is_empty());
}

#[tokio::test]
async fn a_name_only_a_local_network_knows_is_refused() {
    let server = MockServer::start().await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    for address in [
        "https://localhost/pic.png",
        "https://localhost:8080/pic.png",
        "http://localhost/pic.png",
        "https://LOCALHOST/pic.png",
        "https://localhost./pic.png",
        "https://app.localhost/pic.png",
        "https://printer.local/pic.png",
        "https://printer.local./pic.png",
        "https://db.internal/pic.png",
        "https://metadata.google.internal/pic.png",
        "https://nas.lan/pic.png",
        "https://NAS.Lan/pic.png",
        "https://intranet/pic.png",
    ] {
        let error = fetch(&client, address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{address:?}");
    }
    assert!(requests_to(&server).await.is_empty());
}

#[tokio::test]
async fn this_machine_is_loaded_only_for_a_forge_that_is_on_it() {
    // A real host's API: its pictures are never on this machine, so a
    // description can't aim the backend at a service here.
    let client = client_of_a_real_host();
    for address in [
        "http://127.0.0.1:9/pic.png",
        "https://127.0.0.1/pic.png",
        "http://[::1]:9/pic.png",
        "http://localhost:9/pic.png",
        "https://2130706433/pic.png",
        "http://0x7f.1/pic.png",
    ] {
        let error = fetch(&client, address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{address:?}");
    }
}

#[test]
fn an_address_is_vetted_by_scheme_name_and_number() {
    for (address, on_this_machine, allowed) in [
        ("https://example.test/pic.png", false, true),
        (
            "https://cdn.example.test:8443/a/b.png?sig=1#top",
            false,
            true,
        ),
        ("https://avatars.githubusercontent.com/u/1?v=4", false, true),
        ("HTTPS://Example.Test/pic.png", false, true),
        ("http://example.test/pic.png", false, false),
        ("http://example.test/pic.png", true, false),
        ("http://127.0.0.1:8080/pic.png", true, true),
        ("https://127.0.0.1/pic.png", true, true),
        ("http://[::1]:8080/pic.png", true, true),
        ("http://127.0.0.1:8080/pic.png", false, false),
        ("https://127.0.0.1/pic.png", false, false),
        ("http://[::1]:8080/pic.png", false, false),
        ("http://10.0.0.5/pic.png", true, false),
        ("https://10.0.0.5/pic.png", true, false),
        ("http://localhost/pic.png", true, false),
        ("https://localhost/pic.png", true, false),
        ("https://user@example.test/pic.png", false, false),
        ("http://user:pw@127.0.0.1/pic.png", true, false),
    ] {
        let url = Url::parse(address).unwrap();
        assert_eq!(
            check_address(&url, on_this_machine).is_ok(),
            allowed,
            "{address} (forge on this machine: {on_this_machine})"
        );
    }
}

// --- Without a token ---------------------------------------------------------------

/// A token source that holds a token and counts how often it is asked.
struct Counting(AtomicUsize);

#[async_trait]
impl TokenSource for Counting {
    async fn token(&self, _host: &ForgeHost) -> Result<Option<String>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Some(TOKEN.to_owned()))
    }
}

fn forge_of(
    kind: ForgeKind,
    server: &MockServer,
    tokens: Arc<Counting>,
) -> (Arc<dyn ForgePort>, tempfile::TempDir) {
    let (cache, dir) = cache();
    let base = match kind {
        ForgeKind::GitHub => server.uri(),
        ForgeKind::GitLab => format!("{}/api/v4", server.uri()),
    };
    let client = Arc::new(
        ApiClient::new(
            ForgeHost::parse("forge.test").unwrap(),
            kind,
            &base,
            false,
            tokens,
            quick(),
        )
        .unwrap(),
    );
    let forge: Arc<dyn ForgePort> = match kind {
        ForgeKind::GitHub => Arc::new(GithubForge::new(client, cache)),
        ForgeKind::GitLab => Arc::new(GitlabForge::new(
            client,
            cache,
            "https://forge.test".to_owned(),
        )),
    };
    (forge, dir)
}

#[tokio::test]
async fn a_picture_is_asked_for_with_no_token_by_either_forge() {
    for kind in [ForgeKind::GitHub, ForgeKind::GitLab] {
        let server = MockServer::start().await;
        let elsewhere = MockServer::start().await;
        serve(&elsewhere, "/avatar.png", answer(png(), "image/png")).await;
        // Through a redirect to another server, which is allowed because
        // nothing secret goes there.
        serve(
            &server,
            "/avatar",
            moved_to(&format!("{}/avatar.png", elsewhere.uri())),
        )
        .await;
        let tokens = Arc::new(Counting(AtomicUsize::new(0)));
        let (forge, _dir) = forge_of(kind, &server, Arc::clone(&tokens));

        let image = forge
            .fetch_image(&format!("{}/avatar", server.uri()), LIMIT)
            .await
            .unwrap();

        assert_eq!(image.media_type, "image/png", "{kind:?}");
        assert_eq!(image.bytes, png(), "{kind:?}");
        assert_eq!(
            tokens.0.load(Ordering::SeqCst),
            0,
            "{kind:?}: the source was asked"
        );
        let asked_first = requests_to(&server).await;
        let asked_second = requests_to(&elsewhere).await;
        assert_eq!((asked_first.len(), asked_second.len()), (1, 1), "{kind:?}");
        assert_no_token_in(&asked_first);
        assert_no_token_in(&asked_second);
    }
}

#[tokio::test]
async fn both_forges_refuse_what_the_shared_rules_refuse() {
    for kind in [ForgeKind::GitHub, ForgeKind::GitLab] {
        let server = MockServer::start().await;
        let tokens = Arc::new(Counting(AtomicUsize::new(0)));
        let (forge, _dir) = forge_of(kind, &server, Arc::clone(&tokens));
        let error = forge
            .fetch_image("https://10.0.0.5/pic.png", LIMIT)
            .await
            .unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{kind:?}");
        let error = forge
            .fetch_image(&format!("{}/pic", server.uri()), 0)
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::InvalidInput(_)), "{kind:?}");
        assert_eq!(tokens.0.load(Ordering::SeqCst), 0, "{kind:?}");
        assert!(requests_to(&server).await.is_empty(), "{kind:?}");
    }
}

// --- What is returned ----------------------------------------------------------------

#[tokio::test]
async fn a_png_is_returned_with_its_bytes_and_the_type_its_bytes_have() {
    let (server, client, address) = serving(answer(png(), "image/png")).await;
    let image = fetch(&client, &address, LIMIT).await.unwrap();
    assert_eq!(image.media_type, "image/png");
    assert_eq!(image.bytes, png());
    let requests = requests_to(&server).await;
    assert_eq!(requests.len(), 1);
    assert_no_token_in(&requests);
    let accept = requests[0].headers.get("accept").unwrap().to_str().unwrap();
    assert_eq!(accept, "image/png,image/jpeg,image/gif,image/webp");
}

#[tokio::test]
async fn each_kind_of_picture_is_known_by_its_first_bytes() {
    for (bytes, media_type) in [
        (png(), "image/png"),
        (jpeg(), "image/jpeg"),
        (gif(GIF_87A), "image/gif"),
        (gif(GIF_89A), "image/gif"),
        (webp(), "image/webp"),
    ] {
        let (_server, client, address) = serving(answer(bytes.clone(), media_type)).await;
        let image = fetch(&client, &address, LIMIT).await.unwrap();
        assert_eq!(image.media_type, media_type);
        assert_eq!(image.bytes, bytes);
    }
}

#[tokio::test]
async fn the_type_is_the_bytes_not_what_the_host_claims() {
    let (_server, client, address) = serving(answer(png(), "image/jpeg")).await;
    let image = fetch(&client, &address, LIMIT).await.unwrap();
    assert_eq!(image.media_type, "image/png");
}

#[tokio::test]
async fn no_type_or_a_stream_of_bytes_is_taken_when_the_bytes_are_a_picture() {
    let (_server, client, address) = serving(answer_unnamed(png())).await;
    let image = fetch(&client, &address, LIMIT).await.unwrap();
    assert_eq!(image.media_type, "image/png");

    for content_type in [
        "application/octet-stream",
        "binary/octet-stream",
        "application/octet-stream; charset=binary",
        "IMAGE/PNG; charset=binary",
    ] {
        let (_server, client, address) = serving(answer(png(), content_type)).await;
        let image = fetch(&client, &address, LIMIT).await.unwrap();
        assert_eq!(image.media_type, "image/png", "{content_type}");
        assert_eq!(image.bytes, png(), "{content_type}");
    }
}

#[tokio::test]
async fn a_type_that_is_not_an_image_is_refused_whatever_the_bytes() {
    for content_type in [
        "text/html",
        "text/html; charset=utf-8",
        "text/plain",
        "application/json",
        "application/xml",
        "image/svg+xml",
        "image/svg+xml; charset=utf-8",
        "IMAGE/SVG+XML",
    ] {
        let (_server, client, address) = serving(answer(png(), content_type)).await;
        let error = fetch(&client, &address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), NOT_A_PICTURE, "{content_type}");
    }
}

#[tokio::test]
async fn an_svg_is_not_a_picture() {
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>".to_vec();
    for content_type in ["image/svg+xml", "image/png", "application/octet-stream"] {
        let (_server, client, address) = serving(answer(svg.clone(), content_type)).await;
        let error = fetch(&client, &address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), NOT_A_PICTURE, "{content_type}");
    }
    let (_server, client, address) = serving(answer_unnamed(svg)).await;
    let error = fetch(&client, &address, LIMIT).await.unwrap_err();
    assert_eq!(invalid(&error), NOT_A_PICTURE);
}

#[tokio::test]
async fn html_is_not_a_picture() {
    let page = b"<!DOCTYPE html><html><body>Sign in</body></html>".to_vec();
    for content_type in ["text/html", "image/png", "application/octet-stream"] {
        let (_server, client, address) = serving(answer(page.clone(), content_type)).await;
        let error = fetch(&client, &address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), NOT_A_PICTURE, "{content_type}");
    }
}

#[tokio::test]
async fn bytes_that_are_none_of_the_four_are_refused_even_as_image_png() {
    for bytes in [
        b"BM\x36\0\0\0 a bitmap".to_vec(),
        b"GIF90a not a gif".to_vec(),
        b"RIFF\x24\0\0\0WAVEfmt  a sound".to_vec(),
        b"RIFF".to_vec(),
        b"\x89PNG".to_vec(),
        b"\xFF\xD8".to_vec(),
        vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
    ] {
        let (_server, client, address) = serving(answer(bytes.clone(), "image/png")).await;
        let error = fetch(&client, &address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), NOT_A_PICTURE, "{bytes:?}");
    }
}

#[tokio::test]
async fn an_empty_answer_is_refused() {
    for template in [answer(Vec::new(), "image/png"), answer_unnamed(Vec::new())] {
        let (_server, client, address) = serving(template).await;
        let error = fetch(&client, &address, LIMIT).await.unwrap_err();
        assert_eq!(invalid(&error), NOT_A_PICTURE);
    }
}

#[test]
fn the_first_bytes_give_the_type() {
    assert_eq!(sniff(&png()), Some("image/png"));
    assert_eq!(sniff(&jpeg()), Some("image/jpeg"));
    assert_eq!(sniff(&gif(GIF_87A)), Some("image/gif"));
    assert_eq!(sniff(&gif(GIF_89A)), Some("image/gif"));
    assert_eq!(sniff(&webp()), Some("image/webp"));
    assert_eq!(sniff(PNG), Some("image/png"));
    assert_eq!(sniff(b"RIFF\0\0\0\0WEBP"), Some("image/webp"));
    assert_eq!(sniff(b""), None);
    assert_eq!(sniff(b"RIFF\0\0\0\0WEB"), None);
    assert_eq!(sniff(b"RIFF\0\0\0\0WAVE"), None);
    assert_eq!(sniff(b"<svg>"), None);
}

#[test]
fn what_the_answer_says_it_is_may_not_rule_a_picture_out() {
    for (content_type, room) in [
        (None, true),
        (Some(""), true),
        (Some("application/octet-stream"), true),
        (Some("image/png"), true),
        (Some("image/jpeg; charset=binary"), true),
        (Some("image/webp"), true),
        (Some("Image/GIF"), true),
        (Some("image/svg+xml"), false),
        (Some("image/svg+xml; charset=utf-8"), false),
        (Some("text/html"), false),
        (Some("application/json"), false),
        (Some("text/plain; charset=utf-8"), false),
    ] {
        assert_eq!(
            leaves_room_for_a_picture(content_type),
            room,
            "{content_type:?}"
        );
    }
}

// --- The size ---------------------------------------------------------------------------

#[tokio::test]
async fn a_limit_of_nothing_is_refused_before_anything_is_asked() {
    let (server, client, address) = serving(answer(png(), "image/png")).await;
    let error = fetch(&client, &address, 0).await.unwrap_err();
    assert!(matches!(&error, AppError::InvalidInput(_)), "{error:?}");
    assert!(requests_to(&server).await.is_empty());
}

#[tokio::test]
async fn a_picture_over_the_limit_is_refused_not_cut() {
    // The size is declared: the answer says how long it is.
    let (_server, client, address) = serving(answer(padded(png(), 3_000), "image/png")).await;
    let error = fetch(&client, &address, 2_048).await.unwrap_err();
    assert!(invalid(&error).contains("2 KiB"), "{error:?}");
    assert!(invalid(&error).contains("larger"), "{error:?}");
}

#[tokio::test]
async fn a_picture_of_no_declared_size_is_refused_when_more_than_the_limit_arrives() {
    // Sent in chunks, so the answer says nothing about how long it is.
    let template =
        answer(padded(png(), 3_000), "image/png").insert_header("transfer-encoding", "chunked");
    let (_server, client, address) = serving(template).await;
    let error = fetch(&client, &address, 2_048).await.unwrap_err();
    assert!(invalid(&error).contains("2 KiB"), "{error:?}");
}

#[tokio::test]
async fn a_picture_the_size_of_the_limit_is_returned_and_one_byte_more_is_not() {
    let (_server, client, address) = serving(answer(padded(png(), 1_000), "image/png")).await;
    let image = fetch(&client, &address, 1_000).await.unwrap();
    assert_eq!(image.bytes.len(), 1_000);

    let (_server, client, address) = serving(answer(padded(png(), 1_001), "image/png")).await;
    let error = fetch(&client, &address, 1_000).await.unwrap_err();
    assert!(invalid(&error).contains("1 KiB"), "{error:?}");

    let template =
        answer(padded(png(), 1_001), "image/png").insert_header("transfer-encoding", "chunked");
    let (_server, client, address) = serving(template).await;
    let error = fetch(&client, &address, 1_000).await.unwrap_err();
    assert!(invalid(&error).contains("1 KiB"), "{error:?}");
}

#[tokio::test]
async fn the_limit_is_the_callers_to_choose() {
    let (_server, client, address) = serving(answer(padded(png(), 200_000), "image/png")).await;
    let image = fetch(&client, &address, u64::MAX).await.unwrap();
    assert_eq!(image.bytes.len(), 200_000);
}

#[tokio::test]
async fn a_declared_size_over_the_limit_is_not_read() {
    let (_server, client, address) = serving(answer(vec![b'a'; 100], "image/png")).await;
    let (body, content_type) = client
        .fetch_unauthenticated(Url::parse(&address).unwrap(), "image/png", 10, |_| Ok(()))
        .await
        .unwrap();
    assert!(body.bytes.is_empty() && !body.complete, "{body:?}");
    assert_eq!(body.declared, Some(100));
    assert_eq!(content_type.as_deref(), Some("image/png"));
}

#[test]
fn the_allowance_is_said_in_kib_rounded_up() {
    let said = |limit| match too_large(limit) {
        AppError::InvalidInput(message) => message,
        other => panic!("{other:?}"),
    };
    assert!(said(2_048).contains("2 KiB"));
    assert!(said(2_049).contains("3 KiB"));
    assert!(said(1).contains("1 KiB"));
    assert!(said(5 * 1024 * 1024).contains("5120 KiB"));
}

// --- Failures said for a person ---------------------------------------------------------

#[tokio::test]
async fn an_error_status_is_said_with_its_number_and_never_the_address() {
    let server = MockServer::start().await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    for code in [401u16, 403, 404, 410, 418, 429, 500, 503] {
        serve(
            &server,
            &format!("/status/{code}"),
            ResponseTemplate::new(code),
        )
        .await;
        let address = format!("{}/status/{code}?jwt=SECRETSIGNATURE", server.uri());
        let error = fetch(&client, &address, LIMIT).await.unwrap_err();
        let AppError::HttpStatus { status, message } = &error else {
            panic!("{code}: {error:?}");
        };
        assert_eq!(*status, code);
        assert!(message.contains(&format!("HTTP {code}")), "{message}");
        let shown = format!("{error} {error:?}");
        for secret in ["SECRETSIGNATURE", "/status", "127.0.0.1"] {
            assert!(!shown.contains(secret), "{code}: {shown}");
        }
    }
}

#[tokio::test]
async fn a_host_that_cannot_be_reached_is_said_without_its_address() {
    // A port nothing listens on: bound to learn a free one, then let go.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let server = MockServer::start().await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    let address = format!("http://127.0.0.1:{port}/pic.png?jwt=SECRETSIGNATURE");
    let error = fetch(&client, &address, LIMIT).await.unwrap_err();
    let AppError::Network(message) = &error else {
        panic!("{error:?}");
    };
    for secret in ["SECRETSIGNATURE", "127.0.0.1", "pic.png", "github.test"] {
        assert!(!format!("{error} {message}").contains(secret), "{message}");
    }
}

// --- Redirects --------------------------------------------------------------------------

#[tokio::test]
async fn a_redirect_to_an_address_that_is_refused_is_refused() {
    for target in [
        "http://10.0.0.5/pic.png",
        "https://[fe80::1]/pic.png",
        "https://localhost/pic.png",
        "https://printer.local/pic.png",
        "http://example.test/pic.png",
        "ftp://example.test/pic.png",
        "https://alice:secret@example.test/pic.png",
    ] {
        let server = MockServer::start().await;
        serve(&server, "/pic", moved_to(target)).await;
        let client = client_for(&server, ForgeKind::GitLab, "gitlab.test");
        let error = fetch(&client, &format!("{}/pic", server.uri()), LIMIT)
            .await
            .unwrap_err();
        assert_eq!(invalid(&error), REFUSED_ADDRESS, "{target}");
        assert_eq!(requests_to(&server).await.len(), 1, "{target}");
    }
}

#[tokio::test]
async fn a_redirect_to_an_allowed_address_is_followed_even_to_another_server() {
    let server = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    serve(&elsewhere, "/pic.png", answer(png(), "image/png")).await;
    serve(&server, "/near", moved_to("/pic.png")).await;
    serve(&server, "/pic.png", answer(jpeg(), "image/jpeg")).await;
    serve(
        &server,
        "/far",
        moved_to(&format!("{}/pic.png", elsewhere.uri())),
    )
    .await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");

    let near = fetch(&client, &format!("{}/near", server.uri()), LIMIT)
        .await
        .unwrap();
    assert_eq!(near.media_type, "image/jpeg");

    let far = fetch(&client, &format!("{}/far", server.uri()), LIMIT)
        .await
        .unwrap();
    assert_eq!(far.media_type, "image/png");
    assert_eq!(far.bytes, png());
    assert_eq!(requests_to(&elsewhere).await.len(), 1);
    assert_no_token_in(&requests_to(&server).await);
    assert_no_token_in(&requests_to(&elsewhere).await);
}

#[tokio::test]
async fn three_redirects_are_followed_and_a_fourth_is_refused() {
    let server = MockServer::start().await;
    for hop in 0..3 {
        serve(
            &server,
            &format!("/hop{hop}"),
            moved_to(&format!("/hop{}", hop + 1)),
        )
        .await;
    }
    serve(&server, "/hop3", answer(png(), "image/png")).await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    let image = fetch(&client, &format!("{}/hop0", server.uri()), LIMIT)
        .await
        .unwrap();
    assert_eq!(image.media_type, "image/png");
    assert_eq!(
        requests_to(&server).await.len(),
        4,
        "the first and three hops"
    );

    let server = MockServer::start().await;
    for hop in 0..4 {
        serve(
            &server,
            &format!("/hop{hop}"),
            moved_to(&format!("/hop{}", hop + 1)),
        )
        .await;
    }
    serve(&server, "/hop4", answer(png(), "image/png")).await;
    let client = client_for(&server, ForgeKind::GitHub, "github.test");
    let error = fetch(&client, &format!("{}/hop0", server.uri()), LIMIT)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AppError::HttpStatus { status: 302, .. }),
        "{error:?}"
    );
    let asked = requests_to(&server).await;
    assert_eq!(asked.len(), 4, "the fourth hop was never asked for");
    assert!(asked.iter().all(|request| request.url.path() != "/hop4"));
}

#[tokio::test]
async fn a_redirect_with_nowhere_to_go_is_an_error() {
    let (_server, client, address) = serving(ResponseTemplate::new(302)).await;
    let error = fetch(&client, &address, LIMIT).await.unwrap_err();
    assert!(
        matches!(&error, AppError::HttpStatus { status: 302, .. }),
        "{error:?}"
    );
}
