use super::*;
use crate::features::llm::fitting::SendUnscheduled;
use lattice_core::application::ports::llm_port::{invalid_tool_call_problem, RequestSize};
use lattice_core::application::services::model_contract::legacy;
use wiremock::{
    matchers::{body_partial_json, header, method, path},
    Mock, MockServer, ResponseTemplate,
};

fn settings(url: String) -> LLMSettingsDto {
    LLMSettingsDto {
        llama_cpp: LlamaCppSettingsDto {
            url,
            model: "test-model".into(),
            auth_header_name: "Authorization".into(),
        },
        ..Default::default()
    }
}

fn credential() -> Option<RemoteHeader> {
    Some(RemoteHeader {
        name: "Authorization".into(),
        value: "Basic test-credential".into(),
    })
}
fn reply() -> Value {
    json!({"choices":[{"message":{"role":"assistant","content":"Hello"},"finish_reason":"stop"}]})
}

/// The assistant message a response replays.
fn assistant(response: &CompletionResponse) -> Value {
    match response.replay.as_slice() {
        [CompletionInput::Native { value }] => value.clone(),
        other => panic!("a llama-server reply replays as one message, not {other:?}"),
    }
}

/// The body `request` becomes, with no window to cut it to.
fn body_of(client: &LlamaCppLlm, request: &CompletionRequest) -> Result<Value> {
    client.body(&Fitted::uncut(client, request))
}

/// Plain text through the typed path, as string-only callers make it.
async fn text(client: &LlamaCppLlm, prompt: &str, context: &[String]) -> Result<String> {
    let response = client
        .complete(&legacy::completion(legacy::Completion {
            input: lattice_core::application::services::completion_input::from_context(
                "", context, prompt,
            ),
            ..Default::default()
        }))
        .await?;
    if !response.tool_calls.is_empty() {
        return Err(AppError::InvalidState(
            "Unexpected tool call in text generation".into(),
        ));
    }
    Ok(response.text)
}

fn stream_reply(mut message: Value, reason: &str) -> String {
    if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
        for (index, call) in calls.iter_mut().enumerate() {
            call.as_object_mut()
                .unwrap()
                .insert("index".into(), json!(index));
        }
    }
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":message,"finish_reason":reason}]})
    )
}

#[tokio::test]
async fn first_response_and_followup_work_with_a_single_system_template() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let messages = body["messages"].as_array().unwrap();
            if messages
                .iter()
                .enumerate()
                .any(|(index, m)| index > 0 && m["role"] == "system")
            {
                return ResponseTemplate::new(400).set_body_json(json!({"error":{
                    "message":"System message must be at the beginning."}}));
            }
            assert_eq!(
                messages[0],
                json!({"role":"system","content":"Conversation override\n\nCite the PDF."})
            );
            assert!(!body.to_string().contains("Global default"));
            ResponseTemplate::new(200)
                .set_body_string(stream_reply(json!({"content":"Verified answer"}), "stop"))
        })
        .expect(2)
        .mount(&server)
        .await;
    let mut config = settings(server.uri());
    config.prompts.system_prompt = "Global default".into();
    let client = LlamaCppLlm::new(&config, credential()).unwrap();
    let mut context = vec![
        "System: Conversation override".into(),
        "System: Cite the PDF.".into(),
    ];
    let answer = text(&client, "First question", &context).await.unwrap();
    assert_eq!(answer, "Verified answer");
    context.extend([
        "User: First question".into(),
        format!("Assistant: {answer}"),
        "System: Cite the PDF.".into(),
    ]);
    assert_eq!(
        text(&client, "Follow-up", &context).await.unwrap(),
        "Verified answer"
    );
    let requests = server.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(
        body["messages"],
        json!([
            {"role":"system","content":"Conversation override\n\nCite the PDF."},
            {"role":"user","content":"First question"},
            {"role":"assistant","content":"Verified answer"},
            {"role":"user","content":"Follow-up"},
        ])
    );
}

#[test]
fn typed_system_messages_coalesce_without_altering_native_tools_or_images() {
    let client = LlamaCppLlm::new(&settings("http://localhost:8080".into()), credential()).unwrap();
    let assistant = json!({"role":"assistant","content":null,"reasoning_content":"reasoning", "tool_calls":[
        {"id":"call_1","type":"function","function":{"name":"search","arguments":"{}"}}
    ]});
    let request = legacy::completion(legacy::Completion {
        input: vec![
            CompletionInput::Message {
                role: "system".into(),
                content: "First".into(),
            },
            CompletionInput::Message {
                role: "user".into(),
                content: "Question".into(),
            },
            CompletionInput::Native {
                value: assistant.clone(),
            },
            CompletionInput::Native {
                value: json!({"role":"system","content":"Second"}),
            },
            CompletionInput::ToolResult {
                id: "call_1".into(),
                output: "Result".into(),
            },
            CompletionInput::Message {
                role: "system".into(),
                content: "First".into(),
            },
        ],
        ..Default::default()
    });
    let body = body_of(&client, &request).unwrap();
    assert_eq!(
        body["messages"],
        json!([
            {"role":"system","content":"First\n\nSecond"},
            {"role":"user","content":"Question"}, assistant,
            {"role":"tool","tool_call_id":"call_1","content":"Result"}
        ])
    );
    let image = json!({"role":"user","content":[
        {"type":"text","text":"Describe"},
        {"type":"image_url","image_url":{"url":"data:image/png;base64,image-data"}}
    ]});
    let image_request = legacy::completion(legacy::Completion {
        input: vec![
            CompletionInput::Message {
                role: "system".into(),
                content: "Image instructions".into(),
            },
            CompletionInput::Native {
                value: image.clone(),
            },
        ],
        ..Default::default()
    });
    let body = body_of(&client, &image_request).unwrap();
    assert_eq!(
        body["messages"],
        json!([{"role":"system","content":"Image instructions"}, image])
    );
}

#[tokio::test]
async fn template_rejections_explain_the_cause_without_echoing_private_content() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error":{
            "message":"Unable to generate parser for this template. Private prompt, Basic test-credential. System message must be at the beginning."
        }})))
        .mount(&server).await;
    let error = text(
        &LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap(),
        "Private prompt",
        &[],
    )
    .await
    .unwrap_err();
    assert!(matches!(error, AppError::ModelRejected(_)), "{error}");
    let message = error.to_string();
    assert!(message.contains("single system message at the beginning"));
    for secret in ["Private prompt", "test-credential", "check your connection"] {
        assert!(!message.contains(secret));
    }
}

/// Opt-in acceptance check through the real adapter and configured server. The
/// fixture supplies context/prompt; settings and credentials are never printed.
#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and LATTICE_LLAMACPP_CHAT_FIXTURE"]
async fn live_first_response_and_followup() {
    let settings_path = std::env::var("LATTICE_LLAMACPP_SETTINGS").unwrap();
    let fixture_path = std::env::var("LATTICE_LLAMACPP_CHAT_FIXTURE").unwrap();
    let settings: Value = serde_json::from_slice(&std::fs::read(settings_path).unwrap()).unwrap();
    let config: LLMSettingsDto =
        serde_json::from_value(settings["settings"]["llm"].clone()).unwrap();
    let fixture: Value = serde_json::from_slice(&std::fs::read(fixture_path).unwrap()).unwrap();
    let prompt = fixture["prompt"].as_str().unwrap();
    let mut context: Vec<String> = serde_json::from_value(fixture["context"].clone()).unwrap();
    let client = LlamaCppLlm::new(&config, credential()).unwrap();
    let start = std::time::Instant::now();
    let answer = text(&client, prompt, &context).await.unwrap();
    assert!(!answer.trim().is_empty(), "first response was empty");
    println!(
        "Live first response completed: {} characters in {:?}",
        answer.chars().count(),
        start.elapsed()
    );
    context.extend([format!("User: {prompt}"), format!("Assistant: {answer}")]);
    context.push("System: Keep this follow-up to one sentence.".into());
    let start = std::time::Instant::now();
    let followup = text(
        &client,
        "What source did you use in your previous answer?",
        &context,
    )
    .await
    .unwrap();
    assert!(!followup.trim().is_empty(), "follow-up was empty");
    println!(
        "Live follow-up completed: {} characters in {:?}",
        followup.chars().count(),
        start.elapsed()
    );
}

#[tokio::test]
async fn connection_test_lists_models_with_auth_without_loading_a_model() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Basic test-credential"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": "first-model"}, {"id": "second-model"}, {"id": "first-model"}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(reply()))
        .expect(0)
        .mount(&server)
        .await;
    // Stale or mismatched saved model IDs must not block model discovery.
    let mut cfg = settings(format!("{}/v1/", server.uri())).llama_cpp;
    cfg.model = "stale-removed-model".into();
    let models = LlamaCppLlm::test_connection(&cfg, credential())
        .await
        .unwrap();
    assert_eq!(models, ["first-model", "second-model"]);
}

