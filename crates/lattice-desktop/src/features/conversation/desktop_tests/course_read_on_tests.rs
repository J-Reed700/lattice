//! What a turn source's cut result gives the model to read on with: the tutor's
//! tool, the turn's rendering of its result, the model's `read_more`, and the
//! tutor's tool again.

use crate::features::conversation::chat::retrieval::tool_format::render_source_result;
use crate::features::learning::dto::{
    LearningProgramStatus, LearningSourceKind, LearningSourcePolicy,
};
use crate::features::learning::references::trust::capture::not_extracted;
use crate::features::learning::repository::LearningRepository;
use crate::features::learning::source_library::{
    CapturedLearningSource, LearningSourceLibraryRepository, NewLearningSource,
};
use crate::features::learning::tutor::{create_tutor_chat, CourseTurn, CreateTutorChatRequestDto};
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::turn_source::TurnSourcePort;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::tool_handles::{
    CallView, Resume, SourceResult, ToolHandles,
};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

const TIDE_NOTES: &str = "Neap tides come when the sun and the moon pull at right angles. \
Spring tides come when they pull together, at the new moon and the full.";

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The bracketed name that follows `marker` in `text`.
fn name_after(text: &str, marker: &str) -> String {
    let rest = text.split_once(marker).expect("the marker is shown").1;
    let end = rest.find(']').expect("a name follows") + 1;
    rest[..end].to_string()
}

/// A tutor chat bound to a course of one source, and the turn's handles over
/// the names that chat's turn holds, offering the tutor's tools.
async fn tutor() -> (CourseTurn, ToolHandles) {
    let pool = lattice_learning::test_support::pool()
        .await
        .expect("a database");
    let db = Database::new(pool);
    let mut program = lattice_learning::test_support::fixture();
    program.summary.status = LearningProgramStatus::Active;
    LearningRepository::new(db.clone())
        .create(&program)
        .await
        .expect("the course saves");
    let version = id();
    LearningSourceLibraryRepository::new(db.clone())
        .add(
            NewLearningSource {
                operation_id: &id(),
                source_id: &id(),
                version_id: &version,
                program_id: &program.summary.id,
                kind: LearningSourceKind::Pasted,
                operation_kind: "add_text",
                origin: "My text",
                requested_url: None,
                freshness: LearningSourcePolicy::Fixed,
            },
            CapturedLearningSource {
                title: "Tide notes".into(),
                publisher: None,
                requested_url: None,
                resolved_url: None,
                text: TIDE_NOTES.into(),
                truncated: false,
                extraction_version: "test_v1".into(),
                signals: not_extracted("test fixture"),
            },
            format!("source-{version}"),
        )
        .await
        .expect("the source saves");
    let conversation = create_tutor_chat(
        &db,
        &CreateTutorChatRequestDto {
            program_id: program.summary.id.clone(),
            lesson_id: None,
            title: "Tutor".into(),
        },
    )
    .await
    .expect("the chat opens");
    let names = Arc::new(TurnNames::unstored());
    let turn = CourseTurn::resolve(
        &db,
        None,
        &conversation,
        Arc::new(|| {}),
        Arc::clone(&names),
    )
    .await
    .expect("the chat's binding reads")
    .expect("the chat is bound to the course");
    let mut offered = Vec::new();
    turn.add_tools(&mut offered);
    (turn, ToolHandles::in_turn(names, &offered))
}

/// A turn source's result as the model reads it: decoded once, as the tool
/// loop decodes it, then rendered.
fn shown(
    tool: &str,
    arguments: &serde_json::Value,
    result: &FunctionResult,
    allowance: usize,
    handles: &ToolHandles,
) -> Result<String> {
    let read = SourceResult::from_data(result.data.as_ref().expect("the tool returned data"))?;
    render_source_result(
        &read,
        allowance,
        &HashMap::new(),
        &CallView::new(tool, arguments, handles),
    )
    .map(|rendered| rendered.text)
}

