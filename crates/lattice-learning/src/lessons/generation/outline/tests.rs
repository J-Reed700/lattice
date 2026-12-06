//! The outline's two questions: what the model writes, what the app reads from it, and what it keeps.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use super::describe::{Describe, Frame, Outline, Passage, Piece};
use super::prerequisites::{self, Earlier, Module, Needs};
use super::*;
use crate::content_verification::tests::fixture_prompts;
use crate::lessons::course_generation_tests::outline;
use crate::planning::course_depth::tests::{assert_told_as_guidance, every_depth};
use futures::future::BoxFuture;
use lattice_core::application::ports::llm_port::CompletionResponse;
use lattice_core::application::services::model_contract::packed::Packed;
use lattice_core::application::services::model_contract::shown::Told;
use lattice_core::application::services::model_contract::test_support::taint::{holds, Marks};
use lattice_core::application::services::model_contract::test_support::{ScriptedModel, Sent};
use serde_json::Value as Json;

const GATE: &str = "The harbour gate opens at first light.";
const ROTA: &str = "Read the kiln rota before you start.";
const TABLES: &str = "Tide tables are revised each spring.";

fn reply(text: String) -> BoxFuture<'static, Result<CompletionResponse>> {
    Box::pin(std::future::ready(Ok(CompletionResponse::from_text(text))))
}

fn task(sent: &Sent) -> Json {
    let prompt = fixture_prompts(&sent.request)
        .into_iter()
        .next()
        .unwrap_or_default();
    prompt
        .split("\n\n")
        .find_map(|chunk| {
            serde_json::from_str::<Json>(chunk)
                .ok()
                .filter(Json::is_object)
        })
        .unwrap()
}

fn request() -> GenerateLearningProgramRequestDto {
    GenerateLearningProgramRequestDto {
        goal: "Chart the harbour tides".into(),
        prior_knowledge: "Reads tide tables".into(),
        minutes_per_session: 30,
        document_ids: vec![],
        source_urls: vec![],
        course_depth: None,
    }
}

fn describe(llm: &dyn LLMPort) -> Describe {
    let supplied = vec![
        json!({"sourceIndex":0,"title":"Harbour notes","passages":[GATE, ROTA]}),
        json!({"sourceIndex":1,"title":"Tide book","passages":[TABLES]}),
    ];
    Describe::of(
        llm,
        &request(),
        true,
        &supplied,
        &json!({"totalSources":2,"sources":[]}),
    )
}

/// The counts of modules and lessons a request's sizing requirement names.
struct Bounds {
    min_modules: usize,
    max_modules: usize,
    min_lessons: usize,
    max_lessons: usize,
}

/// What the course of `request()` is asked to have.
fn policy() -> &'static DepthPolicy {
    DepthPolicy::of(request().course_depth)
}

