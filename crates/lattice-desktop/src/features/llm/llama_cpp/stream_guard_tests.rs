use super::*;
use crate::features::llm::fitting::ResponseBudget;
use wiremock::{
    matchers::{method, path},
    Mock, MockServer, ResponseTemplate,
};

#[test]
fn stream_rejects_oversized_single_event_without_newline_above_output_budget() {
    let budget = ResponseBudget::for_tokens(16);
    let mut decoder = streaming::Decoder::with_budget(budget);
    let oversized = vec![b'x'; budget.max_event_bytes + 1];
    let error = decoder.push(&oversized).unwrap_err();
    assert!(matches!(error, AppError::AnswerOverBudget(_)), "{error:?}");
    assert!(error.to_string().contains("output budget"), "{error}");
}

#[test]
fn stream_rejects_total_bytes_exceeding_output_budget() {
    let budget = ResponseBudget::for_tokens(8);
    let mut decoder = streaming::Decoder::with_budget(budget);
    // Repeated valid SSE comment/keepalive lines with no token content still hit
    // the wire-byte budget so a stalled/infinite metadata stream cannot OOM.
    let chunk = format!(": {}\n", "a".repeat(256)).into_bytes();
    let mut rejected = None;
    for _ in 0..=(budget.max_stream_bytes / chunk.len() + 2) {
        if let Err(error) = decoder.push(&chunk) {
            rejected = Some(error);
            break;
        }
    }
    let error = rejected.expect("stream exceeding byte budget must fail");
    assert!(matches!(error, AppError::AnswerOverBudget(_)), "{error:?}");
    assert!(error.to_string().contains("output budget"), "{error}");
}

#[test]
fn stream_enforces_token_event_budget_while_allowing_within_budget_and_progress_frames() {
    let budget = ResponseBudget::for_tokens(4);
    let mut ok_decoder = streaming::Decoder::with_budget(budget);
    // Non-token prompt-progress frames do not consume token event budget.
    for _ in 0..10 {
        ok_decoder
            .push(b"data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":null}}],\"prompt_progress\":{\"processed\":1}}\n\n")
            .unwrap();
    }
    // Exactly 4 token events (2 reasoning + 2 content) stay within budget.
    for frame in [
        json!({"choices":[{"delta":{"reasoning_content":"r1"}}]}),
        json!({"choices":[{"delta":{"reasoning_content":"r2"}}]}),
        json!({"choices":[{"delta":{"content":"c1"}}]}),
        json!({"choices":[{"delta":{"content":"c2"},"finish_reason":"stop"}]}),
    ] {
        ok_decoder
            .push(format!("data: {frame}\n\n").as_bytes())
            .unwrap();
    }
    ok_decoder.push(b"data: [DONE]\n\n").unwrap();
    assert_eq!(ok_decoder.into_response().unwrap().text, "c1c2");

    // A 5th token-bearing event exceeds the 4-token budget.
    let mut over_decoder = streaming::Decoder::with_budget(budget);
    for i in 0..4 {
        let frame = json!({"choices":[{"delta":{"content":format!("t{i}")}}]});
        over_decoder
            .push(format!("data: {frame}\n\n").as_bytes())
            .unwrap();
    }
    let fifth = json!({"choices":[{"delta":{"content":"t4"}}]});
    let error = over_decoder
        .push(format!("data: {fifth}\n\n").as_bytes())
        .unwrap_err();
    assert!(matches!(error, AppError::AnswerOverBudget(_)), "{error:?}");
    assert!(error.to_string().contains("token event"), "{error}");
}

#[test]
fn tool_calls_beyond_output_budget_are_rejected_in_stream_and_whole_response() {
    // 16 tokens -> max_tool_calls = 4.
    let budget = ResponseBudget::for_tokens(16);
    let mut decoder = streaming::Decoder::with_budget(budget);
    for idx in 0..4 {
        let frame = json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": idx,
                        "id": format!("call_{idx}"),
                        "type": "function",
                        "function": {"name": "lookup", "arguments": "{}"}
                    }]
                }
            }]
        });
        decoder
            .push(format!("data: {frame}\n\n").as_bytes())
            .unwrap();
    }
    let fifth = json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 4,
                    "id": "call_4",
                    "type": "function",
                    "function": {"name": "lookup", "arguments": "{}"}
                }]
            }
        }]
    });
    let stream_err = decoder
        .push(format!("data: {fifth}\n\n").as_bytes())
        .unwrap_err();
    assert!(
        matches!(stream_err, AppError::AnswerOverBudget(_)),
        "{stream_err:?}"
    );
    assert!(
        stream_err.to_string().contains("tool call count"),
        "{stream_err}"
    );

    let raw_calls: Vec<Value> = (0..5)
        .map(|idx| {
            json!({
                "id": format!("call_{idx}"),
                "type": "function",
                "function": {"name": "lookup", "arguments": "{}"}
            })
        })
        .collect();
    let whole_err = parse_completion_with_budget(
        json!({
            "choices": [{
                "message": {"role": "assistant", "content": "", "tool_calls": raw_calls},
                "finish_reason": "tool_calls"
            }]
        }),
        budget.max_tool_calls,
    )
    .unwrap_err();
    assert!(
        matches!(whole_err, AppError::AnswerOverBudget(_)),
        "{whole_err:?}"
    );
    assert!(
        whole_err.to_string().contains("tool call count"),
        "{whole_err}"
    );
}