/// A source the tutor cut is read on with the model's `read_more` of the name
/// the result shows, and the rest comes back from the tutor's own tool.
#[tokio::test]
async fn a_cut_read_of_a_course_source_reads_on_through_the_models_read_more() {
    let (turn, handles) = tutor().await;
    let outline = turn
        .execute_tool(FunctionCall::new(id(), "course_outline", json!({})), 20_000)
        .await
        .expect("the outline runs")
        .data
        .expect("a result");
    let source = name_after(outline.as_str().expect("text"), "Tide notes ");
    let arguments = json!({ "source": source });
    let cut = turn
        .execute_tool(
            FunctionCall::new(id(), "read_course_source", arguments.clone()),
            640,
        )
        .await
        .expect("it runs");

    let first = shown("read_course_source", &arguments, &cut, 640, &handles).expect("it shows");

    assert!(first.contains("Neap tides"), "{first}");
    assert!(!first.contains("the new moon and the full"), "{first}");
    let name = name_after(&first, "read_more with ");
    let called = handles
        .read_call("read_more", &json!({ "handle": name }))
        .expect("the name is the turn's own");
    assert_eq!(called.tool, "read_course_source");
    let rest = turn
        .execute_tool(
            FunctionCall::new(id(), called.tool.clone(), called.arguments.clone()),
            20_000,
        )
        .await
        .expect("it runs");
    let last = shown(&called.tool, &called.arguments, &rest, 20_000, &handles).expect("it shows");
    assert!(last.contains("the new moon and the full"), "{last}");
    assert!(
        !last.contains("read_more"),
        "the end has nowhere to read on to: {last}"
    );
}

/// The model never writes where a read starts: what it writes for it is dropped.
#[tokio::test]
async fn a_start_the_model_writes_for_a_read_of_the_course_is_not_taken() {
    let (turn, handles) = tutor().await;
    let outline = turn
        .execute_tool(FunctionCall::new(id(), "course_outline", json!({})), 20_000)
        .await
        .expect("the outline runs")
        .data
        .expect("a result");
    let source = name_after(outline.as_str().expect("text"), "Tide notes ");

    let called = handles
        .read_call(
            "read_course_source",
            &json!({ "source": source, "offset": 60 }),
        )
        .expect("the call is read");

    assert_eq!(called.arguments, json!({ "source": source }));
}

/// A text that stopped ends with the line that says how to read on, which
/// always fits the allowance, and the name in it runs the call the text carries.
#[test]
fn a_text_that_stopped_ends_with_the_line_that_reads_on() {
    let handles = ToolHandles::unstored();
    let resume = Resume {
        tool: "read_lesson".to_owned(),
        arguments: json!({ "lesson": "[l1]", "offset": 400 }),
    };
    let data = SourceResult::text(
        "Spring tides come twice a month. ".repeat(30),
        Some(resume.clone()),
    )
    .into_data()
    .expect("the result is data");

    let arguments = json!({});
    let rendered = shown(
        "read_lesson",
        &arguments,
        &FunctionResult::success(data),
        500,
        &handles,
    )
    .expect("it shows");

    assert!(
        rendered.chars().count() <= 500,
        "{}",
        rendered.chars().count()
    );
    let name = name_after(&rendered, "read_more with ");
    let called = handles
        .read_call("read_more", &json!({ "handle": name }))
        .expect("the name is the turn's own");
    assert_eq!(called.tool, "read_lesson");
    assert_eq!(called.arguments, resume.arguments);
}

/// A call to read on that cannot be read is the turn's error, not a text with no way on.
#[test]
fn a_result_whose_call_to_read_on_is_malformed_is_an_error() {
    let handles = ToolHandles::unstored();
    let arguments = json!({});
    let result =
        FunctionResult::success(json!({ "text": "Spring tides", "read_on": { "tool": 3 } }));

    assert!(shown("read_lesson", &arguments, &result, 500, &handles).is_err());
}
