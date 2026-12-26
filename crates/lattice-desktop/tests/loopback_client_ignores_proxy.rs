#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use lattice_core::shared::http::loopback_client_builder;
use wiremock::{
    matchers::{method, path},
    Mock, MockServer, ResponseTemplate,
};

/// The only test in this binary; process-wide proxy variables are mutated before
/// the Tokio runtime starts so no worker threads exist while changing env.
#[test]
fn a_loopback_request_does_not_go_through_the_environment_proxy() {
    let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let unreachable_proxy = format!("http://127.0.0.1:{closed_port}");
    // SAFETY: This integration test is the sole test in its binary and runs
    // before creating the Tokio runtime, so no other thread reads or writes the
    // process environment concurrently.
    #[allow(unsafe_code)]
    unsafe {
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
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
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
    });
}
