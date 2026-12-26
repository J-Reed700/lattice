#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use lattice_core::application::ports::TokenCounting as _;

use super::super::prompt::LessonPrompt;
use super::super::{requirements, Answering, WRONG_CHOICES};
use super::draft::{cite_into, question as stored_question, quotes_of};
use super::input::{Source, Topic};
use super::schema::{
    ClosingDraft, Criterion, Part, Practice, Question, QuestionsDraft, Teaching, Wrong,
};
use super::stages::{authored, WriterStage, DRAFT_BRIEF};
use super::written::{WrittenTeaching, CUT_MARKER};
use super::*;
use crate::dto::{LearningPracticeEvidenceDimension, LearningSourceDto, LessonQuestionKind};
use crate::lessons::rows::Quotes;
use crate::lessons::shape::{ShapePolicy, StandardShape};
use crate::lessons::structured_call::{is_draft_request, task_messages, Asking};
use futures::future::BoxFuture;
use lattice_core::application::ports::llm_port::{CompletionInput, CompletionResponse};
use lattice_core::application::services::model_contract::ask::{ask, Refusal};
use lattice_core::application::services::model_contract::shape::Vocabulary;
use lattice_core::application::services::model_contract::shown::{Kind, Picked};
use lattice_core::application::services::model_contract::test_support::taint::{holds, Marks};
use lattice_core::application::services::model_contract::test_support::ScriptedModel;
use lattice_core::application::services::model_contract::units::Quoted;
use lattice_core::shared::error::AppError;

/// Any input hash: outside a job scope the writer saves nothing.
const INPUT_HASH: &str = "inputs";

const GATE: &str = "The harbour gate opens at first light.";

const CRANE: &str = "The crane lifts crate one before the tide turns.";

const KILN: &str = "The kiln fires every bowl once the damper is shut.";

fn source(id: &str, title: &str, excerpt: &str) -> LearningSourceDto {
    LearningSourceDto {
        id: id.into(),
        title: title.into(),
        url: None,
        excerpt: excerpt.into(),
        acquired_at: 1,
    }
}

fn sources() -> Vec<LearningSourceDto> {
    vec![
        source("source-a", "Harbour almanac", &format!("{GATE} {CRANE}")),
        source("source-b", "Kiln manual", KILN),
    ]
}

/// The prompt the authoring stage saves, read back as a resumed job reads it.
fn stored_prompt() -> LessonPrompt {
    let stored = json!({
        "task": "Prepare one lesson",
        "programGoal": "Learn harbour tides.",
        "priorKnowledge": "Reads a tide table.",
        "courseDepth": null,
        "courseSequence": {"curriculum": [], "coursePlan": []},
        "currentModule": null,
        "lesson": {"title": "Harbour tides"},
        "sources": [
            {"sourceIndex": 0, "title": "Harbour almanac", "url": null, "excerpt": format!("{GATE} {CRANE}")},
            {"sourceIndex": 1, "title": "Kiln manual", "url": null, "excerpt": KILN}
        ],
        "evidenceByTopic": [
            {"topic": "Gate times", "coveringSourceIndexes": [0]},
            {"topic": "Kilns", "coveringSourceIndexes": [0, 1]}
        ],
        "referenceCatalog": [],
        "lessonShape": ["Two ideas, each taught with an explanation and a check."],
        "requirements": ["Old."]
    })
    .to_string();
    LessonPrompt::read(&stored).unwrap()
}

fn request_of(prompt: &LessonPrompt) -> (String, Value) {
    let input = Input::of(prompt, &sources(), StandardShape.lengths());
    let mut scope = Scope::for_question();
    let says = LessonTeachingWriter::says(&input, &mut scope.request()).unwrap();
    (says.instructions, serde_json::from_str(&says.task).unwrap())
}

fn reply(text: String) -> BoxFuture<'static, Result<CompletionResponse>> {
    Box::pin(std::future::ready(Ok(CompletionResponse::from_text(text))))
}

fn stage_slice(full: &str, stage: &str) -> String {
    let Ok(parsed) = serde_json::from_str::<Value>(full) else {
        return full.to_owned();
    };
    let Some(obj) = parsed.as_object() else {
        return full.to_owned();
    };
    match stage {
        "teaching" if obj.contains_key("ideas") => json!({"ideas": obj["ideas"]}).to_string(),
        "closing" if obj.contains_key("guidedPractice") => json!({
            "guidedPractice": obj["guidedPractice"],
            "independentPractice": obj["independentPractice"],
            "reflection": obj["reflection"],
            "recap": obj["recap"],
        })
        .to_string(),
        "questions" if obj.contains_key("questions") => {
            json!({"questions": obj["questions"]}).to_string()
        }
        _ => full.to_owned(),
    }
}

/// A model that answers all three writer stages with slices of `answer(instructions, task)`,
/// and each reasoning draft step with prose.
fn writing(answer: impl Fn(&str, &str) -> String + Send + Sync + 'static) -> ScriptedModel {
    let answer = std::sync::Arc::new(answer);
    let a1 = answer.clone();
    let a2 = answer.clone();
    let a3 = answer;
    ScriptedModel::new()
        .on_request::<LessonTeachingWriter>(move |sent, _| {
            if is_draft_request(&sent.request) {
                return reply("The teaching core is planned.".to_owned());
            }
            let (system, user) = task_messages(&sent.request);
            reply(stage_slice(&a1(system, user), "teaching"))
        })
        .on_request::<LessonClosingWriter>(move |sent, _| {
            if is_draft_request(&sent.request) {
                return reply("The closing sections are planned.".to_owned());
            }
            let (system, user) = task_messages(&sent.request);
            reply(stage_slice(&a2(system, user), "closing"))
        })
        .on_request::<LessonQuestionsWriter>(move |sent, _| {
            if is_draft_request(&sent.request) {
                return reply("The questions are planned.".to_owned());
            }
            let (system, user) = task_messages(&sent.request);
            reply(stage_slice(&a3(system, user), "questions"))
        })
}

/// The handles of one source's sentences, as the task shows them.
fn handles(task: &Value, source: usize) -> Vec<String> {
    task["sources"][source]["excerpt"]
        .as_str()
        .unwrap()
        .split('[')
        .skip(1)
        .map(|marked| marked.split_once(']').unwrap().0.to_owned())
        .collect()
}

fn part(title: &str, cites: &[String]) -> Value {
    json!({"title": title, "body": "Its body.", "cites": cites, "citations": []})
}

fn practice(title: &str, cites: &[String]) -> Value {
    json!({"title": title, "body": "Its body.",
        "rubric": [{"title": "Clear", "description": "States it.", "dimension": "recall"}],
        "cites": cites, "citations": []})
}

fn written(_: &str, user: &str) -> String {
    written_answer(user).to_string()
}