/// The names the request shows its passages under, with their words.
fn named(sent: &Sent) -> Vec<(String, String)> {
    task(sent)["sources"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|source| source["passages"].as_array().unwrap().iter())
        .map(|passage| {
            (
                passage["id"].as_str().unwrap().to_owned(),
                passage["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn name_of(sent: &Sent, words: &str) -> String {
    named(sent)
        .into_iter()
        .find(|(_, text)| text == words)
        .unwrap()
        .0
}

fn module(title: &str, lessons: usize, outcome_cites: &[String], outcome: &str) -> Json {
    json!({
        "title": title,
        "summary": {"text": format!("{title} is read at the quay."), "sources": []},
        "outcomes": [{"text": outcome, "sources": outcome_cites}],
        "project": {
            "title": format!("{title} chart"),
            "brief": "Draw the chart for one tide.",
            "deliverables": [{"text": "A tide chart"}],
            "successCriteria": [{"text": "The chart is legible"}]
        },
        "lessons": (0..lessons).map(|n| json!({
            "title": format!("{title} lesson {n}"),
            "objective": "Read one table.",
            "estimatedMinutes": 20,
            "sources": []
        })).collect::<Vec<_>>()
    })
}

fn modules(count: usize, lessons: usize) -> Vec<Json> {
    (0..count)
        .map(|n| {
            module(
                &format!("Module {n} of the harbour"),
                lessons,
                &[],
                "Reads a tide table.",
            )
        })
        .collect()
}

fn answer(modules: Vec<Json>) -> String {
    json!({ "modules": modules }).to_string()
}

async fn asked(model: &ScriptedModel, input: &Describe) -> Result<Settled<Outline>> {
    ask::<OutlineDescription>(
        model,
        &Asking {
            progress: None,
            reasoning: None,
        },
        &mut Scope::for_question(),
        input,
        &model_call::answer_options(),
    )
    .await
}

fn answered(settled: Settled<Outline>) -> Outline {
    match settled {
        Settled::Answered(outline) => outline,
        Settled::Unanswered(why) => panic!("the outline stayed open: {why:?}"),
    }
}

#[test]
fn the_outline_request_shows_what_the_model_is_told_and_nothing_internal() {
    let mut marks = Marks::new();
    let input = Describe {
        goal: marks.told("Chart the harbour tides".to_owned()),
        prior_knowledge: marks.told("Reads tide tables".to_owned()),
        minutes_per_session: Told(30),
        course_depth: marks.internal(Some(LearningCourseDepth::DeepDive)),
        sourced: marks.internal(true),
        sources: vec![Frame {
            index: marks.internal(424_242_usize),
            fields: marks.told(json!({"title": "Harbour notes"})),
        }],
        catalog: marks.told(json!({"totalSources": 1, "about": "Notes from the quay"})),
        material: Packed::new(
            vec![
                Piece::Passage(Passage {
                    source: marks.reference(424_242_usize),
                    rank: marks.reference(535_353_usize),
                    text: marks.told("The harbour gate opens at first light.".to_owned()),
                }),
                Piece::Entry(marks.told(json!({"title": "The kiln rota"}))),
            ],
            |_| 10,
        ),
    };
    holds::<OutlineDescription>(&input, &marks);
}

#[test]
fn the_prerequisites_request_shows_what_the_model_is_told_and_nothing_internal() {
    let mut marks = Marks::new();
    let earlier = Earlier {
        position: marks.reference(100_001_usize),
        title: marks.told("Reading tide tables".to_owned()),
        summary: marks.told("How the tables are read.".to_owned()),
    };
    let input = Needs {
        goal: marks.told("Chart the harbour tides".to_owned()),
        modules: vec![Module {
            position: marks.reference(100_002_usize),
            title: marks.told("Plotting a tide chart".to_owned()),
            summary: marks.told("How a chart is drawn.".to_owned()),
            outcomes: vec![marks.told("Plots one tide".to_owned())],
            earlier: vec![earlier],
        }],
    };
    holds::<OutlinePrerequisites>(&input, &marks);
}

#[tokio::test]
async fn a_cited_passage_is_named_by_its_handle_and_stored_as_its_words() -> Result<()> {
    let model = ScriptedModel::new().on_request::<OutlineDescription>(|sent, _| {
        let gate = name_of(sent, GATE);
        let count = describe_bounds(sent).min_modules;
        let mut written = modules(count, describe_bounds(sent).min_lessons);
        written[0] = module("The quay", 2, &[gate], "Reads a tide table.");
        reply(answer(written))
    });
    let input = describe(&model);
    let outline = answered(asked(&model, &input).await?);
    let stored = input.stored(&outline);
    assert_eq!(stored[0].outcomes[0].quote, GATE);
    assert_eq!(stored[0].outcomes[0].source_index, Some(0));
    assert_eq!(stored[0].prerequisite_indices, Vec::<usize>::new());
    assert_eq!(model.count::<OutlineDescription>(), 1);
    Ok(())
}

fn describe_bounds(sent: &Sent) -> Bounds {
    let requirement = task(sent)["requirements"][0].as_str().unwrap().to_owned();
    let numbers: Vec<usize> = requirement
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse().ok())
        .collect();
    Bounds {
        min_modules: numbers[0],
        max_modules: numbers[1],
        min_lessons: numbers[2],
        max_lessons: numbers[3],
    }
}

#[tokio::test]
async fn a_handle_that_names_no_passage_costs_only_that_citation() -> Result<()> {
    let model = ScriptedModel::new().on_request::<OutlineDescription>(|sent, _| {
        let bounds = describe_bounds(sent);
        let mut written = modules(bounds.min_modules, bounds.min_lessons);
        written[0] = module(
            "The quay",
            bounds.min_lessons,
            &["p9999".to_owned()],
            "Reads a tide table.",
        );
        reply(answer(written))
    });
    let input = describe(&model);
    let outline = answered(asked(&model, &input).await?);
    let stored = input.stored(&outline);
    assert_eq!(stored[0].outcomes[0].quote, "");
    assert_eq!(stored[0].outcomes[0].source_index, None);
    assert_eq!(stored[0].title, "The quay");
    Ok(())
}

#[tokio::test]
async fn a_lesson_count_outside_the_asked_range_does_not_refuse_the_outline() -> Result<()> {
    let model = ScriptedModel::new().on_request::<OutlineDescription>(|sent, _| {
        let bounds = describe_bounds(sent);
        reply(answer(modules(bounds.min_modules, bounds.max_lessons + 1)))
    });
    let input = describe(&model);
    let outline = answered(asked(&model, &input).await?);
    assert!(outline
        .modules
        .iter()
        .all(|module| module.lessons.len() > *policy().lessons_per_module().end()));
    assert_eq!(model.count::<OutlineDescription>(), 1);
    Ok(())
}

#[tokio::test]
async fn a_module_count_outside_the_asked_range_is_corrected() -> Result<()> {
    let model = ScriptedModel::new().on_request::<OutlineDescription>(|sent, nth| {
        let bounds = describe_bounds(sent);
        let count = if nth == 0 {
            bounds.max_modules + 1
        } else {
            bounds.min_modules
        };
        reply(answer(modules(count, bounds.min_lessons)))
    });
    let input = describe(&model);
    let outline = answered(asked(&model, &input).await?);
    assert_eq!(outline.modules.len(), *policy().modules().start());
    assert_eq!(model.count::<OutlineDescription>(), 2);
    Ok(())
}

#[tokio::test]
async fn an_outline_with_the_modules_a_deep_dive_asks_for_is_accepted_at_once() -> Result<()> {
    let mut asked_for = request();
    asked_for.course_depth = Some(LearningCourseDepth::DeepDive);
    let deep = DepthPolicy::of(asked_for.course_depth);
    let (count, lessons) = (*deep.modules().end(), *deep.lessons_per_module().start());
    assert!(
        !DepthPolicy::of(None).modules().contains(&count),
        "a course with no depth holds fewer modules than a deep dive"
    );
    let model = ScriptedModel::new()
        .on_request::<OutlineDescription>(move |_, _| reply(answer(modules(count, lessons))));
    let input = Describe::of(
        &model,
        &asked_for,
        true,
        &[],
        &json!({"totalSources":0,"sources":[]}),
    );
    let outline = answered(asked(&model, &input).await?);
    assert_eq!(outline.modules.len(), count);
    assert_eq!(model.count::<OutlineDescription>(), 1);
    Ok(())
}

#[tokio::test]
async fn a_blank_outcome_is_corrected() -> Result<()> {
    let model = ScriptedModel::new().on_request::<OutlineDescription>(|sent, nth| {
        let bounds = describe_bounds(sent);
        let mut written = modules(bounds.min_modules, bounds.min_lessons);
        if nth == 0 {
            written[0] = module("The quay", bounds.min_lessons, &[], "   ");
        }
        reply(answer(written))
    });
    let input = describe(&model);
    let outline = answered(asked(&model, &input).await?);
    assert_eq!(outline.modules[0].outcomes[0].text, "Reads a tide table.");
    assert_eq!(model.count::<OutlineDescription>(), 2);
    Ok(())
}

#[tokio::test]
async fn a_module_with_no_lessons_is_corrected() -> Result<()> {
    let model = ScriptedModel::new().on_request::<OutlineDescription>(|sent, nth| {
        let bounds = describe_bounds(sent);
        let mut written = modules(bounds.min_modules, bounds.min_lessons);
        if nth == 0 {
            written[0] = module("The quay", 0, &[], "Reads a tide table.");
        }
        reply(answer(written))
    });
    let input = describe(&model);
    let outline = answered(asked(&model, &input).await?);
    assert!(outline
        .modules
        .iter()
        .all(|module| !module.lessons.is_empty()));
    assert_eq!(model.count::<OutlineDescription>(), 2);
    Ok(())
}

#[tokio::test]
async fn the_outline_schema_carries_the_bounds_of_the_depth_for_a_backend_that_holds_lists_to_them(
) -> Result<()> {
    let model = ScriptedModel::new()
        .enforcing()
        .on_request::<OutlineDescription>(|sent, _| {
            let bounds = describe_bounds(sent);
            reply(answer(modules(bounds.min_modules, bounds.min_lessons)))
        });
    let input = describe(&model);
    answered(asked(&model, &input).await?);
    let sent = model.sent();
    let schema = sent[0].request.schema().unwrap().as_json().clone();
    let (asked_modules, asked_lessons) = (policy().modules(), policy().lessons_per_module());
    let modules = &schema["properties"]["modules"];
    assert_eq!(
        modules["minItems"],
        json!(asked_modules.start()),
        "{schema}"
    );
    assert_eq!(modules["maxItems"], json!(asked_modules.end()), "{schema}");
    let module = &modules["items"]["properties"];
    assert_eq!(module["lessons"]["minItems"], json!(asked_lessons.start()));
    assert_eq!(module["lessons"]["maxItems"], json!(asked_lessons.end()));
    assert_eq!(module["outcomes"]["minItems"], json!(1));
    assert!(module["outcomes"].get("maxItems").is_none());
    let project = &module["project"]["properties"];
    assert_eq!(project["deliverables"]["minItems"], json!(1));
    assert_eq!(project["successCriteria"]["minItems"], json!(1));
    Ok(())
}

#[tokio::test]
async fn the_modules_of_the_outline_ask_which_earlier_ones_they_build_on_by_handle() -> Result<()> {
    let stored: GeneratedOutline = serde_json::from_str(&outline(3, 2).0).unwrap();
    let model = ScriptedModel::new().on_request::<OutlinePrerequisites>(|sent, _| {
        let task = task(sent);
        let entries: Vec<Json> = task["modules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|module| {
                let before: Vec<Json> = module["earlierModules"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|earlier| earlier["module"].clone())
                    .collect();
                json!({"of": module["module"], "prerequisites": before})
            })
            .collect();
        reply(json!({ "entries": entries }).to_string())
    });
    let built = prerequisites::asked(
        &model,
        &crate::outline_progress::OutlineProgress::default(),
        "Chart the harbour tides",
        &stored.modules,
    )
    .await?;
    assert_eq!(built, vec![vec![], vec![0], vec![0, 1]]);
    let sent = model.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(task(&sent[0])["modules"].as_array().unwrap().len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_module_whose_prerequisites_stay_open_records_none() -> Result<()> {
    let stored: GeneratedOutline = serde_json::from_str(&outline(3, 2).0).unwrap();
    let model = ScriptedModel::new().on_request::<OutlinePrerequisites>(|sent, _| {
        let task = task(sent);
        let entries: Vec<Json> = task["modules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|module| module["earlierModules"].as_array().unwrap().len() == 1)
            .map(|module| {
                let first = module["earlierModules"][0]["module"].clone();
                json!({"of": module["module"], "prerequisites": [first]})
            })
            .collect();
        reply(json!({ "entries": entries }).to_string())
    });
    let built = prerequisites::asked(
        &model,
        &crate::outline_progress::OutlineProgress::default(),
        "Chart the harbour tides",
        &stored.modules,
    )
    .await?;
    assert_eq!(built, vec![vec![], vec![0], vec![]]);
    Ok(())
}

#[test]
fn a_lesson_count_is_a_request_the_stored_outline_does_not_refuse() {
    let raw = outline(2, 9).0;
    assert!(decode_outline(&raw, &request(), &[]).is_ok());
}

#[test]
fn a_stored_outline_is_held_to_the_module_count_its_courses_depth_asks_for() {
    let decoded = |modules: usize, depth: Option<LearningCourseDepth>| {
        let mut asked = request();
        asked.course_depth = depth;
        decode_outline(&outline(modules, 3).0, &asked, &[])
    };
    let course = Some(LearningCourseDepth::Course);
    let refused = decoded(2, course).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("The outline needs 4 to 6 modules; this answer has 2."),
        "{refused}"
    );
    decoded(2, Some(LearningCourseDepth::Focused)).unwrap();
    decoded(7, Some(LearningCourseDepth::DeepDive)).unwrap();
    let refused = decoded(7, None).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("The outline needs 2 to 6 modules; this answer has 7."),
        "{refused}"
    );
}

/// Module 1 of a stored outline whose every module has `lessons` lessons.
fn stored_module(lessons: usize) -> GeneratedModule {
    let stored: GeneratedOutline = serde_json::from_str(&outline(2, lessons).0).unwrap();
    stored.modules.into_iter().next().unwrap()
}

#[test]
fn a_modules_own_rules_hold_it_to_no_lesson_count_and_its_depth_rules_hold_it_to_the_depths() {
    let course = DepthPolicy::of(Some(LearningCourseDepth::Course));
    for lessons in [1, 7] {
        let module = stored_module(lessons);
        module_checks(1, &module, &mut Titles::default()).unwrap();
        let refused = module_rules(1, &module, course, &mut Titles::default()).unwrap_err();
        assert_eq!(
            refused.to_string(),
            invalid(format!("Module 1 needs 3 to 5 lessons; it has {lessons}.")).to_string()
        );
    }
    for lessons in [3, 5] {
        module_rules(1, &stored_module(lessons), course, &mut Titles::default()).unwrap();
    }
}

#[test]
fn a_stored_modules_text_is_checked_for_blank_never_for_how_long_it_is() {
    let mut module = stored_module(3);
    module.title = "A module title that keeps going ".repeat(5);
    module.summary.text = "What the module is for, said at length. ".repeat(60);
    module.lessons[0].title = "A lesson title that keeps going ".repeat(7);
    module.lessons[0].objective = "What the learner can do once it is taught. ".repeat(40);
    module_checks(1, &module, &mut Titles::default()).unwrap();
}

#[test]
fn a_stored_module_with_no_lessons_is_refused_whatever_its_depth() {
    let refused = module_checks(1, &stored_module(0), &mut Titles::default()).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("Module 1 needs at least one lesson"),
        "{refused}"
    );
    assert!(decode_outline(&outline(2, 0).0, &request(), &[]).is_err());
}

#[test]
fn a_modules_depth_rules_still_keep_its_own_rules() {
    let mut module = stored_module(4);
    module.outcomes.clear();
    let policy = DepthPolicy::of(Some(LearningCourseDepth::Course));
    let refused = module_rules(1, &module, policy, &mut Titles::default()).unwrap_err();
    assert!(
        refused.to_string().contains("needs at least one outcome"),
        "{refused}"
    );
}

#[test]
fn a_window_refusal_is_the_text_only_when_the_window_meets_what_the_courses_depth_needs() {
    let course = Some(LearningCourseDepth::Course);
    let needed = crate::model_requirements::outline(course)
        .min_context_tokens
        .unwrap();
    let no_depth = crate::model_requirements::outline(None)
        .min_context_tokens
        .unwrap();
    assert!(
        no_depth < needed,
        "the window below must still meet an outline with no depth"
    );
    let refusal = || AppError::WindowTooSmall("The description does not fit.".into());

    let below = ScriptedModel::new().window(needed - 1);
    assert!(matches!(
        description_too_long(&below, course, refusal()),
        AppError::WindowTooSmall(_)
    ));
    let enough = ScriptedModel::new().window(needed);
    assert!(matches!(
        description_too_long(&enough, course, refusal()),
        AppError::InvalidInput(_)
    ));
}

#[test]
fn the_outline_prompt_requires_honest_framing_when_naming_an_external_company() {
    let model = ScriptedModel::new();
    let input = describe(&model);
    let mut scope = Scope::for_question();
    let says = <super::describe::OutlineDescription as lattice_core::application::services::model_contract::ask::Answered>::says(
        &input,
        &mut scope.request(),
    )
    .unwrap();
    assert!(
        says.task.contains("real company or organisation"),
        "{}",
        says.task
    );
}

/// What the outline request of a course of `depth` says.
fn says_for(
    depth: Option<LearningCourseDepth>,
) -> lattice_core::application::services::model_contract::ask::Says {
    let mut asked = request();
    asked.course_depth = depth;
    let input = Describe::of(
        &ScriptedModel::new(),
        &asked,
        true,
        &[],
        &json!({"totalSources":0,"sources":[]}),
    );
    let mut scope = Scope::for_question();
    <super::describe::OutlineDescription as lattice_core::application::services::model_contract::ask::Answered>::says(
        &input,
        &mut scope.request(),
    )
    .unwrap()
}

#[test]
fn every_depth_asks_for_the_shared_requirements_and_the_depth_instruction_only_when_it_has_guidance(
) {
    use super::describe::{CHECKPOINTS, DEPTH, SESSION_LENGTH};
    for depth in every_depth() {
        let says = says_for(depth);
        let requirements = serde_json::from_str::<Json>(&says.task).unwrap()["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| entry.as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let count = |text: &str| requirements.iter().filter(|entry| *entry == text).count();
        assert_eq!(count(SESSION_LENGTH), 1, "{depth:?}");
        assert_eq!(count(CHECKPOINTS), 1, "{depth:?}");
        assert_eq!(
            count(DEPTH),
            usize::from(DepthPolicy::of(depth).guidance().is_some()),
            "{depth:?}"
        );
    }
}

#[test]
fn the_outline_request_sends_the_depth_in_words_and_never_its_serialized_name() {
    for depth in every_depth() {
        let task = serde_json::from_str::<Json>(&says_for(depth).task).unwrap();
        assert_told_as_guidance(&task["courseDepth"], depth);
    }
}

#[test]
fn the_outline_request_asks_for_the_counts_and_the_answer_its_depth_sets() {
    for depth in every_depth() {
        let policy = DepthPolicy::of(depth);
        let says = says_for(depth);
        let task = serde_json::from_str::<Json>(&says.task).unwrap();
        let sizing = task["requirements"][0].as_str().unwrap().to_owned();
        let numbers: Vec<usize> = sizing
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|part| part.parse().ok())
            .collect();
        let (modules, lessons) = (policy.modules(), policy.lessons_per_module());
        assert_eq!(
            numbers,
            [
                *modules.start(),
                *modules.end(),
                *lessons.start(),
                *lessons.end()
            ],
            "{depth:?}: {sizing}"
        );
        assert_eq!(
            says.output_tokens,
            policy.outline_output_tokens(),
            "{depth:?}"
        );
    }
}