#[tokio::test]
async fn model_listing_rejects_empty_or_non_openai_models_response() {
    let empty_server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
        .mount(&empty_server)
        .await;
    let error = LlamaCppLlm::test_connection(&settings(empty_server.uri()).llama_cpp, credential())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("/v1/models"), "{error}");

    let non_openai = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"models": []})))
        .mount(&non_openai)
        .await;
    assert!(
        LlamaCppLlm::test_connection(&settings(non_openai.uri()).llama_cpp, credential())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn tools_and_native_assistant_messages_survive_followup() {
    let server = MockServer::start().await;
    let message = json!({"role":"assistant","content":"","reasoning_content":"retained reasoning",
        "tool_calls":[{"id":"call_1","type":"function","function":{"name":"search","arguments":"{\"q\":\"rust\"}"}}]});
    Mock::given(method("POST")).and(path("/v1/chat/completions")).and(header("authorization","Basic test-credential"))
        .and(body_partial_json(json!({"stream":true,"messages":[{"role":"user","content":"Find rust"}],"tools":[{"type":"function","function":{"name":"search","description":"Search","parameters":{"type":"object"}}}],"parallel_tool_calls":true})))
        .respond_with(ResponseTemplate::new(200).set_body_string(stream_reply(message.clone(), "tool_calls"))).expect(1).mount(&server).await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let response = client
        .complete(&legacy::completion(legacy::Completion {
            input: vec![CompletionInput::Message {
                role: "user".into(),
                content: "Find rust".into(),
            }],
            tools: vec![lattice_core::application::ports::ToolDefinition {
                name: "search".into(),
                description: "Search".into(),
                parameters: json!({"type":"object"}),
            }],
            ..Default::default()
        }))
        .await
        .unwrap();
    assert!(
        matches!(response.tool_calls.first(), Some(CompletionInput::ToolCall { id, name, .. }) if id == "call_1" && name == "search")
    );
    let mut input = response.replay;
    input.push(CompletionInput::ToolResult {
        id: "call_1".into(),
        output: "Found Rust docs".into(),
    });
    let followup = legacy::completion(legacy::Completion {
        input,
        ..Default::default()
    });
    Mock::given(path("/v1/chat/completions")).and(body_partial_json(json!({"messages":[message,{"role":"tool","tool_call_id":"call_1","content":"Found Rust docs"}]})))
        .respond_with(ResponseTemplate::new(200).set_body_string(stream_reply(json!({"role":"assistant","content":"Hello"}), "stop"))).expect(1).mount(&server).await;
    assert_eq!(client.complete(&followup).await.unwrap().text, "Hello");
    // Turn-scoped reasoning is preserved in replay during an active tool loop.
    assert_eq!(response.reasoning.as_deref(), Some("retained reasoning"));
    let requests = server.received_requests().await.unwrap();
    let sent: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
    assert_eq!(
        sent["messages"][0]
            .get("reasoning_content")
            .and_then(Value::as_str),
        Some("retained reasoning")
    );
}

#[tokio::test]
async fn streaming_uses_chat_completions_with_auth_and_emits_content() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Basic test-credential"))
        .and(body_partial_json(
            json!({"stream":true,"model":"test-model"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let shown = std::sync::Mutex::new(Vec::new());
    let on_text = |text: String| {
        shown.lock().unwrap().push(text);
        Ok(())
    };
    let response = client
        .complete_with_progress(&legacy::completion(legacy::Completion::default()), &on_text)
        .await
        .unwrap();
    assert_eq!(response.text, "Hello");
    assert_eq!(*shown.lock().unwrap(), vec!["Hello".to_string()]);
}

#[tokio::test]
async fn errors_do_not_expose_credentials_or_response_bodies() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(401).set_body_string("private response-body"))
        .mount(&server)
        .await;
    let error = text(
        &LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap(),
        "Private prompt",
        &[],
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("401"));
    for secret in ["test-credential", "private response-body", "Private prompt"] {
        assert!(!error.contains(secret));
    }
}

#[test]
fn sse_handles_split_utf8_and_rejects_failed_or_truncated_streams() {
    let event =
        "data: {\"choices\":[{\"delta\":{\"content\":\"你好🙂\"},\"finish_reason\":\"stop\"}]}\r\n\r\ndata: [DONE]\r\n\r\n";
    let mut decoder = streaming::Decoder::default();
    let mut text = Vec::new();
    for byte in event.bytes() {
        text.extend(decoder.push(&[byte]).unwrap());
    }
    decoder.finish().unwrap();
    assert_eq!(text.concat(), "你好🙂");
    assert!(streaming::Decoder::default().finish().is_err());
    for event in [
        r#"{"error":{"message":"private"}}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"content_filter"}]}"#,
    ] {
        assert!(streaming::Decoder::default()
            .push(format!("data: {event}\n\n").as_bytes())
            .is_err());
    }
}

/// Running out of answer room keeps what was written; the caller sees why it
/// stopped and decides what a cut-short answer is worth.
#[test]
fn sse_length_stop_keeps_the_text_and_reports_the_reason() {
    let mut decoder = streaming::Decoder::for_completion();
    let text = decoder
        .push(b"data: {\"choices\":[{\"delta\":{\"content\":\"half an answer\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n")
        .unwrap();
    assert_eq!(text.concat(), "half an answer");
    let response = decoder.into_response().unwrap();
    assert_eq!(response.text, "half an answer");
    assert_eq!(response.finish_reason, "length");
}

#[test]
fn sse_error_names_the_servers_error_type_and_tells_its_words() {
    let failure = |event: &str| {
        streaming::Decoder::default()
            .push(format!("data: {event}\n\n").as_bytes())
            .unwrap_err()
            .to_string()
    };

    let named = failure(
        r#"{"error":{"code":500,"type":"server_error","message":"slot 1 ran out of memory"}}"#,
    );
    assert!(named.contains("(500 server_error)"), "{named}");
    assert!(named.contains("slot 1 ran out of memory"), "{named}");

    // A type that is not an identifier is free text, and is dropped like one.
    let unnamed = failure(r#"{"error":{"type":"The prompt said: private"}}"#);
    assert!(!unnamed.contains("private"));

    // A message the client recognises is told in fixed words.
    let known = failure(r#"{"error":{"code":500,"message":"Compute error."}}"#);
    assert!(known.contains("inference computation failed"), "{known}");
}

#[test]
fn connections_reject_unsafe_urls() {
    for (url, valid) in [
        ("https://example.com", true),
        ("https://example.com/v1/", true),
        ("file:///tmp/test", false),
        ("https://user:pass@example.com", false),
        ("https://example.com?token=secret", false),
    ] {
        assert_eq!(
            settings(url.into()).llama_cpp.validated_base_url().is_ok(),
            valid
        );
    }
}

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

#[test]
fn streamed_tool_arguments_reasoning_and_usage_survive_fragmentation() {
    let events = [
        json!({"choices":[{"delta":{"reasoning_content":"Look ","tool_calls":[{"index":1,"id":"second","function":{"name":"search","arguments":"{\"q\":\""}}]}}]}),
        json!({"choices":[{"delta":{"reasoning_content":"here","tool_calls":[{"index":0,"id":"first","function":{"name":"lookup","arguments":"{}"}},{"index":1,"function":{"arguments":"专利\"}"}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":20,"completion_tokens":30}}),
    ];
    let mut decoder = streaming::Decoder::for_completion();
    for event in events {
        for byte in format!("data: {event}\r\n\r\n").bytes() {
            decoder.push(&[byte]).unwrap();
        }
    }
    decoder.push(b"data: [DONE]\n\n").unwrap();
    let response = decoder.into_response().unwrap();
    assert_eq!(response.finish_reason, "tool_calls");
    assert_eq!(response.input_tokens, 20);
    assert_eq!(response.output_tokens, 30);
    assert_eq!(
        assistant(&response)
            .get("reasoning_content")
            .and_then(Value::as_str),
        Some("Look here"),
        "turn-scoped reasoning is preserved in replay for interleaved tool loops"
    );
    assert_eq!(response.reasoning.as_deref(), Some("Look here"));
    assert!(matches!(&response.tool_calls[0], CompletionInput::ToolCall {id, ..} if id == "first"));
    assert!(
        matches!(&response.tool_calls[1], CompletionInput::ToolCall {id, arguments, ..} if id == "second" && *arguments == json!({"q":"专利"}))
    );
}

#[test]
fn a_malformed_streamed_tool_call_comes_back_as_an_invalid_call_not_an_error() {
    for (arguments, finish) in [
        ("{", "tool_calls"),
        ("not json", "tool_calls"),
        ("{\"q\":\"ru", "length"),
    ] {
        let mut decoder = streaming::Decoder::for_completion();
        decoder.push(stream_reply(json!({"content":"Let me look.","tool_calls":[{"id":"call", "function":{"name":"search", "arguments":arguments}}]}), finish).as_bytes()).unwrap();
        let response = decoder.into_response().unwrap();
        assert_eq!(response.text, "Let me look.");
        let [CompletionInput::ToolCall {
            id,
            name,
            arguments: marker,
        }] = response.tool_calls.as_slice()
        else {
            panic!("expected one call, got {:?}", response.tool_calls);
        };
        assert_eq!((id.as_str(), name.as_str()), ("call", "search"));
        assert_eq!(marker["raw"], arguments);
        let problem = invalid_tool_call_problem(marker).unwrap();
        assert!(problem.contains(arguments), "{problem}");
        if finish == "length" {
            assert!(problem.contains("cut off"), "{problem}");
        }
        // The replayed assistant message carries arguments the template can parse.
        let message = assistant(&response);
        let replayed = message["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap();
        assert!(serde_json::from_str::<Value>(replayed).is_ok());
    }
    let mut decoder = streaming::Decoder::for_completion();
    decoder
        .push(b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n")
        .unwrap();
    assert!(decoder.into_response().is_err());
}

#[test]
fn a_call_with_no_id_or_no_name_is_given_one_and_kept() {
    let response = parse_completion(json!({"choices":[{"message":{"tool_calls":[
        {"type":"function","function":{"name":"search","arguments":"{\"q\":\"x\"}"}},
        {"id":"b","type":"function","function":{"arguments":"{}"}}
    ]},"finish_reason":"tool_calls"}]}))
    .unwrap();
    let ids: Vec<_> = response
        .tool_calls
        .iter()
        .map(|call| match call {
            CompletionInput::ToolCall { id, arguments, .. } => {
                (id.clone(), invalid_tool_call_problem(arguments).is_some())
            }
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    // The id-less call is valid and runnable; the nameless one is reported.
    assert_eq!(
        ids,
        [
            ("call_invalid_0".to_string(), false),
            ("b".to_string(), true)
        ]
    );
    assert_eq!(
        assistant(&response)["tool_calls"][0]["id"],
        "call_invalid_0"
    );
}

#[test]
fn ordinary_arguments_are_never_mistaken_for_the_invalid_marker() {
    assert!(invalid_tool_call_problem(&json!({"invalid": true, "query": "x"})).is_none());
    assert!(invalid_tool_call_problem(&json!({"q": "x"})).is_none());
}

async fn read_request_body(socket: &mut tokio::net::TcpStream) -> Value {
    use tokio::io::AsyncReadExt;
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let count = socket.read(&mut buffer).await.unwrap();
        assert!(count > 0);
        request.extend_from_slice(&buffer[..count]);
        if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&request[..end]);
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap();
            if request.len() >= end + 4 + length {
                return serde_json::from_slice(&request[end + 4..end + 4 + length]).unwrap();
            }
        }
    }
}

#[tokio::test]
async fn active_completion_can_outlast_the_read_timeout() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let body = read_request_body(&mut socket).await;
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["return_progress"], true);
        let chunks = [
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Thinking\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        ];
        let size: usize = chunks.iter().map(|chunk| chunk.len()).sum();
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        for chunk in chunks {
            tokio::time::sleep(Duration::from_millis(650)).await;
            socket.write_all(chunk.as_bytes()).await.unwrap();
        }
    });
    let mut config = settings(format!("http://{address}"));
    config.timeout_seconds = 1;
    let client = LlamaCppLlm::new(&config, credential()).unwrap();
    let response = client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .unwrap();
    assert_eq!(response.text, "Hello");
    server.await.unwrap();
}

const PROMPT_PROGRESS_EVENT: &str = "data: {\"choices\":[{\"finish_reason\":null,\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null}}],\"prompt_progress\":{\"total\":10,\"cache\":0,\"processed\":0,\"time_ms\":1}}\n\n";

#[tokio::test]
async fn stream_that_goes_silent_after_starting_is_retried() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        // First attempt: an answer starts, then silence with the body unfinished.
        let (mut stalled, _) = listener.accept().await.unwrap();
        read_request_body(&mut stalled).await;
        let started = format!(
            "{PROMPT_PROGRESS_EVENT}data: {{\"choices\":[{{\"delta\":{{\"content\":\"Partial\"}}}}]}}\n\n"
        );
        stalled.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{started}", started.len() + 1024).as_bytes()).await.unwrap();
        let (mut healthy, _) = listener.accept().await.unwrap();
        read_request_body(&mut healthy).await;
        let body = format!(
            "{PROMPT_PROGRESS_EVENT}{}",
            stream_reply(json!({"content":"Recovered"}), "stop")
        );
        healthy.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        drop(stalled);
    });
    let mut config = settings(format!("http://{address}"));
    config.timeout_seconds = 1;
    let client = LlamaCppLlm::new(&config, credential()).unwrap();
    let retries = std::sync::atomic::AtomicUsize::new(0);
    let response = client
        .complete_with_retry_progress(
            &legacy::completion(legacy::Completion::default()),
            &|_| Ok(()),
            &|_| {
                retries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap();
    assert_eq!(response.text, "Recovered");
    assert_eq!(retries.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// Prompt processing can outlast the stall timeout on a large prompt; the events
/// that report it must not make the request less patient than silence would.
#[tokio::test]
async fn prompt_progress_alone_does_not_arm_the_stall_timer() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        read_request_body(&mut socket).await;
        let answer = stream_reply(json!({"content":"Processed"}), "stop");
        let size = PROMPT_PROGRESS_EVENT.len() + answer.len();
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{PROMPT_PROGRESS_EVENT}").as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        socket.write_all(answer.as_bytes()).await.unwrap();
    });
    let mut config = settings(format!("http://{address}"));
    config.timeout_seconds = 1;
    let client = LlamaCppLlm::new(&config, credential()).unwrap();
    let response = client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .unwrap();
    assert_eq!(response.text, "Processed");
    server.await.unwrap();
}

/// A second full budget would let the retry finish; a shared one must not.
#[tokio::test]
async fn a_retry_shares_the_budget_instead_of_restarting_it() {
    let server = MockServer::start().await;
    let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |_: &wiremock::Request| {
            let delay = Duration::from_millis(400);
            if attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                ResponseTemplate::new(503)
                    .insert_header("Retry-After", "0")
                    .set_delay(delay)
            } else {
                sse_response(json!({"content":"Too late"})).set_delay(delay)
            }
        })
        .mount(&server)
        .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let error = client
        .complete(&legacy::completion(legacy::Completion {
            time_budget: Some(Duration::from_millis(600)),
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("time budget"), "{error}");
}

#[tokio::test]
async fn queued_request_may_wait_longer_than_the_stall_timeout() {
    let server = sequence_server(vec![
        sse_response(json!({"content":"Served"})).set_delay(Duration::from_millis(1500))
    ])
    .await;
    let mut config = settings(server.uri());
    config.timeout_seconds = 1;
    let client = LlamaCppLlm::new(&config, credential()).unwrap();
    let response = client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .unwrap();
    assert_eq!(response.text, "Served");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn time_budget_bounds_the_whole_generation() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(sse_response(json!({"content":"Late"})).set_delay(Duration::from_secs(5)))
        .mount(&server)
        .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let error = client
        .complete(&legacy::completion(legacy::Completion {
            time_budget: Some(Duration::from_millis(300)),
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("time budget"), "{error}");
}

#[test]
fn prompt_progress_events_are_not_answer_text() {
    let mut decoder = streaming::Decoder::for_completion();
    assert!(decoder
        .push(PROMPT_PROGRESS_EVENT.as_bytes())
        .unwrap()
        .is_empty());
    decoder
        .push(stream_reply(json!({"content":"Answer"}), "stop").as_bytes())
        .unwrap();
    assert_eq!(decoder.into_response().unwrap().text, "Answer");
}

#[tokio::test]
async fn typed_completion_delivers_answer_progress_and_preserves_tool_response() {
    let server = MockServer::start().await;
    Mock::given(method("POST")).and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"private reasoning\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"First \"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"answer\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"))
        .mount(&server).await;
    let llm = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let deltas = std::sync::Mutex::new(Vec::new());
    let on_text = |text: String| {
        deltas.lock().unwrap().push(text);
        Ok(())
    };
    let response = llm
        .complete_with_progress(
            &legacy::completion(legacy::Completion {
                input: vec![CompletionInput::Message {
                    role: "user".into(),
                    content: "A question".into(),
                }],
                ..Default::default()
            }),
            &on_text,
        )
        .await
        .unwrap();
    assert_eq!(*deltas.lock().unwrap(), vec!["First ", "answer"]);
    assert_eq!(response.text, "First answer");
    assert_eq!(response.finish_reason, "stop");
}

#[tokio::test]
async fn typed_completion_delivers_reasoning_on_its_own_progress_channel() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Compare \"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"sources\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"Answer\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        ))
        .mount(&server)
        .await;
    let llm = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let reasoning = std::sync::Mutex::new(String::new());
    let response = llm
        .complete_with_reasoning_progress(
            &legacy::completion(legacy::Completion::default()),
            &|_| Ok(()),
            &|delta| {
                reasoning.lock().unwrap().push_str(&delta);
                Ok(())
            },
            &|_| Ok(()),
        )
        .await
        .unwrap();

    assert_eq!(*reasoning.lock().unwrap(), "Compare sources");
    assert_eq!(response.reasoning.as_deref(), Some("Compare sources"));
    assert_eq!(response.text, "Answer");
}

async fn sequence_server(responses: Vec<ResponseTemplate>) -> MockServer {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let server = MockServer::start().await;
    let count = responses.len();
    let index = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |_: &wiremock::Request| {
            responses[index.fetch_add(1, Ordering::SeqCst).min(count - 1)].clone()
        })
        .expect(count as u64)
        .mount(&server)
        .await;
    server
}
fn sse_response(message: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_string(stream_reply(message, "stop"))
}

#[tokio::test]
async fn response_status_preserves_outages_for_durable_callers() {
    let statuses = [408, 429, 400, 401, 503];
    let server = sequence_server(
        statuses
            .iter()
            .map(|status| ResponseTemplate::new(*status))
            .collect(),
    )
    .await;
    for status in statuses {
        let response = reqwest::Client::new()
            .post(format!("{}/v1/chat/completions", server.uri()))
            .send()
            .await
            .unwrap();
        let error = check_status(response).await.unwrap_err();
        match status {
            408 | 503 => assert!(matches!(error, AppError::Network(_))),
            429 => assert!(matches!(error, AppError::RateLimitExceeded(_))),
            400 => assert!(matches!(error, AppError::ModelRejected(_))),
            401 => assert!(matches!(error, AppError::InvalidConfig(_))),
            _ => assert!(matches!(error, AppError::InvalidState(_))),
        }
    }
}

#[tokio::test]
async fn reasoning_only_empty_and_transient_failures_retry_identical_request() {
    let server = sequence_server(vec![
        sse_response(json!({"reasoning_content":"private thought"})),
        sse_response(json!({"content":""})),
        ResponseTemplate::new(429).insert_header("Retry-After", "0"),
        sse_response(json!({"content":"Recovered answer"})),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let response = client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .unwrap();
    assert_eq!(response.text, "Recovered answer");
    let requests = server.received_requests().await.unwrap();
    assert!(requests.windows(2).all(|pair| pair[0].body == pair[1].body));
}

#[tokio::test]
async fn transient_sse_errors_retry_but_context_errors_do_not() {
    let server = sequence_server(vec![
        ResponseTemplate::new(200).set_body_string(
            "data: {\"error\":{\"code\":500,\"type\":\"server_error\",\"message\":\"private\"}}\n\n",
        ),
        sse_response(json!({"content":"Recovered"})),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let attempts = std::sync::Mutex::new(Vec::new());
    let response = client
        .complete_with_retry_progress(
            &legacy::completion(legacy::Completion::default()),
            &|_| Ok(()),
            &|attempt| {
                attempts.lock().unwrap().push(attempt);
                Ok(())
            },
        )
        .await
        .unwrap();
    assert_eq!(response.text, "Recovered");
    assert_eq!(*attempts.lock().unwrap(), vec![2]);
    let requests = server.received_requests().await.unwrap();
    let mut original: Value = serde_json::from_slice(&requests[0].body).unwrap();
    let recovered: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert!(original.get("cache_prompt").is_none());
    original["cache_prompt"] = json!(false);
    assert_eq!(
        original, recovered,
        "Only server prompt-cache reuse changes"
    );

    let server = sequence_server(vec![ResponseTemplate::new(200).set_body_string(
        "data: {\"error\":{\"code\":400,\"type\":\"exceed_context_size_error\",\"message\":\"request (9000 tokens) exceeds the available context size (8192 tokens)\"}}\n\n",
    )])
    .await;
    let error = LlamaCppLlm::new(&settings(server.uri()), credential())
        .unwrap()
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            AppError::PromptExceedsWindow {
                counted_exactly: false,
                ..
            }
        ),
        "{error}"
    );
    let told = error.to_string();
    for expected in [
        "llama.cpp rejected this request: (400 exceed_context_size_error) request (9000 tokens)",
        "configured context window is 131072",
        "lower the context window in Settings to match the server",
    ] {
        assert!(told.contains(expected), "{told}");
    }
}

#[test]
fn streamed_server_errors_keep_their_failure_category() {
    for (code, expected) in [
        (500, "service"),
        (503, "network"),
        (429, "rate"),
        (408, "network"),
        (400, "rejected"),
        (401, "config"),
    ] {
        let mut decoder = streaming::Decoder::for_completion();
        let event = format!(
            "data: {}\n\n",
            json!({"error":{"code":code,"type":"server_error","message":"it failed"}})
        );
        let error = decoder.push(event.as_bytes()).unwrap_err();
        assert!(decoder.take_server_failure().is_some());
        let actual = match error {
            AppError::ServiceNotAvailable(_) => "service",
            AppError::RateLimitExceeded(_) => "rate",
            AppError::Network(_) => "network",
            AppError::ModelRejected(_) => "rejected",
            AppError::InvalidConfig(_) => "config",
            AppError::InvalidState(_) => "invalid",
            _ => panic!("Unexpected category"),
        };
        assert_eq!(actual, expected);
    }
}

#[tokio::test]
async fn http_server_failure_retries_with_a_fresh_prompt_cache_and_same_input() {
    let server = sequence_server(vec![
        ResponseTemplate::new(500).insert_header("Retry-After", "0"),
        sse_response(json!({"content":"Recovered"})),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let response = client
        .complete(&legacy::completion(legacy::Completion {
            no_time_limit: true,
            ..Default::default()
        }))
        .await
        .unwrap();
    assert_eq!(response.text, "Recovered");
    let requests = server.received_requests().await.unwrap();
    let mut original: Value = serde_json::from_slice(&requests[0].body).unwrap();
    original["cache_prompt"] = json!(false);
    assert_eq!(
        original,
        serde_json::from_slice::<Value>(&requests[1].body).unwrap()
    );
}

#[tokio::test]
async fn failed_partial_draft_is_reset_before_recovery_and_tools_are_returned_once() {
    let truncated = ResponseTemplate::new(200).set_body_string(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Discard this\",\"tool_calls\":[{\"index\":0,\"id\":\"partial\",\"function\":{\"name\":\"search\",\"arguments\":\"{\"}}]}}]}\n\n"
    );
    let server = sequence_server(vec![truncated, sse_response(json!({
        "content":"Recovered", "tool_calls":[{"id":"valid", "type":"function", "function":{"name":"search", "arguments":"{}"}}]
    }))]).await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let events = std::sync::Mutex::new(Vec::new());
    let response = client
        .complete_with_retry_progress(
            &legacy::completion(legacy::Completion::default()),
            &|text| {
                events.lock().unwrap().push(text);
                Ok(())
            },
            &|attempt| {
                events.lock().unwrap().push(format!("reset {attempt}"));
                Ok(())
            },
        )
        .await
        .unwrap();
    assert_eq!(
        *events.lock().unwrap(),
        vec!["Discard this", "reset 2", "Recovered"]
    );
    assert_eq!(response.tool_calls.len(), 1);
    assert!(
        matches!(&response.tool_calls[0], CompletionInput::ToolCall { id, .. } if id == "valid")
    );
}

#[tokio::test]
async fn empty_response_exhaustion_returns_error_after_five_attempts() {
    let server = sequence_server(vec![sse_response(json!({"reasoning":"hidden"})); 5]).await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    assert!(client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .is_err());
}

#[tokio::test]
async fn authentication_and_invalid_tools_are_not_retried() {
    let server = sequence_server(vec![ResponseTemplate::new(401)]).await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    assert!(client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .is_err());

    // A malformed call is the model's to fix next round, not a request to
    // repeat: it comes back once, marked, with no retry.
    let server = sequence_server(vec![sse_response(
        json!({"tool_calls":[{"id":"x","type":"function","function":{"name":"search","arguments":"[1]"}}]}),
    )])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let response = client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .unwrap();
    assert!(matches!(&response.tool_calls[..],
        [CompletionInput::ToolCall { arguments, .. }] if invalid_tool_call_problem(arguments).is_some()));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_output_limit_stop_returns_the_text_once_without_retrying() {
    let server = sequence_server(vec![ResponseTemplate::new(200)
        .set_body_string(stream_reply(json!({"content":"unfinished"}), "length"))])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let response = client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .unwrap();
    assert_eq!(response.text, "unfinished");
    assert_eq!(response.finish_reason, "length");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // Spent it all thinking: nothing to keep, and a retry would do the same.
    let server = sequence_server(vec![ResponseTemplate::new(200)
        .set_body_string(stream_reply(json!({"reasoning_content":"hmm"}), "length"))])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    assert!(client
        .complete(&legacy::completion(legacy::Completion::default()))
        .await
        .is_err());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn dropping_generation_during_backoff_prevents_another_request() {
    let server = sequence_server(vec![
        ResponseTemplate::new(503).insert_header("Retry-After", "30")
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let reset = std::sync::atomic::AtomicBool::new(false);
    let request = legacy::completion(legacy::Completion::default());
    let on_retry = |_| {
        reset.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    };
    let result = tokio::time::timeout(
        Duration::from_millis(150),
        client.complete_with_retry_progress(&request, &|_| Ok(()), &on_retry),
    )
    .await;
    assert!(result.is_err());
    assert!(reset.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn callback_failure_does_not_retry() {
    let server = sequence_server(vec![sse_response(json!({"content":"Answer"}))]).await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    assert!(client
        .complete_with_retry_progress(
            &legacy::completion(legacy::Completion::default()),
            &|_| Err(AppError::InvalidState("cancelled".into())),
            &|_| Ok(())
        )
        .await
        .is_err());
}

#[test]
fn done_marker_without_finish_reason_is_rejected_and_duplicate_tool_ids_are_split() {
    let mut decoder = streaming::Decoder::for_completion();
    decoder.push(b"data: [DONE]\n\n").unwrap();
    assert!(decoder.into_response().is_err());
    // Two calls sharing an id would have their results confused; the second
    // is given its own, and the replayed message says so too.
    let call = json!({"id":"same","type":"function","function":{"name":"search","arguments":"{}"}});
    let response = parse_completion(json!({"choices":[{"message":{"tool_calls":[call.clone(), call]},"finish_reason":"tool_calls"}]})).unwrap();
    let ids: Vec<_> = assistant(&response)["tool_calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|call| call["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, ["same", "call_invalid_1"]);
}

#[tokio::test]
async fn text_only_progress_does_not_repeat_a_partial_answer() {
    let server = sequence_server(vec![ResponseTemplate::new(200)
        .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"Partial\"}}]}\n\n")])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let text = std::sync::Mutex::new(String::new());
    let result = client
        .complete_with_progress(
            &legacy::completion(legacy::Completion::default()),
            &|chunk| {
                text.lock().unwrap().push_str(&chunk);
                Ok(())
            },
        )
        .await;
    assert!(result.is_err());
    assert_eq!(*text.lock().unwrap(), "Partial");
}

#[test]
fn a_logprobs_request_reads_the_first_tokens_alternatives_back() {
    let client = LlamaCppLlm::new(&settings("http://127.0.0.1:1".into()), credential()).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: "Answer in one word.".into(),
        }],
        want_logprobs: true,
        ..Default::default()
    });
    let body = body_of(&client, &request).unwrap();
    assert_eq!(body["logprobs"], true);
    assert!(body["top_logprobs"].as_u64().unwrap() > 1);
    let mut unranked = request.clone();
    unranked.want_logprobs = false;
    let plain = body_of(&client, &unranked).unwrap();
    assert!(plain.get("logprobs").is_none());

    // Streamed: the first chunk carries the first token's alternatives; later
    // chunks' logprobs must not replace them.
    let events = [
        json!({"choices":[{"delta":{"content":"supported"},"logprobs":{"content":[{"token":"supported","logprob":-0.2,"top_logprobs":[{"token":"supported","logprob":-0.2},{"token":"uns","logprob":-1.9}]}]}}]}),
        json!({"choices":[{"delta":{"content":"."},"logprobs":{"content":[{"token":".","logprob":-0.01,"top_logprobs":[]}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
    ];
    let mut decoder = streaming::Decoder::for_completion();
    for event in events {
        decoder
            .push(format!("data: {event}\n\n").as_bytes())
            .unwrap();
    }
    decoder.push(b"data: [DONE]\n\n").unwrap();
    let response = decoder.into_response().unwrap();
    assert_eq!(response.text, "supported.");
    let alternatives = response.first_token_logprobs.unwrap();
    assert_eq!(alternatives[0], ("supported".to_string(), -0.2));
    assert_eq!(alternatives[1], ("uns".to_string(), -1.9));

    // Not asked for: nothing reported.
    let parsed = parse_completion(reply()).unwrap();
    assert!(parsed.first_token_logprobs.is_none());
}

#[test]
fn calls_made_in_one_round_replay_as_one_assistant_message() {
    let call = |id: &str| CompletionInput::ToolCall {
        id: id.into(),
        name: "search".into(),
        arguments: json!({"q": id}),
    };
    let result = |id: &str| CompletionInput::ToolResult {
        id: id.into(),
        output: "found".into(),
    };
    let messages = chat_messages(&[
        CompletionInput::Message {
            role: "user".into(),
            content: "q".into(),
        },
        call("a"),
        call("b"),
        result("a"),
        result("b"),
        call("c"),
    ])
    .unwrap();
    let roles: Vec<_> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "assistant", "tool", "tool", "assistant"]);
    assert_eq!(messages[1]["tool_calls"].as_array().unwrap().len(), 2);
    assert_eq!(messages[4]["tool_calls"].as_array().unwrap().len(), 1);
}

/// A call the model wrote as text is replayed as its text and then its call,
/// and the two are one assistant turn, as a call the server parsed would be.
#[test]
fn a_call_joins_the_text_written_before_it() {
    let messages = chat_messages(&[
        CompletionInput::Message {
            role: "user".into(),
            content: "q".into(),
        },
        CompletionInput::Message {
            role: "assistant".into(),
            content: "Let me look.".into(),
        },
        CompletionInput::ToolCall {
            id: "a".into(),
            name: "search".into(),
            arguments: json!({"q": "a"}),
        },
        CompletionInput::ToolResult {
            id: "a".into(),
            output: "found".into(),
        },
    ])
    .unwrap();
    let roles: Vec<_> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "assistant", "tool"]);
    assert_eq!(messages[1]["content"], "Let me look.");
    assert_eq!(messages[1]["tool_calls"][0]["id"], "a");
}

#[tokio::test]
async fn interactive_completion_is_not_cut_off_by_a_request_time_budget() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            sse_response(json!({"content":"Completed"})).set_delay(Duration::from_millis(150)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let result = client
        .complete(&legacy::completion(legacy::Completion {
            time_budget: Some(Duration::from_millis(10)),
            no_time_limit: true,
            ..Default::default()
        }))
        .await
        .unwrap();
    assert_eq!(result.text, "Completed");
    assert!(
        !serde_json::from_slice::<Value>(&server.received_requests().await.unwrap()[0].body)
            .unwrap()
            .to_string()
            .contains("no_time_limit")
    );
}

#[test]
fn reasoning_probabilities_are_never_treated_as_verdict_confidence() {
    let probability = |word: &str| json!({"content":[{"token":word,"logprob":-0.1,"top_logprobs":[{"token":word,"logprob":-0.1}]}]});
    let mut decoder = streaming::Decoder::for_completion();
    for frame in [
        json!({"choices":[{"delta":{"reasoning_content":"contradicted"},"logprobs":probability("contradicted")}]}),
        json!({"choices":[{"delta":{"content":"supported"},"logprobs":probability("supported"),"finish_reason":"stop"}]}),
    ] {
        decoder
            .push(format!("data: {frame}\n\n").as_bytes())
            .unwrap();
    }
    decoder.push(b"data: [DONE]\n\n").unwrap();
    let response = decoder.into_response().unwrap();
    assert_eq!(response.text, "supported");
    assert_eq!(response.first_token_logprobs.unwrap()[0].0, "supported");
    let combined = parse_completion(json!({"choices":[{"message":{"role":"assistant","content":"supported","reasoning_content":"contradicted"},"logprobs":probability("contradicted"),"finish_reason":"stop"}]})).unwrap();
    assert!(combined.first_token_logprobs.is_none());
}

#[test]
fn a_scheduled_request_carries_its_slot_and_reuses_the_cached_prefix() {
    let client = LlamaCppLlm::new(&settings("http://localhost:8080".into()), credential()).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: "Hello".into(),
        }],
        ..Default::default()
    });
    let body = client
        .body(&Fitted::uncut(&client, &request).in_slot(Some(1)))
        .unwrap();
    assert_eq!(body["id_slot"], 1);
    assert_eq!(body["cache_prompt"], true);

    let unscheduled = body_of(&client, &request).unwrap();
    assert!(unscheduled.get("id_slot").is_none());
}

#[tokio::test]
async fn a_remote_server_is_sized_from_its_props_and_counts_tokens_exactly() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/props"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"total_slots": 3, "default_generation_settings": {"n_ctx": 32768}}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"tokens": [1, 2, 3, 4]})))
        .mount(&server)
        .await;

    let llm = LlamaCppLlm::new(&settings(server.uri()), credential())
        .unwrap()
        .schedule(&SchedulerRegistry::default())
        .await;
    assert!(llm.counts_tokens_exactly());
    assert_eq!(llm.count_tokens_exact("four tokens here").await.unwrap(), 4);
    assert_eq!(llm.max_context_tokens(), 32768);
}

#[tokio::test]
async fn a_remote_server_that_does_not_report_its_window_is_sized_to_the_setting() {
    let server = MockServer::start().await;
    let configured = settings(server.uri());

    let llm = LlamaCppLlm::new(&configured, credential())
        .unwrap()
        .schedule(&SchedulerRegistry::default())
        .await;
    assert_eq!(llm.max_context_tokens(), configured.context_window as usize);
}

/// The config both a bundled and a remote server can be described by.
fn server_config(prefill_guard: bool) -> ServerConfig {
    let settings = settings("http://localhost:8080".into());
    ServerConfig {
        model: "test-model".into(),
        generation: GenerationConfig::from_settings(&settings),
        context_window: settings.context_window as usize,
        stall_timeout: Duration::from_secs(30),
        supports_tools: true,
        supports_thinking: false,
        model_thinking: ThinkingPolicy::PerRequest,
        prefill_guard,
        vision: None,
    }
}

/// The bundled sidecar and a server the user runs differ in where the server
/// is, how it authenticates and who owns its process — never in what they ask
/// of it.
#[tokio::test]
async fn the_bundled_sidecar_and_a_remote_server_send_identical_requests() {
    let remote_server = MockServer::start().await;
    let sidecar_server = MockServer::start().await;
    for (server, auth) in [
        (&remote_server, "Basic test-credential"),
        (&sidecar_server, "Bearer sidecar-token"),
    ] {
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", auth))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(stream_reply(json!({"content":"Answer"}), "stop")),
            )
            .expect(1)
            .mount(server)
            .await;
    }
    let remote = LlamaCppLlm::new(&settings(remote_server.uri()), credential()).unwrap();
    let sidecar =
        LlamaCppLlm::connect(&sidecar_server.uri(), "sidecar-token", server_config(true)).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![
            CompletionInput::Message {
                role: "system".into(),
                content: "Answer from the passages.".into(),
            },
            CompletionInput::Message {
                role: "user".into(),
                content: "Which passage says so? 世界".into(),
            },
            CompletionInput::ToolCall {
                id: "call_1".into(),
                name: "search".into(),
                arguments: json!({"q": "rust"}),
            },
            CompletionInput::ToolResult {
                id: "call_1".into(),
                output: "Found Rust docs".into(),
            },
        ],
        tools: vec![lattice_core::application::ports::ToolDefinition {
            name: "search".into(),
            description: "Search".into(),
            parameters: json!({"type":"object"}),
        }],
        json_schema: Some(json!({"type":"object"})),
        reasoning_effort: Some("low".into()),
        sampling: Some(
            lattice_core::application::ports::llm_port::SamplingOverride::deterministic(),
        ),
        max_output_tokens: Some(512),
        want_logprobs: true,
        ..Default::default()
    });
    let fitted = Fitted::uncut(&remote, &request).in_slot(Some(2));
    assert_eq!(
        remote.send(&fitted, Progress::None).await.unwrap().text,
        "Answer"
    );
    let fitted = Fitted::uncut(&sidecar, &request).in_slot(Some(2));
    assert_eq!(
        sidecar.send(&fitted, Progress::None).await.unwrap().text,
        "Answer"
    );
    let sent = |requests: Vec<wiremock::Request>| -> Value {
        serde_json::from_slice(&requests[0].body).unwrap()
    };
    let remote_body = sent(remote_server.received_requests().await.unwrap());
    let sidecar_body = sent(sidecar_server.received_requests().await.unwrap());
    assert_eq!(remote_body, sidecar_body);
    assert_eq!(remote_body["id_slot"], 2);
    // An effort level is not a switch: the tool round still goes out with
    // thinking explicitly off.
    assert_eq!(
        remote_body["chat_template_kwargs"]["enable_thinking"],
        false
    );
    assert!(remote_body.get("reasoning_effort").is_none());
    assert_eq!(remote_body["max_tokens"], 512);
}

#[test]
fn a_model_without_a_tool_template_refuses_tool_traffic() {
    let config = ServerConfig {
        supports_tools: false,
        ..server_config(true)
    };
    let client = LlamaCppLlm::connect("http://127.0.0.1:9", "token", config).unwrap();
    let plain = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: "Hi".into(),
        }],
        ..Default::default()
    });
    assert!(body_of(&client, &plain).is_ok());
    let replayed_result = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::ToolResult {
            id: "call_1".into(),
            output: "Result".into(),
        }],
        ..Default::default()
    });
    assert!(matches!(
        body_of(&client, &replayed_result),
        Err(AppError::InvalidConfig(_))
    ));
    assert!(!client.supports_tool_calling());
}