fn written_answer(user: &str) -> Value {
    let task: Value = serde_json::from_str(user).unwrap();
    let gate = handles(&task, 0);
    let (first, second) = (gate[0].clone(), gate[1].clone());
    let kiln = handles(&task, 1)[0].clone();
    json!({
        "ideas": [
            {"sections": [
                {"kind": "explanation", "title": "Gates", "body": "The gate opens early.",
                 "cites": [first], "citations": [{"sentence": "The gate opens early.", "cites": [first, second]}]},
                {"kind": "worked_example", "title": "Case", "body": "Work a case.", "cites": [second], "citations": []}
            ]},
            {"sections": [
                {"kind": "explanation", "title": "Kilns", "body": "Bowls fire.",
                 "cites": ["zz9", kiln], "citations": [{"sentence": "Bowls fire once shut.", "cites": ["q99"]}]}
            ]}
        ],
        "guidedPractice": practice("Try", std::slice::from_ref(&first)),
        "independentPractice": practice("Make", std::slice::from_ref(&first)),
        "reflection": part("Reflect", std::slice::from_ref(&kiln)),
        "recap": part("Recap", std::slice::from_ref(&kiln)),
        "questions": [{
            "kind": "quiz", "prompt": "When does the gate open?", "right": "Early",
            "wrong": [
                {"option": "Late", "reason": "It opens at first light."},
                {"option": "Never", "reason": "It does open."},
                {"option": "Noon", "reason": "Noon is long after."}
            ],
            "explanation": "It opens early.", "cites": [kiln], "citations": []
        }]
    })
}

#[test]
fn the_request_shows_what_the_model_is_told_and_nothing_internal() {
    let mut marks = Marks::new();
    let input = Input {
        brief: marks.told(stored_prompt().brief),
        sources: vec![Source {
            id: marks.reference("source-harbour-17".to_owned()),
            title: marks.told("Harbour almanac".to_owned()),
            url: Some(marks.told("https://example.test/almanac".to_owned())),
            excerpt: marks.told("The harbour gate opens at first light.".to_owned()),
        }],
        topics: vec![Topic {
            topic: marks.told("Gate times".to_owned()),
            covering: marks.internal(vec!["source-harbour-17".to_owned()]),
        }],
        reference_catalog: marks.told(json!([])),
        lesson_shape: marks.told(vec![
            "Two ideas, each taught with an explanation and a check.".to_owned(),
        ]),
        lengths: StandardShape.lengths(),
    };
    holds::<LessonTeachingWriter>(&input, &marks);
    let followup = FollowupInput {
        base: input,
        written_teaching: WrittenTeaching::of(
            &ScriptedModel::new(),
            &[json!({"kind": "explanation", "title": "Harbour gates", "body": "The harbour gates open early."})],
        )
        .unwrap(),
    };
    holds::<LessonClosingWriter>(&followup, &marks);
    holds::<LessonQuestionsWriter>(&followup, &marks);
}

#[test]
fn the_request_names_sources_and_their_sentences_by_handle() {
    let (_, task) = request_of(&stored_prompt());
    let keys: Vec<&str> = task
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "task",
            "programGoal",
            "priorKnowledge",
            "courseDepth",
            "courseSequence",
            "currentModule",
            "lesson",
            "sources",
            "evidenceByTopic",
            "referenceCatalog",
            "lessonShape",
            "requirements",
            "stageInstructions"
        ]
    );
    assert_eq!(task["sources"][0]["id"], "s1");
    assert_eq!(task["sources"][1]["id"], "s2");
    assert_eq!(
        task["sources"][0]["excerpt"],
        format!("[q1] {GATE} [q2] {CRANE}")
    );
    assert_eq!(task["sources"][1]["excerpt"], format!("[q3] {KILN}"));
    assert_eq!(
        task["evidenceByTopic"][1]["coveringSources"],
        json!(["s1", "s2"])
    );
    assert!(task["sources"][0].get("sourceIndex").is_none());
}

#[test]
fn the_writers_text_never_speaks_of_numbers_positions_or_parallel_lists() {
    let (instructions, task) = request_of(&stored_prompt());
    let text = format!("{instructions}\n{task}");
    for old in [
        "sourceIndex",
        "correctIndex",
        "rationales",
        "coveringSourceIndexes",
        "copy the supporting words",
    ] {
        assert!(!text.contains(old), "{old} in {text}");
    }
}

#[test]
fn the_saved_prompt_keeps_asking_for_what_later_stages_read() {
    let stored = requirements(Answering::Stored { grounded: true }).to_string();
    for kept in [
        "sourceIndexes whose excerpts cover each",
        "rationales has one entry per choice",
        "All other blocks use an empty rubric array.",
    ] {
        assert!(stored.contains(kept), "{kept} missing from {stored}");
    }
}

#[tokio::test]
async fn the_answer_becomes_the_draft_later_stages_read() {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let model = writing(written);

    let stored: Value =
        serde_json::from_str(&write(&model, &input, INPUT_HASH).await.unwrap()).unwrap();

    assert!(super::super::reads_as_lesson(&stored));
    let blocks = stored["blocks"].as_array().unwrap();
    let kinds: Vec<&str> = blocks.iter().map(|b| b["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "explanation",
            "worked_example",
            "explanation",
            "guided_practice",
            "independent_practice",
            "reflection",
            "recap"
        ]
    );
    assert_eq!(blocks[0]["sourceIndex"], 0);
    assert_eq!(blocks[0]["quote"], GATE);
    let cited = blocks[0]["citations"].as_array().unwrap();
    assert_eq!(cited.len(), 2);
    assert_eq!(
        cited[0],
        json!({"sentence": "The gate opens early.", "sourceIndex": 0, "quote": GATE})
    );
    assert_eq!(cited[1]["quote"], CRANE);
    assert_eq!(blocks[1]["sourceIndex"], 0);
    assert_eq!(blocks[1]["quote"], CRANE);
    assert_eq!(blocks[2]["sourceIndex"], 1);
    assert_eq!(blocks[2]["quote"], KILN);
    assert_eq!(blocks[2]["citations"], json!([]));
    assert_eq!(blocks[3]["rubric"][0]["dimension"], "recall");
    assert_eq!(blocks[0]["rubric"], json!([]));
    let question = &stored["questions"][0];
    let right = question["correctIndex"].as_u64().unwrap() as usize;
    assert_eq!(question["options"][right], "Early");
    assert_eq!(question["rationales"][right], "");
    for (option, reason) in [
        ("Late", "It opens at first light."),
        ("Never", "It does open."),
        ("Noon", "Noon is long after."),
    ] {
        let at = question["options"]
            .as_array()
            .unwrap()
            .iter()
            .position(|shown| shown == option)
            .unwrap();
        assert_eq!(question["rationales"][at], reason);
    }
}

#[test]
fn the_right_choice_is_not_always_laid_out_first() {
    let shown = |prompt: &str| {
        let wrong = |option: &str| Wrong {
            option: option.into(),
            reason: format!("{option} fails."),
        };
        let question = Question {
            kind: LessonQuestionKind::Quiz,
            prompt: prompt.into(),
            right: "Right".into(),
            wrong: vec![wrong("A"), wrong("B"), wrong("C")],
            explanation: "Why.".into(),
            cites: Vec::new(),
            cited: Vec::new(),
        };
        stored_question(&Quotes::default(), &question)["correctIndex"]
            .as_u64()
            .unwrap()
    };
    let prompts = [
        "Which tide is highest?",
        "When does the gate open?",
        "What does the kiln need?",
        "Where does the crane stand?",
        "Why is the damper shut?",
        "How is the crate lifted?",
    ];
    let positions: Vec<u64> = prompts.iter().map(|prompt| shown(prompt)).collect();
    assert!(positions.iter().any(|at| *at != 0), "{positions:?}");
    assert!(
        positions.iter().any(|at| *at != positions[0]),
        "{positions:?}"
    );
    let expected: Vec<u64> = prompts
        .iter()
        .map(|prompt| {
            crate::assessment::assessment_engine::option_order(
                crate::assessment::assessment_engine::LearningItemFormat::SingleChoice,
                4,
                prompt,
            )
            .iter()
            .position(|at| *at == 0)
            .unwrap() as u64
        })
        .collect();
    assert_eq!(positions, expected);
}

