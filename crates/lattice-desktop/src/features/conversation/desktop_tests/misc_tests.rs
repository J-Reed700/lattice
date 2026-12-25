//! A chat turn over the app's own model client and file explorer.

use crate::features::conversation::chat::reply_text::{markers, wire, ReplyText};
use crate::features::conversation::chat::TurnSource;
use lattice_core::application::contracts::replies::LinesDto;
use lattice_core::application::ports::llm_port::CompletionInput;
use lattice_core::application::services::model_contract::kept::TurnNames;
use std::sync::Arc;

/// A malformed call reaches the loop as a call whose reply is the error,
/// quoting what the model wrote, so the next round can correct it.
#[test]
fn a_malformed_call_is_answered_with_the_error() {
    let response = crate::features::llm::llama_cpp::parse_completion(serde_json::json!({
        "choices":[{"message":{"content":"Searching.","tool_calls":[{"id":"c1","type":"function",
            "function":{"name":"web_search","arguments":"{query: rust"}}]},
            "finish_reason":"tool_calls"}]}))
    .unwrap();
    assert_eq!(response.text, "Searching.");
    let Some(CompletionInput::ToolCall { arguments, .. }) = response.tool_calls.first() else {
        panic!("the malformed call must be kept");
    };
    let reply = lattice_core::application::ports::llm_port::invalid_tool_call_problem(arguments)
        .expect("marked invalid");
    assert!(reply.contains("not valid JSON"), "{reply}");
    assert!(reply.contains("{query: rust"), "{reply}");
}

fn folder_source(names: Arc<TurnNames>) -> (tempfile::TempDir, TurnSource) {
    let dir = tempfile::tempdir().unwrap();
    let scope = lattice_core::shared::fs::scope::Scope::open(dir.path().to_str().unwrap()).unwrap();
    let turn =
        crate::features::explorer::prompt::ExplorerTurn::with_index(scope, None, None, names);
    (dir, Arc::new(turn))
}

#[test]
fn an_explorer_turn_reads_an_old_backtick_line_reference_as_a_file_reference() {
    let names = Arc::new(TurnNames::unstored());
    let (_dir, source) = folder_source(Arc::clone(&names));
    let reply = ReplyText::legacy(
        &names,
        Some(&source),
        "See `src/a.rs:3-5` and `cargo build`.",
        &[],
    )
    .unwrap();
    assert_eq!(reply.text, "See [f1:3-5] and `cargo build`.");
    assert_eq!(reply.references.len(), 1);
    let wire = wire(&reply.references[0].reference);
    assert_eq!(wire.kind, "file");
    assert_eq!(wire.name.as_deref(), Some("src/a.rs"));
    assert_eq!(wire.lines, Some(LinesDto { first: 3, last: 5 }));

    let plain = ReplyText::legacy(&names, None, "See `src/a.rs:3-5`.", &[]).unwrap();
    assert_eq!(plain.text, "See `src/a.rs:3-5`.");
}

#[test]
fn a_reply_of_a_turn_without_a_folder_keeps_a_file_marker_as_text() {
    let names = Arc::new(TurnNames::unstored());
    let (_dir, source) = folder_source(Arc::clone(&names));
    ReplyText::legacy(&names, Some(&source), "`src/a.rs:1`", &[]).unwrap();
    let reply = ReplyText::read(&names, markers(None), "See [f1:2].");
    assert_eq!(reply.text, "See [f1:2].");
    assert!(reply.references.is_empty());
    let with_folder = ReplyText::read(&names, markers(Some(&source)), "See [f1:2].");
    assert_eq!(with_folder.references.len(), 1);
}