#[test]
fn ownership_names_the_provider_and_keeps_a_remote_server_alive() {
    let remote = LlamaCppLlm::new(&settings("http://localhost:8080".into()), credential()).unwrap();
    assert_eq!(remote.provider_name(), "llamacpp");
    assert!(remote.is_alive());
    assert!(!remote.config.prefill_guard);
}

const PROGRESS_FRAME: &str = "data: {\"choices\":[{\"finish_reason\":null,\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null}}],\"prompt_progress\":{\"total\":4000,\"cache\":0,\"processed\":2048,\"time_ms\":1}}\n\n";

/// Frames delivered at virtual times, for driving the stream clocks on a
/// paused runtime.
fn scripted(
    frames: Vec<(u64, String)>,
) -> impl futures::Stream<Item = std::result::Result<Vec<u8>, std::io::Error>> + Unpin {
    Box::pin(futures::stream::unfold(
        frames.into_iter(),
        |mut frames| async move {
            let (delay, frame) = frames.next()?;
            tokio::time::sleep(Duration::from_secs(delay)).await;
            Some((Ok(frame.into_bytes()), frames))
        },
    ))
}

fn io_error(_: std::io::Error) -> AppError {
    AppError::Network("fixture stream failed".into())
}

async fn read(
    frames: Vec<(u64, String)>,
    first_frame: Option<Duration>,
) -> std::result::Result<CompletionResponse, retry::Failure> {
    retry::read_stream(
        scripted(frames),
        crate::features::llm::fitting::ResponseBudget::default(),
        retry::Patience {
            first_frame,
            stall: Duration::from_secs(30),
        },
        io_error,
        &|_| Ok(()),
        None,
        &mut false,
    )
    .await
    .map(|(response, _)| response)
}