#[tokio::test]
async fn a_scripted_saved_lesson_is_written_as_the_same_lesson() {
    use crate::lessons::course_generation_tests::lesson_response;
    let mut old = lesson_response();
    for field in ["blocks", "questions"] {
        for item in old[field].as_array_mut().unwrap() {
            item["sourceIndex"] = json!(0);
            item["quote"] = json!(GATE);
        }
    }
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let saved = old.to_string();
    let model =
        writing(move |system, user| scripted_lesson(&saved, &format!("{system}\n\n{user}")));

    let stored: Value =
        serde_json::from_str(&write(&model, &input, INPUT_HASH).await.unwrap()).unwrap();

    assert_eq!(
        stored["blocks"].as_array().unwrap().len(),
        old["blocks"].as_array().unwrap().len()
    );
    assert_eq!(stored["blocks"][0]["quote"], GATE);
    let (old_question, question) = (&old["questions"][0], &stored["questions"][0]);
    assert_eq!(
        question["options"].as_array().unwrap().len(),
        old_question["options"].as_array().unwrap().len()
    );
    let (old_right, right) = (
        old_question["correctIndex"].as_u64().unwrap() as usize,
        question["correctIndex"].as_u64().unwrap() as usize,
    );
    assert_eq!(
        question["options"][right],
        old_question["options"][old_right]
    );
    assert_eq!(question["rationales"][right], "");
}

#[test]
fn a_sentence_under_the_quote_floor_carries_no_handle() {
    let short = "The gate opens.";
    let sources = vec![source(
        "source-a",
        "Harbour almanac",
        &format!("{short} {CRANE}"),
    )];
    let input = Input::of(&stored_prompt(), &sources, StandardShape.lengths());
    let mut scope = Scope::for_question();
    let says = LessonTeachingWriter::says(&input, &mut scope.request()).unwrap();
    let task: Value = serde_json::from_str(&says.task).unwrap();

    assert_eq!(
        task["sources"][0]["excerpt"],
        format!("{short} [q1] {CRANE}")
    );
}

#[test]
fn the_stored_quote_of_a_cite_is_the_sentences_exact_words() {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let quotes = quotes_of(&input);
    let mut scope = Scope::for_question();
    let mut showing = scope.request();
    let shown = showing.show(quotes.all()).unwrap();
    let cites: Vec<Picked<Quoted>> = shown
        .iter()
        .map(|(handle, quoted)| Picked {
            handle: handle.clone(),
            reference: quoted.reference(),
        })
        .collect();
    let mut part = Map::new();
    cite_into(&quotes, &mut part, &cites[1..2], &[]);

    assert_eq!(part["sourceIndex"], 0);
    assert_eq!(part["quote"], CRANE);
}

async fn stage_schemas_for(held: &[LearningSourceDto], enforcing: bool) -> (Value, Value, Value) {
    let s1 = std::sync::Arc::new(std::sync::Mutex::new(None));
    let s2 = std::sync::Arc::new(std::sync::Mutex::new(None));
    let s3 = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (c1, c2, c3) = (s1.clone(), s2.clone(), s3.clone());
    let base = ScriptedModel::new();
    let base = if enforcing { base.enforcing() } else { base };
    let model = base
        .on_request::<LessonTeachingWriter>(move |sent, _| {
            if !is_draft_request(&sent.request) {
                if let Some(schema) = sent.request.schema() {
                    *c1.lock().unwrap() = Some(schema.as_json().clone());
                }
            } else {
                return reply("Plan.".to_owned());
            }
            let (_, user) = task_messages(&sent.request);
            let task: Value = serde_json::from_str(user).unwrap();
            let first = task["sources"]
                .as_array()
                .filter(|s| !s.is_empty())
                .map(|_| vec![handles(&task, 0)[0].clone()])
                .unwrap_or_default();
            reply(
                json!({
                    "ideas": [{
                        "sections": [{
                            "kind": "explanation",
                            "title": "Gates",
                            "body": "Body.",
                            "cites": first,
                            "citations": []
                        }]
                    }]
                })
                .to_string(),
            )
        })
        .on_request::<LessonClosingWriter>(move |sent, _| {
            if !is_draft_request(&sent.request) {
                if let Some(schema) = sent.request.schema() {
                    *c2.lock().unwrap() = Some(schema.as_json().clone());
                }
            } else {
                return reply("Plan.".to_owned());
            }
            reply("not-json".to_owned())
        })
        .on_request::<LessonQuestionsWriter>(move |sent, _| {
            if !is_draft_request(&sent.request) {
                if let Some(schema) = sent.request.schema() {
                    *c3.lock().unwrap() = Some(schema.as_json().clone());
                }
            } else {
                return reply("Plan.".to_owned());
            }
            reply("not-json".to_owned())
        });
    let input = Input::of(&stored_prompt(), held, StandardShape.lengths());
    let _ = write(&model, &input, INPUT_HASH).await;
    // Also probe LessonQuestionsWriter directly with a FollowupInput so we always capture its schema.
    let followup = FollowupInput::of(&model, &input, &[]).unwrap();
    let mut scope = Scope::for_question();
    let _ = ask::<LessonClosingWriter>(
        &model,
        &Asking {
            progress: None,
            reasoning: None,
        },
        &mut scope,
        &followup,
        &crate::model_call::authoring_options(),
    )
    .await;
    let mut scope = Scope::for_question();
    let _ = ask::<LessonQuestionsWriter>(
        &model,
        &Asking {
            progress: None,
            reasoning: None,
        },
        &mut scope,
        &followup,
        &crate::model_call::authoring_options(),
    )
    .await;
    let result = (
        s1.lock().unwrap().clone().unwrap(),
        s2.lock().unwrap().clone().unwrap(),
        s3.lock().unwrap().clone().unwrap(),
    );
    result
}

async fn schema_for(held: &[LearningSourceDto]) -> Value {
    let (s1, s2, s3) = stage_schemas_for(held, false).await;
    let mut merged = s1["properties"].as_object().cloned().unwrap();
    merged.extend(s2["properties"].as_object().cloned().unwrap());
    merged.extend(s3["properties"].as_object().cloned().unwrap());
    json!({"type": "object", "properties": merged})
}

/// The schemas the writers send to a backend that holds an answer to its schema.
async fn enforced_schemas() -> (Value, Value) {
    let (s1, _, s3) = stage_schemas_for(&sources(), true).await;
    (s1, s3)
}

