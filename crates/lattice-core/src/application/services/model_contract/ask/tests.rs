use crate::application::ports::{ModelCapabilities as _, TokenCounting as _};

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::*;
use crate::application::ports::llm_port::{CompletionInput, CompletionRequest, CompletionResponse};
use crate::application::services::model_contract::shape::{Authored, Fields, Form, New as Items};
use crate::application::services::model_contract::shown::Drawn;
use crate::application::services::model_contract::ContractId;

const STOP: &str = "stop";
const LENGTH: &str = "length";
const REFUSAL: &str = "refusal";

const BAD_REASON: &str = "Bad is not a colour.";
const BAD_TOLD: &str = "Bad is not a colour. Answer again.";

/// A reason written without a full stop must not run into the instruction after it.
#[test]
fn a_correction_ends_the_reason_before_it_asks_again() {
    let told = |why: Why| super::diagnostics::told(&why, "").map(|correction| correction.told);
    assert_eq!(
        told(Why::Refused("the reply holds no verdict".into())).as_deref(),
        Some("the reply holds no verdict. Answer again.")
    );
    assert_eq!(
        told(Why::Refused("Which one?".into())).as_deref(),
        Some("Which one? Answer again.")
    );
}

#[derive(Debug, Clone, PartialEq)]
struct Tile(u32);

impl Kind for Tile {
    const PREFIX: &'static str = "t";
    const DRAWN: Drawn = Drawn::Name;
    type Ref = u32;

    fn reference(&self) -> u32 {
        self.0
    }
}