#[tokio::test]
async fn test_connection_rejects_oversized_non_streamed_completion_response() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": "test-model"}]
        })))
        .mount(&server)
        .await;
    let probe_budget = ResponseBudget::for_tokens(2048);
    let oversized_text = "a".repeat(probe_budget.max_whole_bytes + 1024);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "message": {"role": "assistant", "content": oversized_text},
                "finish_reason": "stop"
            }]
        })))
        .mount(&server)
        .await;

    let connection = LlamaCppSettingsDto {
        url: server.uri(),
        model: "test-model".into(),
        ..Default::default()
    };
    let error = LlamaCppLlm::test_connection(&connection, None)
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::AnswerOverBudget(_)), "{error:?}");
    assert!(error.to_string().contains("output budget"), "{error}");
}

#[tokio::test]
async fn read_stream_flushes_unterminated_final_line_before_finish_and_timings() {
    use std::sync::Mutex;

    // Final SSE frame intentionally has NO trailing newline; it carries text,
    // reasoning, finish_reason, and timings.
    let first = b"data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n".to_vec();
    let final_unterminated = b"data: {\"choices\":[{\"delta\":{\"content\":\"world\",\"reasoning_content\":\"checked\"},\"finish_reason\":\"stop\"}],\"timings\":{\"prompt_n\":12,\"prompt_ms\":250.0,\"predicted_n\":4,\"predicted_ms\":100.0}}".to_vec();

    let stream = futures::stream::iter([
        Ok::<_, std::io::Error>(first),
        Ok::<_, std::io::Error>(final_unterminated),
    ]);
    let text = Mutex::new(String::new());
    let reasoning = Mutex::new(String::new());
    let mut emitted = false;
    let on_text = |chunk: String| {
        text.lock().unwrap().push_str(&chunk);
        Ok(())
    };
    let on_reasoning = |chunk: String| {
        reasoning.lock().unwrap().push_str(&chunk);
        Ok(())
    };

    let Ok((response, timings)) = retry::read_stream(
        stream,
        ResponseBudget::default(),
        retry::Patience {
            first_frame: Some(Duration::from_secs(5)),
            stall: Duration::from_secs(5),
        },
        |e| AppError::Network(e.to_string()),
        &on_text,
        Some(&on_reasoning),
        &mut emitted,
    )
    .await
    else {
        panic!("unterminated final SSE line must flush before finish() and timings()");
    };

    assert!(emitted);
    assert_eq!(*text.lock().unwrap(), "Hello world");
    assert_eq!(*reasoning.lock().unwrap(), "checked");
    assert_eq!(response.text, "Hello world");
    assert_eq!(response.reasoning.as_deref(), Some("checked"));
    assert_eq!(response.finish_reason, "stop");
    let timings = timings.expect("timings from flushed final line must be preserved");
    assert_eq!(timings.evaluated_prompt_tokens, 12);
    assert_eq!(timings.generated_tokens, 4);
}

#[tokio::test]
async fn a_stream_cut_inside_its_last_line_is_retried_not_refused_as_malformed() {
    let stream = futures::stream::iter([
        Ok::<_, std::io::Error>(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n".to_vec(),
        ),
        Ok(b"data: {\"choices\":[{\"delta\":{\"con".to_vec()),
    ]);
    let result = retry::read_stream(
        stream,
        ResponseBudget::default(),
        retry::Patience {
            first_frame: Some(Duration::from_secs(5)),
            stall: Duration::from_secs(5),
        },
        |e| AppError::Network(e.to_string()),
        &|_: String| Ok(()),
        None,
        &mut false,
    )
    .await;
    assert!(matches!(result, Err(retry::Failure::Retry(_, None))));
}

/// Only a line cut short is worth another try: a whole one the decoder refuses
/// would be refused again.
#[tokio::test]
async fn a_whole_last_line_that_is_refused_is_not_retried() {
    let stream = futures::stream::iter([Ok::<_, std::io::Error>(
        b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"content_filter\"}]}".to_vec(),
    )]);
    let result = retry::read_stream(
        stream,
        ResponseBudget::default(),
        retry::Patience {
            first_frame: Some(Duration::from_secs(5)),
            stall: Duration::from_secs(5),
        },
        |e| AppError::Network(e.to_string()),
        &|_: String| Ok(()),
        None,
        &mut false,
    )
    .await;
    assert!(matches!(result, Err(retry::Failure::Permanent(_))));
}

#[test]
fn dual_field_reasoning_proxy_does_not_duplicate_reasoning_delta() {
    let mut decoder = streaming::Decoder::for_completion();
    let frame = json!({
        "choices": [{
            "delta": {
                "reasoning_content": "Step 1.",
                "reasoning": "Step 1."
            }
        }]
    });
    decoder
        .push(format!("data: {frame}\n\n").as_bytes())
        .unwrap();
    assert_eq!(decoder.take_reasoning_delta(), "Step 1.");

    // When `reasoning_content` is empty, fallback `reasoning` is still read.
    let fallback = json!({
        "choices": [{
            "delta": {
                "reasoning_content": "",
                "reasoning": " Step 2."
            },
            "finish_reason": "stop"
        }]
    });
    decoder
        .push(format!("data: {fallback}\n\n").as_bytes())
        .unwrap();
    assert_eq!(decoder.take_reasoning_delta(), " Step 2.");
}
