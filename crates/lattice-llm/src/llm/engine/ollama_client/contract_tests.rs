//! Contract tests for Ollama streaming tool call accumulation and tool replay coalescing.

use super::*;
use lattice_core::application::services::model_contract::legacy;

#[test]
fn unindexed_streamed_tool_calls_across_chunks_do_not_overwrite_index_zero() {
    let mut answer = Answer::default();
    let chunk1 = serde_json::json!({
        "model": "qwen",
        "created_at": "2026-09-28T00:00:00Z",
        "message": {
            "role": "assistant",
            "content": "",
            "tool_calls": [
                {"function": {"name": "search", "arguments": {"q": "first"}}}
            ]
        },
        "done": false
    });
    let chunk2 = serde_json::json!({
        "model": "qwen",
        "created_at": "2026-09-28T00:00:01Z",
        "message": {
            "role": "assistant",
            "content": "",
            "tool_calls": [
                {"function": {"name": "fetch", "arguments": {"id": 2}}}
            ]
        },
        "done": true,
        "done_reason": "stop"
    });
    answer
        .push_line(chunk1.to_string().as_bytes(), &|_| Ok(()), &|_| Ok(()))
        .unwrap();
    answer
        .push_line(chunk2.to_string().as_bytes(), &|_| Ok(()), &|_| Ok(()))
        .unwrap();
    let response = answer.into_response().unwrap();
    assert_eq!(response.tool_calls.len(), 2);
    assert!(matches!(
        &response.tool_calls[0],
        CompletionInput::ToolCall { name, arguments, .. } if name == "search" && arguments["q"] == "first"
    ));
    assert!(matches!(
        &response.tool_calls[1],
        CompletionInput::ToolCall { name, arguments, .. } if name == "fetch" && arguments["id"] == 2
    ));
}

#[test]
fn non_native_tool_calls_coalesce_with_preceding_assistant_message() {
    let client = OllamaClient::with_model("http://localhost:11434", "qwen").unwrap();
    let request = legacy::completion(legacy::Completion {
        input: vec![
            CompletionInput::Message {
                role: "user".into(),
                content: "Find both.".into(),
            },
            CompletionInput::Message {
                role: "assistant".into(),
                content: "Looking up both.".into(),
            },
            CompletionInput::ToolCall {
                id: "c1".into(),
                name: "search".into(),
                arguments: serde_json::json!({"q": "a"}),
            },
            CompletionInput::ToolCall {
                id: "c2".into(),
                name: "fetch".into(),
                arguments: serde_json::json!({"id": 2}),
            },
            CompletionInput::ToolResult {
                id: "c1".into(),
                output: "r1".into(),
            },
            CompletionInput::ToolResult {
                id: "c2".into(),
                output: "r2".into(),
            },
        ],
        ..Default::default()
    });
    let wire = client
        .chat_request(&Fitted::uncut(&client, &request))
        .unwrap();
    assert_eq!(wire.messages.len(), 4);
    assert_eq!(wire.messages[1].role, "assistant");
    assert_eq!(wire.messages[1].content, "Looking up both.");
    let calls = wire.messages[1].tool_calls.as_ref().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].function.name, "search");
    assert_eq!(calls[1].function.name, "fetch");
    assert_eq!(wire.messages[2].tool_name.as_deref(), Some("search"));
    assert_eq!(wire.messages[3].tool_name.as_deref(), Some("fetch"));
}