fn tiles(n: u32) -> Vec<Tile> {
    (1..=n).map(Tile).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Input {
    open: Vec<u32>,
    settled: Vec<(u32, String)>,
    fills: bool,
    pad: usize,
}

impl Input {
    fn of(open: &[u32]) -> Self {
        Self {
            open: open.to_vec(),
            settled: Vec::new(),
            fills: false,
            pad: 0,
        }
    }
}

fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
    let things: Vec<Tile> = input.open.iter().map(|n| Tile(*n)).collect();
    let shown = showing.show(&things)?;
    let list = shown
        .iter()
        .map(|(handle, tile)| {
            format!(
                "{} is tile {}{}",
                handle.bracketed(),
                tile.0,
                "x".repeat(input.pad)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let facts = input
        .settled
        .iter()
        .map(|(n, word)| format!("tile {n} is {word}"))
        .collect::<Vec<_>>()
        .join("; ");
    let mut says = Says::new(
        "You judge tiles.",
        format!("Judge these tiles.\n{list}\nSettled so far: {facts}"),
    );
    says.output_tokens = 100;
    says.output_fills_window = input.fills;
    Ok(says)
}

fn refuse(statement: &str) -> std::result::Result<(), Refusal> {
    if statement == "bad" {
        Err(Refusal(BAD_REASON.into()))
    } else {
        Ok(())
    }
}

/// One word per tile, written `t1=red` on a line of its own.
struct Verdicts;

impl Shape for Verdicts {
    type Statement = String;

    fn schema(_showing: &Showing<'_>, _pointers: Held) -> Option<Schema> {
        None
    }
}

impl PerItem for Verdicts {
    type Item = Tile;

    fn read(written: &Written<'_>, showing: &Showing<'_>) -> Vec<(Picked<Tile>, Settled<String>)> {
        let lines: Vec<(&str, &str)> = written
            .text
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();
        showing
            .shown::<Tile>()
            .into_iter()
            .map(|picked| {
                let name = picked.handle.written();
                let words: Vec<&str> = lines
                    .iter()
                    .filter(|(handle, _)| *handle == name)
                    .map(|(_, word)| *word)
                    .collect();
                let settled = match words.as_slice() {
                    [word] => Settled::Answered((*word).to_owned()),
                    [first, rest @ ..] if rest.iter().all(|word| word == first) => {
                        Settled::Answered((*first).to_owned())
                    }
                    [_, ..] => Settled::Unanswered(Why::Contradicted(format!(
                        "You gave {name} two different words."
                    ))),
                    [] => match written.ended {
                        Ended::Complete if lines.is_empty() => Settled::Unanswered(Why::NotRead),
                        Ended::Complete => Settled::Unanswered(Why::Missing),
                        Ended::CutOff => Settled::Unanswered(Why::CutOff),
                        Ended::Declined => Settled::Unanswered(Why::Declined),
                    },
                };
                (picked, settled)
            })
            .collect()
    }
}

/// The whole text is the one word.
struct Word;

impl Shape for Word {
    type Statement = String;

    fn schema(_showing: &Showing<'_>, _pointers: Held) -> Option<Schema> {
        None
    }
}

impl Single for Word {
    fn read(written: &Written<'_>, _showing: &Showing<'_>) -> Settled<String> {
        let text = written.text.trim();
        match written.ended {
            Ended::Complete if text.is_empty() => Settled::Unanswered(Why::NotRead),
            Ended::Complete => Settled::Answered(text.to_owned()),
            Ended::CutOff => Settled::Unanswered(Why::CutOff),
            Ended::Declined => Settled::Unanswered(Why::Declined),
        }
    }
}

/// New words, written `+ red` on a line of their own.
struct Names;

impl Shape for Names {
    type Statement = String;

    fn schema(_showing: &Showing<'_>, _pointers: Held) -> Option<Schema> {
        None
    }
}

impl Listed for Names {
    fn read(written: &Written<'_>, _showing: &Showing<'_>) -> Found<String> {
        let items: Vec<String> = written
            .text
            .lines()
            .filter_map(|line| line.strip_prefix("+ "))
            .map(str::to_owned)
            .collect();
        let left_out = written
            .text
            .lines()
            .filter(|line| line.starts_with("- "))
            .count();
        let rest = match written.ended {
            Ended::Complete
                if items.is_empty() && left_out == 0 && !written.text.trim().is_empty() =>
            {
                Some(Why::NotRead)
            }
            Ended::Complete => None,
            Ended::CutOff => Some(Why::CutOff),
            Ended::Declined => Some(Why::Declined),
        };
        Found {
            items,
            rest,
            left_out,
            unread_why: None,
        }
    }
}

macro_rules! contract {
    ($name:ident, $id:literal, $shape:ty, $alone:expr) => {
        struct $name;

        impl Contract for $name {
            const ID: ContractId = ContractId::new($id);
            type Input = Input;
        }

        impl Answered for $name {
            type Answer = $shape;
            const ALONE: Alone = $alone;

            fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
                says(input, showing)
            }

            fn prose(statement: &String) -> Vec<&str> {
                vec![statement]
            }

            fn accept(_input: &Input, statement: &String) -> std::result::Result<(), Refusal> {
                refuse(statement)
            }
        }
    };
}

contract!(Each, "test-each", Verdicts, Alone::Pending);
contract!(EachFails, "test-each-fails", Verdicts, Alone::Fails);
contract!(One, "test-one", Word, Alone::Pending);
contract!(OneFails, "test-one-fails", Word, Alone::Fails);
contract!(New, "test-new", Names, Alone::Pending);
contract!(NewFails, "test-new-fails", Names, Alone::Fails);

type Responder = Box<dyn Fn(&str) -> (String, &'static str) + Send + Sync>;
type TooLarge = Box<dyn Fn(&str) -> bool + Send + Sync>;
type Holds = Box<dyn Fn(&Schema) -> bool + Send + Sync>;

/// A model that returns queued replies, then the responder's, then the fallback, and records every request.
struct Script {
    window: usize,
    replies: Mutex<VecDeque<(String, &'static str)>>,
    responder: Option<Responder>,
    fallback: Option<(String, &'static str)>,
    seen: Mutex<Vec<CompletionRequest>>,
    enforcing: bool,
    enforces_where: Option<Holds>,
    fail_at: Option<usize>,
    too_large: Option<TooLarge>,
}

impl Script {
    fn new(replies: &[(&str, &'static str)]) -> Self {
        Self {
            window: 32_768,
            replies: Mutex::new(
                replies
                    .iter()
                    .map(|(text, finish)| ((*text).to_owned(), *finish))
                    .collect(),
            ),
            responder: None,
            fallback: None,
            seen: Mutex::new(Vec::new()),
            enforcing: false,
            enforces_where: None,
            fail_at: None,
            too_large: None,
        }
    }

    fn always(mut self, text: &str, finish: &'static str) -> Self {
        self.fallback = Some((text.to_owned(), finish));
        self
    }

    fn responding(
        mut self,
        responder: impl Fn(&str) -> (String, &'static str) + Send + Sync + 'static,
    ) -> Self {
        self.responder = Some(Box::new(responder));
        self
    }

    fn enforcing(mut self) -> Self {
        self.enforcing = true;
        self
    }

    /// Enforces exactly the schemas `holds` says it does.
    fn enforcing_where(mut self, holds: impl Fn(&Schema) -> bool + Send + Sync + 'static) -> Self {
        self.enforces_where = Some(Box::new(holds));
        self
    }

    fn failing_at(mut self, send: usize) -> Self {
        self.fail_at = Some(send);
        self
    }

    /// Refuses, as too large for the window, every request whose prompt `too_large` says is.
    fn refusing_for_size(
        mut self,
        too_large: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.too_large = Some(Box::new(too_large));
        self
    }

    fn window(mut self, tokens: usize) -> Self {
        self.window = tokens;
        self
    }

    fn requests(&self) -> Vec<CompletionRequest> {
        self.seen.lock().unwrap().clone()
    }

    fn sent(&self) -> usize {
        self.requests().len()
    }

    fn prompt(&self, index: usize) -> String {
        prompt_of(&self.requests()[index])
    }
}

fn prompt_of(request: &CompletionRequest) -> String {
    request
        .input()
        .iter()
        .filter_map(|item| match item {
            CompletionInput::Message { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[async_trait]
impl crate::application::ports::CompletionPort for Script {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let number = {
            let mut seen = self.seen.lock().unwrap();
            seen.push(request.clone());
            seen.len()
        };
        if self.fail_at == Some(number) {
            return Err(AppError::Network("the model is unreachable".into()));
        }
        if let Some(too_large) = &self.too_large {
            if too_large(&prompt_of(request)) {
                return Err(AppError::PromptExceedsWindow {
                    prompt_tokens: 40_000,
                    window: self.window,
                    counted_exactly: true,
                    message: "the request is over the window".into(),
                });
            }
        }
        let queued = self.replies.lock().unwrap().pop_front();
        let (text, finish) = if let Some(reply) = queued {
            reply
        } else if let Some(responder) = &self.responder {
            responder(&prompt_of(request))
        } else if let Some((text, finish)) = &self.fallback {
            (text.clone(), *finish)
        } else {
            return Err(AppError::InternalError("the script ran out".into()));
        };
        Ok(CompletionResponse {
            finish_reason: finish.into(),
            ..CompletionResponse::from_text(text)
        })
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl crate::application::ports::ModelCapabilities for Script {
    fn model_name(&self) -> &str {
        "script"
    }

    fn max_context_tokens(&self) -> usize {
        self.window
    }

    fn enforces(&self, schema: &Schema) -> bool {
        match &self.enforces_where {
            Some(holds) => holds(schema),
            None => self.enforcing,
        }
    }
}

impl crate::application::ports::TokenCounting for Script {}

impl crate::application::ports::BackendTelemetry for Script {}

impl crate::application::ports::PromptCacheControl for Script {}

/// A transport that drafts first and then answers from the draft: two
/// requests per send, one per follow-up.
struct Drafting;

#[async_trait]
impl Transport for Drafting {
    async fn send(&self, llm: &dyn LLMPort, request: GroundedRequest) -> Result<Sent> {
        let draft = grounded_generation::generate(llm, request.draft_step("Think first.")).await?;
        let answer = request.answer_step(
            "Now answer.",
            "Answer from your draft.",
            "Think first.",
            &draft.text,
        );
        Plain.send(llm, answer).await
    }

    async fn follow(&self, llm: &dyn LLMPort, step: Followup) -> Result<Sent> {
        Plain.follow(llm, step).await
    }
}

fn rows(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(handle, word)| format!("{handle}={word}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Answers `ok` for every tile the prompt lists.
fn answer_all(prompt: &str) -> (String, &'static str) {
    let text = prompt
        .lines()
        .filter_map(|line| line.strip_prefix('['))
        .filter_map(|line| line.split_once(']'))
        .filter(|(_, tail)| tail.starts_with(" is tile"))
        .map(|(handle, _)| format!("{handle}=ok"))
        .collect::<Vec<_>>()
        .join("\n");
    (text, STOP)
}

fn listed(prompt: &str) -> usize {
    prompt.matches(" is tile ").count()
}

type Calls = Mutex<Vec<(Vec<u32>, Vec<(u32, String)>)>>;

fn answered(words: &[&str]) -> Vec<Settled<String>> {
    words
        .iter()
        .map(|word| Settled::Answered((*word).to_owned()))
        .collect()
}

macro_rules! each_runner {
    ($name:ident, $contract:ty) => {
        async fn $name(
            script: &Script,
            things: &[Tile],
            calls: &Calls,
            pad: usize,
            facts: bool,
        ) -> Result<Vec<Settled<String>>> {
            let mut scope = Scope::for_question();
            ask_each::<$contract>(
                script,
                &Plain,
                &mut scope,
                things,
                |open: &[&Tile], entries: &[(Picked<Tile>, String)]| {
                    let settled: Vec<(u32, String)> = entries
                        .iter()
                        .map(|(picked, word)| (picked.reference, word.clone()))
                        .collect();
                    let open: Vec<u32> = open.iter().map(|tile| tile.0).collect();
                    calls.lock().unwrap().push((open.clone(), settled.clone()));
                    Input {
                        open,
                        settled: if facts { settled } else { Vec::new() },
                        fills: false,
                        pad,
                    }
                },
                &CallOptions::default(),
            )
            .await
        }
    };
}

each_runner!(run_each, Each);
each_runner!(run_each_fails, EachFails);

macro_rules! one_runner {
    ($name:ident, $contract:ty) => {
        async fn $name(script: &Script, input: &Input) -> Result<Settled<String>> {
            let mut scope = Scope::for_question();
            ask::<$contract>(script, &Plain, &mut scope, input, &CallOptions::default()).await
        }
    };
}

one_runner!(run_one, One);
one_runner!(run_one_fails, OneFails);

struct OneDefault;

impl Contract for OneDefault {
    const ID: ContractId = ContractId::new("test-one-default");
    type Input = Input;
}

impl Answered for OneDefault {
    type Answer = Word;
    const ALONE: Alone = Alone::Pending;

    fn says(_input: &Input, _showing: &mut Showing<'_>) -> Result<Says> {
        Ok(Says::new("You judge tiles.", "Judge the tile."))
    }

    fn accept(_input: &Input, statement: &String) -> std::result::Result<(), Refusal> {
        refuse(statement)
    }
}

one_runner!(run_one_default, OneDefault);

struct OneHalf;

impl Contract for OneHalf {
    const ID: ContractId = ContractId::new("test-one-half");
    type Input = Input;
}

impl Answered for OneHalf {
    type Answer = Word;
    const ALONE: Alone = Alone::Pending;

    fn says(_input: &Input, _showing: &mut Showing<'_>) -> Result<Says> {
        let mut says = Says::new("You judge tiles.", "Judge the tile.");
        says.output_tokens = HALF_WINDOW;
        Ok(says)
    }

    fn accept(_input: &Input, statement: &String) -> std::result::Result<(), Refusal> {
        refuse(statement)
    }
}

const HALF_WINDOW: usize = 2_000;

one_runner!(run_one_half, OneHalf);

macro_rules! new_runner {
    ($name:ident, $contract:ty) => {
        async fn $name(script: &Script, limit: usize) -> Result<Found<String>> {
            let mut scope = Scope::for_question();
            let asking_after = |standing: &[String]| Input {
                open: Vec::new(),
                settled: standing
                    .iter()
                    .enumerate()
                    .map(|(index, word)| (u32::try_from(index).unwrap_or(0), word.clone()))
                    .collect(),
                fills: false,
                pad: 0,
            };
            ask_new::<$contract>(
                script,
                &Plain,
                &mut scope,
                asking_after(&[]),
                |standing: &[String]| (standing.len() < limit).then(|| asking_after(standing)),
                &CallOptions::default(),
            )
            .await
        }
    };
}

new_runner!(run_new, New);
new_runner!(run_new_fails, NewFails);

fn no_calls() -> Calls {
    Mutex::new(Vec::new())
}

// One subject.

#[tokio::test]
async fn an_answered_single_settles_in_one_tagged_send() {
    let script = Script::new(&[("ok", STOP)]);
    let settled = run_one(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Answered("ok".to_owned()));
    assert_eq!(script.sent(), 1);
    let request = &script.requests()[0];
    assert_eq!(request.contract().map(|call| call.id), Some(One::ID));
}

#[tokio::test]
async fn a_refusal_gets_one_correction_quoting_the_reason() {
    let script = Script::new(&[("bad", STOP), ("good", STOP)]);
    let settled = run_one(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Answered("good".to_owned()));
    assert_eq!(script.sent(), 2);
    let correction = script.prompt(1);
    assert!(correction.contains(BAD_TOLD), "{correction}");
    assert!(
        correction.contains("bad"),
        "the refused answer is in the history"
    );
}

#[tokio::test]
async fn a_second_refusal_settles_unanswered_with_the_last_reason() {
    let script = Script::new(&[("bad", STOP), ("bad", STOP)]);
    let settled = run_one(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(
        settled,
        Settled::Unanswered(Why::Refused(BAD_REASON.to_owned()))
    );
    assert_eq!(script.sent(), 2);
}

#[tokio::test]
async fn an_unreadable_answer_is_corrected_once() {
    let script = Script::new(&[("", STOP), ("ok", STOP)]);
    let settled = run_one(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Answered("ok".to_owned()));
    assert!(script.prompt(1).contains(NOT_READ));
}

#[tokio::test]
async fn a_not_read_correction_includes_the_compact_json_schema_when_present() {
    let script = Script::new(&[("not-json", STOP), (POINTS_AT_A_TILE, STOP)]);
    let found = run_pointing(&script).await;
    assert_eq!(found.items.len(), 1);
    let retry_prompt = script.prompt(1);
    assert!(retry_prompt.contains(NOT_READ), "{retry_prompt}");
    assert!(
        retry_prompt.contains("Follow this exact JSON schema:"),
        "{retry_prompt}"
    );
    assert!(retry_prompt.contains("\"items\""), "{retry_prompt}");
    assert!(retry_prompt.contains("\"tile\""), "{retry_prompt}");
}

#[tokio::test]
async fn a_not_read_correction_reports_missing_and_unexpected_fields_and_does_not_drop_large_schemas(
) {
    let script = Script::new(&[(r#"{"wrongKey": []}"#, STOP), (POINTS_AT_A_TILE, STOP)]);
    let found = run_pointing(&script).await;
    assert_eq!(found.items.len(), 1);
    let retry_prompt = script.prompt(1);
    assert!(
        retry_prompt.contains("Problems with your previous answer:"),
        "{retry_prompt}"
    );
    assert!(
        retry_prompt.contains("items: missing required field"),
        "{retry_prompt}"
    );
    assert!(
        retry_prompt.contains("root: unexpected field(s): wrongKey"),
        "{retry_prompt}"
    );

    let draft_like_schema = serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["ideas", "guidedPractice", "independentPractice", "reflection", "recap", "questions"],
        "properties": {
            "ideas": {"type": "array", "minItems": 2, "maxItems": 3},
            "guidedPractice": {
                "type": "object",
                "additionalProperties": false,
                "required": ["title", "body", "rubric"],
                "properties": {
                    "title": {"type": "string"},
                    "body": {"type": "string"},
                    "rubric": {"type": "array"}
                }
            },
            "independentPractice": {"type": "object"},
            "reflection": {"type": "object"},
            "recap": {"type": "object"},
            "questions": {"type": "array"}
        }
    });
    let mismatches: Vec<String> = super::fitting::describe_schema_mismatches(
        r#"{"ideas": [1], "guidedPractice": {"title": "G", "body": "B"}, "rubric": []}"#,
        &draft_like_schema,
    )
    .iter()
    .map(super::super::shape::FieldError::format)
    .collect();
    for expected in [
        "independentPractice: missing required field",
        "reflection: missing required field",
        "recap: missing required field",
        "questions: missing required field",
        "root: unexpected field(s): rubric",
        "ideas: has 1 item(s), expected at least 2",
        "guidedPractice.rubric: missing required field",
    ] {
        assert!(
            mismatches.iter().any(|m| m.contains(expected)),
            "missing '{expected}' in {mismatches:?}"
        );
    }
}

#[tokio::test]
async fn anyof_mismatches_report_branch_details_and_refused_includes_problems_without_schema() {
    let anyof_schema = serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["items"],
        "properties": {
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["finding"],
                    "properties": {
                        "finding": {
                            "anyOf": [
                                {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "required": ["kind", "statement", "otherStatement"],
                                    "properties": {
                                        "kind": {"type": "string", "enum": ["contradiction"]},
                                        "statement": {"type": "string", "enum": ["u1", "u2"]},
                                        "otherStatement": {"type": "string", "enum": ["u1", "u2"]}
                                    }
                                },
                                {
                                    "type": "object",
                                    "additionalProperties": false,
                                    "required": ["kind", "words", "what"],
                                    "properties": {
                                        "kind": {"type": "string", "enum": ["unseen"]},
                                        "words": {"type": "string", "enum": ["u1", "u2"]},
                                        "what": {"type": "string"}
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        }
    });

    let bad_reply = serde_json::json!({
        "items": [
            {"finding": {"kind": "contradiction", "statement": "BAD", "otherStatement": "u1"}},
            {"finding": {"kind": "unseen", "words": "u2", "what": false}}
        ]
    })
    .to_string();

    let mismatches: Vec<String> =
        super::fitting::describe_schema_mismatches(&bad_reply, &anyof_schema)
            .iter()
            .map(super::super::shape::FieldError::format)
            .collect();
    assert!(
        mismatches.iter().any(|m| m.contains(
            r#"items[0].finding.statement: value "BAD" is not in allowed enum ["u1", "u2"]"#
        )),
        "{mismatches:?}"
    );
    assert!(
        mismatches
            .iter()
            .any(|m| m.contains(r#"items[1].finding.what: expected "string", got boolean"#)),
        "{mismatches:?}"
    );

    let mut request = GroundedRequest::of("sys".into(), "task".into());
    request.schema =
        Some(crate::application::services::model_contract::shape::Schema::made(anyof_schema));
    let correction = super::diagnostics::Correction {
        told: "cites names none of the things shown: name at least one. Answer again.".to_owned(),
        restate_schema: false,
        is_refusal: true,
    };
    let refused_prompt = super::fitting::correction_for(
        &Script::new(&[]),
        &Sent {
            request,
            text: bad_reply,
            finish: Finish::Complete,
            usage: Usage::default(),
            first_token_logprobs: None,
        },
        &correction,
        None,
        &[],
    )
    .await
    .unwrap();
    let user_msg = refused_prompt.request().task();
    assert!(
        user_msg.contains("Problems with your previous answer:"),
        "{user_msg}"
    );
    assert!(
        user_msg.contains("items[0].finding.statement"),
        "{user_msg}"
    );
    assert!(
        !user_msg.contains("Follow this exact JSON schema:"),
        "{user_msg}"
    );
}

#[test]
fn jsonschema_reports_all_constraints_root_combinators_and_caps_at_limit() {
    let strict_schema = serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["label", "code", "count", "tags", "handle", "mixed"],
        "properties": {
            "label": {"type": "string", "minLength": 3, "maxLength": 5},
            "code": {"type": "string", "pattern": "^[A-Z]{2}$"},
            "count": {"type": "integer", "minimum": 1, "maximum": 10},
            "tags": {"type": "array", "minItems": 2, "maxItems": 2, "uniqueItems": true, "items": {"const": "ok"}},
            "handle": {"type": "string", "enum": ["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9"]},
            "mixed": {"type": ["string", "integer"]}
        }
    });

    let bad_json: Vec<String> =
        super::fitting::describe_schema_mismatches("not json", &strict_schema)
            .iter()
            .map(super::super::shape::FieldError::format)
            .collect();
    assert!(
        bad_json
            .iter()
            .any(|m| m.starts_with("root: reply is not valid JSON")),
        "{bad_json:?}"
    );

    let reply = serde_json::json!({
        "label": "hi",
        "code": "bad",
        "count": 0,
        "tags": ["no", "no", "no"],
        "handle": "s99",
        "mixed": true
    })
    .to_string();
    let issues: Vec<String> = super::fitting::describe_schema_mismatches(&reply, &strict_schema)
        .iter()
        .map(super::super::shape::FieldError::format)
        .collect();
    for expected_substr in [
        "label: string length is shorter than minimum 3",
        "code: value \"bad\" does not match pattern",
        "count: value 0 is less than minimum 1",
        "tags: has 3 item(s), expected at most 2",
        "tags: array items must be unique",
        "tags[0]: expected \"ok\", got \"no\"",
        "handle: value \"s99\" is not in allowed enum [\"s1\", \"s2\", \"s3\", ... (9 allowed), \"s9\"]",
        "mixed: expected one of [\"integer\", \"string\"], got boolean",
    ] {
        assert!(
            issues.iter().any(|issue| issue.contains(expected_substr)),
            "missing '{expected_substr}' in {issues:?}"
        );
    }

    let root_oneof = serde_json::json!({
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "reason"],
                "properties": {
                    "kind": {"type": "string", "const": "skip"},
                    "reason": {"type": "string"}
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["kind", "count"],
                "properties": {
                    "kind": {"type": "string", "const": "keep"},
                    "count": {"type": "integer"}
                }
            }
        ]
    });
    let root_issues: Vec<String> = super::fitting::describe_schema_mismatches(
        r#"{"kind": "keep", "count": "two"}"#,
        &root_oneof,
    )
    .iter()
    .map(super::super::shape::FieldError::format)
    .collect();
    assert!(
        root_issues
            .iter()
            .any(|issue| issue.contains("count: expected \"integer\", got string")),
        "{root_issues:?}"
    );

    let many_schema = serde_json::json!({
        "type": "array",
        "items": {"type": "integer"}
    });
    let thirty_strings = serde_json::Value::Array(vec![serde_json::json!("bad"); 30]).to_string();
    let capped: Vec<String> =
        super::fitting::describe_schema_mismatches(&thirty_strings, &many_schema)
            .iter()
            .map(super::super::shape::FieldError::format)
            .collect();
    assert_eq!(
        capped.len(),
        super::schema_validation::MAX_REPORTED_ISSUES + 1,
        "{capped:?}"
    );
    assert_eq!(
        capped.last().map(String::as_str),
        Some("... and 5 more issue(s).")
    );
}

#[tokio::test]
async fn non_enforcing_backend_still_gets_enum_mismatches_from_validation_schema_on_retry() {
    let script = Script::new(&[(POINTS_AT_NOTHING, STOP), (POINTS_AT_A_TILE, STOP)]);
    assert!(!script.enforces(&Schema::made(serde_json::json!({}))));
    let found = run_pointing(&script).await;
    assert_eq!(found.items.len(), 1);
    let retry_prompt = script.prompt(1);
    assert!(retry_prompt.contains(UNPLACED), "{retry_prompt}");
    assert!(
        retry_prompt.contains("Problems with your previous answer:"),
        "{retry_prompt}"
    );
    assert!(
        retry_prompt.contains(r#"items[0].tile: value "t9" is not in allowed enum ["t1"]"#),
        "{retry_prompt}"
    );
}

#[tokio::test]
async fn prose_wrapped_json_validates_extracted_object_and_missing_field_is_not_duplicated() {
    let script = Script::new(&[
        (
            r#"Here is the answer: {"items":[{"note":"only note"}]}"#,
            STOP,
        ),
        (POINTS_AT_A_TILE, STOP),
    ]);
    let found = run_pointing(&script).await;
    assert_eq!(found.items.len(), 1);
    let retry_prompt = script.prompt(1);
    assert!(
        !retry_prompt.contains("reply is not valid JSON"),
        "tolerant reader parsed the object, so json error must not appear: {retry_prompt}"
    );
    let tile_missing_count = retry_prompt.matches("items[0].tile:").count();
    assert_eq!(
        tile_missing_count, 1,
        "missing field should be reported once at child path, got: {retry_prompt}"
    );
}

#[derive(Debug, Clone, PartialEq)]
struct TimedTile {
    minutes: u32,
    tile: Picked<Tile>,
}

impl Authored for TimedTile {
    fn form() -> Form {
        Form::new().number("minutes").point::<Tile>("tile")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        let minutes = fields.number("minutes")?;
        let tile = fields.point::<Tile>("tile")?;
        Some(Self { minutes, tile })
    }
}

struct TimedPick;

impl Contract for TimedPick {
    const ID: ContractId = ContractId::new("test-timed-pick");
    type Input = Input;
}

impl Answered for TimedPick {
    type Answer = super::super::shape::Value<TimedTile>;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
        says(input, showing)
    }
}

#[tokio::test]
async fn negative_integer_and_field_errors_surface_on_retry_prompt() {
    let script = Script::new(&[
        (r#"{"minutes":-3,"tile":"t9"}"#, STOP),
        (r#"{"minutes":5,"tile":"t1"}"#, STOP),
    ]);
    let mut scope = Scope::for_question();
    let settled = ask::<TimedPick>(
        &script,
        &Plain,
        &mut scope,
        &Input::of(&[1]),
        &CallOptions::default(),
    )
    .await
    .unwrap();
    assert!(
        matches!(settled, Settled::Answered(TimedTile { minutes: 5, .. })),
        "{settled:?}"
    );
    let retry_prompt = script.prompt(1);
    assert!(
        retry_prompt.contains("minutes: expected a non-negative integer, got -3"),
        "{retry_prompt}"
    );
    assert!(
        retry_prompt.contains(r#"tile: value "t9" is not in allowed enum ["t1"]"#),
        "{retry_prompt}"
    );
}

#[tokio::test]
async fn a_cut_off_answer_with_room_gets_exactly_one_larger_send() {
    let script = Script::new(&[("", LENGTH), ("fine", STOP)]);
    let settled = run_one(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Answered("fine".to_owned()));
    let requests = script.requests();
    assert_eq!(requests.len(), 2);
    let first = requests[0].max_output_tokens().unwrap();
    let second = requests[1].max_output_tokens().unwrap();
    assert!(second > first, "{second} should exceed {first}");
    assert!(
        !script.prompt(1).contains(CUT_OFF),
        "a larger send is not a correction"
    );
}

#[tokio::test]
async fn a_larger_send_doubles_the_default_room_of_a_request_that_set_none() {
    let script = Script::new(&[("", LENGTH), ("fine", STOP)]).window(65_536);
    let settled = run_one_default(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Answered("fine".to_owned()));
    let requests = script.requests();
    assert_eq!(requests.len(), 2);
    let first = requests[0].max_output_tokens().unwrap();
    let second = requests[1].max_output_tokens().unwrap();
    assert_eq!(second, first * 2);
}

#[tokio::test]
async fn a_larger_send_doubles_the_room_a_request_set() {
    let script = Script::new(&[("", LENGTH), ("fine", STOP)]).window(65_536);
    let settled = run_one(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Answered("fine".to_owned()));
    let requests = script.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].max_output_tokens(), Some(100));
    assert_eq!(requests[1].max_output_tokens(), Some(200));
}

#[tokio::test]
async fn a_cut_off_answer_whose_room_is_already_half_the_window_is_corrected_not_sent_again() {
    let script = Script::new(&[("", LENGTH), ("fine", STOP)]).window(HALF_WINDOW * 2);
    let settled = run_one_half(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Answered("fine".to_owned()));
    assert_eq!(
        script.requests()[0].max_output_tokens(),
        Some(HALF_WINDOW as u32)
    );
    assert_eq!(script.sent(), 2);
    assert!(
        script.prompt(1).contains(CUT_OFF),
        "the second send is the correction, not the same request again"
    );
}

#[tokio::test]
async fn an_answer_cut_off_again_gets_one_correction_and_no_more() {
    let script = Script::new(&[]).always("", LENGTH);
    let settled = run_one(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Unanswered(Why::CutOff));
    assert_eq!(script.sent(), 3);
    assert!(script.prompt(2).contains(CUT_OFF));
}

#[tokio::test]
async fn a_cut_off_answer_that_fills_the_window_gets_no_larger_send() {
    let script = Script::new(&[("", LENGTH), ("fine", STOP)]);
    let input = Input {
        fills: true,
        ..Input::of(&[])
    };
    let settled = run_one(&script, &input).await.unwrap();
    assert_eq!(settled, Settled::Answered("fine".to_owned()));
    assert_eq!(script.sent(), 2);
    assert!(
        script.prompt(1).contains(CUT_OFF),
        "the second send is the correction"
    );
}

#[tokio::test]
async fn a_declined_answer_gets_no_correction() {
    let script = Script::new(&[("", REFUSAL), ("never asked", STOP)]);
    let settled = run_one(&script, &Input::of(&[])).await.unwrap();
    assert_eq!(settled, Settled::Unanswered(Why::Declined));
    assert_eq!(script.sent(), 1);
}

struct CountedPointing;

impl Contract for CountedPointing {
    const ID: ContractId = ContractId::new("test-counted-pointing");
    type Input = Input;
}

impl Answered for CountedPointing {
    type Answer = Items<Pointed>;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
        showing.asks(&super::super::shape::STATEMENTS, 1..=2);
        says(input, showing)
    }
}

async fn run_counted_pointing(script: &Script) -> Found<Pointed> {
    let mut scope = Scope::for_question();
    ask_new::<CountedPointing>(
        script,
        &Plain,
        &mut scope,
        Input::of(&[1]),
        |_: &[Pointed]| None,
        &CallOptions::default(),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn the_schema_is_the_enum_form_only_where_the_backend_enforces_it() {
    let enforcing = Script::new(&[(POINTS_AT_A_TILE, STOP)]).enforcing();
    run_counted_pointing(&enforcing).await;
    let plain = Script::new(&[(POINTS_AT_A_TILE, STOP)]);
    run_counted_pointing(&plain).await;
    let enforcing_schema = enforcing.requests()[0].schema().unwrap().as_json().clone();
    let plain_schema = plain.requests()[0].schema().unwrap().as_json().clone();
    assert_eq!(enforcing_schema["properties"]["items"]["minItems"], 1);
    assert_eq!(
        enforcing_schema["properties"]["items"]["items"]["properties"]["tile"]["enum"],
        serde_json::json!(["t1"])
    );
    assert!(plain_schema["properties"]["items"]["minItems"].is_null());
    assert!(plain_schema["properties"]["items"]["items"]["properties"]["tile"]["enum"].is_null());
}

#[tokio::test]
async fn a_backend_that_refuses_the_lengths_is_sent_the_enum_form_without_them() {
    let refuses_counts = Script::new(&[(POINTS_AT_A_TILE, STOP)]).enforcing_where(|schema| {
        schema.as_json()["properties"]["items"]
            .get("minItems")
            .is_none()
    });
    run_counted_pointing(&refuses_counts).await;
    let sent = refuses_counts.requests()[0]
        .schema()
        .unwrap()
        .as_json()
        .clone();
    assert!(sent["properties"]["items"]["minItems"].is_null());
    assert_eq!(
        sent["properties"]["items"]["items"]["properties"]["tile"]["enum"],
        serde_json::json!(["t1"])
    );
}

#[tokio::test]
async fn a_backend_that_enforces_no_schema_is_sent_the_plain_form() {
    let none = Script::new(&[(POINTS_AT_A_TILE, STOP)]).enforcing_where(|_| false);
    run_counted_pointing(&none).await;
    let sent = none.requests()[0].schema().unwrap().as_json().clone();
    assert!(sent["properties"]["items"]["minItems"].is_null());
    assert!(sent["properties"]["items"]["items"]["properties"]["tile"]["enum"].is_null());
}

#[tokio::test]
async fn a_correction_continues_the_answer_step_of_a_transport_that_drafts_first() {
    #[derive(Debug, Clone, PartialEq)]
    struct DraftedText(String);
    impl super::super::shape::Authored for DraftedText {
        fn form() -> Form {
            Form::new().text("word")
        }
        fn read(fields: &mut super::super::shape::Fields<'_, '_>) -> Option<Self> {
            fields.text("word").map(Self)
        }
    }
    struct DraftedOne;
    impl Contract for DraftedOne {
        const ID: ContractId = ContractId::new("test-drafted-one");
        type Input = Input;
    }
    impl Answered for DraftedOne {
        type Answer = super::super::shape::Value<DraftedText>;
        const ALONE: Alone = Alone::Pending;
        fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
            says(input, showing)
        }
        fn accept(_: &Input, statement: &DraftedText) -> std::result::Result<(), Refusal> {
            refuse(&statement.0)
        }
    }

    let script = Script::new(&[
        ("my thinking", STOP),
        (r#"{"word": "bad"}"#, STOP),
        (r#"{"word": "good"}"#, STOP),
    ]);
    let mut scope = Scope::for_question();
    let settled = ask::<DraftedOne>(
        &script,
        &Drafting,
        &mut scope,
        &Input::of(&[]),
        &CallOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(settled, Settled::Answered(DraftedText("good".to_owned())));
    let requests = script.requests();
    assert_eq!(requests.len(), 3, "no second draft");
    assert!(requests[0].schema().is_none(), "a draft step has no schema");
    assert!(requests[1].schema().is_some());
    assert!(script.prompt(1).contains("my thinking"));
    assert!(requests[2].schema().is_some());
    let correction = script.prompt(2);
    let draft = correction.find("my thinking").expect("the draft");
    let refused = correction.find("bad").expect("the refused answer");
    let told = correction.find(BAD_TOLD).expect("the reason");
    assert!(draft < refused && refused < told, "{correction}");
}

#[tokio::test]
async fn a_larger_send_repeats_the_answer_step_of_a_transport_that_drafts_first() {
    let script = Script::new(&[("my thinking", STOP), ("", LENGTH), ("good", STOP)]);
    let mut scope = Scope::for_question();
    let settled = ask::<One>(
        &script,
        &Drafting,
        &mut scope,
        &Input::of(&[]),
        &CallOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(settled, Settled::Answered("good".to_owned()));
    let requests = script.requests();
    assert_eq!(requests.len(), 3, "no second draft");
    assert_eq!(script.prompt(2), script.prompt(1));
    let first = requests[1].max_output_tokens().unwrap();
    let second = requests[2].max_output_tokens().unwrap();
    assert!(second > first, "{second} should exceed {first}");
}

// A set of items.

#[tokio::test]
async fn an_empty_set_sends_nothing() {
    let script = Script::new(&[]);
    let settled = run_each(&script, &[], &no_calls(), 0, true).await.unwrap();
    assert!(settled.is_empty());
    assert_eq!(script.sent(), 0);
}

#[tokio::test]
async fn every_item_answered_in_one_send() {
    let script = Script::new(&[(
        &*rows(&[("t1", "red"), ("t2", "blue"), ("t3", "green")]),
        STOP,
    )]);
    let calls = no_calls();
    let settled = run_each(&script, &tiles(3), &calls, 0, true).await.unwrap();
    assert_eq!(settled, answered(&["red", "blue", "green"]));
    assert_eq!(script.sent(), 1);
    assert_eq!(listed(&script.prompt(0)), 3);
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_cut_off_reply_keeps_what_closed_and_halves_the_rest() {
    let script = Script::new(&[
        (&*rows(&[("t1", "a"), ("t2", "b")]), LENGTH),
        (
            &*rows(&[("t3", "c"), ("t4", "d"), ("t5", "e"), ("t6", "f")]),
            STOP,
        ),
        (&*rows(&[("t7", "g"), ("t8", "h")]), STOP),
    ]);
    let calls = no_calls();
    let settled = run_each(&script, &tiles(8), &calls, 0, true).await.unwrap();
    assert_eq!(settled, answered(&["a", "b", "c", "d", "e", "f", "g", "h"]));
    assert_eq!(script.sent(), 3);
    assert_eq!(listed(&script.prompt(1)), 4, "six left, in batches of four");
    assert_eq!(listed(&script.prompt(2)), 2);
    let first_two = vec![(1, "a".to_owned()), (2, "b".to_owned())];
    let first_six: Vec<(u32, String)> = first_two
        .iter()
        .cloned()
        .chain(
            ["c", "d", "e", "f"]
                .iter()
                .enumerate()
                .map(|(index, word)| (u32::try_from(index).unwrap() + 3, (*word).to_owned())),
        )
        .collect();
    assert_eq!(
        *calls.lock().unwrap(),
        vec![
            ((1..=8).collect::<Vec<u32>>(), Vec::new()),
            (vec![3, 4, 5, 6], first_two),
            (vec![7, 8], first_six),
        ],
        "input_for is given exactly the entries settled so far"
    );
}

#[tokio::test]
async fn a_complete_reply_missing_two_items_asks_for_them_as_one_batch() {
    let script = Script::new(&[
        (&*rows(&[("t1", "a"), ("t2", "b"), ("t3", "c")]), STOP),
        (&*rows(&[("t4", "d"), ("t5", "e")]), STOP),
    ]);
    let calls = no_calls();
    let settled = run_each(&script, &tiles(5), &calls, 0, true).await.unwrap();
    assert_eq!(settled, answered(&["a", "b", "c", "d", "e"]));
    assert_eq!(script.sent(), 2);
    assert_eq!(listed(&script.prompt(1)), 2);
    assert_eq!(calls.lock().unwrap()[1].0, vec![4, 5]);
}

#[tokio::test]
async fn an_item_with_differing_entries_is_asked_alone() {
    let script = Script::new(&[
        (
            &*rows(&[("t1", "a"), ("t2", "b"), ("t2", "c"), ("t3", "d")]),
            STOP,
        ),
        (&*rows(&[("t2", "b")]), STOP),
    ]);
    let calls = no_calls();
    let settled = run_each(&script, &tiles(3), &calls, 0, true).await.unwrap();
    assert_eq!(settled, answered(&["a", "b", "d"]));
    assert_eq!(script.sent(), 2);
    assert_eq!(listed(&script.prompt(1)), 1);
    assert_eq!(calls.lock().unwrap()[1].0, vec![2]);
}

#[tokio::test]
async fn an_item_still_contradicted_alone_is_corrected_once_with_what_contradicts() {
    let script = Script::new(&[
        (&*rows(&[("t1", "a"), ("t2", "b"), ("t2", "c")]), STOP),
        (&*rows(&[("t2", "b"), ("t2", "c")]), STOP),
        (&*rows(&[("t2", "b")]), STOP),
    ]);
    let settled = run_each(&script, &tiles(2), &no_calls(), 0, true)
        .await
        .unwrap();
    assert_eq!(settled, answered(&["a", "b"]));
    assert_eq!(script.sent(), 3);
    assert!(script
        .prompt(2)
        .contains("You gave t2 two different words. Answer again and say one thing."));
}

#[tokio::test]
async fn a_missing_item_alone_is_told_its_handle() {
    let script = Script::new(&[
        (&*rows(&[("t1", "a")]), STOP),
        (&*rows(&[("t9", "z")]), STOP),
        (&*rows(&[("t2", "b")]), STOP),
    ]);
    let settled = run_each(&script, &tiles(2), &no_calls(), 0, true)
        .await
        .unwrap();
    assert_eq!(settled, answered(&["a", "b"]));
    assert!(script
        .prompt(2)
        .contains("Your answer said nothing about t2. Answer for it."));
}

#[tokio::test]
async fn a_refused_entry_is_corrected_alone_while_the_others_stand() {
    let script = Script::new(&[
        (&*rows(&[("t1", "a"), ("t2", "bad"), ("t3", "c")]), STOP),
        (&*rows(&[("t2", "fixed")]), STOP),
    ]);
    let calls = no_calls();
    let settled = run_each(&script, &tiles(3), &calls, 0, true).await.unwrap();
    assert_eq!(settled, answered(&["a", "fixed", "c"]));
    assert_eq!(script.sent(), 2);
    let alone = script.prompt(1);
    assert!(alone.contains(BAD_TOLD), "{alone}");
    assert_eq!(listed(&alone), 1);
    assert_eq!(
        calls.lock().unwrap()[1],
        (vec![2], vec![(1, "a".to_owned()), (3, "c".to_owned())])
    );
}

struct EachByItem;

impl Contract for EachByItem {
    const ID: ContractId = ContractId::new("test-each-by-item");
    type Input = Input;
}

impl Answered for EachByItem {
    type Answer = Verdicts;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
        says(input, showing)
    }

    fn accept_for(
        _input: &Input,
        of: &Picked<Tile>,
        statement: &String,
    ) -> std::result::Result<(), Refusal> {
        if of.reference == 2 && statement == "x" {
            Err(Refusal(BAD_REASON.into()))
        } else {
            Ok(())
        }
    }
}

each_runner!(run_each_by_item, EachByItem);

#[tokio::test]
async fn a_rule_that_depends_on_the_item_refuses_that_entry_only() {
    let script = Script::new(&[
        (&*rows(&[("t1", "x"), ("t2", "x"), ("t3", "x")]), STOP),
        (&*rows(&[("t2", "y")]), STOP),
    ]);
    let settled = run_each_by_item(&script, &tiles(3), &no_calls(), 0, true)
        .await
        .unwrap();
    assert_eq!(settled, answered(&["x", "y", "x"]));
    assert_eq!(script.sent(), 2);
    let alone = script.prompt(1);
    assert!(alone.contains(BAD_TOLD), "{alone}");
    assert_eq!(listed(&alone), 1);
}

#[tokio::test]
async fn a_refused_entry_refused_again_settles_unanswered_without_a_third_send() {
    let script = Script::new(&[
        (&*rows(&[("t1", "a"), ("t2", "bad")]), STOP),
        (&*rows(&[("t2", "bad")]), STOP),
    ]);
    let settled = run_each(&script, &tiles(2), &no_calls(), 0, true)
        .await
        .unwrap();
    assert_eq!(
        settled,
        vec![
            Settled::Answered("a".to_owned()),
            Settled::Unanswered(Why::Refused(BAD_REASON.to_owned()))
        ]
    );
    assert_eq!(script.sent(), 2);
}

#[tokio::test]
async fn an_item_keeps_its_handle_and_a_settled_handle_resolves_to_nothing_later() {
    let script = Script::new(&[
        (&*rows(&[("t1", "a")]), STOP),
        (&*rows(&[("t1", "zzz"), ("t2", "b"), ("t3", "c")]), STOP),
    ]);
    let settled = run_each(&script, &tiles(3), &no_calls(), 0, true)
        .await
        .unwrap();
    assert_eq!(settled, answered(&["a", "b", "c"]));
    let second = script.prompt(1);
    assert!(second.contains("[t2] is tile 2"), "{second}");
    assert!(second.contains("[t3] is tile 3"), "{second}");
    assert!(!second.contains("[t1]"), "{second}");
}

#[tokio::test]
async fn a_batch_that_does_not_fit_is_split_before_any_send() {
    let pad = 800;
    let window = window_holding(4, pad).await;
    let script = Script::new(&[]).window(window).responding(answer_all);
    let settled = run_each(&script, &tiles(8), &no_calls(), pad, false)
        .await
        .unwrap();
    assert_eq!(settled, answered(&["ok"; 8]));
    let counts: Vec<usize> = (0..script.sent())
        .map(|i| listed(&script.prompt(i)))
        .collect();
    assert_eq!(counts, vec![4, 4]);
}

#[tokio::test]
async fn a_single_item_the_window_cannot_hold_waits_and_is_not_sent() {
    let script = Script::new(&[]).window(300).responding(answer_all);
    let settled = run_each(&script, &tiles(1), &no_calls(), 4_000, false)
        .await
        .unwrap();
    assert_eq!(settled, vec![no_room()]);
    assert_eq!(script.sent(), 0);
}

#[tokio::test]
async fn a_single_item_the_window_cannot_hold_fails_a_contract_whose_item_cannot_stay_open() {
    let script = Script::new(&[]).window(300).responding(answer_all);
    let error = run_each_fails(&script, &tiles(1), &no_calls(), 4_000, false)
        .await
        .unwrap_err();
    assert_eq!(ErrorClass::of(&error), ErrorClass::DoesNotFit, "{error:?}");
    assert_eq!(script.sent(), 0);
}

const HEAVY: u32 = 90;
const CAPACITY: usize = 2;

/// The opening of the open tiles the request holds: none from a heavy tile on,
/// at most `CAPACITY`, and none while facts stand beside them.
fn held_within(input: &Input) -> Option<Input> {
    let room = if input.settled.is_empty() {
        CAPACITY
    } else {
        0
    };
    let open = input
        .open
        .iter()
        .copied()
        .take_while(|number| *number < HEAVY)
        .take(room)
        .collect();
    Some(Input {
        open,
        ..input.clone()
    })
}

macro_rules! packing {
    ($name:ident, $id:literal, $alone:expr) => {
        struct $name;

        impl Contract for $name {
            const ID: ContractId = ContractId::new($id);
            type Input = Input;
        }

        impl Answered for $name {
            type Answer = Verdicts;
            const ALONE: Alone = $alone;

            fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
                says(input, showing)
            }

            fn accept(_input: &Input, statement: &String) -> std::result::Result<(), Refusal> {
                refuse(statement)
            }

            fn within(input: &Input, _room: usize) -> Option<Input> {
                held_within(input)
            }
        }
    };
}

packing!(Packing, "test-packing", Alone::Pending);
packing!(PackingFails, "test-packing-fails", Alone::Fails);

async fn run_packing<C>(
    script: &Script,
    noting: &Noting,
    numbers: &[u32],
    facts: bool,
) -> Result<Vec<Settled<String>>>
where
    C: Answered<Answer = Verdicts, Input = Input>,
{
    let things: Vec<Tile> = numbers.iter().map(|number| Tile(*number)).collect();
    let mut scope = Scope::for_question();
    ask_each::<C>(
        script,
        noting,
        &mut scope,
        &things,
        |open: &[&Tile], entries: &[Entry<C>]| Input {
            settled: if facts {
                entries
                    .iter()
                    .map(|(picked, word)| (picked.reference, word.clone()))
                    .collect()
            } else {
                Vec::new()
            },
            ..Input::of(&open.iter().map(|tile| tile.0).collect::<Vec<u32>>())
        },
        &CallOptions::default(),
    )
    .await
}

fn no_room() -> Settled<String> {
    Settled::Unanswered(Why::NoRoom)
}

fn ok() -> Settled<String> {
    Settled::Answered("ok".to_owned())
}

#[tokio::test]
async fn a_batch_whose_request_shows_none_of_its_items_is_not_sent_but_split() {
    let script = Script::new(&[]).responding(answer_all);
    let noting = Noting::new();
    let settled = run_packing::<Packing>(&script, &noting, &[91, 92, 1, 2], false)
        .await
        .unwrap();
    assert_eq!(settled, vec![no_room(), no_room(), ok(), ok()]);
    assert_eq!(script.sent(), 1, "only the half that shows something");
    let prompt = script.prompt(0);
    assert_eq!(listed(&prompt), 2);
    assert!(
        prompt.contains("tile 1") && prompt.contains("tile 2"),
        "{prompt}"
    );
    assert!(noting.told().is_empty());
}

#[tokio::test]
async fn an_item_whose_material_never_fits_is_unanswered_for_want_of_room_and_not_asked() {
    let script = Script::new(&[]).responding(answer_all);
    let settled = run_packing::<Packing>(&script, &Noting::new(), &[1, 91, 2], false)
        .await
        .unwrap();
    assert_eq!(settled, vec![ok(), no_room(), ok()]);
    assert_eq!(script.sent(), 2);
    for at in 0..script.sent() {
        assert!(
            !script.prompt(at).contains("tile 91"),
            "{}",
            script.prompt(at)
        );
    }
}

#[tokio::test]
async fn an_item_that_does_not_fit_fails_a_contract_whose_item_cannot_stay_open() {
    let script = Script::new(&[]).responding(answer_all);
    let error = run_packing::<PackingFails>(&script, &Noting::new(), &[1, 91], false)
        .await
        .unwrap_err();
    assert_eq!(
        crate::shared::error::ErrorClass::of(&error),
        crate::shared::error::ErrorClass::DoesNotFit,
        "{error:?}"
    );
    assert_eq!(script.sent(), 1);
}

#[tokio::test]
async fn a_batch_the_backend_refuses_for_size_is_split_and_every_item_is_answered() {
    let script = Script::new(&[])
        .responding(answer_all)
        .refusing_for_size(|prompt| listed(prompt) > 2);
    let things: Vec<Tile> = (1..=4).map(Tile).collect();
    let settled = run_each(&script, &things, &Calls::default(), 0, false)
        .await
        .unwrap();
    assert_eq!(settled, vec![ok(), ok(), ok(), ok()]);
    assert_eq!(script.sent(), 3);
}

#[tokio::test]
async fn an_item_the_backend_refuses_for_size_alone_waits_and_the_others_are_answered() {
    let script = Script::new(&[])
        .responding(answer_all)
        .refusing_for_size(|prompt| prompt.contains("tile 91"));
    let things = [Tile(1), Tile(91), Tile(2)];
    let settled = run_each(&script, &things, &Calls::default(), 0, false)
        .await
        .unwrap();
    assert_eq!(settled, vec![ok(), no_room(), ok()]);
}

#[tokio::test]
async fn an_item_the_backend_refuses_for_size_alone_fails_a_contract_whose_item_cannot_stay_open() {
    let script = Script::new(&[])
        .responding(answer_all)
        .refusing_for_size(|prompt| prompt.contains("tile 91"));
    let things = [Tile(1), Tile(91), Tile(2)];
    let error = run_each_fails(&script, &things, &Calls::default(), 0, false)
        .await
        .unwrap_err();
    assert!(
        matches!(error, AppError::PromptExceedsWindow { .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_batch_answered_for_every_item_it_showed_is_not_reported_and_the_rest_is_asked_next() {
    let script = Script::new(&[]).responding(answer_all);
    let noting = Noting::new();
    let settled = run_packing::<Packing>(&script, &noting, &[1, 2, 3], false)
        .await
        .unwrap();
    assert_eq!(settled, vec![ok(), ok(), ok()]);
    assert_eq!(script.sent(), 2);
    assert_eq!(listed(&script.prompt(0)), 2);
    let next = script.prompt(1);
    assert_eq!(listed(&next), 1);
    assert!(next.contains("tile 3"), "{next}");
    assert!(noting.told().is_empty(), "{:?}", noting.told());
}

#[tokio::test]
async fn a_batch_that_leaves_a_shown_item_unanswered_is_reported_once() {
    let script = Script::new(&[(&*rows(&[("t1", "a")]), STOP)]).responding(answer_all);
    let noting = Noting::new();
    let settled = run_packing::<Packing>(&script, &noting, &[1, 2, 3], false)
        .await
        .unwrap();
    assert_eq!(settled, vec![Settled::Answered("a".to_owned()), ok(), ok()]);
    let told = noting.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("tile 1") && told[0].contains("tile 2"),
        "{}",
        told[0]
    );
    assert!(!told[0].contains("tile 3"), "{}", told[0]);
}

#[tokio::test]
async fn an_item_refused_in_a_batch_and_no_longer_shown_alone_is_unanswered_for_want_of_room() {
    let script =
        Script::new(&[(&*rows(&[("t1", "a"), ("t2", "bad")]), STOP)]).responding(answer_all);
    let settled = run_packing::<Packing>(&script, &Noting::new(), &[1, 2], true)
        .await
        .unwrap();
    assert_eq!(settled, vec![Settled::Answered("a".to_owned()), no_room()]);
    assert_eq!(script.sent(), 1, "the restated request was not sent");
}

/// The smallest window (in steps of 50 tokens) in which `n` tiles padded by `pad` fit.
async fn window_holding(n: u32, pad: usize) -> usize {
    let things: Vec<u32> = (1..=n).collect();
    for window in (1_000..400_000).step_by(50) {
        let script = Script::new(&[]).window(window);
        let mut scope = Scope::for_question();
        let input = Input {
            pad,
            ..Input::of(&things)
        };
        let (_, request) =
            render::<Each>(&script, &mut scope, &input, &CallOptions::default()).unwrap();
        if fits(&script, &request).await {
            return window;
        }
    }
    panic!("no window holds {n} tiles");
}

#[tokio::test]
async fn a_backend_that_never_answers_ends_within_four_n_minus_one_sends() {
    for (text, finish) in [("", STOP), ("", LENGTH), ("???", STOP)] {
        for n in [1_u32, 2, 5, 8] {
            let script = Script::new(&[]).always(text, finish);
            let settled = run_each(&script, &tiles(n), &no_calls(), 0, true)
                .await
                .unwrap();
            assert_eq!(settled.len(), n as usize);
            assert!(
                settled
                    .iter()
                    .all(|settled| matches!(settled, Settled::Unanswered(_))),
                "{settled:?}"
            );
            let bound = 4 * n as usize - 1;
            assert!(
                script.sent() <= bound,
                "{n} items took {} sends, the bound is {bound}",
                script.sent()
            );
        }
    }
}

#[tokio::test]
async fn a_send_fault_is_an_error_and_never_a_settlement() {
    let script = Script::new(&[("ok", STOP)]).failing_at(1);
    assert!(run_one(&script, &Input::of(&[])).await.is_err());
    let script = Script::new(&[]).failing_at(1);
    assert!(run_each(&script, &tiles(3), &no_calls(), 0, true)
        .await
        .is_err());
    let script = Script::new(&[(&*rows(&[("t1", "a")]), STOP)]).failing_at(2);
    assert!(run_each(&script, &tiles(3), &no_calls(), 0, true)
        .await
        .is_err());
    let script = Script::new(&[("+ a", LENGTH)]).failing_at(2);
    assert!(run_new(&script, 10).await.is_err());
}

#[tokio::test]
async fn nothing_about_content_is_an_error_when_unanswered_items_stay_pending() {
    for (text, finish) in [("", REFUSAL), ("", LENGTH), ("bad", STOP), ("", STOP)] {
        let script = Script::new(&[]).always(text, finish);
        assert!(run_one(&script, &Input::of(&[])).await.is_ok());
        let script = Script::new(&[]).always(text, finish);
        assert!(run_each(&script, &tiles(3), &no_calls(), 0, true)
            .await
            .is_ok());
        let script = Script::new(&[]).always(text, finish);
        assert!(run_new(&script, 10).await.is_ok());
    }
}

// Alone::Fails.

#[tokio::test]
async fn a_failing_contract_returns_the_error_of_its_reason() {
    let cut_off = Script::new(&[]).always("", LENGTH);
    let error = run_one_fails(&cut_off, &Input::of(&[])).await.unwrap_err();
    assert!(matches!(error, AppError::AnswerCutOff(_)), "{error:?}");

    let declined = Script::new(&[]).always("", REFUSAL);
    let error = run_one_fails(&declined, &Input::of(&[])).await.unwrap_err();
    assert!(
        matches!(error, AppError::ModelAnswerUnusable(_)),
        "{error:?}"
    );

    let refused = Script::new(&[]).always("bad", STOP);
    let error = run_one_fails(&refused, &Input::of(&[])).await.unwrap_err();
    assert!(
        matches!(&error, AppError::ModelAnswerUnusable(text) if text == BAD_REASON),
        "{error:?}"
    );

    let unanswered = Script::new(&[]).always("", LENGTH);
    let error = run_each_fails(&unanswered, &tiles(3), &no_calls(), 0, true)
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::AnswerCutOff(_)), "{error:?}");

    let ok = Script::new(&[("ok", STOP)]);
    assert!(run_one_fails(&ok, &Input::of(&[])).await.is_ok());
}

#[test]
fn failed_names_its_reason_and_picks_the_variant_callers_retry_on() {
    assert!(matches!(failed(&Why::CutOff), AppError::AnswerCutOff(_)));
    for why in [
        Why::NotRead,
        Why::Missing,
        Why::Unplaced,
        Why::Declined,
        Why::Contradicted("It contradicts.".into()),
        Why::Refused("It is refused.".into()),
    ] {
        assert!(
            matches!(failed(&why), AppError::ModelAnswerUnusable(_)),
            "{why:?}"
        );
    }
    assert!(matches!(
        failed(&Why::Refused("It is refused.".into())),
        AppError::ModelAnswerUnusable(text) if text == "It is refused."
    ));
    assert!(matches!(
        failed(&Why::Contradicted("It contradicts.".into())),
        AppError::ModelAnswerUnusable(text) if text == "It contradicts."
    ));
}

// New things.

#[tokio::test]
async fn items_of_a_cut_off_reply_stand_and_the_next_request_is_built_from_them() {
    let script = Script::new(&[("+ a\n+ b", LENGTH), ("+ c", STOP)]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(
        found,
        Found {
            items: vec!["a".to_owned(), "b".to_owned(), "c".to_owned()],
            rest: None,
            left_out: 0,
            unread_why: None
        }
    );
    assert_eq!(script.sent(), 2);
    assert!(script.prompt(1).contains("tile 0 is a; tile 1 is b"));
}

#[tokio::test]
async fn rest_is_none_only_after_a_reply_read_to_its_end() {
    let script = Script::new(&[("+ a", LENGTH), ("+ b", LENGTH)]);
    let found = run_new(&script, 2).await.unwrap();
    assert_eq!(found.items, vec!["a".to_owned(), "b".to_owned()]);
    assert_eq!(found.rest, Some(Why::CutOff));

    let script = Script::new(&[("+ a", STOP)]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(found.rest, None);
    assert_eq!(script.sent(), 1);
}

#[tokio::test]
async fn no_input_stops_the_asking() {
    let script = Script::new(&[("+ a", LENGTH), ("+ never asked", STOP)]);
    let found = run_new(&script, 1).await.unwrap();
    assert_eq!(
        found,
        Found {
            items: vec!["a".to_owned()],
            rest: Some(Why::CutOff),
            left_out: 0,
            unread_why: None
        }
    );
    assert_eq!(script.sent(), 1);
}

#[tokio::test]
async fn a_refused_item_is_left_out() {
    let script = Script::new(&[("+ a\n+ bad\n+ c", STOP)]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(found.items, vec!["a".to_owned(), "c".to_owned()]);
    assert_eq!(found.rest, None);
    assert_eq!(found.left_out, 1);
}

#[tokio::test]
async fn an_unread_item_is_counted_and_a_clean_answer_counts_none() {
    let script = Script::new(&[(
        "+ a
- x
+ b",
        STOP,
    )]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(found.items, vec!["a".to_owned(), "b".to_owned()]);
    assert_eq!(found.left_out, 1);

    let script = Script::new(&[("+ a", STOP)]);
    assert_eq!(run_new(&script, 10).await.unwrap().left_out, 0);
}

#[tokio::test]
async fn an_item_left_in_a_cut_off_tail_is_not_counted() {
    let script = Script::new(&[(
        "+ a
+ b", LENGTH,
    )]);
    let found = run_new(&script, 1).await.unwrap();
    assert_eq!(found.rest, Some(Why::CutOff));
    assert_eq!(found.left_out, 0);
}

#[tokio::test]
async fn a_cut_off_reply_that_adds_nothing_gets_one_larger_send() {
    let script = Script::new(&[("", LENGTH), ("+ a", STOP)]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(found.items, vec!["a".to_owned()]);
    assert_eq!(found.rest, None);
    assert_eq!(script.sent(), 2);
    let requests = script.requests();
    assert!(requests[1].max_output_tokens() > requests[0].max_output_tokens());
}

#[tokio::test]
async fn nothing_read_and_nothing_standing_gets_one_correction() {
    let script = Script::new(&[("???", STOP), ("+ a", STOP)]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(found.items, vec!["a".to_owned()]);
    assert!(script.prompt(1).contains(NOT_READ));

    let script = Script::new(&[]).always("???", STOP);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(
        found,
        Found {
            items: Vec::new(),
            rest: Some(Why::NotRead),
            left_out: 0,
            unread_why: None
        }
    );
    assert_eq!(script.sent(), 2);
}

#[tokio::test]
async fn a_failing_contract_with_no_item_and_an_unread_answer_is_an_error() {
    let script = Script::new(&[]).always("???", STOP);
    let error = run_new_fails(&script, 10).await.unwrap_err();
    assert!(
        matches!(error, AppError::ModelAnswerUnusable(_)),
        "{error:?}"
    );

    let script = Script::new(&[]).always("", LENGTH);
    let error = run_new_fails(&script, 10).await.unwrap_err();
    assert!(matches!(error, AppError::AnswerCutOff(_)), "{error:?}");

    let script = Script::new(&[("+ a", LENGTH)]);
    let found = run_new_fails(&script, 1).await.unwrap();
    assert_eq!(found.items, vec!["a".to_owned()]);
}

#[tokio::test]
async fn an_answer_whose_items_were_all_left_out_gets_one_correction() {
    let script = Script::new(&[("+ bad", STOP), ("+ a", STOP)]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(found.items, vec!["a".to_owned()]);
    assert_eq!(found.rest, None);
    assert!(
        script.prompt(1).contains(BAD_REASON),
        "{}",
        script.prompt(1)
    );

    let script = Script::new(&[("- x", STOP), ("+ a", STOP)]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(found.items, vec!["a".to_owned()]);
    assert_eq!(found.rest, None);
    assert!(script.prompt(1).contains(NOT_READ), "{}", script.prompt(1));
}

#[tokio::test]
async fn an_answer_left_out_whole_twice_is_unanswered() {
    let script = Script::new(&[]).always("+ bad", STOP);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(
        found,
        Found {
            items: Vec::new(),
            rest: Some(Why::Refused(BAD_REASON.into())),
            left_out: 2,
            unread_why: None
        }
    );
    assert_eq!(script.sent(), 2);

    let script = Script::new(&[]).always("+ bad", STOP);
    let error = run_new_fails(&script, 10).await.unwrap_err();
    assert!(
        matches!(&error, AppError::ModelAnswerUnusable(why) if why.contains(BAD_REASON)),
        "{error:?}"
    );
    assert_eq!(script.sent(), 2);

    let script = Script::new(&[]).always("- x", STOP);
    let error = run_new_fails(&script, 10).await.unwrap_err();
    assert!(
        matches!(error, AppError::ModelAnswerUnusable(_)),
        "{error:?}"
    );
}

#[derive(Debug, Clone, PartialEq)]
struct Pointed {
    note: String,
    tile: Picked<Tile>,
}

impl Authored for Pointed {
    fn form() -> Form {
        Form::new().text("note").point::<Tile>("tile")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        let note = fields.text("note")?;
        let tile = fields.point::<Tile>("tile")?;
        Some(Self { note, tile })
    }
}

struct Pointing;

impl Contract for Pointing {
    const ID: ContractId = ContractId::new("test-pointing");
    type Input = Input;
}

impl Answered for Pointing {
    type Answer = Items<Pointed>;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
        says(input, showing)
    }
}

const POINTS_AT_NOTHING: &str = r#"{"items":[{"note":"a first sentence","tile":"t9"}]}"#;
const POINTS_AT_A_TILE: &str = r#"{"items":[{"note":"a first sentence","tile":"t1"}]}"#;

async fn run_pointing(script: &Script) -> Found<Pointed> {
    let mut scope = Scope::for_question();
    ask_new::<Pointing>(
        script,
        &Plain,
        &mut scope,
        Input::of(&[1]),
        |_: &[Pointed]| None,
        &CallOptions::default(),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn items_that_point_at_nothing_shown_are_corrected_as_unplaced() {
    let script = Script::new(&[(POINTS_AT_NOTHING, STOP), (POINTS_AT_A_TILE, STOP)]);
    let found = run_pointing(&script).await;
    assert_eq!(found.items.len(), 1);
    assert!(script.prompt(1).contains(UNPLACED), "{}", script.prompt(1));
    assert!(!script.prompt(1).contains(NOT_READ));
}

#[tokio::test]
async fn items_that_point_at_nothing_shown_twice_are_unanswered_as_unplaced() {
    let script = Script::new(&[]).always(POINTS_AT_NOTHING, STOP);
    let found = run_pointing(&script).await;
    assert!(found.items.is_empty());
    assert_eq!(found.rest, Some(Why::Unplaced));
    assert_eq!(found.left_out, 2);
    assert_eq!(script.sent(), 2);
}

#[tokio::test]
async fn an_answer_that_holds_nothing_is_read_to_its_end_and_not_asked_again() {
    let script = Script::new(&[("", STOP)]);
    let found = run_new(&script, 10).await.unwrap();
    assert_eq!(
        found,
        Found {
            items: Vec::new(),
            rest: None,
            left_out: 0,
            unread_why: None
        }
    );
    assert_eq!(script.sent(), 1);
}

// The transport's notice of an unanswered request.

/// Plain sending that records the text of each request it is told was left unanswered.
struct Noting {
    told: Mutex<Vec<String>>,
}

impl Noting {
    fn new() -> Self {
        Self {
            told: Mutex::new(Vec::new()),
        }
    }

    fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().clone()
    }
}

/// What a request says: its history, then its task.
fn text_of(request: &GroundedRequest) -> String {
    request
        .history()
        .iter()
        .map(|item| item.content.as_str())
        .chain(std::iter::once(request.task()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[async_trait]
impl Transport for Noting {
    async fn send(&self, llm: &dyn LLMPort, request: GroundedRequest) -> Result<Sent> {
        Plain.send(llm, request).await
    }

    async fn follow(&self, llm: &dyn LLMPort, step: Followup) -> Result<Sent> {
        Plain.follow(llm, step).await
    }

    async fn unanswered(&self, _llm: &dyn LLMPort, request: &GroundedRequest) -> Result<()> {
        self.told.lock().unwrap().push(text_of(request));
        Ok(())
    }
}

async fn each_noted(script: &Script, noting: &Noting, n: u32) -> Result<Vec<Settled<String>>> {
    let mut scope = Scope::for_question();
    ask_each::<Each>(
        script,
        noting,
        &mut scope,
        &tiles(n),
        |open: &[&Tile], _entries: &[(Picked<Tile>, String)]| {
            Input::of(&open.iter().map(|tile| tile.0).collect::<Vec<u32>>())
        },
        &CallOptions::default(),
    )
    .await
}

#[tokio::test]
async fn an_answered_request_is_not_reported_unanswered() {
    let script = Script::new(&[("ok", STOP)]);
    let noting = Noting::new();
    let mut scope = Scope::for_question();
    let settled = ask::<One>(
        &script,
        &noting,
        &mut scope,
        &Input::of(&[]),
        &CallOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(settled, Settled::Answered("ok".to_owned()));
    assert!(noting.told().is_empty());
}

#[tokio::test]
async fn a_request_left_unanswered_is_reported_once_as_first_sent() {
    let script = Script::new(&[]).always("", STOP);
    let noting = Noting::new();
    let mut scope = Scope::for_question();
    let settled = ask::<One>(
        &script,
        &noting,
        &mut scope,
        &Input::of(&[]),
        &CallOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(settled, Settled::Unanswered(Why::NotRead));
    assert_eq!(script.sent(), 2, "the request and its one correction");
    assert!(script.prompt(1).contains(NOT_READ));
    let told = noting.told();
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("Judge these tiles."), "{}", told[0]);
    assert!(!told[0].contains(NOT_READ), "{}", told[0]);
}

#[tokio::test]
async fn a_request_that_fails_alone_is_reported_before_it_fails() {
    let script = Script::new(&[]).always("", STOP);
    let noting = Noting::new();
    let mut scope = Scope::for_question();
    let result = ask::<OneFails>(
        &script,
        &noting,
        &mut scope,
        &Input::of(&[]),
        &CallOptions::default(),
    )
    .await;
    assert!(result.is_err());
    let told = noting.told();
    assert_eq!(told.len(), 1);
    assert!(!told[0].contains(NOT_READ), "{}", told[0]);
}

#[tokio::test]
async fn a_batch_answered_in_part_is_reported() {
    let script = Script::new(&[
        (&*rows(&[("t1", "a"), ("t2", "b")]), STOP),
        (&*rows(&[("t3", "c")]), STOP),
    ]);
    let noting = Noting::new();
    let settled = each_noted(&script, &noting, 3).await.unwrap();
    assert_eq!(settled, answered(&["a", "b", "c"]));
    let told = noting.told();
    assert_eq!(told.len(), 1, "the batch, not the item asked alone");
    assert!(told[0].contains("[t1] is tile 1"), "{}", told[0]);
    assert!(told[0].contains("[t3] is tile 3"), "{}", told[0]);
}

#[tokio::test]
async fn a_batch_answered_whole_is_not_reported() {
    let script = Script::new(&[(&*rows(&[("t1", "a"), ("t2", "b"), ("t3", "c")]), STOP)]);
    let noting = Noting::new();
    let settled = each_noted(&script, &noting, 3).await.unwrap();
    assert_eq!(settled, answered(&["a", "b", "c"]));
    assert!(noting.told().is_empty());
}

#[tokio::test]
async fn an_item_left_unanswered_alone_is_reported() {
    let script = Script::new(&[(&*rows(&[("t1", "a"), ("t2", "b")]), STOP)]).always("", STOP);
    let noting = Noting::new();
    let settled = each_noted(&script, &noting, 3).await.unwrap();
    assert_eq!(
        settled,
        vec![
            Settled::Answered("a".to_owned()),
            Settled::Answered("b".to_owned()),
            Settled::Unanswered(Why::NotRead)
        ]
    );
    let told = noting.told();
    assert_eq!(told.len(), 2, "the batch, then the item alone");
    assert!(told[0].contains("[t1] is tile 1"), "{}", told[0]);
    assert!(told[1].contains("[t3] is tile 3"), "{}", told[1]);
    assert!(!told[1].contains("[t1]"), "{}", told[1]);
}

#[tokio::test]
async fn new_things_cut_off_are_reported() {
    let script = Script::new(&[("+ a", LENGTH), ("+ b", STOP)]);
    let noting = Noting::new();
    let mut scope = Scope::for_question();
    let asking_after = |standing: &[String]| Input {
        settled: standing
            .iter()
            .enumerate()
            .map(|(index, word)| (u32::try_from(index).unwrap_or(0), word.clone()))
            .collect(),
        ..Input::of(&[])
    };
    let found = ask_new::<New>(
        &script,
        &noting,
        &mut scope,
        asking_after(&[]),
        |standing: &[String]| Some(asking_after(standing)),
        &CallOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(found.items, vec!["a".to_owned(), "b".to_owned()]);
    assert_eq!(found.rest, None);
    let told = noting.told();
    assert_eq!(told.len(), 1, "only the cut-off round");
    assert!(!told[0].contains("tile 0 is a"), "{}", told[0]);
}

mod fitting {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;

    use super::*;
    use crate::application::services::model_contract::packed::Packed;
    use crate::application::services::model_contract::shape::Value;
    use crate::application::services::model_contract::shown::Told;
    use crate::application::services::model_contract::test_support::samples::{
        Finding, FitEachInput, FitInput, Page, SampleFit, SampleFitEach, SampleFitEachLeast,
        SampleFitLeast, SamplePick, Tool,
    };
    use crate::application::services::model_contract::test_support::taint::Marks;
    use crate::application::services::model_contract::test_support::ScriptedModel;
    use crate::shared::text::group_digits;

    const WINDOW: usize = 16_384;
    const QUESTION: &str = "When is slack water at the harbour mouth?";
    const CITES_P3: &str = r#"{"text":"Slack water is at noon.","pages":["p3"]}"#;
    const CITES_P1_AND_P5: &str = r#"{"text":"Slack water is at noon.","pages":["p1","p5"]}"#;
    const CITES_P1: &str = r#"{"text":"Slack water is at noon.","pages":["p1"]}"#;
    const CITES_NONE: &str = r#"{"text":"No page was held.","pages":[]}"#;

    /// A model with a window of its own that counts exactly at `exact_percent` of the estimate, or cannot count.
    struct Fitting {
        inner: ScriptedModel,
        window: usize,
        exact_percent: Option<usize>,
        exact_calls: AtomicUsize,
    }

    impl Fitting {
        fn new<C: Contract>(window: usize, exact_percent: Option<usize>, reply: &str) -> Self {
            let reply = reply.to_owned();
            let inner = ScriptedModel::new().on_request::<C>(move |_, _| {
                let text = reply.clone();
                Box::pin(async move { Ok(CompletionResponse::from_text(text)) })
            });
            Self::around(inner, window, exact_percent)
        }

        fn around(inner: ScriptedModel, window: usize, exact_percent: Option<usize>) -> Self {
            Self {
                inner,
                window,
                exact_percent,
                exact_calls: AtomicUsize::new(0),
            }
        }

        fn prompts(&self) -> Vec<String> {
            self.inner
                .sent()
                .iter()
                .map(|sent| prompt_of(&sent.request))
                .collect()
        }

        fn exact_calls(&self) -> usize {
            self.exact_calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl crate::application::ports::CompletionPort for Fitting {
        async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
            self.inner.complete(request).await
        }

        async fn is_ready(&self) -> Result<bool> {
            Ok(true)
        }
    }

    impl crate::application::ports::ModelCapabilities for Fitting {
        fn model_name(&self) -> &str {
            self.inner.model_name()
        }

        fn max_context_tokens(&self) -> usize {
            self.window
        }

        fn enforces(
            &self,
            schema: &crate::application::services::model_contract::shape::Schema,
        ) -> bool {
            self.inner.enforces(schema)
        }
    }

    #[async_trait]
    impl crate::application::ports::TokenCounting for Fitting {
        fn counts_tokens_exactly(&self) -> bool {
            self.exact_percent.is_some()
        }

        async fn count_tokens_exact(&self, text: &str) -> Result<usize> {
            self.exact_calls.fetch_add(1, Ordering::SeqCst);
            let estimate = self.inner.count_tokens(text);
            Ok((estimate * self.exact_percent.unwrap_or(100)).div_ceil(100))
        }
    }

    impl crate::application::ports::BackendTelemetry for Fitting {}

    impl crate::application::ports::PromptCacheControl for Fitting {}

    /// The text of a page that the model estimates at `tokens`.
    fn page_text(model: &Fitting, number: usize, tokens: usize) -> String {
        let mut text = format!("Page {number} of the tide table:");
        while model.count_tokens(&text) < tokens {
            text.push_str(" tide");
        }
        text
    }

    /// One page for each of `tokens`, written at that size and costed at it.
    fn pages_of(model: &Fitting, tokens: &[usize]) -> Vec<(String, usize)> {
        tokens
            .iter()
            .enumerate()
            .map(|(at, tokens)| (page_text(model, at + 1, *tokens), *tokens))
            .collect()
    }

    /// Small pages that are costed at `costs`, whatever their text.
    fn costed_pages(model: &Fitting, costs: &[usize]) -> Vec<(String, usize)> {
        pages_of(model, &vec![10; costs.len()])
            .into_iter()
            .zip(costs)
            .map(|((text, _), cost)| (text, *cost))
            .collect()
    }

    /// The tokens the request leaves for pages once it holds none.
    fn space_of(model: &Fitting) -> usize {
        let skeleton = FitInput::of(QUESTION, &[]);
        room::<SampleFit>(model, &skeleton, &CallOptions::default()).unwrap()
    }

    /// The numbers, of the first `of` handles, that `prompt` shows.
    fn handles_in(prompt: &str, of: usize) -> Vec<usize> {
        (1..=of)
            .filter(|n| prompt.contains(&format!("[p{n}]")))
            .collect()
    }

    async fn ask_pages(model: &Fitting, input: &FitInput) -> Settled<Finding> {
        let mut scope = Scope::for_question();
        ask::<SampleFit>(model, &Plain, &mut scope, input, &CallOptions::default())
            .await
            .unwrap()
    }

    fn cited(settled: Settled<Finding>) -> Vec<usize> {
        let Settled::Answered(finding) = settled else {
            panic!("the answer did not settle: {settled:?}");
        };
        finding
            .pages
            .iter()
            .map(|picked| picked.reference)
            .collect()
    }

    #[tokio::test]
    async fn material_that_fits_is_all_shown() {
        let model = Fitting::new::<SampleFit>(WINDOW, None, CITES_P3);
        let space = space_of(&model);
        assert!(space > 1_000, "{space}");
        let pages = pages_of(&model, &[space / 5; 3]);
        let settled = ask_pages(&model, &FitInput::of(QUESTION, &pages)).await;
        let prompts = model.prompts();
        assert_eq!(prompts.len(), 1);
        assert_eq!(handles_in(&prompts[0], 3), [1, 2, 3]);
        assert_eq!(cited(settled), [3]);
    }

    #[tokio::test]
    async fn material_beyond_the_room_is_left_out() {
        let model = Fitting::new::<SampleFit>(WINDOW, None, CITES_P1_AND_P5);
        let space = space_of(&model);
        let pages = pages_of(&model, &[space * 3 / 10; 5]);
        let settled = ask_pages(&model, &FitInput::of(QUESTION, &pages)).await;
        let prompts = model.prompts();
        assert_eq!(prompts.len(), 1);
        assert_eq!(handles_in(&prompts[0], 5), [1, 2, 3]);
        assert_eq!(cited(settled), [1]);
    }

    #[tokio::test]
    async fn a_backend_that_counts_more_than_the_estimate_is_given_less() {
        let estimating = Fitting::new::<SampleFit>(WINDOW, None, CITES_P1);
        let counting = Fitting::new::<SampleFit>(WINDOW, Some(150), CITES_P1);
        let space = space_of(&estimating);
        let pages = pages_of(&estimating, &[space / 6; 5]);
        let input = FitInput::of(QUESTION, &pages);
        ask_pages(&estimating, &input).await;
        ask_pages(&counting, &input).await;
        assert_eq!(handles_in(&estimating.prompts()[0], 5), [1, 2, 3, 4, 5]);
        assert_eq!(estimating.exact_calls(), 0);
        let shown = handles_in(&counting.prompts()[0], 5);
        let opening: Vec<usize> = (1..=shown.len()).collect();
        assert_eq!(shown, opening);
        assert!(shown.len() < 5, "{shown:?}");
        assert!(counting.exact_calls() > 0);
    }

    #[tokio::test]
    async fn no_room_asks_without_material() {
        let model = Fitting::new::<SampleFit>(WINDOW, None, CITES_NONE);
        let space = space_of(&model);
        let costed = costed_pages(&model, &[space + 1, 10, 10]);
        let settled = ask_pages(&model, &FitInput::of(QUESTION, &costed)).await;
        let prompts = model.prompts();
        assert_eq!(prompts.len(), 1);
        assert!(handles_in(&prompts[0], 3).is_empty());
        assert!(cited(settled).is_empty());
    }

    async fn ask_least(model: &Fitting, input: &FitInput) -> Result<Settled<Finding>> {
        let mut scope = Scope::for_question();
        ask::<SampleFitLeast>(model, &Plain, &mut scope, input, &CallOptions::default()).await
    }

    #[tokio::test]
    async fn a_least_room_the_request_does_not_leave_fails_and_sends_nothing() {
        let model = Fitting::new::<SampleFitLeast>(WINDOW, None, CITES_NONE);
        let space = space_of(&model);
        let costed = costed_pages(&model, &[space + 1, 10, 10]);
        let error = ask_least(&model, &FitInput::of(QUESTION, &costed))
            .await
            .unwrap_err();
        let AppError::WindowTooSmall(message) = error else {
            panic!("expected the window to be too small, got {error:?}");
        };
        // Counts are grouped as the app shows them everywhere: 16,384.
        for fact in [
            model.model_name().to_owned(),
            group_digits(WINDOW as u64),
            group_digits(space as u64),
            group_digits((space + 1) as u64),
        ] {
            assert!(message.contains(&fact), "{fact} is not in {message}");
        }
        assert!(model.prompts().is_empty());
    }

    /// [`SampleFitLeast`], whose material cuts to none once there is room for
    /// any: the fitting finds nothing to send but the request without it.
    struct SampleFitBare;

    impl Contract for SampleFitBare {
        const ID: ContractId = ContractId::new("sample-fit-bare");
        type Input = FitInput;
    }

    impl Answered for SampleFitBare {
        type Answer = Value<Finding>;
        const ALONE: Alone = Alone::Pending;

        fn says(input: &FitInput, showing: &mut Showing<'_>) -> Result<Says> {
            SampleFitLeast::says(input, showing)
        }

        fn within(input: &FitInput, room: usize) -> Option<FitInput> {
            SampleFitLeast::within(input, room).filter(|_| room == 0)
        }

        fn least_room(llm: &dyn LLMPort, input: &FitInput) -> usize {
            SampleFitLeast::least_room(llm, input)
        }
    }

    /// Every way the fitting ends without material holds the request to its
    /// least room: one that finds nothing to cut sends nothing either.
    #[tokio::test]
    async fn a_request_left_without_material_still_needs_its_least_room() {
        let model = Fitting::new::<SampleFitBare>(WINDOW, None, CITES_NONE);
        let costed = costed_pages(&model, &[10, 10]);
        let input = FitInput::of(QUESTION, &costed);
        let mut scope = Scope::for_question();
        let error =
            ask::<SampleFitBare>(&model, &Plain, &mut scope, &input, &CallOptions::default())
                .await
                .unwrap_err();
        assert!(matches!(error, AppError::WindowTooSmall(_)), "{error:?}");
        assert!(model.prompts().is_empty());
    }

    #[tokio::test]
    async fn a_request_whose_skeleton_does_not_fit_fails_when_a_least_room_is_declared() {
        let model = Fitting::new::<SampleFitLeast>(40, None, CITES_NONE);
        let costed = costed_pages(&model, &[1, 1]);
        let error = ask_least(&model, &FitInput::of(QUESTION, &costed))
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::WindowTooSmall(_)), "{error:?}");
        assert!(model.prompts().is_empty());
    }

    #[tokio::test]
    async fn the_least_room_decides_at_the_boundary_for_the_fitting_and_for_the_early_decision() {
        let space = space_of(&Fitting::new::<SampleFitLeast>(WINDOW, None, CITES_P1));
        for (least, leaves) in [(space - 1, true), (space, true), (space + 1, false)] {
            let model = Fitting::new::<SampleFitLeast>(WINDOW, None, CITES_P1);
            let costed = costed_pages(&model, &[least, 10]);
            let input = FitInput::of(QUESTION, &costed);
            let early =
                leaves_least_room::<SampleFitLeast>(&model, &input, &CallOptions::default());
            assert_eq!(early.unwrap(), leaves, "{least} against {space}");
            let asked = ask_least(&model, &input).await;
            assert_eq!(asked.is_ok(), leaves, "{least} against {space}");
            assert_eq!(model.prompts().len(), usize::from(leaves));
        }
    }

    #[tokio::test]
    async fn a_backend_that_counts_more_than_the_estimate_fails_a_request_shrunk_below_its_least_room(
    ) {
        let model = Fitting::new::<SampleFitLeast>(WINDOW, Some(150), CITES_P1);
        let space = space_of(&model);
        let pages = pages_of(&model, &[space * 9 / 10]);
        let input = FitInput::of(QUESTION, &pages);
        assert!(
            leaves_least_room::<SampleFitLeast>(&model, &input, &CallOptions::default()).unwrap(),
            "the estimate leaves the room"
        );
        let error = ask_least(&model, &input).await.unwrap_err();
        assert!(matches!(error, AppError::WindowTooSmall(_)), "{error:?}");
        assert!(model.exact_calls() > 0, "the shrink came of a measure");
        assert!(model.prompts().is_empty());
    }

    /// Pages to note new findings from, and the findings noted so far.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct NoteInput {
        pages: Packed<Page>,
        noted: Vec<String>,
    }

    /// New findings from the pages, written as [`Names`] reads them, and not
    /// worth asking without the first page. A request for the rest lists the
    /// findings noted so far, so it grows with them. Finding none leaves the
    /// ask open rather than failing it, so a first request refused for want of
    /// room is told apart from an answer that found nothing.
    struct SampleNotes;

    impl Contract for SampleNotes {
        const ID: ContractId = ContractId::new("sample-notes");
        type Input = NoteInput;
    }

    impl Answered for SampleNotes {
        type Answer = Names;
        const ALONE: Alone = Alone::Pending;

        fn says(input: &NoteInput, showing: &mut Showing<'_>) -> Result<Says> {
            let held: Vec<Page> = input.pages.iter().cloned().collect();
            let pages = showing
                .show(&held)?
                .iter()
                .map(|(handle, page)| format!("{} {}", handle.bracketed(), page.text.0))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(Says::new(
                "You note what the tide tables of a harbour say.",
                format!(
                    "Note each new finding on a line of its own, after a plus sign.\n\nNoted so far:\n{}\n\n{pages}",
                    input.noted.join("\n")
                ),
            ))
        }

        fn within(input: &NoteInput, room: usize) -> Option<NoteInput> {
            Some(NoteInput {
                pages: input.pages.within(room),
                noted: input.noted.clone(),
            })
        }

        fn least_room(_llm: &dyn LLMPort, input: &NoteInput) -> usize {
            input.pages.least()
        }
    }

    /// A request for the rest that the findings noted so far leave short of
    /// its least room is not sent: the ask ends with what stands, the rest
    /// unanswered for want of room, rather than failing and losing it.
    #[tokio::test]
    async fn a_request_for_the_rest_short_of_its_least_room_ends_with_what_stands() {
        let finding = format!(
            "Slack water comes at noon{}.",
            " and again near midnight".repeat(20)
        );
        let reply = format!("+ {finding}\n");
        let script = Script::new(&[(reply.as_str(), LENGTH)]);
        let call = CallOptions::default();
        let bare = |noted: &[String]| NoteInput {
            pages: Packed::default(),
            noted: noted.to_vec(),
        };
        let first_room = room::<SampleNotes>(&script, &bare(&[]), &call).unwrap();
        let rest_room =
            room::<SampleNotes>(&script, &bare(std::slice::from_ref(&finding)), &call).unwrap();
        assert!(rest_room < first_room, "{rest_room} against {first_room}");
        // The first page takes all the room the first request leaves.
        let page = Page {
            number: 1,
            text: Told("Page 1 of the tide table: slack water at noon.".to_owned()),
        };
        let asked = NoteInput {
            pages: Packed::new(vec![page], |_| first_room),
            noted: Vec::new(),
        };
        let mut scope = Scope::for_question();
        let found = ask_new::<SampleNotes>(
            &script,
            &Plain,
            &mut scope,
            asked.clone(),
            |standing: &[String]| {
                Some(NoteInput {
                    noted: standing.to_vec(),
                    ..asked.clone()
                })
            },
            &call,
        )
        .await
        .unwrap();
        assert_eq!(found.items, [finding]);
        assert_eq!(found.rest, Some(Why::NoRoom));
        assert_eq!(script.sent(), 1, "the request for the rest is not sent");
        assert!(script.prompt(0).contains("[p1] Page 1 of the tide table"));
    }

    /// The first request of an ask for new things, with nothing standing,
    /// fails as [`ask`] does and sends nothing.
    #[tokio::test]
    async fn a_first_request_for_new_things_short_of_its_least_room_fails_and_sends_nothing() {
        let script = Script::new(&[]);
        let call = CallOptions::default();
        let bare = NoteInput {
            pages: Packed::default(),
            noted: Vec::new(),
        };
        let space = room::<SampleNotes>(&script, &bare, &call).unwrap();
        let page = Page {
            number: 1,
            text: Told("Page 1 of the tide table: slack water at noon.".to_owned()),
        };
        let asked = NoteInput {
            pages: Packed::new(vec![page], |_| space + 1),
            noted: Vec::new(),
        };
        let mut scope = Scope::for_question();
        let error = ask_new::<SampleNotes>(
            &script,
            &Plain,
            &mut scope,
            asked,
            |_: &[String]| None,
            &call,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::WindowTooSmall(_)), "{error:?}");
        assert_eq!(script.sent(), 0);
    }

    #[tokio::test]
    async fn a_contract_that_packs_nothing_always_leaves_its_least_room() {
        let model = Fitting::new::<SamplePick>(WINDOW, None, r#"{"pick":"t1"}"#);
        let input = SamplePick::fixture(&mut Marks::new());
        assert!(leaves_least_room::<SamplePick>(&model, &input, &CallOptions::default()).unwrap());
    }

    #[tokio::test]
    async fn a_contract_without_material_is_not_measured() {
        let model = Fitting::new::<SamplePick>(WINDOW, Some(200), r#"{"pick":"t1"}"#);
        assert!(model.counts_tokens_exactly());
        let input = SamplePick::fixture(&mut Marks::new());
        let mut scope = Scope::for_question();
        let settled =
            ask::<SamplePick>(&model, &Plain, &mut scope, &input, &CallOptions::default())
                .await
                .unwrap();
        assert!(matches!(settled, Settled::Answered(Some(_))), "{settled:?}");
        assert_eq!(model.prompts().len(), 1);
        assert_eq!(model.exact_calls(), 0);
    }

    #[tokio::test]
    async fn each_batch_is_cut_to_the_room() {
        let reply = r#"{"entries":[{"of":"t1","mood":"calm","why":"dry"},{"of":"t2","mood":"tense","why":"damp"}]}"#;
        let model = Fitting::new::<SampleFitEach>(WINDOW, None, reply);
        let tools: Vec<Tool> = ["brass compass", "rope coil"]
            .iter()
            .enumerate()
            .map(|(at, name)| Tool {
                key: format!("tool-{at}"),
                name: Told((*name).to_owned()),
                slots: Vec::new(),
            })
            .collect();
        let skeleton = FitEachInput {
            tools: tools.clone(),
            pages: Packed::default(),
        };
        let space = room::<SampleFitEach>(&model, &skeleton, &CallOptions::default()).unwrap();
        let pages = FitInput::of(QUESTION, &pages_of(&model, &[space * 3 / 10; 5])).pages;
        let mut scope = Scope::for_question();
        let settled = ask_each::<SampleFitEach>(
            &model,
            &Plain,
            &mut scope,
            &tools,
            |open: &[&Tool], _: &[Entry<SampleFitEach>]| FitEachInput {
                tools: open.iter().map(|tool| (*tool).clone()).collect(),
                pages: pages.clone(),
            },
            &CallOptions::default(),
        )
        .await
        .unwrap();
        let prompts = model.prompts();
        assert_eq!(prompts.len(), 1);
        let shown: Vec<usize> = (1..=5)
            .filter(|n| prompts[0].contains(&format!("Page {n} of the tide table")))
            .collect();
        assert_eq!(shown, [1, 2, 3]);
        let whys: Vec<String> = settled
            .into_iter()
            .map(|one| match one {
                Settled::Answered(verdict) => verdict.why,
                Settled::Unanswered(why) => panic!("unanswered: {why:?}"),
            })
            .collect();
        assert_eq!(whys, ["dry", "damp"]);
    }

    #[tokio::test]
    async fn a_batch_whose_least_room_does_not_fit_is_split_before_any_send() {
        let judging = ScriptedModel::new().on_request::<SampleFitEachLeast>(|sent, _| {
            let prompt = sent.prompt();
            let entries: Vec<String> = [("t1", "dry"), ("t2", "damp")]
                .iter()
                .filter(|(handle, _)| prompt.contains(&format!("[{handle}] ")))
                .map(|(handle, why)| format!(r#"{{"of":"{handle}","mood":"calm","why":"{why}"}}"#))
                .collect();
            let reply = format!(r#"{{"entries":[{}]}}"#, entries.join(","));
            Box::pin(async move { Ok(CompletionResponse::from_text(reply)) })
        });
        let model = Fitting::around(judging, WINDOW, None);
        let tools: Vec<Tool> = ["brass compass", "rope coil"]
            .iter()
            .enumerate()
            .map(|(at, name)| Tool {
                key: format!("tool-{at}"),
                name: Told((*name).to_owned()),
                slots: Vec::new(),
            })
            .collect();
        let skeleton = FitEachInput {
            tools: tools.clone(),
            pages: Packed::default(),
        };
        let space = room::<SampleFitEachLeast>(&model, &skeleton, &CallOptions::default()).unwrap();
        // One copy of the first page is required for each tool: two do not fit, one does.
        let pages = FitInput::of(QUESTION, &costed_pages(&model, &[space * 3 / 4])).pages;
        let mut scope = Scope::for_question();
        let settled = ask_each::<SampleFitEachLeast>(
            &model,
            &Plain,
            &mut scope,
            &tools,
            |open: &[&Tool], _: &[Entry<SampleFitEachLeast>]| FitEachInput {
                tools: open.iter().map(|tool| (*tool).clone()).collect(),
                pages: pages.clone(),
            },
            &CallOptions::default(),
        )
        .await
        .unwrap();
        let prompts = model.prompts();
        assert_eq!(prompts.len(), 2, "one request for each tool, none for both");
        assert!(prompts[0].contains("brass compass") && !prompts[0].contains("rope coil"));
        assert!(prompts[1].contains("rope coil") && !prompts[1].contains("brass compass"));
        let whys: Vec<String> = settled
            .into_iter()
            .map(|one| match one {
                Settled::Answered(verdict) => verdict.why,
                Settled::Unanswered(why) => panic!("unanswered: {why:?}"),
            })
            .collect();
        assert_eq!(whys, ["dry", "damp"]);
    }

    #[tokio::test]
    async fn an_item_whose_least_room_does_not_fit_alone_fails_the_ask() {
        let model = Fitting::around(
            ScriptedModel::new().on_request::<SampleFitEachLeast>(|_, _| {
                Box::pin(async {
                    Ok(CompletionResponse::from_text(
                        r#"{"entries":[]}"#.to_owned(),
                    ))
                })
            }),
            WINDOW,
            None,
        );
        let tools = vec![Tool {
            key: "tool-0".to_owned(),
            name: Told("brass compass".to_owned()),
            slots: Vec::new(),
        }];
        let skeleton = FitEachInput {
            tools: tools.clone(),
            pages: Packed::default(),
        };
        let space = room::<SampleFitEachLeast>(&model, &skeleton, &CallOptions::default()).unwrap();
        let pages = FitInput::of(QUESTION, &costed_pages(&model, &[space + 1])).pages;
        let mut scope = Scope::for_question();
        let error = ask_each::<SampleFitEachLeast>(
            &model,
            &Plain,
            &mut scope,
            &tools,
            |open: &[&Tool], _: &[Entry<SampleFitEachLeast>]| FitEachInput {
                tools: open.iter().map(|tool| (*tool).clone()).collect(),
                pages: pages.clone(),
            },
            &CallOptions::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::WindowTooSmall(_)), "{error:?}");
        assert!(model.prompts().is_empty());
    }

    #[test]
    fn room_is_what_the_skeleton_leaves() {
        let call = CallOptions::default();
        let skeleton = FitInput::of(QUESTION, &[]);
        let room_in = |window: usize| {
            let model = Fitting::new::<SampleFit>(window, None, "");
            room::<SampleFit>(&model, &skeleton, &call).unwrap()
        };
        let normal = room_in(WINDOW);
        let smaller = room_in(WINDOW / 4);
        assert!(smaller > 0, "{smaller}");
        assert!(normal > smaller, "{normal} {smaller}");
        assert_eq!(room_in(40), 0);
    }
}

mod ruling {
    use super::*;

    /// [`One`], which declares no text for a person.
    struct OneQuiet;

    impl Contract for OneQuiet {
        const ID: ContractId = ContractId::new("test-one-quiet");
        type Input = Input;
    }

    impl Answered for OneQuiet {
        type Answer = Word;
        const ALONE: Alone = Alone::Pending;

        fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
            says(input, showing)
        }

        fn accept(_input: &Input, statement: &String) -> std::result::Result<(), Refusal> {
            refuse(statement)
        }
    }

    fn shown_two() -> Input {
        Input::of(&[1, 2])
    }

    fn refused_for(settled: Settled<String>) -> String {
        match settled {
            Settled::Unanswered(Why::Refused(reason)) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn text_for_a_person_that_writes_a_shown_name_is_refused_and_corrected_once() {
        let script = Script::new(&[("see [t1] for it", STOP), ("it holds", STOP)]);
        let settled = run_one(&script, &shown_two()).await.unwrap();
        assert_eq!(settled, Settled::Answered("it holds".to_owned()));
        assert_eq!(script.sent(), 2);
    }

    #[tokio::test]
    async fn the_refusal_names_the_group_that_was_written() {
        let script = Script::new(&[("see [t1, t2]", STOP), ("see [t1, t2]", STOP)]);
        let reason = refused_for(run_one(&script, &shown_two()).await.unwrap());
        assert!(reason.contains("[t1, t2]"), "{reason}");
        assert_eq!(script.sent(), 2);
    }

    #[tokio::test]
    async fn text_that_only_looks_like_a_name_or_is_in_code_is_accepted() {
        for text in [
            "The range [Q1, Q3] spans it.",
            "Nothing was shown as [t9].",
            "Index it with `a[t1]` here.",
        ] {
            let script = Script::new(&[(text, STOP)]);
            let settled = run_one(&script, &shown_two()).await.unwrap();
            assert_eq!(settled, Settled::Answered(text.to_owned()), "{text}");
            assert_eq!(script.sent(), 1);
        }
    }

    #[tokio::test]
    async fn a_contract_that_declares_no_text_for_a_person_is_not_refused_for_a_name() {
        let script = Script::new(&[("see [t1]", STOP)]);
        let mut scope = Scope::for_question();
        let settled = ask::<OneQuiet>(
            &script,
            &Plain,
            &mut scope,
            &shown_two(),
            &CallOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(settled, Settled::Answered("see [t1]".to_owned()));
    }

    #[tokio::test]
    async fn the_names_that_count_are_the_ones_this_request_showed_not_a_count_of_things() {
        let mut scope = Scope::for_question();
        let ask_about = |tiles: &[u32], replies: &[(&str, &'static str)]| {
            let script = Script::new(replies);
            let input = Input::of(tiles);
            (script, input)
        };
        let (script, input) = ask_about(&[7, 8], &[("first", STOP)]);
        ask::<One>(&script, &Plain, &mut scope, &input, &CallOptions::default())
            .await
            .unwrap();

        // Tiles 9 and 10 are named t3 and t4: a scope never reuses a name.
        let (script, input) = ask_about(&[9, 10], &[("see [t3]", STOP), ("see [t3]", STOP)]);
        let settled = ask::<One>(&script, &Plain, &mut scope, &input, &CallOptions::default())
            .await
            .unwrap();
        assert!(refused_for(settled).contains("[t3]"));

        // t1 was shown to the first request of the scope, not to this one.
        let (script, input) = ask_about(&[9, 10], &[("see [t1]", STOP)]);
        let settled = ask::<One>(&script, &Plain, &mut scope, &input, &CallOptions::default())
            .await
            .unwrap();
        assert_eq!(settled, Settled::Answered("see [t1]".to_owned()));
    }

    #[tokio::test]
    async fn a_new_item_that_writes_a_shown_name_is_left_out_and_the_others_stand() {
        let script = Script::new(&[("+ see [t1]\n+ fine", STOP)]);
        let mut scope = Scope::for_question();
        let found = ask_new::<New>(
            &script,
            &Plain,
            &mut scope,
            shown_two(),
            |_: &[String]| None,
            &CallOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(found.items, ["fine"]);
        assert_eq!(found.left_out, 1);
    }

    #[tokio::test]
    async fn an_entry_that_writes_a_shown_name_is_refused_in_the_batch_and_again_when_asked_alone()
    {
        let script = Script::new(&[("t1=see [t2]\nt2=ok", STOP), ("t1=see [t1]", STOP)]);
        let settled = run_each(&script, &tiles(2), &no_calls(), 0, false)
            .await
            .unwrap();
        let [first, second] = <[Settled<String>; 2]>::try_from(settled).unwrap();
        assert_eq!(second, Settled::Answered("ok".to_owned()));
        assert!(refused_for(first).contains("[t1]"));
        assert_eq!(script.sent(), 2);
    }
}

mod metering {
    use super::*;

    /// A model that reports 7 input and 3 output tokens for every reply.
    struct Counting {
        replies: Mutex<VecDeque<&'static str>>,
    }

    impl Counting {
        fn new(replies: &[&'static str]) -> Self {
            Self {
                replies: Mutex::new(replies.iter().copied().collect()),
            }
        }
    }

    #[async_trait]
    impl crate::application::ports::CompletionPort for Counting {
        async fn complete(&self, _request: &CompletionRequest) -> Result<CompletionResponse> {
            let text = self.replies.lock().unwrap().pop_front().unwrap_or("red");
            Ok(CompletionResponse {
                input_tokens: 7,
                output_tokens: 3,
                finish_reason: STOP.into(),
                ..CompletionResponse::from_text(text)
            })
        }

        async fn is_ready(&self) -> Result<bool> {
            Ok(true)
        }
    }

    impl crate::application::ports::ModelCapabilities for Counting {
        fn model_name(&self) -> &str {
            "counting"
        }

        fn max_context_tokens(&self) -> usize {
            32_768
        }

        fn enforces(
            &self,
            _schema: &crate::application::services::model_contract::shape::Schema,
        ) -> bool {
            false
        }
    }

    impl crate::application::ports::TokenCounting for Counting {}

    impl crate::application::ports::BackendTelemetry for Counting {}

    impl crate::application::ports::PromptCacheControl for Counting {}

    #[tokio::test]
    async fn a_plain_send_carries_the_tokens_the_model_reported() {
        let llm = Counting::new(&["red"]);
        let request = GroundedRequest::of("You judge tiles.".into(), "Say a word.".into());
        let sent = Plain.send(&llm, request).await.unwrap();
        assert_eq!(
            sent.usage,
            Usage {
                sends: 1,
                input: 7,
                output: 3
            }
        );
    }

    #[tokio::test]
    async fn a_metered_transport_adds_up_every_send_and_follow() {
        let llm = Counting::new(&["bad", "red"]);
        let plain = Plain;
        let metered = Metered::new(&plain);
        assert_eq!(metered.used(), Usage::default());
        let settled = ask::<One>(
            &llm,
            &metered,
            &mut Scope::for_question(),
            &Input::of(&[]),
            &CallOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(settled, Settled::Answered("red".to_owned()));
        assert_eq!(llm.replies.lock().unwrap().len(), 0);
        assert_eq!(
            metered.used(),
            Usage {
                sends: 2,
                input: 14,
                output: 6
            },
            "the send and its correction"
        );
    }
}