/// Ninety seconds of prompt processing, reported every 45, then the answer.
fn slow_prefill() -> Vec<(u64, String)> {
    let answer = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Answer\"},\"finish_reason\":null}]}\n\n";
    let finish = "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    vec![
        (45, PROGRESS_FRAME.to_string()),
        (45, PROGRESS_FRAME.to_string()),
        (10, answer.to_string()),
        (1, finish.to_string()),
    ]
}

/// A flat first-token wait failed this turn; progress frames are liveness.
#[tokio::test(start_paused = true)]
async fn a_bundled_servers_prompt_progress_keeps_its_first_frame_wait_alive() {
    // "user" and "hi" are 2 estimated tokens; the template adds 8 for the
    // message and 16 for the answer.
    let allowance = retry::prefill_allowance(&RequestSize {
        prompt_tokens: 26,
        ..Default::default()
    });
    assert_eq!(
        allowance,
        retry::FIRST_FRAME_FLOOR + Duration::from_secs(1),
        "a short prompt gets the floor and the seconds of its few tokens"
    );
    let response = read(slow_prefill(), Some(allowance)).await.ok().unwrap();
    assert_eq!(response.text, "Answer");
}

/// Every request a bundled server sees went through its scheduler, so a
/// server that says nothing past the allowance has hung: the attempt fails
/// for good rather than queueing a retry behind it.
#[tokio::test(start_paused = true)]
async fn a_silent_bundled_server_fails_without_a_retry_but_a_remote_one_is_waited_for() {
    let answer = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Late\"},\"finish_reason\":\"stop\"}]}\n\n";
    let frames = vec![(70, answer.to_string())];
    let bundled = read(frames.clone(), Some(Duration::from_secs(60))).await;
    assert!(matches!(
        bundled,
        Err(retry::Failure::Permanent(AppError::ServiceNotAvailable(_)))
    ));
    let remote = read(frames, None).await.ok().unwrap();
    assert_eq!(remote.text, "Late");
}

