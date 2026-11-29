//! The two-step call against a recording model: what each step sends, when a
//! call stays in one step, and how a saved draft resumes.
#![allow(clippy::indexing_slicing)]
use super::*;
use crate::lesson_drafts::tests::lesson_job;
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse, ThinkingMode,
};
use lattice_core::application::services::grounded_generation;
use lattice_core::application::services::model_contract::ask::{Alone, Answered, Says};
use lattice_core::application::services::model_contract::shape::Value as One;
use lattice_core::application::services::model_contract::shown::{Scope, Showing};
use lattice_core::application::services::model_contract::test_support::samples::{
    Input as NoteInput, Note, SampleValue,
};
use lattice_core::application::services::model_contract::test_support::taint::Marks;
use lattice_core::application::services::model_contract::{
    legacy, Contract, ContractId, PromptInput,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const SYSTEM: &str = "Teach one idea to a beginner.";
const PROMPT: &str = r#"{"task":"Explain why the sky looks blue","priorKnowledge":"none"}"#;
const BRIEF: &str = "Work out the explanation step by step and check each step.";
const DRAFT: &str = "Sunlight scatters off air molecules, and shorter wavelengths scatter most.";
const ANSWER: &str = r#"{"answer":"Air scatters blue light more than red light."}"#;

struct Probe;

impl Contract for Probe {
    const ID: ContractId = ContractId::new("structured-call-probe");
    type Input = PromptInput;
}

fn probe() -> ContractCall {
    ContractCall::of::<Probe>(&PromptInput {
        system: SYSTEM.into(),
        prompt: PROMPT.into(),
    })
    .expect("a probe input serializes")
}

/// Answers the prose step with a draft and the schema step with an answer, or
/// fails the schema step as a dropped connection would. Schema steps answer
/// with `first_answers`, in order, before `answer`. With `exact`, its
/// tokenizer counts twice the tokens its estimate does.
struct Recorder {
    window: usize,
    exact: bool,
    /// Whether it thinks before every answer, as Claude does.
    thinks: bool,
    /// Whether it supports on-demand native thinking (`ThinkingMode::On`).
    native_thinking: bool,
    draft: CompletionResponse,
    answer: Option<&'static str>,
    answer_error: Option<fn() -> AppError>,
    first_answers: Mutex<Vec<&'static str>>,
    sent: Mutex<Vec<CompletionRequest>>,
}

impl Recorder {
    fn new(window: usize) -> Self {
        Self {
            window,
            exact: false,
            thinks: false,
            native_thinking: false,
            draft: CompletionResponse::from_text(DRAFT),
            answer: Some(ANSWER),
            answer_error: None,
            first_answers: Mutex::new(Vec::new()),
            sent: Mutex::new(Vec::new()),
        }
    }

    fn answering_first(window: usize, answers: &[&'static str]) -> Self {
        let recorder = Self::new(window);
        *recorder.first_answers.lock().unwrap() = answers.to_vec();
        recorder
    }

    fn sent(&self) -> Vec<CompletionRequest> {
        self.sent
            .lock()
            .map(|sent| sent.clone())
            .unwrap_or_default()
    }
}

#[async_trait::async_trait]
impl LLMPort for Recorder {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        if let Ok(mut sent) = self.sent.lock() {
            sent.push(request.clone());
        }
        if request.schema().is_none() {
            return Ok(self.draft.clone());
        }
        if let Some(first) = self
            .first_answers
            .lock()
            .ok()
            .filter(|answers| !answers.is_empty())
            .map(|mut answers| answers.remove(0))
        {
            return Ok(CompletionResponse::from_text(first));
        }
        if let Some(error) = self.answer_error {
            return Err(error());
        }
        self.answer
            .map(CompletionResponse::from_text)
            .ok_or_else(|| AppError::Network("fixture connection dropped".into()))
    }
    fn model_name(&self) -> &str {
        "two-step-recorder"
    }
    fn max_context_tokens(&self) -> usize {
        self.window
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
    async fn count_tokens_exact(&self, text: &str) -> Result<usize> {
        Ok(if self.exact {
            text.len() / 2
        } else {
            self.count_tokens(text)
        })
    }
    fn counts_tokens_exactly(&self) -> bool {
        self.exact
    }
    fn thinks_before_answering(&self) -> bool {
        self.thinks
    }
    fn supports_native_thinking(&self) -> bool {
        self.thinks || self.native_thinking
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

fn schema() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["answer"],"properties":{"answer":{"type":"string"}}})
}

/// As [`call`], with the answer checked as JSON by the call itself.
async fn parsed(llm: &Recorder) -> Result<String> {
    complete_checked(
        llm,
        &probe(),
        SYSTEM,
        PROMPT.into(),
        schema(),
        1000,
        None,
        Some(ReasonFirst {
            kind: CallKind::Authoring,
            subject: "the explanation",
            brief: BRIEF,
        }),
        |text| crate::generation::parse_json::<Value>(text).map(|_| text.to_owned()),
    )
    .await
}

async fn call(llm: &Recorder, kind: CallKind) -> Result<String> {
    complete_reasoned_json(
        llm,
        &probe(),
        SYSTEM,
        PROMPT.into(),
        schema(),
        1000,
        None,
        ReasonFirst {
            kind,
            subject: "the explanation",
            brief: BRIEF,
        },
    )
    .await
}

fn messages(request: &CompletionRequest) -> Vec<(&str, &str)> {
    request
        .input()
        .iter()
        .filter_map(|item| match item {
            CompletionInput::Message { role, content } => Some((role.as_str(), content.as_str())),
            _ => None,
        })
        .collect()
}

fn two_step_system() -> String {
    format!("{SYSTEM}\n\n{TWO_STEPS} {BRIEF} {DRAFT_CLOSE}")
}

/// What a request would say if it still asked for the format in words.
const FORMAT_DEMANDS: [&str; 6] = [
    "JSON",
    "schema",
    "format",
    "Return only",
    "no prose",
    "no other text",
];

#[tokio::test]
async fn the_draft_is_answered_from_under_the_schema_with_no_format_named() -> Result<()> {
    let llm = Recorder::new(32_000);
    let answer = call(&llm, CallKind::Authoring).await?;
    assert_eq!(answer, ANSWER);

    let sent = llm.sent();
    assert_eq!(sent.len(), 2, "one prose step, one answer step");
    let (draft, structured) = (&sent[0], &sent[1]);
    let system = two_step_system();

    assert!(draft.schema().is_none());
    assert!(
        draft.sampling.is_none(),
        "the draft samples as the chat does"
    );
    assert_eq!(draft.max_output_tokens(), Some(1000));
    assert_eq!(
        messages(draft),
        vec![("system", system.as_str()), ("user", PROMPT)]
    );

    // The answer step continues the draft's conversation, so it opens with
    // exactly the messages the server has just read.
    assert_eq!(
        structured.schema().map(|schema| schema.as_json()),
        Some(&schema())
    );
    let answer_step = answer_step_task();
    assert_eq!(
        messages(structured),
        vec![
            ("system", system.as_str()),
            ("user", PROMPT),
            ("assistant", DRAFT),
            ("user", answer_step.as_str()),
        ]
    );
    let sampling = structured.sampling.unwrap_or_default();
    assert_eq!(sampling.temperature, Some(0.0));
    assert_eq!(sampling.top_k, Some(1));
    for request in [draft, structured] {
        for (_, content) in messages(request) {
            for demand in FORMAT_DEMANDS {
                assert!(
                    !content.contains(demand),
                    "a two-step request still names a format: {demand}"
                );
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_window_without_room_for_a_draft_answers_in_one_step() -> Result<()> {
    // Room for the prompt and one answer, not for a draft beside it.
    let llm = Recorder::new(2_400);
    assert_eq!(call(&llm, CallKind::Authoring).await?, ANSWER);
    let sent = llm.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].schema().map(|schema| schema.as_json()),
        Some(&schema())
    );
    assert_eq!(
        messages(&sent[0]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    Ok(())
}

#[tokio::test]
async fn an_answer_step_only_the_exact_count_rejects_falls_back_to_one_step() -> Result<()> {
    // The estimate holds this draft beside the task and its answer; the
    // tokenizer counts it at twice that and does not.
    let mut llm = Recorder::new(8_192);
    llm.exact = true;
    llm.draft = CompletionResponse::from_text("Sunlight scatters off the air. ".repeat(600));
    assert_eq!(call(&llm, CallKind::Authoring).await?, ANSWER);
    let sent = llm.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].schema().map(|schema| schema.as_json()), None);
    assert_eq!(
        sent[1].schema().map(|schema| schema.as_json()),
        Some(&schema())
    );
    assert_eq!(
        messages(&sent[1]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    Ok(())
}

#[tokio::test]
async fn each_kind_follows_its_knob() -> Result<()> {
    for (kind, reasons_first) in [
        (CallKind::Authoring, model_call::REASON_FIRST_AUTHORING),
        (CallKind::Classifier, model_call::REASON_FIRST_CLASSIFIERS),
    ] {
        let llm = Recorder::new(32_000);
        call(&llm, kind).await?;
        assert_eq!(llm.sent().len(), if reasons_first { 2 } else { 1 });
    }
    Ok(())
}

/// A model that thinks before every answer reasons first already, and
/// Claude refuses the prose draft as a request for its chain of thought, so
/// the call is made in one step.
#[tokio::test]
async fn a_model_that_thinks_before_answering_is_asked_in_one_step() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    llm.thinks = true;
    assert_eq!(call(&llm, CallKind::Authoring).await?, ANSWER);
    let sent = llm.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].schema().map(|schema| schema.as_json()),
        Some(&schema())
    );
    assert_eq!(
        messages(&sent[0]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    Ok(())
}

/// Claude's classifier can decline a draft partway, with some text written;
/// the call answers in one step rather than from a draft that was refused.
#[tokio::test]
async fn a_declined_draft_falls_back_to_the_one_step_request() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    llm.draft = CompletionResponse {
        text: "Sunlight scatters".into(),
        finish_reason: "refusal".into(),
        ..Default::default()
    };
    assert_eq!(call(&llm, CallKind::Authoring).await?, ANSWER);
    let sent = llm.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        messages(&sent[1]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    Ok(())
}

#[tokio::test]
async fn a_draft_that_ran_out_of_room_falls_back_to_the_one_step_request() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    llm.draft = CompletionResponse {
        text: "Sunlight scatters off air molecules, and".into(),
        finish_reason: "length".into(),
        ..Default::default()
    };
    assert_eq!(call(&llm, CallKind::Authoring).await?, ANSWER);
    let sent = llm.sent();
    assert_eq!(
        sent.len(),
        3,
        "the draft, the draft with twice the room, the answer"
    );
    assert_eq!(
        sent[1].max_output_tokens(),
        sent[0].max_output_tokens().map(|tokens| tokens * 2)
    );
    assert_eq!(
        messages(&sent[2]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    Ok(())
}

#[tokio::test]
async fn an_empty_draft_falls_back_to_the_one_step_request() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    llm.draft = CompletionResponse::from_text("  ");
    assert_eq!(call(&llm, CallKind::Authoring).await?, ANSWER);
    let sent = llm.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        messages(&sent[1]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    Ok(())
}

#[tokio::test]
async fn a_lesson_job_interrupted_before_the_answer_resumes_from_its_saved_draft() -> Result<()> {
    let (database, jobs, job_id, lesson) = lesson_job().await?;
    let mut interrupted = Recorder::new(32_000);
    interrupted.answer = None;
    let first = lesson_drafts::run(
        &database,
        &jobs,
        &job_id,
        &lesson,
        call(&interrupted, CallKind::Authoring),
    )
    .await;
    assert!(matches!(first, Err(AppError::Network(_))));
    assert_eq!(interrupted.sent().len(), 2);

    let resumed = Recorder::new(32_000);
    let answer = lesson_drafts::run(
        &database,
        &jobs,
        &job_id,
        &lesson,
        call(&resumed, CallKind::Authoring),
    )
    .await?;
    assert_eq!(answer, ANSWER);
    let sent = resumed.sent();
    assert_eq!(sent.len(), 1, "the saved draft is not written again");
    assert_eq!(
        sent[0].schema().map(|schema| schema.as_json()),
        Some(&schema())
    );
    assert!(messages(&sent[0]).contains(&("assistant", DRAFT)));
    Ok(())
}

#[tokio::test]
async fn a_draft_whose_answer_cannot_be_read_is_written_again_on_retry() -> Result<()> {
    let (database, jobs, job_id, lesson) = lesson_job().await?;
    let mut unreadable = Recorder::new(32_000);
    unreadable.answer = Some("not an answer");
    let first = lesson_drafts::run(&database, &jobs, &job_id, &lesson, parsed(&unreadable)).await;
    assert!(first.is_err());

    let retried = Recorder::new(32_000);
    let answer = lesson_drafts::run(&database, &jobs, &job_id, &lesson, parsed(&retried)).await?;
    assert_eq!(answer, ANSWER);
    assert_eq!(
        retried.sent().len(),
        2,
        "the draft is written again, then answered"
    );
    Ok(())
}

#[test]
fn the_fixture_view_of_an_answer_step_is_the_one_step_task() {
    let input = |messages: &[(&str, &str)]| {
        legacy::completion(legacy::Completion {
            input: messages
                .iter()
                .map(|(role, content)| CompletionInput::Message {
                    role: (*role).into(),
                    content: (*content).into(),
                })
                .collect(),
            json_schema: Some(schema()),
            ..Default::default()
        })
    };
    let system = two_step_system();
    let answer_step = answer_step_task();
    let answer = input(&[
        ("system", system.as_str()),
        ("user", PROMPT),
        ("assistant", DRAFT),
        ("user", answer_step.as_str()),
    ]);
    assert_eq!(task_messages(&answer), (SYSTEM, PROMPT));
    assert!(!is_draft_request(&answer));
    let mut draft = input(&[("system", system.as_str()), ("user", PROMPT)]);
    *legacy::says(&mut draft).schema = None;
    assert!(is_draft_request(&draft));
    let direct = input(&[("system", SYSTEM), ("user", PROMPT)]);
    assert_eq!(task_messages(&direct), (SYSTEM, PROMPT));
}

/// llama.cpp drops a request's whole grammar when any repetition bound
/// exceeds `GRAMMAR_REPETITION_LIMIT`, and nothing else holds the shape. This
/// checks the literal bounds, including schemas whose calls have no fixture.
#[test]
fn no_learning_schema_literal_exceeds_the_grammar_repetition_limit() -> Result<()> {
    use lattice_core::application::ports::llm_port::GRAMMAR_REPETITION_LIMIT;
    let pattern = regex::Regex::new(r#""(maxLength|maxItems|minLength|minItems)"\s*:\s*(\d+)"#)
        .map_err(|error| AppError::InternalError(error.to_string()))?;
    let roots = [
        concat!(env!("CARGO_MANIFEST_DIR"), "/src"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../lattice-desktop/src"),
    ];
    let mut scanned = 0;
    for root in roots {
        for entry in walkdir::WalkDir::new(root) {
            let entry = entry.map_err(|error| AppError::InternalError(error.to_string()))?;
            if entry.path().extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            scanned += 1;
            let source = std::fs::read_to_string(entry.path())?;
            for found in pattern.captures_iter(&source) {
                let bound: usize = found
                    .get(2)
                    .and_then(|digits| digits.as_str().parse().ok())
                    .unwrap_or(usize::MAX);
                assert!(
                    bound <= GRAMMAR_REPETITION_LIMIT,
                    "{} sets a schema bound of {bound}, above llama.cpp's grammar limit of {GRAMMAR_REPETITION_LIMIT}",
                    entry.path().display()
                );
            }
        }
    }
    assert!(scanned > 50, "the learning sources were not found");
    Ok(())
}

/// Cuts its first structured answer off at the output limit, then answers.
struct TruncatesOnce {
    sent: Mutex<Vec<CompletionRequest>>,
}

#[async_trait::async_trait]
impl LLMPort for TruncatesOnce {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let mut sent = self.sent.lock().unwrap();
        sent.push(request.clone());
        let mut response = CompletionResponse::from_text(if sent.len() == 1 {
            "{\"answer\":\"cut of"
        } else {
            ANSWER
        });
        if sent.len() == 1 {
            response.finish_reason = "length".into();
        }
        Ok(response)
    }
    fn model_name(&self) -> &str {
        "truncates-once"
    }
    fn max_context_tokens(&self) -> usize {
        128_000
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

#[tokio::test]
async fn an_answer_cut_at_its_output_limit_is_asked_for_once_more_with_twice_the_room() -> Result<()>
{
    let llm = TruncatesOnce {
        sent: Mutex::new(Vec::new()),
    };
    let raw = complete_json(&llm, &probe(), "Answer.", "Task.".into(), schema(), 1_000).await?;
    assert_eq!(raw, ANSWER);
    let sent = llm.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    let first = sent[0].max_output_tokens().unwrap();
    assert_eq!(sent[1].max_output_tokens().unwrap(), 2 * first);
    Ok(())
}

/// Accepts only [`ANSWER`]; refuses anything else, naming it.
fn only_the_answer(raw: &str) -> Result<String> {
    if raw == ANSWER {
        return Ok(raw.to_owned());
    }
    Err(AppError::InvalidInput(format!(
        "The answer {raw} explains nothing."
    )))
}

async fn checked(llm: &Recorder, reasoning: Option<ReasonFirst<'_>>) -> Result<String> {
    complete_checked(
        llm,
        &probe(),
        SYSTEM,
        PROMPT.into(),
        schema(),
        1000,
        None,
        reasoning,
        only_the_answer,
    )
    .await
}

fn reask(reason: &str) -> String {
    format!("{CORRECTION_LEAD} {reason} Answer the same task again, fixing that.")
}

#[tokio::test]
async fn a_refused_answer_is_asked_for_once_more_with_the_reason() -> Result<()> {
    let llm = Recorder::answering_first(32_000, &["{\"answer\":\"Blue.\"}"]);
    assert_eq!(checked(&llm, None).await?, ANSWER);

    let sent = llm.sent();
    assert_eq!(sent.len(), 2, "the first answer and one more");
    let reason = reask("The answer {\"answer\":\"Blue.\"} explains nothing.");
    assert_eq!(
        messages(&sent[1]),
        vec![
            ("system", SYSTEM),
            ("user", PROMPT),
            ("assistant", "{\"answer\":\"Blue.\"}"),
            ("user", reason.as_str()),
        ]
    );
    // The request asking again opens with every message of the first, so the
    // server reuses what it has just read.
    assert_eq!(messages(&sent[0]), messages(&sent[1])[..2].to_vec());
    assert_eq!(
        sent[1].schema().map(|schema| schema.as_json()),
        Some(&schema())
    );
    assert_eq!(task_messages(&sent[1]), (SYSTEM, PROMPT));
    Ok(())
}

#[tokio::test]
async fn a_second_refusal_fails_with_its_own_reason_without_blaming_the_input() {
    let llm = Recorder::answering_first(32_000, &["first", "second"]);
    let error = checked(&llm, None).await.unwrap_err();
    assert!(
        matches!(&error, AppError::ModelAnswerUnusable(reason) if reason == "The answer second explains nothing."),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "The model's answer could not be used: The answer second explains nothing."
    );
    assert_eq!(llm.sent().len(), 2, "asked once more, never twice");
}

#[tokio::test]
async fn a_refused_answer_asked_again_shows_the_learner_only_that_it_is_asking_again() -> Result<()>
{
    let llm = Recorder::answering_first(32_000, &["{\"answer\":\"Blue.\"}"]);
    let (value, stages) = crate::lesson_progress::staged(checked(&llm, None)).await;
    assert_eq!(value?, ANSWER);

    let asking = "The model's answer could not be used; asking once more.";
    assert!(stages.iter().any(|stage| stage == asking), "{stages:?}");
    assert!(
        stages
            .iter()
            .all(|stage| !stage.contains("explains nothing") && !stage.contains("Blue.")),
        "{stages:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_window_too_full_for_the_refused_answer_sends_the_task_again_with_the_reason(
) -> Result<()> {
    let refused: &'static str = Box::leak("blue ".repeat(4_000).into_boxed_str());
    let llm = Recorder::answering_first(4_000, &[refused]);
    let accept = |raw: &str| {
        if raw == ANSWER {
            return Ok(raw.to_owned());
        }
        Err(AppError::InvalidInput("It explains nothing.".into()))
    };
    let value = complete_checked(
        &llm,
        &probe(),
        SYSTEM,
        PROMPT.into(),
        schema(),
        1000,
        None,
        None,
        accept,
    )
    .await?;
    assert_eq!(value, ANSWER);

    let sent = llm.sent();
    assert_eq!(sent.len(), 2, "the first answer and one more");
    let task = format!("{PROMPT}\n\n{RESTATE} It explains nothing.");
    assert_eq!(
        messages(&sent[1]),
        vec![("system", SYSTEM), ("user", task.as_str())]
    );
    Ok(())
}

#[tokio::test]
async fn a_transport_error_is_not_asked_again() {
    let mut dropped = Recorder::new(32_000);
    dropped.answer = None;
    let error = checked(&dropped, None).await.unwrap_err();
    assert!(matches!(error, AppError::Network(_)), "{error:?}");
    assert_eq!(dropped.sent().len(), 1);
}

#[tokio::test]
async fn any_error_an_accept_returns_gets_one_correction_then_is_unusable() {
    let llm = Recorder::new(32_000);
    let error = complete_checked(
        &llm,
        &probe(),
        SYSTEM,
        PROMPT.into(),
        schema(),
        1000,
        None,
        None,
        |_| -> Result<()> { Err(AppError::InvalidState("not the answer's fault".into())) },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(error, AppError::ModelAnswerUnusable(_)),
        "{error:?}"
    );
    assert_eq!(llm.sent().len(), 2, "asked once more, never twice");
}

#[tokio::test]
async fn an_accept_that_answers_unusable_still_gets_one_correction() -> Result<()> {
    let llm = Recorder::new(32_000);
    let attempts = AtomicUsize::new(0);
    let value = complete_checked(
        &llm,
        &probe(),
        SYSTEM,
        PROMPT.into(),
        schema(),
        1000,
        None,
        None,
        |raw| {
            if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(AppError::ModelAnswerUnusable("x".into()));
            }
            Ok(raw.to_owned())
        },
    )
    .await;
    assert!(value.is_ok(), "{value:?}");
    let sent = llm.sent();
    assert_eq!(sent.len(), 2, "the first answer and one correction");
    let last = messages(&sent[1])
        .last()
        .map_or("", |(_, content)| *content);
    assert!(
        last.starts_with(CORRECTION_LEAD) && last.contains('x'),
        "the correction quotes the reason: {last}"
    );
    Ok(())
}

#[tokio::test]
async fn a_two_step_call_asks_again_for_its_answer_step_only() -> Result<()> {
    let llm = Recorder::answering_first(32_000, &["{}"]);
    let answer = checked(
        &llm,
        Some(ReasonFirst {
            kind: CallKind::Authoring,
            subject: "the explanation",
            brief: BRIEF,
        }),
    )
    .await?;
    assert_eq!(answer, ANSWER);

    let sent = llm.sent();
    assert_eq!(sent.len(), 3, "one draft, the answer, and one more answer");
    assert_eq!(
        sent.iter()
            .filter(|request| is_draft_request(request))
            .count(),
        1
    );
    let system = two_step_system();
    let answer_step = answer_step_task();
    let reason = reask("The answer {} explains nothing.");
    assert_eq!(
        messages(&sent[2]),
        vec![
            ("system", system.as_str()),
            ("user", PROMPT),
            ("assistant", DRAFT),
            ("user", answer_step.as_str()),
            ("assistant", "{}"),
            ("user", reason.as_str()),
        ]
    );
    assert_eq!(messages(&sent[1]), messages(&sent[2])[..4].to_vec());
    assert_eq!(task_messages(&sent[2]), (SYSTEM, PROMPT));
    Ok(())
}

/// Refuses anything but [`ANSWER`], giving `reason`.
fn refusing_with(reason: String) -> impl Fn(&str) -> Result<String> {
    move |raw| {
        if raw == ANSWER {
            return Ok(raw.to_owned());
        }
        Err(AppError::InvalidInput(reason.clone()))
    }
}

/// The request [`complete_checked`] builds for the fixtures.
fn first_request() -> GroundedRequest {
    model_call::structured(SYSTEM, PROMPT.into(), schema(), 1000)
}

/// What the planner says the task sent again with `reason` measures.
fn restated_size(llm: &Recorder, reason: &str) -> usize {
    let restated = restate(first_request(), reason);
    match grounded_generation::estimate(llm, &restated) {
        Ok(measured) => measured.prompt_tokens,
        Err(error) => error.overflow().unwrap().required,
    }
}

/// The refusal of a call that a packer sent, as `send_fitted` sets its scope.
async fn refused_beyond_the_window(llm: &Recorder, reason: &str) -> AppError {
    let contract = probe();
    let call = complete_checked_request(
        llm,
        &contract,
        first_request(),
        None,
        None,
        refusing_with(reason.into()),
    );
    model_call::PACKED.scope((), call).await.unwrap_err()
}

#[tokio::test]
async fn a_correction_that_overflows_the_window_is_refused_for_its_size() {
    let llm = Recorder::answering_first(4_000, &["first"]);
    let reason = "Too vague. ".repeat(1_100);
    let error = refused_beyond_the_window(&llm, &reason).await;
    let AppError::PromptExceedsWindow {
        prompt_tokens,
        window,
        counted_exactly,
        message,
    } = error
    else {
        panic!("expected a size refusal, got {error:?}");
    };
    assert_eq!(
        (prompt_tokens, counted_exactly),
        (restated_size(&llm, &reason), false)
    );
    assert_eq!(window, 4_000);
    assert!(prompt_tokens > 2_000, "{prompt_tokens}");
    assert!(message.contains(&reason), "{message}");
    assert!(message.contains(&prompt_tokens.to_string()), "{message}");
    assert!(message.contains("4000"), "{message}");
    assert_eq!(llm.sent().len(), 1, "no correction was sent");
}

#[tokio::test]
async fn a_correction_only_the_exact_count_overflows_is_refused_with_that_count() {
    let mut llm = Recorder::answering_first(4_000, &["first"]);
    llm.exact = true;
    let reason = "Too vague. ".repeat(550);
    let error = refused_beyond_the_window(&llm, &reason).await;
    let AppError::PromptExceedsWindow {
        prompt_tokens,
        counted_exactly,
        ..
    } = error
    else {
        panic!("expected a size refusal, got {error:?}");
    };
    let restated = restate(first_request(), &reason);
    let measured = grounded_generation::measure(&llm, &restated).await.unwrap();
    assert_eq!(
        (prompt_tokens, measured.exact),
        (measured.prompt_tokens, true)
    );
    assert!(counted_exactly);
    assert_eq!(llm.sent().len(), 1, "no correction was sent");
}

#[tokio::test]
async fn a_packed_request_whose_correction_does_not_fit_is_sent_again_with_less_material(
) -> Result<()> {
    let llm = Recorder::answering_first(8_000, &["first"]);
    let build = |room: usize| {
        model_call::structured(
            SYSTEM,
            format!("{{\"material\":\"{}\"}}", "x".repeat(room * 4)),
            schema(),
            1000,
        )
    };
    let room = model_call::source_room(&llm, &build(0), usize::MAX);
    let reason = "Too vague. ".repeat(40);
    let contract = probe();
    let answer = model_call::send_fitted(&llm, room, build, |request| {
        complete_checked_request(
            &llm,
            &contract,
            request,
            None,
            None,
            refusing_with(reason.clone()),
        )
    })
    .await?;
    assert_eq!(answer.as_deref(), Some(ANSWER));

    let carried: Vec<usize> = llm
        .sent()
        .iter()
        .map(|request| request.user_text().matches('x').count())
        .collect();
    assert_eq!(carried.len(), 2, "the refused request and the smaller one");
    assert!(carried.iter().all(|material| *material > 0), "{carried:?}");
    assert!(carried[1] < carried[0], "{carried:?}");
    Ok(())
}

/// Passes on the code from before the scope too: only a packer is refused for size.
#[tokio::test]
async fn a_correction_that_overflows_the_window_of_an_unpacked_call_is_an_unusable_answer() {
    let llm = Recorder::answering_first(4_000, &["first"]);
    let reason = "Too vague. ".repeat(1_100);
    let error = complete_checked_request(
        &llm,
        &probe(),
        first_request(),
        None,
        None,
        refusing_with(reason.clone()),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, AppError::ModelAnswerUnusable(given) if *given == reason),
        "{error:?}"
    );
    assert_eq!(llm.sent().len(), 1, "no correction was sent");
}

fn authoring() -> Option<ReasonFirst<'static>> {
    Some(ReasonFirst {
        kind: CallKind::Authoring,
        subject: "the explanation",
        brief: BRIEF,
    })
}

fn asking(reasoning: Option<ReasonFirst<'static>>) -> Asking<'static> {
    Asking {
        progress: None,
        reasoning,
    }
}

fn draft_requests(sent: &[CompletionRequest]) -> usize {
    sent.iter()
        .filter(|request| is_draft_request(request))
        .count()
}

#[tokio::test]
async fn a_layer_request_is_drafted_then_answered_from_its_draft() -> Result<()> {
    let llm = Recorder::new(32_000);
    let sent = ask::Transport::send(&asking(authoring()), &llm, first_request()).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent();
    assert_eq!(requests.len(), 2, "one prose step, one answer step");
    assert!(is_draft_request(&requests[0]));
    assert!(!is_draft_request(&requests[1]));
    assert_eq!(sent.request.task(), answer_step_task());
    assert!(sent
        .request
        .history()
        .iter()
        .any(|item| item.role == "assistant" && item.content == DRAFT));
    assert!(messages(&requests[1]).contains(&("assistant", DRAFT)));
    Ok(())
}

#[tokio::test]
async fn a_layer_request_without_reasoning_is_sent_in_one_step() -> Result<()> {
    let llm = Recorder::new(32_000);
    let request = first_request();
    let sent = ask::Transport::send(&asking(None), &llm, request.clone()).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        messages(&requests[0]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    assert_eq!(sent.request.instructions(), request.instructions());
    assert_eq!(sent.request.task(), request.task());
    assert_eq!(sent.request.history().len(), request.history().len());
    assert_eq!(sent.request.output_tokens(), request.output_tokens());
    Ok(())
}

#[tokio::test]
async fn a_thinking_layer_request_is_asked_in_one_step() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    llm.thinks = true;
    ask::Transport::send(&asking(authoring()), &llm, first_request()).await?;
    let requests = llm.sent();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        messages(&requests[0]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    Ok(())
}

#[tokio::test]
async fn a_declined_draft_is_answered_in_one_step() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    llm.draft = CompletionResponse {
        text: "Sunlight scatters".into(),
        finish_reason: "refusal".into(),
        ..Default::default()
    };
    let request = first_request();
    let sent = ask::Transport::send(&asking(authoring()), &llm, request.clone()).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent();
    assert_eq!(requests.len(), 2, "the draft, then the one-step request");
    assert_eq!(
        messages(&requests[1]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    assert_eq!(sent.request.task(), request.task());
    assert!(sent.request.history().is_empty());
    Ok(())
}

/// Cuts its first prose step off at the output limit and completes the second.
struct CutsDraftOnce {
    sent: Mutex<Vec<CompletionRequest>>,
}

#[async_trait::async_trait]
impl LLMPort for CutsDraftOnce {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let mut sent = self.sent.lock().unwrap();
        sent.push(request.clone());
        if request.schema().is_some() {
            return Ok(CompletionResponse::from_text(ANSWER));
        }
        if sent.len() == 1 {
            return Ok(CompletionResponse {
                text: "Sunlight scatters off air molecules, and".into(),
                finish_reason: "length".into(),
                ..Default::default()
            });
        }
        Ok(CompletionResponse::from_text(DRAFT))
    }
    fn model_name(&self) -> &str {
        "cuts-draft-once"
    }
    fn max_context_tokens(&self) -> usize {
        128_000
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

#[tokio::test]
async fn a_cut_off_draft_is_asked_for_once_more_with_twice_the_room() -> Result<()> {
    let llm = CutsDraftOnce {
        sent: Mutex::new(Vec::new()),
    };
    let sent = ask::Transport::send(&asking(authoring()), &llm, first_request()).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent.lock().unwrap();
    assert_eq!(
        requests.len(),
        3,
        "the draft, the draft with twice the room, the answer"
    );
    assert!(is_draft_request(&requests[0]) && is_draft_request(&requests[1]));
    assert_eq!(
        requests[1].max_output_tokens(),
        requests[0].max_output_tokens().map(|tokens| tokens * 2)
    );
    assert!(messages(&requests[2]).contains(&("assistant", DRAFT)));
    Ok(())
}

/// A contract of the layer whose request carries no evidence, so it can be drafted.
struct Brief;

impl Contract for Brief {
    const ID: ContractId = ContractId::new("structured-call-brief");
    type Input = NoteInput;
}

impl Answered for Brief {
    type Answer = One<Note>;
    const ALONE: Alone = Alone::Pending;

    fn says(_input: &NoteInput, _showing: &mut Showing<'_>) -> Result<Says> {
        Ok(Says::new(SYSTEM, "Write one note about the tide tables."))
    }
}

#[tokio::test]
async fn a_follow_up_is_sent_as_the_one_step_it_is() -> Result<()> {
    let llm = Recorder::answering_first(32_000, &["not an answer"]);
    let input = SampleValue::fixture(&mut Marks::new());
    ask::ask::<Brief>(
        &llm,
        &asking(authoring()),
        &mut Scope::for_question(),
        &input,
        &model_call::answer_options(),
    )
    .await?;

    let requests = llm.sent();
    assert_eq!(requests.len(), 3, "the draft, the answer, the follow-up");
    assert!(is_draft_request(&requests[0]));
    assert!(!is_draft_request(&requests[1]));
    assert!(!is_draft_request(&requests[2]));
    let (answered, followed) = (messages(&requests[1]), messages(&requests[2]));
    assert!(followed.len() > answered.len());
    assert_eq!(answered, followed[..answered.len()].to_vec());
    Ok(())
}

#[tokio::test]
async fn an_unanswered_request_lets_its_saved_draft_go() -> Result<()> {
    for (unanswered, drafts) in [(false, 1), (true, 2)] {
        let (database, jobs, job_id, lesson) = lesson_job().await?;
        let llm = Recorder::new(32_000);
        let transport = asking(authoring());
        lesson_drafts::run(&database, &jobs, &job_id, &lesson, async {
            let request = first_request();
            ask::Transport::send(&transport, &llm, request.clone()).await?;
            if unanswered {
                ask::Transport::unanswered(&transport, &llm, &request).await?;
            }
            ask::Transport::send(&transport, &llm, request).await
        })
        .await?;
        assert_eq!(
            draft_requests(&llm.sent()),
            drafts,
            "unanswered: {unanswered}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_unusable_answer_step_clears_the_saved_draft_while_a_network_error_keeps_it(
) -> Result<()> {
    struct Case {
        label: &'static str,
        answer_error: fn() -> AppError,
        expected_retry_drafts: usize,
    }
    let cases = [
        Case {
            label: "unusable",
            answer_error: || AppError::ModelAnswerUnusable("answer could not be used".into()),
            expected_retry_drafts: 1,
        },
        Case {
            label: "network",
            answer_error: || AppError::Network("fixture connection dropped".into()),
            expected_retry_drafts: 0,
        },
    ];
    for case in cases {
        let Case {
            label,
            answer_error,
            expected_retry_drafts,
        } = case;
        let (database, jobs, job_id, lesson) = lesson_job().await?;
        let transport = asking(authoring());

        let mut failing = Recorder::new(32_000);
        failing.answer_error = Some(answer_error);
        let first = lesson_drafts::run(
            &database,
            &jobs,
            &job_id,
            &lesson,
            ask::Transport::send(&transport, &failing, first_request()),
        )
        .await;
        assert!(first.is_err(), "{label}: expected answer step error");
        assert_eq!(
            failing.sent().len(),
            2,
            "{label}: one draft and one failed answer step"
        );

        let retried = Recorder::new(32_000);
        let sent = lesson_drafts::run(
            &database,
            &jobs,
            &job_id,
            &lesson,
            ask::Transport::send(&transport, &retried, first_request()),
        )
        .await?;
        assert_eq!(sent.text, ANSWER);
        assert_eq!(
            draft_requests(&retried.sent()),
            expected_retry_drafts,
            "{label}: unexpected draft count on retry"
        );
        assert_eq!(
            retried.sent().len(),
            expected_retry_drafts + 1,
            "{label}: unexpected total requests on retry"
        );
    }
    Ok(())
}

#[tokio::test]
async fn streamed_draft_step_uses_the_window_leaving_only_step_two_headroom() -> Result<()> {
    let llm = Recorder::new(32_000);
    let progress = OutlineProgress::default();
    let request = model_call::structured(SYSTEM, PROMPT.into(), schema(), 1000);
    let transport = Asking {
        progress: Some(&progress),
        reasoning: authoring(),
    };
    let sent = ask::Transport::send(&transport, &llm, request).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent();
    assert_eq!(requests.len(), 2, "one prose draft, one structured answer");
    let draft_cap = requests[0].max_output_tokens().unwrap() as usize;
    let answer_cap = requests[1].max_output_tokens().unwrap() as usize;
    assert!(
        draft_cap > 20_000,
        "streamed draft should fill the Step-2-fitting window instead of capping at 1000, got {draft_cap}"
    );
    assert!(
        draft_cap < answer_cap,
        "draft ({draft_cap}) should leave Step 2's answer reservation and framing headroom below answer ({answer_cap})"
    );
    Ok(())
}

#[tokio::test]
async fn a_non_empty_cut_off_draft_in_steps_is_kept_for_step_two() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    let partial_draft = "Sunlight scatters off air molecules, and blue light";
    llm.draft = CompletionResponse {
        text: partial_draft.into(),
        finish_reason: "length".into(),
        ..Default::default()
    };
    let sent = ask::Transport::send(&asking(authoring()), &llm, first_request()).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent();
    assert_eq!(
        requests.len(),
        3,
        "the draft, the draft retried with twice the room, and Step 2 using the partial draft"
    );
    assert!(is_draft_request(&requests[0]) && is_draft_request(&requests[1]));
    assert!(!is_draft_request(&requests[2]));
    assert!(messages(&requests[2]).contains(&("assistant", partial_draft)));
    Ok(())
}

#[tokio::test]
async fn an_empty_cut_off_draft_in_steps_falls_back_to_one_step() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    llm.draft = CompletionResponse {
        text: "   ".into(),
        finish_reason: "length".into(),
        ..Default::default()
    };
    let sent = ask::Transport::send(&asking(authoring()), &llm, first_request()).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent();
    assert_eq!(
        requests.len(),
        3,
        "the draft, the draft retried with twice the room, then one-step fallback"
    );
    assert_eq!(
        messages(&requests[2]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );
    Ok(())
}

#[tokio::test]
async fn a_model_with_native_thinking_sends_one_request_with_thinking_on() -> Result<()> {
    let mut llm = Recorder::new(32_000);
    llm.native_thinking = true;

    let sent = ask::Transport::send(&asking(authoring()), &llm, first_request()).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent();
    assert_eq!(requests.len(), 1, "no separate prose draft step");
    assert_eq!(
        requests[0].schema().map(|schema| schema.as_json()),
        Some(&schema())
    );
    assert_eq!(requests[0].thinking, ThinkingMode::On);
    // `first_request()` explicitly sets `ANSWER_EFFORT` ("low"), which is preserved.
    assert_eq!(requests[0].reasoning_effort.as_deref(), Some("low"));
    assert_eq!(
        messages(&requests[0]),
        vec![("system", SYSTEM), ("user", PROMPT)]
    );

    // When `reasoning_effort` is unset (as in `ask::` contracts), native thinking
    // defaults to "medium" so models like Qwen 3.8 do not fall back to "xhigh".
    let mut llm_unset = Recorder::new(32_000);
    llm_unset.native_thinking = true;
    let mut unset_request = first_request();
    unset_request.call.reasoning_effort = None;
    ask::Transport::send(&asking(authoring()), &llm_unset, unset_request).await?;
    assert_eq!(llm_unset.sent()[0].thinking, ThinkingMode::On);
    assert_eq!(
        llm_unset.sent()[0].reasoning_effort.as_deref(),
        Some("medium")
    );

    // Same behavior through `complete_reasoned_json` (`complete_checked_request`).
    let mut llm_direct = Recorder::new(32_000);
    llm_direct.native_thinking = true;
    assert_eq!(call(&llm_direct, CallKind::Authoring).await?, ANSWER);
    let direct_requests = llm_direct.sent();
    assert_eq!(direct_requests.len(), 1);
    assert_eq!(direct_requests[0].thinking, ThinkingMode::On);
    assert_eq!(direct_requests[0].reasoning_effort.as_deref(), Some("low"));

    // A classifier or non-reasoning call does not force ThinkingMode::On.
    let mut llm_plain = Recorder::new(32_000);
    llm_plain.native_thinking = true;
    ask::Transport::send(&asking(None), &llm_plain, first_request()).await?;
    assert_eq!(llm_plain.sent()[0].thinking, ThinkingMode::Off);
    Ok(())
}

#[tokio::test]
async fn a_model_without_native_thinking_keeps_two_step_prose_draft() -> Result<()> {
    let llm = Recorder::new(32_000);
    assert!(!llm.thinks_before_answering());
    assert!(!llm.supports_native_thinking());

    let sent = ask::Transport::send(&asking(authoring()), &llm, first_request()).await?;
    assert_eq!(sent.text, ANSWER);

    let requests = llm.sent();
    assert_eq!(requests.len(), 2, "one prose draft, one structured answer");
    assert!(is_draft_request(&requests[0]));
    assert!(!is_draft_request(&requests[1]));
    assert_eq!(requests[0].thinking, ThinkingMode::Off);
    assert_eq!(requests[1].thinking, ThinkingMode::Off);
    Ok(())
}

#[tokio::test]
async fn two_step_calls_share_a_per_call_cache_key_across_steps() -> Result<()> {
    let llm = Recorder::new(32_000);
    let request_a = model_call::structured(SYSTEM, "Task A".into(), schema(), 1000);
    let request_b = model_call::structured(SYSTEM, "Task B".into(), schema(), 1000);

    ask::Transport::send(&asking(authoring()), &llm, request_a).await?;
    ask::Transport::send(&asking(authoring()), &llm, request_b).await?;

    let requests = llm.sent();
    assert_eq!(requests.len(), 4);
    assert!(requests[0].cache_key.is_some());
    assert_eq!(requests[0].cache_key, requests[1].cache_key);
    assert!(requests[2].cache_key.is_some());
    assert_eq!(requests[2].cache_key, requests[3].cache_key);
    assert_ne!(requests[0].cache_key, requests[2].cache_key);
    Ok(())
}