fn bounds(list: &Value) -> (Option<u64>, Option<u64>) {
    (list["minItems"].as_u64(), list["maxItems"].as_u64())
}

fn asked(range: (usize, usize)) -> (Option<u64>, Option<u64>) {
    (Some(range.0 as u64), Some(range.1 as u64))
}

#[tokio::test]
async fn an_enforcing_backend_holds_the_writers_lists_to_their_lengths() {
    let (teaching_schema, questions_schema) = enforced_schemas().await;
    let lengths = StandardShape.lengths();
    let ideas = &teaching_schema["properties"]["ideas"];
    let questions = &questions_schema["properties"]["questions"];

    assert_eq!(bounds(ideas), asked(lengths.ideas), "{teaching_schema}");
    assert_eq!(
        bounds(&ideas["items"]["properties"]["sections"]),
        asked(lengths.sections),
        "{teaching_schema}"
    );
    assert_eq!(
        bounds(questions),
        asked(lengths.questions),
        "{questions_schema}"
    );
    assert_eq!(
        bounds(&questions["items"]["properties"]["wrong"]),
        asked((WRONG_CHOICES, WRONG_CHOICES)),
        "{questions_schema}"
    );
}

/// The property names and the `minItems` of `cites` of every object of `schema` that has a `cites`.
fn cite_fields(schema: &Value, out: &mut Vec<(Vec<String>, Option<u64>)>) {
    match schema {
        Value::Object(object) => {
            if let Some(properties) = object.get("properties").and_then(Value::as_object) {
                if let Some(cites) = properties.get("cites") {
                    out.push((
                        properties.keys().cloned().collect(),
                        cites.get("minItems").and_then(Value::as_u64),
                    ));
                }
            }
            for value in object.values() {
                cite_fields(value, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                cite_fields(item, out);
            }
        }
        _ => {}
    }
}

fn cite_minimums(schema: &Value) -> Vec<(Vec<String>, Option<u64>)> {
    let mut out = Vec::new();
    cite_fields(schema, &mut out);
    out
}

fn holds_name(keys: &[String], name: &str) -> bool {
    keys.iter().any(|key| key == name)
}

#[tokio::test]
async fn with_sources_each_part_must_cite_at_least_one_sentence() {
    let found = cite_minimums(&schema_for(&sources()).await);

    let parts: Vec<_> = found
        .iter()
        .filter(|(keys, _)| !holds_name(keys, "sentence"))
        .collect();
    let held = |name: &str| parts.iter().any(|(keys, _)| holds_name(keys, name));
    assert!(held("kind") && held("rubric") && held("wrong"), "{found:?}");
    assert!(
        parts
            .iter()
            .any(|(keys, _)| keys.len() == 4 && !holds_name(keys, "kind")),
        "{found:?}"
    );
    for (keys, least) in parts {
        assert_eq!(*least, Some(1), "{keys:?}");
    }
    let entries: Vec<_> = found
        .iter()
        .filter(|(keys, _)| holds_name(keys, "sentence"))
        .collect();
    assert!(!entries.is_empty(), "{found:?}");
    for (keys, least) in entries {
        assert_eq!(*least, None, "{keys:?}");
    }
}

#[tokio::test]
async fn with_no_sources_no_part_must_cite() {
    let found = cite_minimums(&schema_for(&[]).await);

    assert!(!found.is_empty(), "{found:?}");
    for (keys, least) in found {
        assert_eq!(least, None, "{keys:?}");
    }
}

#[tokio::test]
async fn the_wrong_choices_are_asked_before_the_right_one() {
    let found = cite_minimums(&schema_for(&sources()).await);

    let (keys, _) = found
        .iter()
        .find(|(keys, _)| holds_name(keys, "wrong"))
        .unwrap();
    assert_eq!(
        keys,
        &[
            "kind",
            "prompt",
            "wrong",
            "right",
            "explanation",
            "cites",
            "citations"
        ]
    );
}

fn uncited(user: &str) -> Value {
    let mut answer = written_answer(user);
    for section in answer["ideas"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .flat_map(|idea| idea["sections"].as_array_mut().unwrap())
    {
        section["cites"] = json!([]);
    }
    for key in [
        "guidedPractice",
        "independentPractice",
        "reflection",
        "recap",
    ] {
        answer[key]["cites"] = json!([]);
    }
    for question in answer["questions"].as_array_mut().unwrap() {
        question["cites"] = json!([]);
    }
    answer
}

fn assert_refused_for_citing_nothing(written: Result<String>) {
    let Err(error) = written else {
        panic!("an answer with a part that cites nothing was read");
    };
    assert!(
        error
            .to_string()
            .contains("cites names none of the things shown: name at least one."),
        "{error}"
    );
}

#[tokio::test]
async fn an_answer_with_an_uncited_section_is_not_read_when_sources_are_shown() {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let model = writing(|_, user| {
        let mut answer = written_answer(user);
        answer["ideas"][0]["sections"][0]["cites"] = json!([]);
        answer["ideas"][0]["sections"][0]["citations"] = json!([]);
        answer.to_string()
    });

    let err = write(&model, &input, INPUT_HASH).await.unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains(
            "ideas[0].sections[0].cites names none of the things shown: name at least one."
        ),
        "{msg}"
    );
}

#[tokio::test]
async fn an_answer_with_empty_cites_recovers_from_citations_when_sources_are_shown() {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let model = writing(|_, user| {
        let mut answer = written_answer(user);
        answer["ideas"][0]["sections"][0]["cites"] = json!([]);
        answer.to_string()
    });

    let stored: Value =
        serde_json::from_str(&write(&model, &input, INPUT_HASH).await.unwrap()).unwrap();
    assert_eq!(stored["blocks"][0]["sourceIndex"], json!(0));
}

#[tokio::test]
async fn an_answer_with_an_uncited_question_is_not_read_when_sources_are_shown() {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let model = writing(|_, user| {
        let mut answer = written_answer(user);
        answer["questions"][0]["cites"] = json!([]);
        answer.to_string()
    });

    assert_refused_for_citing_nothing(write(&model, &input, INPUT_HASH).await);
}

#[tokio::test]
async fn an_answer_with_an_uncited_closing_section_is_not_read_when_sources_are_shown() {
    for key in [
        "guidedPractice",
        "independentPractice",
        "reflection",
        "recap",
    ] {
        let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
        let model = writing(move |_, user| {
            let mut answer = written_answer(user);
            answer[key]["cites"] = json!([]);
            answer.to_string()
        });

        assert_refused_for_citing_nothing(write(&model, &input, INPUT_HASH).await);
    }
}

#[tokio::test]
async fn an_answer_that_cites_nothing_is_read_when_no_sources_are_shown() {
    let input = Input::of(&stored_prompt(), &[], StandardShape.lengths());
    let (_, task) = request_of(&stored_prompt());
    let answer = uncited(&task.to_string()).to_string();
    let model = writing(move |_, _| answer.clone());

    let stored: Value =
        serde_json::from_str(&write(&model, &input, INPUT_HASH).await.unwrap()).unwrap();

    assert_eq!(stored["blocks"][0]["sourceIndex"], Value::Null);
}

#[test]
fn the_form_asks_for_wrong_choices_first_and_for_a_citation_in_every_part() {
    assert!(QUESTIONS_FORM.contains(
        "the wrong choices in wrong (each with its option and its reason), then the right choice in right"
    ));
    assert!(TEACHING_FORM.contains("Each entry of citations has the sentence it cites"));
    assert!(CLOSING_FORM.contains("Each entry of citations has the sentence it cites"));
    assert!(QUESTIONS_FORM.contains("Each entry of citations has the sentence it cites"));
    assert!(!QUESTIONS_FORM.contains("the right choice in right, the other choices"));
}

#[tokio::test]
async fn followup_stages_see_written_teaching_without_internal_metadata() {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let seen_followup = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let capture_closing = seen_followup.clone();
    let capture_questions = seen_followup.clone();
    let model = ScriptedModel::new()
        .on_request::<LessonTeachingWriter>(move |sent, _| {
            if is_draft_request(&sent.request) {
                return reply("Plan.".to_owned());
            }
            let (_, user) = task_messages(&sent.request);
            reply(stage_slice(&written("", user), "teaching"))
        })
        .on_request::<LessonClosingWriter>(move |sent, _| {
            if is_draft_request(&sent.request) {
                return reply("Plan.".to_owned());
            }
            let (_, user) = task_messages(&sent.request);
            let task: Value = serde_json::from_str(user).unwrap();
            capture_closing
                .lock()
                .unwrap()
                .push(task["writtenTeaching"].clone());
            reply(stage_slice(&written("", user), "closing"))
        })
        .on_request::<LessonQuestionsWriter>(move |sent, _| {
            if is_draft_request(&sent.request) {
                return reply("Plan.".to_owned());
            }
            let (_, user) = task_messages(&sent.request);
            let task: Value = serde_json::from_str(user).unwrap();
            capture_questions
                .lock()
                .unwrap()
                .push(task["writtenTeaching"].clone());
            reply(stage_slice(&written("", user), "questions"))
        });

    let _ = write(&model, &input, INPUT_HASH).await.unwrap();
    let captured = seen_followup.lock().unwrap();
    assert_eq!(captured.len(), 2);
    for wt in captured.iter() {
        let blocks = wt.as_array().unwrap();
        assert_eq!(blocks.len(), 3);
        for block in blocks {
            assert!(block.get("kind").is_some());
            assert!(block.get("title").is_some());
            assert!(block.get("body").is_some());
            assert!(block.get("sourceIndex").is_none());
            assert!(block.get("quote").is_none());
            assert!(block.get("citations").is_none());
            assert!(block.get("rubric").is_none());
        }
    }
}

/// What `write` fails with when the model's answer is `edited` from a clean one.
async fn refusal_of(edited: impl Fn(&mut Value, &Value) + Send + Sync + 'static) -> String {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let model = writing(move |_, user| {
        let mut answer = written_answer(user);
        edited(&mut answer, &serde_json::from_str(user).unwrap());
        answer.to_string()
    });
    write(&model, &input, INPUT_HASH)
        .await
        .unwrap_err()
        .to_string()
}