/// Once the model is generating, silence is a stall, and a stall is retried.
#[tokio::test(start_paused = true)]
async fn silence_after_generation_starts_is_still_a_stall() {
    let answer = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"A\"},\"finish_reason\":null}]}\n\n";
    let frames = vec![(1, answer.to_string()), (45, answer.to_string())];
    let result = read(frames, Some(Duration::from_secs(60))).await;
    assert!(matches!(result, Err(retry::Failure::Retry(..))));
}

/// A long prompt with no progress frames gets one batch at the floor rate.
#[test]
fn a_long_prompt_gets_a_batch_of_prefill_on_top_of_the_floor() {
    // 40,004 characters are 10,001 estimated tokens, and the template adds 24.
    let long = RequestSize {
        prompt_tokens: 10_025,
        ..Default::default()
    };
    assert_eq!(
        retry::prefill_allowance(&long),
        retry::FIRST_FRAME_FLOOR
            + Duration::from_secs(
                (retry::PREFILL_BATCH_TOKENS / retry::PREFILL_FLOOR_TOKENS_PER_SEC) as u64
            )
    );
}

/// A server failure the server reports in its HTTP status, with its words.
fn server_failure(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .insert_header("Retry-After", "0")
        .set_body_json(json!({"error":{"code":status,"type":"server_error","message":message}}))
}

