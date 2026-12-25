use lattice_core::application::ports::llm_port::RemoteHeader;
use serde_json::json;
use wiremock::matchers::{header, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn ollama_test_does_not_accept_a_llama_cpp_model_list() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"data":[{"id":"test-model"}]})),
        )
        .expect(0)
        .mount(&server)
        .await;
    let error = crate::features::settings::plugin::probe_ollama_connection(&server.uri(), None)
        .await
        .unwrap_err();
    assert!(error
        .details
        .as_deref()
        .is_some_and(|details| details.contains("llama.cpp")));
}

#[tokio::test]
async fn ollama_test_keeps_native_model_discovery() {
    let server = MockServer::start().await;
    Mock::given(path("/api/tags"))
        .and(header("authorization", "Basic test-credential"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"models":[{"name":"llama3.2"}]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let response = crate::features::settings::plugin::probe_ollama_connection(
        &server.uri(),
        Some(RemoteHeader {
            name: "Authorization".into(),
            value: "Basic test-credential".into(),
        }),
    )
    .await
    .unwrap();
    assert_eq!(response.endpoint, "/api/tags");
    assert_eq!(response.models, ["llama3.2"]);
}