#[tokio::test]
async fn the_teaching_stage_refuses_a_source_handle_in_a_section_a_learner_reads() {
    let refusal = refusal_of(|answer, task| {
        let source = task["sources"][1]["id"].as_str().unwrap();
        answer["ideas"][0]["sections"][1]["body"] =
            json!(format!("The manual [{source}] says so."));
    })
    .await;
    assert!(refusal.contains("[s2]"), "{refusal}");
}

#[tokio::test]
async fn the_closing_stage_refuses_a_sentence_handle_in_a_rubric_a_learner_reads() {
    let refusal = refusal_of(|answer, task| {
        let sentence = &handles(task, 0)[1];
        answer["independentPractice"]["rubric"][0]["description"] =
            json!(format!("States what [{sentence}] says."));
    })
    .await;
    assert!(refusal.contains("[q2]"), "{refusal}");
}

#[tokio::test]
async fn the_questions_stage_refuses_a_handle_group_in_the_reason_a_choice_fails() {
    let refusal = refusal_of(|answer, task| {
        let (first, second) = (&handles(task, 0)[0], &handles(task, 0)[1]);
        answer["questions"][0]["wrong"][1]["reason"] =
            json!(format!("Both [{first}, {second}] rule it out."));
    })
    .await;
    assert!(refusal.contains("[q1, q2]"), "{refusal}");
}

fn long_teaching(words: usize) -> Vec<Value> {
    ["Tides", "Gates", "Kilns"]
        .iter()
        .map(|title| json!({"kind": "explanation", "title": title, "body": "word ".repeat(words)}))
        .collect()
}

#[test]
fn written_teaching_shortens_every_body_evenly_and_drops_no_section() {
    let model = ScriptedModel::new();
    let blocks = vec![
        json!({"kind": "explanation", "title": "Short", "body": "word ".repeat(10)}),
        json!({"kind": "worked_example", "title": "Long", "body": "word ".repeat(2_000)}),
        json!({"kind": "check", "title": "Longer", "body": "word ".repeat(4_000)}),
    ];
    let teaching = WrittenTeaching::of(&model, &blocks).unwrap();
    let tokens = |teaching: &WrittenTeaching| -> Vec<usize> {
        teaching
            .view()
            .as_array()
            .unwrap()
            .iter()
            .map(|section| model.count_tokens(section["body"].as_str().unwrap()))
            .collect()
    };
    let whole = tokens(&teaching);
    assert_eq!(tokens(&teaching.within(usize::MAX)), whole);
    let room = whole[0] + 1_000;
    let cut = teaching.within(room);
    let kept = tokens(&cut);
    assert_eq!(kept[0], whole[0], "a body under its share stays whole");
    assert!(kept[1] < whole[1] && kept[2] < whole[2]);
    assert!(
        kept[1].abs_diff(kept[2]) <= 2,
        "the longer bodies are cut to one level: {kept:?}"
    );
    assert!(kept.iter().sum::<usize>() <= room);
    let view = cut.view();
    let titles: Vec<&str> = view
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Short", "Long", "Longer"]);
    let kinds: Vec<&str> = view
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["explanation", "worked_example", "check"]);
    assert!(
        bodies(&teaching.within(0))
            .iter()
            .all(|body| body == CUT_MARKER.trim_start()),
        "a room too small for any text still marks every body as cut"
    );
}

const KNEADING: &str = "Knead the dough until the gluten forms a smooth, elastic skin that springs back when pressed. Rest it under a damp cloth so the flour can finish absorbing the water, then shape it gently without pressing out the gas the yeast has made.";

const LEDGER: &str = "Every transaction is entered twice, once as a debit in one account and once as a credit in another, so the books always balance. The trial balance lists every account with its closing balance and shows at a glance whether the debits equal the credits.";

fn bread_and_bookkeeping() -> Vec<Value> {
    vec![
        json!({"kind": "explanation", "title": "Kneading", "body": KNEADING}),
        json!({"kind": "explanation", "title": "Double entry", "body": LEDGER}),
    ]
}