/// The loop seen in production: a request the server fails the same way twice
/// is not sent a third time, and the error says what the server said and how
/// large the request was against the configured window.
#[tokio::test]
async fn the_same_server_failure_twice_is_one_rejection_and_no_third_attempt() {
    let server = sequence_server(vec![
        server_failure(500, "Context size has been exceeded."),
        server_failure(500, "Context size has been exceeded."),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let retries = std::sync::Mutex::new(Vec::new());
    let error = client
        .complete_with_retry_progress(
            &legacy::completion(legacy::Completion {
                no_time_limit: true,
                ..Default::default()
            }),
            &|_| Ok(()),
            &|attempt| {
                retries.lock().unwrap().push(attempt);
                Ok(())
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            AppError::PromptExceedsWindow {
                counted_exactly: false,
                ..
            }
        ),
        "{error}"
    );
    let told = error.to_string();
    for expected in [
        "llama.cpp rejected this request twice: (500 server_error) the server exhausted its context capacity.",
        "configured context window is 131072",
        "lower the context window in Settings to match the server",
    ] {
        assert!(told.contains(expected), "{told}");
    }
    assert_eq!(
        *retries.lock().unwrap(),
        vec![2],
        "retried once, then stopped"
    );
    let requests = server.received_requests().await.unwrap();
    let retried: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(retried["cache_prompt"], false);
}

/// Outages and failures of another kind are not a verdict on the request:
/// they are retried as before.
#[tokio::test]
async fn outages_and_failures_of_another_kind_are_still_retried() {
    let server = sequence_server(vec![
        ResponseTemplate::new(503).insert_header("Retry-After", "0"),
        ResponseTemplate::new(503).insert_header("Retry-After", "0"),
        server_failure(500, "slot 0 failed"),
        ResponseTemplate::new(500).set_body_json(
            json!({"error":{"code":500,"type":"unavailable_error","message":"slot 0 failed"}}),
        ),
        sse_response(json!({"content":"Recovered"})),
    ])
    .await;
    let response = LlamaCppLlm::new(&settings(server.uri()), credential())
        .unwrap()
        .complete(&legacy::completion(legacy::Completion {
            no_time_limit: true,
            ..Default::default()
        }))
        .await
        .unwrap();
    assert_eq!(response.text, "Recovered");
}

/// A server whose words carry a changing token, a request id or a slot, still
/// fails the same way: its status and error type are what repeat.
#[tokio::test]
async fn a_failure_whose_words_change_each_time_is_still_the_same_failure() {
    let server = sequence_server(vec![
        server_failure(500, "slot 0 failed, request 7f3a"),
        server_failure(500, "slot 1 failed, request 9c21"),
    ])
    .await;
    let error = LlamaCppLlm::new(&settings(server.uri()), credential())
        .unwrap()
        .complete(&legacy::completion(legacy::Completion {
            no_time_limit: true,
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::ModelRejected(_)), "{error}");
    assert!(
        error.to_string().contains("rejected this request twice"),
        "{error}"
    );
}

/// The server's words reach the error; the prompt they quote back does not.
#[tokio::test]
async fn a_rejection_shows_the_servers_words_but_never_the_prompt_they_quote() {
    let private = "my private medical history must never appear in an error message";
    let quoted = format!("could not decode: {private}");
    let server = sequence_server(vec![
        server_failure(500, &quoted),
        server_failure(500, &quoted),
    ])
    .await;
    let error = LlamaCppLlm::new(&settings(server.uri()), credential())
        .unwrap()
        .complete(&legacy::completion(legacy::Completion {
            input: vec![CompletionInput::Message {
                role: "user".into(),
                content: private.into(),
            }],
            no_time_limit: true,
            ..Default::default()
        }))
        .await
        .unwrap_err();
    let told = error.to_string();
    assert!(
        told.contains("(500 server_error) could not decode: […]"),
        "{told}"
    );
    assert!(!told.contains("medical history"), "{told}");
    assert!(
        told.contains("same request would fail the same way again"),
        "{told}"
    );
}

/// A request whose prompt alone fills the configured window is refused with
/// its numbers and never reaches the server.
#[tokio::test]
async fn a_request_the_configured_window_cannot_hold_is_never_sent() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse_response(json!({"content":"never"})))
        .expect(0)
        .mount(&server)
        .await;
    let settings = LLMSettingsDto {
        context_window: 4_096,
        ..settings(server.uri())
    };
    let error = LlamaCppLlm::new(&settings, credential())
        .unwrap()
        .schedule(&SchedulerRegistry::default())
        .await
        .complete(&legacy::completion(legacy::Completion {
            input: vec![CompletionInput::Message {
                role: "user".into(),
                content: "word ".repeat(4_000),
            }],
            max_output_tokens: Some(1_024),
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            AppError::PromptExceedsWindow {
                prompt_tokens: 5_025,
                window: 4_096,
                counted_exactly: false,
                ..
            }
        ),
        "{error}"
    );
    let told = error.to_string();
    for expected in [
        "prompt is 5025 tokens (estimated), which leaves no room for an answer",
        "configured context window is 4096",
        "It was not sent",
    ] {
        assert!(told.contains(expected), "{told}");
    }
}

/// The lesson check seen in production: the caller sized its answer to the
/// room its own count of the prompt left, this client counts the prompt 26
/// tokens higher (two, and 24 of framing), and the request goes out with the
/// answer that much shorter instead of being refused.
#[tokio::test]
async fn an_answer_larger_than_the_room_left_is_cut_to_fit_not_refused() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse_response(json!({"content":"ok"})))
        .expect(1)
        .mount(&server)
        .await;
    let settings = LLMSettingsDto {
        context_window: 4_096,
        ..settings(server.uri())
    };
    // "user" and 11 996 characters: 3 000 tokens by the estimate and 24 of
    // framing, 1 072 left.
    LlamaCppLlm::new(&settings, credential())
        .unwrap()
        .schedule(&SchedulerRegistry::default())
        .await
        .complete(&legacy::completion(legacy::Completion {
            input: vec![CompletionInput::Message {
                role: "user".into(),
                content: "x".repeat(11_996),
            }],
            max_output_tokens: Some(1_098),
            ..Default::default()
        }))
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    let sent = requests
        .iter()
        .find(|request| request.url.path() == "/v1/chat/completions")
        .unwrap();
    let body: Value = serde_json::from_slice(&sent.body).unwrap();
    assert_eq!(body["max_tokens"], json!(1_072));
}

#[test]
fn unmatched_think_close_drops_trailing_duplicate_without_touching_explicit_think_blocks() {
    let mut decoder = streaming::Decoder::for_completion();
    let mut streamed = String::new();
    for frame in [
        json!({"choices":[{"delta":{"content":"The stopcock is under the sink [s1].\n"}}]}),
        json!({"choices":[{"delta":{"content":"</th"}}]}),
        json!({"choices":[{"delta":{"content":"ink>"}}]}),
        json!({"choices":[{"delta":{"content":"\n\nThe stopcock is under the sink [s1]."}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":12,"completion_tokens":20}}),
    ] {
        for piece in decoder
            .push(format!("data: {frame}\n\n").as_bytes())
            .unwrap()
        {
            streamed.push_str(&piece);
        }
    }
    for piece in decoder.push(b"data: [DONE]\n\n").unwrap() {
        streamed.push_str(&piece);
    }
    assert!(!streamed.contains("</think>"), "{streamed}");
    assert_eq!(streamed, "The stopcock is under the sink [s1].\n");
    let response = decoder.into_response().unwrap();
    assert_eq!(response.text, "The stopcock is under the sink [s1].");
    assert_eq!(
        assistant(&response)["content"],
        json!("The stopcock is under the sink [s1].")
    );

    let non_stream = parse_completion(json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "The stopcock is under the sink [s1].\n</think>\n\nThe stopcock is under the sink [s1]."
            },
            "finish_reason": "stop"
        }]
    }))
    .unwrap();
    assert_eq!(non_stream.text, "The stopcock is under the sink [s1].");
    assert_eq!(
        assistant(&non_stream)["content"],
        json!("The stopcock is under the sink [s1].")
    );

    let leading = parse_completion(json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "</think>\n\nClean answer [s2]."
            },
            "finish_reason": "stop"
        }]
    }))
    .unwrap();
    assert_eq!(leading.text, "Clean answer [s2].");

    let explicit = parse_completion(json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "<think>\ninternal reasoning\n</think>\n\nPublic answer."
            },
            "finish_reason": "stop"
        }]
    }))
    .unwrap();
    assert_eq!(
        explicit.text,
        "<think>\ninternal reasoning\n</think>\n\nPublic answer."
    );

    let mut angle_decoder = streaming::Decoder::for_completion();
    let mut angle_streamed = String::new();
    for ch in "2 < 3 and <code>x <".bytes() {
        let piece_str = std::str::from_utf8(std::slice::from_ref(&ch)).unwrap();
        let ev = json!({"choices":[{"delta":{"content":piece_str}}]});
        for piece in angle_decoder
            .push(format!("data: {ev}\n\n").as_bytes())
            .unwrap()
        {
            angle_streamed.push_str(&piece);
        }
    }
    let fin = json!({"choices":[{"delta":{},"finish_reason":"stop"}]});
    for piece in angle_decoder
        .push(format!("data: {fin}\n\ndata: [DONE]\n\n").as_bytes())
        .unwrap()
    {
        angle_streamed.push_str(&piece);
    }
    assert_eq!(angle_streamed, "2 < 3 and <code>x <");
    assert_eq!(
        angle_decoder.into_response().unwrap().text,
        "2 < 3 and <code>x <"
    );
}

fn decode_stream_chunks(chunks: &[&str], finish_reason: &str) -> (String, String) {
    let mut decoder = streaming::Decoder::for_completion();
    let mut streamed = String::new();
    for chunk in chunks {
        let ev = json!({"choices":[{"delta":{"content":chunk}}]});
        for piece in decoder.push(format!("data: {ev}\n\n").as_bytes()).unwrap() {
            streamed.push_str(&piece);
        }
    }
    let fin = json!({"choices":[{"delta":{},"finish_reason":finish_reason}]});
    for piece in decoder
        .push(format!("data: {fin}\n\ndata: [DONE]\n\n").as_bytes())
        .unwrap()
    {
        streamed.push_str(&piece);
    }
    let final_text = decoder.into_response().unwrap().text;
    (streamed, final_text)
}

fn parse_non_stream_text(content: &str) -> String {
    parse_completion(json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": content
            },
            "finish_reason": "stop"
        }]
    }))
    .unwrap()
    .text
}

#[test]
fn unmatched_think_close_preserves_prose_code_and_json_mentions() {
    let cases = [
        (
            "prose",
            vec![
                "The model emits ",
                "</th",
                "ink>",
                " to finish hidden reasoning.",
            ],
        ),
        (
            "markdown_fence",
            vec!["```xml\n", "</think>", "\n```\nUse that closing tag."],
        ),
        (
            "memory_json",
            vec![
                "{\"memories\":[{\"text\":\"Discussed ",
                "</think>",
                " tag handling\"}]}",
            ],
        ),
        (
            "trailing_inline",
            vec!["The closing marker is ", "</think>"],
        ),
    ];

    for (label, chunks) in cases {
        let full = chunks.concat();
        let (streamed, stream_text) = decode_stream_chunks(&chunks, "stop");
        assert_eq!(streamed, full, "{label}: streamed");
        assert_eq!(stream_text, full, "{label}: stream response");
        assert_eq!(parse_non_stream_text(&full), full, "{label}: non-stream");
    }
}

