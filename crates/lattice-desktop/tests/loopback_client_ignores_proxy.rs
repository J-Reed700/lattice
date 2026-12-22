#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use lattice::features::hub::spoke_client::SpokeHttpClient;
use lattice_core::shared::http::loopback_client_builder;
use lattice_hub::domain::ContentDigest;
use wiremock::{
    matchers::{method, path},
    Mock, MockServer, ResponseTemplate,
};

/// The only test in this binary, so setting process-wide variables is safe.
#[tokio::test]
async fn a_loopback_request_does_not_go_through_the_environment_proxy() {
    let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let unreachable_proxy = format!("http://127.0.0.1:{closed_port}");
    for variable in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        std::env::set_var(variable, &unreachable_proxy);
    }
    for variable in ["NO_PROXY", "no_proxy", "LATTICE_DISABLE_SYSTEM_PROXY"] {
        std::env::remove_var(variable);
    }

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let url = format!("{}/health", server.uri());

    let ordinary = lattice_core::shared::http::reqwest_client_builder()
        .build()
        .unwrap();
    assert!(
        ordinary.get(&url).send().await.is_err(),
        "control: an ordinary client must be captured by the environment proxy, or this test proves nothing"
    );

    let client = loopback_client_builder().build().unwrap();
    let response = client
        .get(&url)
        .send()
        .await
        .expect("a loopback request must not use the proxy");
    assert!(response.status().is_success());

    // A Memory Hub on this computer is reached the same way: its token travels
    // unencrypted, so a proxy would read it.
    let hub =
        SpokeHttpClient::new(server.uri().parse().unwrap(), "token".to_owned().into()).unwrap();
    let held = hub
        .head_blob(&ContentDigest::from_bytes([0; 32]))
        .await
        .expect("a Hub on this computer must not be reached through the proxy");
    assert!(!held);
}