fn bodies(teaching: &WrittenTeaching) -> Vec<String> {
    teaching
        .view()
        .as_array()
        .unwrap()
        .iter()
        .map(|section| section["body"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_shortened_body_ends_with_the_marker_and_splits_no_word() {
    let model = ScriptedModel::new();
    let teaching = WrittenTeaching::of(&model, &bread_and_bookkeeping()).unwrap();
    let whole = bodies(&teaching);
    let held: usize = whole.iter().map(|body| model.count_tokens(body)).sum();
    let cut = bodies(&teaching.within(held / 2));
    for (kept, original) in cut.iter().zip([KNEADING, LEDGER]) {
        let opening = kept
            .strip_suffix(CUT_MARKER)
            .unwrap_or_else(|| panic!("a shortened body ends with the marker: {kept}"));
        assert!(original.starts_with(opening), "{opening}");
        assert!(
            original[opening.len()..].starts_with(char::is_whitespace),
            "a word was split: {opening}"
        );
        assert!(opening.len() < original.len());
    }
}

#[test]
fn a_body_that_fits_is_shown_whole_without_a_marker() {
    let model = ScriptedModel::new();
    let teaching = WrittenTeaching::of(&model, &bread_and_bookkeeping()).unwrap();
    let held: usize = bodies(&teaching)
        .iter()
        .map(|body| model.count_tokens(body))
        .sum();
    assert_eq!(bodies(&teaching.within(held)), [KNEADING, LEDGER]);
    assert!(bodies(&teaching.within(held / 2))
        .iter()
        .all(|body| body.ends_with(CUT_MARKER)));
}

#[test]
fn shortened_bodies_with_their_markers_fit_the_room() {
    let model = ScriptedModel::new();
    let teaching = WrittenTeaching::of(&model, &bread_and_bookkeeping()).unwrap();
    for room in [10, 25, 40, 60, 80] {
        let shown: usize = bodies(&teaching.within(room))
            .iter()
            .map(|body| model.count_tokens(body))
            .sum();
        assert!(shown <= room, "{shown} tokens shown in a room of {room}");
    }
}

#[test]
fn a_saved_block_that_is_not_a_written_section_is_an_error() {
    assert!(WrittenTeaching::of(&ScriptedModel::new(), &[json!({"kind": "explanation"})]).is_err());
}

/// A model that answers the closing and questions stages, noting the `writtenTeaching`
/// each was sent: closing first, questions second.
fn noting(
    window: usize,
) -> (
    ScriptedModel,
    std::sync::Arc<std::sync::Mutex<[Vec<Value>; 2]>>,
) {
    let seen = std::sync::Arc::new(std::sync::Mutex::new([Vec::new(), Vec::new()]));
    let (closing, questions) = (seen.clone(), seen.clone());
    let model = ScriptedModel::new()
        .window(window)
        .on_request::<LessonClosingWriter>(move |sent, _| {
            if is_draft_request(&sent.request) {
                return reply("Plan.".to_owned());
            }
            let (_, user) = task_messages(&sent.request);
            let task: Value = serde_json::from_str(user).unwrap();
            closing.lock().unwrap()[0].push(task["writtenTeaching"].clone());
            reply(stage_slice(&written("", user), "closing"))
        })
        .on_request::<LessonQuestionsWriter>(move |sent, _| {
            if is_draft_request(&sent.request) {
                return reply("Plan.".to_owned());
            }
            let (_, user) = task_messages(&sent.request);
            let task: Value = serde_json::from_str(user).unwrap();
            questions.lock().unwrap()[1].push(task["writtenTeaching"].clone());
            reply(stage_slice(&written("", user), "questions"))
        });
    (model, seen)
}

fn bodies_tokens(model: &ScriptedModel, teaching: &Value) -> usize {
    teaching
        .as_array()
        .unwrap()
        .iter()
        .map(|section| model.count_tokens(section["body"].as_str().unwrap()))
        .sum()
}

/// A window that leaves each follow-up stage the room it needs for the
/// teaching, and not the room to hold a long one whole.
const WINDOW_WITH_ROOM: usize = 40_960;

#[tokio::test]
async fn both_followup_writers_fit_the_teaching_to_their_own_request() {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let blocks = long_teaching(15_000);
    let (model, seen) = noting(WINDOW_WITH_ROOM);
    let followup = FollowupInput::of(&model, &input, &blocks).unwrap();
    let whole = bodies_tokens(&model, &followup.written_teaching.view());
    assert!(
        whole > WINDOW_WITH_ROOM,
        "the teaching alone overflows the window"
    );
    authored::<LessonClosingWriter>(&model, &followup, "Plan.")
        .await
        .unwrap();
    authored::<LessonQuestionsWriter>(&model, &followup, "Plan.")
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    for sent in [&seen[0], &seen[1]] {
        let teaching = sent.last().unwrap();
        assert_eq!(
            teaching.as_array().unwrap().len(),
            3,
            "no section is dropped"
        );
        let kept = bodies_tokens(&model, teaching);
        assert!(0 < kept && kept < whole, "kept {kept} of {whole}");
    }
}

#[tokio::test]
async fn a_window_too_small_for_the_bare_request_fails_without_sending_it() {
    let input = Input::of(&stored_prompt(), &sources(), StandardShape.lengths());
    let (model, seen) = noting(400);
    let followup = FollowupInput::of(&model, &input, &long_teaching(50)).unwrap();
    for error in [
        authored::<LessonClosingWriter>(&model, &followup, "Plan.")
            .await
            .map(|_| ())
            .unwrap_err(),
        authored::<LessonQuestionsWriter>(&model, &followup, "Plan.")
            .await
            .map(|_| ())
            .unwrap_err(),
    ] {
        assert!(matches!(error, AppError::WindowTooSmall(_)), "{error:?}");
    }
    let seen = seen.lock().unwrap();
    assert!(seen[0].is_empty() && seen[1].is_empty());
}

/// The output room Stage 1 is sized with: small beside what the follow-up stages reserve.
const STAGE_ONE_RESERVE: usize = 1_000;

fn writer_input() -> Input {
    Input::of(&stored_prompt(), &sources(), StandardShape.lengths())
}

/// The least window, up to a million tokens, for which `accepts` holds, found
/// by halving. A window of a thousand tokens is too small for any request.
async fn least_window<Accepted: std::future::Future<Output = bool>>(
    accepts: impl Fn(usize) -> Accepted,
) -> usize {
    let (mut refused, mut accepted) = (1_000, 1_000_000);
    assert!(
        !accepts(refused).await,
        "a window of {refused} tokens is large enough"
    );
    assert!(
        accepts(accepted).await,
        "a window of {accepted} tokens is too small"
    );
    while accepted - refused > 1 {
        let middle = refused + (accepted - refused) / 2;
        if accepts(middle).await {
            accepted = middle;
        } else {
            refused = middle;
        }
    }
    accepted
}

#[tokio::test]
async fn the_preflight_asks_for_the_room_the_fitting_measures() {
    let at = |window: usize| ScriptedModel::new().window(window);
    let preflight = |window: usize| async move {
        fits(&at(window), &writer_input(), STAGE_ONE_RESERVE)
            .await
            .unwrap()
    };
    let least = least_window(preflight).await;

    let says = request(&writer_input()).unwrap();
    let stage_one = crate::generation::fits(
        &at(least - 1),
        &says.instructions,
        &says.task,
        STAGE_ONE_RESERVE,
    )
    .await;
    assert!(
        stage_one,
        "the preflight refuses {} tokens for Stage 1, not for the follow-up stages",
        least - 1
    );
    assert!(!preflight(least - 1).await && preflight(least).await);
}

/// Pins that stage `C` is refused, sending nothing, in a window one token
/// below the least that leaves it the room it needs, and asked in that least.
async fn assert_refused_below_its_least_room<C: WriterStage<Input = FollowupInput>>() {
    let followup_in = |model: &ScriptedModel| {
        FollowupInput::of(model, &writer_input(), &long_teaching(50)).unwrap()
    };
    let leaves_the_room = |window: usize| async move {
        let model = ScriptedModel::new().window(window);
        ask::leaves_least_room::<C>(
            &model,
            &followup_in(&model),
            &crate::model_call::authoring_options(),
        )
        .unwrap()
    };
    let least = least_window(leaves_the_room).await;

    let (model, seen) = noting(least - 1);
    let refused = authored::<C>(&model, &followup_in(&model), "Plan.").await;
    assert!(
        matches!(refused, Err(AppError::WindowTooSmall(_))),
        "{:?}",
        refused.map(|_| ())
    );
    assert!(seen.lock().unwrap().iter().all(Vec::is_empty));

    let (model, seen) = noting(least);
    authored::<C>(&model, &followup_in(&model), "Plan.")
        .await
        .unwrap();
    assert_eq!(seen.lock().unwrap().iter().map(Vec::len).sum::<usize>(), 1);
}

#[tokio::test]
async fn the_closing_stage_fails_below_the_room_it_needs_and_sends_nothing() {
    assert_refused_below_its_least_room::<LessonClosingWriter>().await;
}

#[tokio::test]
async fn the_questions_stage_fails_below_the_room_it_needs_and_sends_nothing() {
    assert_refused_below_its_least_room::<LessonQuestionsWriter>().await;
}

/// The system message and task of the first reasoning step `C` was sent.
fn reasoning_step<C: Contract>(model: &ScriptedModel) -> (String, String) {
    let sent = model.sent();
    let draft = sent
        .iter()
        .find(|sent| sent.call.id == C::ID && is_draft_request(&sent.request))
        .expect("the stage reasoned first");
    let message = |role: &str| {
        draft
            .request
            .input()
            .iter()
            .find_map(|item| match item {
                CompletionInput::Message { role: of, content } if of == role => {
                    Some(content.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("the reasoning step has no {role} message"))
    };
    (message("system"), message("user"))
}

#[tokio::test]
async fn the_three_stages_share_their_system_message_and_their_task_up_to_where_they_differ() {
    let model = writing(written);
    write(&model, &writer_input(), INPUT_HASH).await.unwrap();

    let (teaching_system, teaching_task) = reasoning_step::<LessonTeachingWriter>(&model);
    let (closing_system, closing_task) = reasoning_step::<LessonClosingWriter>(&model);
    let (questions_system, questions_task) = reasoning_step::<LessonQuestionsWriter>(&model);

    assert_eq!(teaching_system, closing_system);
    assert_eq!(teaching_system, questions_system);
    let before = |task: &str, key: &str| {
        let (shared, _) = task
            .split_once(&format!(",\"{key}\":"))
            .unwrap_or_else(|| panic!("no {key} in {task}"));
        shared.to_owned()
    };
    let shared = before(&teaching_task, "stageInstructions");
    assert_eq!(shared, before(&closing_task, "writtenTeaching"));
    assert_eq!(shared, before(&questions_task, "writtenTeaching"));
}

#[test]
fn the_citation_rule_is_stated_once_in_the_system_message() {
    let system = shared_system_instructions();
    assert_eq!(system.matches("must cite").count(), 1, "{system}");
    assert!(
        system.contains("at least one whenever sources are shown"),
        "{system}"
    );
}

#[test]
fn every_prompt_of_the_writer_that_speaks_of_depth_holds_the_one_definition() {
    let lacking: Vec<&str> = [
        (
            "the writer's requirements",
            requirements(Answering::Writer).to_string(),
        ),
        (
            "the saved prompt's requirements",
            requirements(Answering::Stored { grounded: true }).to_string(),
        ),
        ("the teaching form", TEACHING_FORM.to_owned()),
    ]
    .into_iter()
    .filter(|(_, text)| !text.contains(depth_layers!()))
    .map(|(prompt, _)| prompt)
    .collect();
    assert!(lacking.is_empty(), "{lacking:?} lack the definition");
}

#[test]
fn the_follow_up_stages_are_told_what_the_cut_marker_means() {
    let followup = FollowupInput::of(
        &ScriptedModel::new(),
        &writer_input(),
        &bread_and_bookkeeping(),
    )
    .unwrap();
    let note = WrittenTeaching::marker_note();
    assert!(note.contains(CUT_MARKER.trim_start()), "{note}");
    let task_of = |says: Says| serde_json::from_str::<Value>(&says.task).unwrap();
    let closing = task_of(
        LessonClosingWriter::says(&followup, &mut Scope::for_question().request()).unwrap(),
    );
    let questions = task_of(
        LessonQuestionsWriter::says(&followup, &mut Scope::for_question().request()).unwrap(),
    );
    assert_eq!(closing["writtenTeachingNote"], note);
    assert_eq!(questions["writtenTeachingNote"], note);
}

#[test]
fn a_stage_is_keyed_by_the_input_it_is_sent() {
    let model = ScriptedModel::new();
    let followup = |body: &str| {
        let teaching = [json!({"kind": "explanation", "title": "Proving", "body": body})];
        FollowupInput::of(&model, &writer_input(), &teaching).unwrap()
    };
    let proved = followup("Dough rises while the yeast feeds.");
    let rewritten = followup("Dough rises until it has doubled in size.");

    let closing = |input: &FollowupInput| LessonClosingWriter::key("inputs", input);
    let questions = |input: &FollowupInput| LessonQuestionsWriter::key("inputs", input);
    assert_eq!(closing(&proved), closing(&proved.clone()));
    assert_ne!(closing(&proved), closing(&rewritten));
    assert_eq!(questions(&proved), questions(&proved.clone()));
    assert_ne!(questions(&proved), questions(&rewritten));
    assert_ne!(closing(&proved), questions(&proved));
    assert_ne!(
        LessonTeachingWriter::key("inputs", &writer_input()),
        LessonTeachingWriter::key("other inputs", &writer_input())
    );
}

/// Counts the follow-up stages' answers by the instructions of the stage asked.
fn counting_follow_ups() -> (ScriptedModel, std::sync::Arc<std::sync::Mutex<[usize; 2]>>) {
    let counts = std::sync::Arc::new(std::sync::Mutex::new([0; 2]));
    let seen = counts.clone();
    let model = writing(move |_, user| {
        let task: Value = serde_json::from_str(user).unwrap();
        let mut counts = seen.lock().unwrap();
        match task["stageInstructions"].as_str() {
            Some(CLOSING_FORM) => counts[0] += 1,
            Some(QUESTIONS_FORM) => counts[1] += 1,
            _ => {}
        }
        written_answer(user).to_string()
    });
    (model, counts)
}

#[tokio::test]
async fn a_saved_follow_up_stage_is_reused_only_for_the_teaching_it_was_written_from() -> Result<()>
{
    let (database, jobs, job_id, lesson) = crate::lesson_drafts::tests::lesson_job().await?;
    let (model, counts) = counting_follow_ups();
    let input = writer_input();
    crate::lesson_drafts::run(&database, &jobs, &job_id, &lesson, async {
        let first = write(&model, &input, INPUT_HASH).await?;
        assert_eq!(*counts.lock().unwrap(), [1, 1]);

        assert_eq!(write(&model, &input, INPUT_HASH).await?, first);
        assert_eq!(
            *counts.lock().unwrap(),
            [1, 1],
            "a resumed job does not write a saved stage again"
        );

        let key = LessonTeachingWriter::key(INPUT_HASH, &input);
        let mut teaching: Vec<Value> = crate::lesson_drafts::saved(&key).await?.unwrap();
        teaching[0]["body"] = json!("The gate opens only at the turn of the tide.");
        crate::lesson_drafts::record_checkpoint(&key, json!(teaching)).await?;
        write(&model, &input, INPUT_HASH).await?;
        assert_eq!(
            *counts.lock().unwrap(),
            [2, 2],
            "stages written from other teaching are written again"
        );
        Ok(())
    })
    .await
}

#[test]
fn every_text_the_writer_sends_fits_every_subject() {
    for text in [
        DRAFT_BRIEF,
        TEACHING_FORM,
        CLOSING_FORM,
        QUESTIONS_FORM,
        &WrittenTeaching::marker_note(),
    ] {
        crate::tests::assert_subject_neutral(text);
    }
}

#[test]
fn every_form_ends_with_the_one_citations_sentence() {
    for form in [TEACHING_FORM, CLOSING_FORM, QUESTIONS_FORM] {
        assert!(form.ends_with(citations_sentence!()));
    }
}

#[test]
fn the_words_the_writer_may_write_are_the_words_its_parts_are_saved_with() {
    for (word, kind) in Teaching::WORDS {
        assert_eq!(json!(word), json!(kind.canonical()));
    }
    let asked: Vec<&str> = LessonQuestionKind::WORDS
        .iter()
        .map(|(word, _)| *word)
        .collect();
    assert_eq!(
        asked,
        LessonQuestionKind::ALL.map(LessonQuestionKind::as_str)
    );
    for (word, kind) in LessonQuestionKind::WORDS {
        assert_eq!(json!(word), json!(kind));
    }
    let judged: Vec<Value> = LearningPracticeEvidenceDimension::WORDS
        .iter()
        .map(|(word, dimension)| {
            assert_eq!(json!(word), json!(dimension));
            json!(dimension)
        })
        .collect();
    assert_eq!(
        judged,
        ["recall", "explanation", "application", "transfer"].map(|word| json!(word)),
        "every dimension a rubric saves can be written, once"
    );
}

/// What a stage says when it refuses an answer, or nothing when it accepts it.
fn refusal(accepted: std::result::Result<(), Refusal>) -> String {
    accepted.err().map(|Refusal(why)| why).unwrap_or_default()
}

/// A closing draft whose two practices are each judged by `rubric`.
fn closing_with(rubric: &[Criterion]) -> ClosingDraft {
    let part = |title: &str| Part {
        title: title.into(),
        body: "Tie the knot around the spar and pull it sideways.".into(),
        cites: Vec::new(),
        cited: Vec::new(),
    };
    let practice = |title: &str| Practice {
        part: part(title),
        rubric: rubric.to_vec(),
    };
    ClosingDraft {
        guided: practice("Tie a rolling hitch"),
        independent: practice("Rig a load"),
        reflection: part("Explain the hitch"),
        recap: part("Recap"),
    }
}

#[test]
fn a_practice_whose_rubric_the_lesson_would_drop_is_asked_for_again() {
    let followup = FollowupInput::of(&ScriptedModel::new(), &writer_input(), &[]).unwrap();
    let criterion = |title: &str, description: &str| Criterion {
        title: title.into(),
        description: description.into(),
        dimension: LearningPracticeEvidenceDimension::Application,
    };
    let holds = criterion(
        "Holds under load",
        "The hitch does not slip when pulled sideways.",
    );
    let kept = [
        holds.clone(),
        criterion("Tied neatly", "No turn crosses another."),
    ];
    assert_eq!(
        refusal(LessonClosingWriter::accept(&followup, &closing_with(&kept))),
        ""
    );
    // Each of these is a rubric the saved lesson drops (`teaching::rubric`).
    for dropped in [
        vec![criterion(
            "  ",
            "The hitch does not slip when pulled sideways.",
        )],
        vec![criterion("Holds under load", "")],
        vec![holds.clone(), holds],
        Vec::new(),
    ] {
        let why = refusal(LessonClosingWriter::accept(
            &followup,
            &closing_with(&dropped),
        ));
        assert!(
            why.contains("guidedPractice"),
            "{dropped:?} refused for: {why:?}"
        );
    }
}

#[test]
fn a_wrong_choice_without_its_reason_is_asked_for_again() {
    let followup = FollowupInput::of(&ScriptedModel::new(), &writer_input(), &[]).unwrap();
    let draft = |first_reason: &str| QuestionsDraft {
        questions: vec![Question {
            kind: LessonQuestionKind::Quiz,
            prompt: "Which knot holds a spar that is pulled sideways?".into(),
            right: "A rolling hitch".into(),
            wrong: (0..WRONG_CHOICES)
                .map(|at| Wrong {
                    option: format!("Knot {}", at + 1),
                    reason: if at == 0 {
                        first_reason.into()
                    } else {
                        "It slips along the spar under a sideways pull.".into()
                    },
                })
                .collect(),
            explanation: "A rolling hitch grips the spar along its length.".into(),
            cites: Vec::new(),
            cited: Vec::new(),
        }],
    };
    let reasoned = draft("It slips along the spar under a sideways pull.");
    assert_eq!(
        refusal(LessonQuestionsWriter::accept(&followup, &reasoned)),
        ""
    );
    let why = refusal(LessonQuestionsWriter::accept(&followup, &draft("  ")));
    assert!(why.contains("Question 1"), "refused for: {why:?}");
}

#[test]
fn a_body_written_without_spaces_keeps_its_opening_when_shortened() {
    let model = ScriptedModel::new();
    // Nursing notes in Japanese, whose words are not set apart by spaces.
    let body = "患者の体温を四時間ごとに測り、記録用紙に時刻と値を書きます。".repeat(20);
    let teaching = WrittenTeaching::of(
        &model,
        &[json!({"kind": "explanation", "title": "体温の記録", "body": body})],
    )
    .unwrap();

    let shown = teaching.within(model.count_tokens(&body) / 2).view();

    let cut = shown[0]["body"].as_str().unwrap();
    let opening = cut.strip_suffix(CUT_MARKER).unwrap_or_default();
    assert!(
        !opening.is_empty(),
        "the shortened body kept none of its opening: {cut}"
    );
    assert!(body.starts_with(opening), "{cut}");
}