#[test]
fn unmatched_think_close_preserves_leaked_reasoning_followed_by_real_answer() {
    let leaked_chunks = [
        "Let me check section 4 carefully.\n",
        "</th",
        "ink>\n",
        "The stopcock is under the sink [s1].",
    ];
    let full = leaked_chunks.concat();
    let (streamed, stream_text) = decode_stream_chunks(&leaked_chunks, "stop");
    assert_eq!(streamed, full);
    assert_eq!(stream_text, full);
    assert_eq!(parse_non_stream_text(&full), full);

    let overlapping_chunks = [
        "First check the manual\n",
        "</think>\n",
        "First check the manual carefully, then turn clockwise [s1].",
    ];
    let overlapping_full = overlapping_chunks.concat();
    let (streamed_overlap, overlap_text) = decode_stream_chunks(&overlapping_chunks, "stop");
    assert_eq!(streamed_overlap, overlapping_full);
    assert_eq!(overlap_text, overlapping_full);
    assert_eq!(parse_non_stream_text(&overlapping_full), overlapping_full);
}

#[test]
fn unmatched_think_close_handles_mid_content_think_blocks_and_confirmed_replays() {
    let mid_chunks = [
        "Intro line.\n",
        "<thi",
        "nk>\nscratchpad\n",
        "</th",
        "ink>\nFinal answer.",
    ];
    let mid_full = mid_chunks.concat();
    let (streamed_mid, mid_text) = decode_stream_chunks(&mid_chunks, "stop");
    assert_eq!(streamed_mid, mid_full);
    assert_eq!(mid_text, mid_full);
    assert_eq!(parse_non_stream_text(&mid_full), mid_full);

    let leading_chunks = [
        "</th",
        "ink>\n",
        "<think>\nreasoning\n</think>\n\nPublic answer.",
    ];
    let (streamed_leading, leading_text) = decode_stream_chunks(&leading_chunks, "stop");
    assert_eq!(
        streamed_leading,
        "<think>\nreasoning\n</think>\n\nPublic answer."
    );
    assert_eq!(
        leading_text,
        "<think>\nreasoning\n</think>\n\nPublic answer."
    );
    assert_eq!(
        parse_non_stream_text(&leading_chunks.concat()),
        "<think>\nreasoning\n</think>\n\nPublic answer."
    );

    let think_then_replay = [
        "<think>\nreasoning\n</think>\n",
        "The answer [s1].\n",
        "</think>\n\nThe answer [s1].",
    ];
    let (streamed_tr, tr_text) = decode_stream_chunks(&think_then_replay, "stop");
    assert_eq!(
        streamed_tr,
        "<think>\nreasoning\n</think>\nThe answer [s1].\n"
    );
    assert_eq!(tr_text, "<think>\nreasoning\n</think>\nThe answer [s1].");
    assert_eq!(
        parse_non_stream_text(&think_then_replay.concat()),
        "<think>\nreasoning\n</think>\nThe answer [s1]."
    );

    let prose_then_replay = [
        "Explain </think> safely.\n",
        "</think>\n\nExplain </think> safely.",
    ];
    let (streamed_pr, pr_text) = decode_stream_chunks(&prose_then_replay, "stop");
    assert_eq!(streamed_pr, "Explain </think> safely.\n");
    assert_eq!(pr_text, "Explain </think> safely.");
    assert_eq!(
        parse_non_stream_text(&prose_then_replay.concat()),
        "Explain </think> safely."
    );

    let truncated_replay = [
        "The stopcock is under the sink [s1]. Turn clockwise to shut off.\n",
        "</think>\n\nThe stopcock is under the sink",
    ];
    let (streamed_len, len_text) = decode_stream_chunks(&truncated_replay, "length");
    assert_eq!(
        streamed_len,
        "The stopcock is under the sink [s1]. Turn clockwise to shut off.\n"
    );
    assert_eq!(
        len_text,
        "The stopcock is under the sink [s1]. Turn clockwise to shut off."
    );
    assert_eq!(
        parse_non_stream_text(&truncated_replay.concat()),
        "The stopcock is under the sink [s1]. Turn clockwise to shut off."
    );
}

#[test]
fn tool_calls_past_128_and_high_tool_indices_are_preserved() {
    let count = 135usize;
    let raw_calls: Vec<Value> = (0..count)
        .map(|index| {
            json!({
                "id": format!("call_{index}"),
                "type": "function",
                "function": {"name": "lookup", "arguments": format!("{{\"i\":{index}}}")}
            })
        })
        .collect();
    let parsed = parse_completion(json!({
        "choices": [{
            "message": {"role": "assistant", "content": "", "tool_calls": raw_calls},
            "finish_reason": "tool_calls"
        }]
    }))
    .unwrap();
    assert_eq!(parsed.tool_calls.len(), count);

    let mut decoder = streaming::Decoder::for_completion();
    let event = json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 200,
                    "id": "call_200",
                    "type": "function",
                    "function": {"name": "lookup", "arguments": "{\"i\":200}"}
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });
    decoder
        .push(format!("data: {event}\n\ndata: [DONE]\n\n").as_bytes())
        .unwrap();
    let streamed = decoder.into_response().unwrap();
    assert_eq!(streamed.tool_calls.len(), 1);
    assert!(matches!(
        &streamed.tool_calls[0],
        CompletionInput::ToolCall { id, name, arguments }
            if id == "call_200" && name == "lookup" && *arguments == json!({"i": 200})
    ));
}

#[test]
fn long_unique_stream_does_not_trigger_repetition_detector() {
    let mut decoder = streaming::Decoder::for_completion();
    for i in 0..120 {
        let sentence = format!(
            "Section {i} explains clinical observation #{i} with distinct terminology code C{:04} and measurement {}. ",
            i * 37,
            i * 13 + 7
        );
        let event = json!({"choices":[{"delta":{"content":sentence},"finish_reason":null}]});
        decoder
            .push(format!("data: {event}\n\n").as_bytes())
            .unwrap();
    }
    decoder
        .push(
            b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    assert!(!decoder.repetition_loop());
    assert!(decoder.into_response().unwrap().text.len() > 10_000);
}

#[test]
fn structured_json_reusing_shared_source_quotes_does_not_trigger_repetition_detector() {
    let shared_quote = "The US Core Implementation Guide is based on FHIR Version R4 and defines the minimum set of constraints on the FHIR resources to create the US Core Profiles and RESTful interactions.";
    let mut decoder = streaming::Decoder::for_completion();
    decoder
        .push(b"data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"answers\\\":[\"},\"finish_reason\":null}]}\n\n")
        .unwrap();
    for i in 1..=20 {
        let comma = if i > 1 { "," } else { "" };
        let entry = format!(
            "{comma}{{\"finding\":\"f{i}\",\"part\":\"/blocks/{}\",\"sentence\":\"Distinct lesson statement #{i} covering interoperability contract clause {}\",\"sourceIndex\":0,\"quote\":\"{shared_quote}\"}}",
            i % 10,
            i * 17
        );
        let event = json!({"choices":[{"delta":{"content":entry},"finish_reason":null}]});
        decoder
            .push(format!("data: {event}\n\n").as_bytes())
            .unwrap();
    }
    decoder
        .push(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"]}\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        )
        .unwrap();
    assert!(!decoder.repetition_loop());
    let response = decoder.into_response().unwrap();
    assert!(response.text.contains("\"finding\":\"f20\""));
}

#[test]
fn perturbed_repetition_loop_is_caught_by_shingle_detector() {
    let mut decoder = streaming::Decoder::for_completion();
    let mut tripped = false;
    for i in 0..200 {
        let sentence = format!(
            "Wait, let me check section 8 and verify whether the patient identifier constraint requires a system and value pair variant_{i} before deciding if this contradicts section 1. "
        );
        let event = json!({"choices":[{"delta":{"content":sentence},"finish_reason":null}]});
        if decoder
            .push(format!("data: {event}\n\n").as_bytes())
            .is_err()
        {
            tripped = true;
            break;
        }
    }
    assert!(tripped);
    assert!(decoder.repetition_loop());
}

#[tokio::test]
async fn repetition_loop_in_stream_aborts_and_retries_with_loop_breaking_dry() {
    let repeated = "Wait, let me check Sentence 8 again. Reason: The inventory statement omits the explicit qualifier 'not just at design time'. ".repeat(60);
    let server = sequence_server(vec![
        ResponseTemplate::new(200)
            .set_body_string(stream_reply(json!({"content": repeated}), "stop")),
        ResponseTemplate::new(200)
            .set_body_string(stream_reply(json!({"content": "{\"ok\":true}"}), "stop")),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: "Check coverage".into(),
        }],
        ..Default::default()
    });
    let response = client.complete(&request).await.unwrap();
    assert_eq!(response.text, "{\"ok\":true}");

    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 2);
    let first: Value = serde_json::from_slice(&received[0].body).unwrap();
    let second: Value = serde_json::from_slice(&received[1].body).unwrap();
    assert!(first.get("dry_multiplier").is_none());
    assert_eq!(second["repeat_last_n"], json!(512));
    assert_eq!(second["frequency_penalty"], json!(0.15));
    assert_eq!(second["dry_multiplier"], json!(0.6));
    assert_eq!(second["dry_allowed_length"], json!(10));
    assert_eq!(second["dry_penalty_last_n"], json!(2048));
}

#[tokio::test]
async fn structured_output_invalid_json_relaxes_greedy_sampling_on_retry() {
    let error_event = format!(
        "data: {}\n\n",
        json!({
            "error": {
                "type": "structured_output_failed",
                "message": "model did not return valid JSON: Expecting property name enclosed in double quotes"
            }
        })
    );
    let server = sequence_server(vec![
        ResponseTemplate::new(200).set_body_string(error_event),
        ResponseTemplate::new(200)
            .set_body_string(stream_reply(json!({"content": "{\"ok\":true}"}), "stop")),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: "Verify claim".into(),
        }],
        sampling: Some(
            lattice_core::application::ports::llm_port::SamplingOverride::deterministic(),
        ),
        json_schema: Some(json!({
            "type": "object",
            "properties": {"ok": {"type": "boolean"}},
            "required": ["ok"]
        })),
        ..Default::default()
    });
    let response = client.complete(&request).await.unwrap();
    assert_eq!(response.text, "{\"ok\":true}");

    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 2);
    let first: Value = serde_json::from_slice(&received[0].body).unwrap();
    let second: Value = serde_json::from_slice(&received[1].body).unwrap();
    assert_eq!(first["temperature"], json!(0.0));
    assert_eq!(first["top_k"], json!(1));
    assert_eq!(second["temperature"], json!(0.2));
    assert_eq!(second["top_k"], json!(20));
    assert_eq!(second["cache_prompt"], json!(false));
    assert!(second.get("dry_multiplier").is_none());
    assert!(second.get("frequency_penalty").is_none());
    assert!(second.get("repeat_last_n").is_none());
    assert!(second.get("response_format").is_some());
}

#[tokio::test]
async fn repeated_structured_output_failure_drops_response_format_with_schema_prompt() {
    let error_event = format!(
        "data: {}\n\n",
        json!({
            "error": {
                "type": "structured_output_failed",
                "message": "model did not return valid JSON: Expecting value: line 1 column 122"
            }
        })
    );
    let server = sequence_server(vec![
        ResponseTemplate::new(200).set_body_string(error_event.clone()),
        ResponseTemplate::new(200).set_body_string(error_event),
        ResponseTemplate::new(200)
            .set_body_string(stream_reply(json!({"content": "{\"ok\":true}"}), "stop")),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![
            CompletionInput::Message {
                role: "system".into(),
                content: "Review the lesson carefully.".into(),
            },
            CompletionInput::Message {
                role: "user".into(),
                content: "Check quality".into(),
            },
        ],
        sampling: Some(
            lattice_core::application::ports::llm_port::SamplingOverride::deterministic(),
        ),
        json_schema: Some(json!({
            "type": "object",
            "properties": {"ok": {"type": "boolean"}},
            "required": ["ok"]
        })),
        ..Default::default()
    });
    let response = client.complete(&request).await.unwrap();
    assert_eq!(response.text, "{\"ok\":true}");

    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 3);
    let first: Value = serde_json::from_slice(&received[0].body).unwrap();
    let second: Value = serde_json::from_slice(&received[1].body).unwrap();
    let third: Value = serde_json::from_slice(&received[2].body).unwrap();
    assert!(first.get("response_format").is_some());
    assert!(second.get("response_format").is_some());
    assert_eq!(second["cache_prompt"], json!(false));
    assert!(second.get("dry_multiplier").is_none());
    assert!(second.get("frequency_penalty").is_none());
    assert!(third.get("response_format").is_none());
    assert_eq!(third["cache_prompt"], json!(false));
    assert!(third.get("dry_multiplier").is_none());
    assert!(third.get("frequency_penalty").is_none());
    let system_prompt = third["messages"][0]["content"].as_str().unwrap();
    assert_eq!(system_prompt, "Review the lesson carefully.");
    let user_prompt = third["messages"][1]["content"].as_str().unwrap();
    assert!(user_prompt.contains("Check quality"));
    assert!(user_prompt.contains("\"required\":[\"ok\"]"));
}

#[tokio::test]
async fn post_hoc_schema_validation_failure_drops_response_format_on_first_retry_even_when_greedy()
{
    let error_event = format!(
        "data: {}\n\n",
        json!({
            "error": {
                "type": "structured_output_failed",
                "message": "model output failed the JSON Schema at /: property 'ok' is required"
            }
        })
    );
    let server = sequence_server(vec![
        ResponseTemplate::new(200).set_body_string(error_event),
        ResponseTemplate::new(200)
            .set_body_string(stream_reply(json!({"content": "{\"ok\":true}"}), "stop")),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![
            CompletionInput::Message {
                role: "system".into(),
                content: "Review the lesson carefully.".into(),
            },
            CompletionInput::Message {
                role: "user".into(),
                content: "Check quality".into(),
            },
        ],
        sampling: Some(
            lattice_core::application::ports::llm_port::SamplingOverride::deterministic(),
        ),
        json_schema: Some(json!({
            "type": "object",
            "properties": {"ok": {"type": "boolean"}},
            "required": ["ok"]
        })),
        ..Default::default()
    });
    let response = client.complete(&request).await.unwrap();
    assert_eq!(response.text, "{\"ok\":true}");

    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 2);
    let first: Value = serde_json::from_slice(&received[0].body).unwrap();
    let second: Value = serde_json::from_slice(&received[1].body).unwrap();
    assert!(first.get("response_format").is_some());
    assert!(second.get("response_format").is_none());
    assert_ne!(second.get("cache_prompt"), Some(&json!(false)));
    assert_eq!(
        second["messages"][0]["content"],
        json!("Review the lesson carefully.")
    );
    let user_prompt = second["messages"][1]["content"].as_str().unwrap();
    assert!(user_prompt.contains("Check quality"));
    assert!(user_prompt.contains("\"required\":[\"ok\"]"));
}

#[tokio::test]
async fn non_greedy_structured_output_failure_drops_response_format_on_first_retry() {
    let error_event = format!(
        "data: {}\n\n",
        json!({
            "error": {
                "type": "structured_output_failed",
                "message": "model did not return valid JSON: Expecting value: line 1 column 122"
            }
        })
    );
    let server = sequence_server(vec![
        ResponseTemplate::new(200).set_body_string(error_event),
        ResponseTemplate::new(200)
            .set_body_string(stream_reply(json!({"content": "{\"ok\":true}"}), "stop")),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![
            CompletionInput::Message {
                role: "system".into(),
                content: "Author a lesson.".into(),
            },
            CompletionInput::Message {
                role: "user".into(),
                content: "Write module".into(),
            },
        ],
        json_schema: Some(json!({
            "type": "object",
            "properties": {"ok": {"type": "boolean"}},
            "required": ["ok"]
        })),
        ..Default::default()
    });
    let response = client.complete(&request).await.unwrap();
    assert_eq!(response.text, "{\"ok\":true}");

    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 2);
    let second: Value = serde_json::from_slice(&received[1].body).unwrap();
    assert!(second.get("response_format").is_none());
    assert_ne!(second.get("cache_prompt"), Some(&json!(false)));
    assert!(second["messages"][1]["content"]
        .as_str()
        .unwrap()
        .contains("\"required\":[\"ok\"]"));
}

#[test]
fn pure_whitespace_runaway_triggers_repetition_detector_while_normal_indentation_does_not() {
    let normal_json = format!(
        "{{\"items\":[\n{}\n]}}",
        (0..60)
            .map(|i| format!(
                "    {{\"id\": \"item-{i}\", \"text\": \"Distinct sentence #{i} explaining workflow step {}.\"}}",
                i * 19 + 3
            ))
            .collect::<Vec<_>>()
            .join(",\n")
    );
    assert!(!repetition::has_repetition_loop(&normal_json));

    let runaway = format!(
        "{}{}",
        "Distinct preamble text explaining FHIR Patient identity. ".repeat(60),
        " \n\t ".repeat(600)
    );
    assert!(repetition::has_repetition_loop(&runaway));
}

#[tokio::test]
async fn multi_slot_logprobs_rejection_retries_without_logprobs_and_remembers() {
    let server = sequence_server(vec![
        ResponseTemplate::new(400).set_body_json(json!({
            "error": {
                "type": "invalid_request_error",
                "message": "logprobs is available with \"parallel\" (batch slots) only for max_tokens 1; run the server without \"--parallel\" for longer replies"
            }
        })),
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"supported\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            ),
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"contradicted\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            ),
    ])
    .await;

    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: "Check claim".into(),
        }],
        max_output_tokens: Some(4096),
        want_logprobs: true,
        no_time_limit: true,
        ..Default::default()
    });

    let first = client.complete(&request).await.unwrap();
    assert_eq!(first.text, "supported");
    assert!(first.first_token_logprobs.is_none());

    let second = client.complete(&request).await.unwrap();
    assert_eq!(second.text, "contradicted");

    let received = server.received_requests().await.unwrap();
    assert_eq!(
        received.len(),
        3,
        "second call should omit logprobs upfront"
    );
    let attempt1: Value = serde_json::from_slice(&received[0].body).unwrap();
    let attempt2: Value = serde_json::from_slice(&received[1].body).unwrap();
    let second_call: Value = serde_json::from_slice(&received[2].body).unwrap();
    assert_eq!(attempt1["logprobs"], json!(true));
    assert!(attempt1.get("top_logprobs").is_some());
    assert!(attempt2.get("logprobs").is_none());
    assert!(attempt2.get("top_logprobs").is_none());
    assert!(second_call.get("logprobs").is_none());
    assert!(second_call.get("top_logprobs").is_none());
}

fn sse_reply(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!(
            "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{text}\"}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"
        ))
}

fn logprobs_request(max_output_tokens: u32) -> CompletionRequest {
    legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: "Check claim".into(),
        }],
        max_output_tokens: Some(max_output_tokens),
        want_logprobs: true,
        no_time_limit: true,
        ..Default::default()
    })
}

fn refusal(message: &str) -> ResponseTemplate {
    ResponseTemplate::new(400).set_body_json(json!({
        "error": {"type": "invalid_request_error", "message": message}
    }))
}

#[tokio::test]
async fn multi_slot_refusal_arms_the_state_and_tools_stream_refusal_does_not() {
    let server = sequence_server(vec![
        refusal("logprobs is not supported with tools + stream"),
        sse_reply("supported"),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    let reply = client.complete(&logprobs_request(4096)).await.unwrap();
    assert_eq!(reply.text, "supported");
    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 2);
    let retried: Value = serde_json::from_slice(&received[1].body).unwrap();
    assert!(retried.get("logprobs").is_none());
    assert!(
        client
            .multi_token_logprobs_refusal
            .allows(std::time::Instant::now()),
        "a tools + stream refusal must not arm the multi-token state"
    );

    let server = sequence_server(vec![
        refusal(
            "logprobs is available with \"parallel\" (batch slots) only for max_tokens 1; run the server without \"--parallel\" for longer replies",
        ),
        sse_reply("supported"),
        sse_reply("one"),
        sse_reply("two"),
    ])
    .await;
    let client = LlamaCppLlm::new(&settings(server.uri()), credential()).unwrap();
    client.complete(&logprobs_request(4096)).await.unwrap();
    let now = std::time::Instant::now();
    assert!(!client.multi_token_logprobs_refusal.allows(now));

    // The armed state spares multi-token requests, never `max_tokens == 1`.
    client.complete(&logprobs_request(4096)).await.unwrap();
    client.complete(&logprobs_request(1)).await.unwrap();
    let received = server.received_requests().await.unwrap();
    let multi: Value = serde_json::from_slice(&received[2].body).unwrap();
    let single: Value = serde_json::from_slice(&received[3].body).unwrap();
    assert!(multi.get("logprobs").is_none());
    assert_eq!(single["logprobs"], json!(true));
}

#[test]
fn the_refusal_lapses_after_its_interval_and_a_fresh_refusal_rearms_it() {
    use super::logprobs_refusal::{still_refused, MultiTokenLogprobsRefusal, REFUSAL_MEMORY};
    let start = std::time::Instant::now();
    assert!(!still_refused(None, start));
    assert!(still_refused(Some(start), start));
    assert!(still_refused(
        Some(start),
        start + REFUSAL_MEMORY - Duration::from_secs(1)
    ));
    assert!(!still_refused(Some(start), start + REFUSAL_MEMORY));

    let state = MultiTokenLogprobsRefusal::default();
    assert!(state.allows(start));
    state.arm(start);
    assert!(!state.allows(start + Duration::from_secs(60)));
    let later = start + REFUSAL_MEMORY + Duration::from_secs(1);
    assert!(state.allows(later), "lapsed state asks again");
    state.arm(later);
    assert!(!state.allows(later + Duration::from_secs(1)));
}
