#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::lessons::course_generation_tests::length_bounds;
use crate::review_findings::{FindingSite, Rule};
use lattice_core::application::services::model_contract::Contract;
use serde_json::{json, Value};

const STEPS_IN_ORDER: &str = "The learner does the lesson's steps in order, with their own tools and materials, so each step starts from what the steps before it left: a later step uses what an earlier one made or set up, and never has the learner make or set it up again.";

const EXCERPT: &str =
    "Water boils at 99.97 degrees Celsius at one standard atmosphere of pressure.";

fn source() -> LearningSourceDto {
    LearningSourceDto {
        id: "source-a".into(),
        title: "Steam tables".into(),
        url: None,
        excerpt: EXCERPT.into(),
        acquired_at: 1,
    }
}

fn block(kind: &str, title: &str, body: &str, cited: bool) -> Value {
    json!({"kind":kind,"title":title,"body":body,"rubric":[],
        "sourceIndex":if cited { json!(0) } else { Value::Null },
        "quote":if cited { EXCERPT } else { "" },"citations":[]})
}

fn question(kind: &str, prompt: &str, cited: bool) -> Value {
    json!({"kind":kind,"prompt":prompt,"options":["One","Two","Three","Four"],"correctIndex":1,"rationales":["One fails here.","","Three fails here.","Four fails here."],"explanation":"Two follows.",
        "sourceIndex":if cited { json!(0) } else { Value::Null },
        "quote":if cited { EXCERPT } else { "" },"citations":[]})
}

/// Seven sections, two sharing a title, one with no body, no reflection; five
/// questions, one of them practice.
fn off_shape_value(cited: bool) -> Value {
    let long = |part: u8| -> String {
        (0..30u8)
            .map(|n| {
                format!(
                    "A substantive explanation {}{} of part {}. ",
                    char::from(b'a' + n / 26),
                    char::from(b'a' + n % 26),
                    char::from(b'a' + part)
                )
            })
            .collect()
    };
    let mut blocks: Vec<_> = [
        "explanation",
        "explanation",
        "worked_example",
        "worked_example",
        "guided_practice",
        "independent_practice",
    ]
    .iter()
    .enumerate()
    .map(|(i, kind)| {
        block(
            kind,
            &format!("Part {i}"),
            &long(u8::try_from(i).unwrap()),
            cited,
        )
    })
    .collect();
    blocks[1]["title"] = json!("Part 0");
    blocks.push(block("recap", "Recap", "", cited));
    let questions: Vec<_> = ["practice", "quiz", "quiz", "test", "test"]
        .iter()
        .enumerate()
        .map(|(i, kind)| question(kind, &format!("Question {i}?"), cited))
        .collect();
    json!({"blocks":blocks,"questions":questions})
}

#[test]
fn a_lesson_off_its_shape_is_saved_and_its_rules_are_findings_not_refusals() {
    let sources = [source()];
    let (prepared, citations) = assemble(&off_shape_value(true), &sources).unwrap();
    assert_eq!((prepared.blocks.len(), prepared.questions.len()), (7, 5));
    assert_eq!(prepared.keys.len(), 5);
    assert!(citations.is_empty());
    // The rules come back as findings for the user, not as an error.
    let policy = crate::lessons::shape::policy();
    let schema = policy.schema(crate::lessons::shape::Phase::Draft, 1);
    let findings = crate::teaching::structural_findings(
        crate::teaching::ReviewSchema::Lesson(crate::lessons::shape::LessonShape::new(
            &schema, policy,
        )),
        &off_shape_value(true).to_string(),
        &Default::default(),
    )
    .unwrap();
    let keys: std::collections::BTreeSet<_> = findings.iter().map(|f| f.place().id()).collect();
    let expected = [
        "structure:lesson",
        "structure:section-1",
        "structure:section-4",
        "structure:section-5",
        "structure:section-6",
    ]
    .map(String::from);
    assert_eq!(keys, std::collections::BTreeSet::from(expected));
}

#[test]
fn a_quotation_that_does_not_match_keeps_its_source_and_waits_for_the_user() {
    let mut lesson = off_shape_value(true);
    lesson["blocks"][2]["quote"] =
        json!("Water boils at exactly one hundred degrees in every kitchen.");
    let (prepared, citations) = assemble(&lesson, &[source()]).unwrap();
    assert_eq!(prepared.blocks[2].source_ids, ["source-a"]);
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0].place().id(), "quotation:section-2");
    assert!(citations[0].note.contains("blocks[2]"));
    assert_eq!(
        citations[0].summary,
        "The quotation cited in section 3 could not be found in its source."
    );
    assert_eq!(
        citations[0].passage.as_deref(),
        Some("Water boils at exactly one hundred degrees in every kitchen.")
    );
    assert_eq!(citations[0].sentence, None);
}

#[test]
fn a_cited_sentence_adds_its_source_and_one_that_cannot_be_confirmed_is_a_finding() {
    const KETTLE: &str = "The kettle whistles once the water inside it has boiled away.";
    let kettle = LearningSourceDto {
        id: "source-b".into(),
        title: "Kettle notes".into(),
        url: None,
        excerpt: KETTLE.into(),
        acquired_at: 2,
    };
    let mut lesson = off_shape_value(true);
    lesson["blocks"][2]["citations"] = json!([
        {"sentence":"A kettle whistles when it runs dry.","sourceIndex":1,"quote":KETTLE},
        {"sentence":"Water boils at 50 degrees Celsius.","sourceIndex":0,
         "quote":"Water boils at exactly fifty degrees in every kitchen."}
    ]);

    let (prepared, findings) = assemble(&lesson, &[source(), kettle]).unwrap();

    assert_eq!(prepared.blocks[2].source_ids, ["source-a", "source-b"]);
    assert_eq!(prepared.blocks[3].source_ids, ["source-a"]);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].place().id(), "quotation:section-2");
    assert_eq!(
        findings[0].passage.as_deref(),
        Some("Water boils at exactly fifty degrees in every kitchen.")
    );
}

const CURLY: &str =
    "If you\u{2019}re ever unsure, the file reader will show you exactly which file is open.";
const STRAIGHT: &str =
    "If you're ever unsure, the file reader will show you exactly which file is open.";

fn curly_source() -> LearningSourceDto {
    LearningSourceDto {
        id: "source-b".into(),
        title: "Reader notes".into(),
        url: None,
        excerpt: CURLY.into(),
        acquired_at: 2,
    }
}

#[test]
fn a_sentence_citation_differing_from_its_source_only_in_typography_is_confirmed() {
    let mut lesson = off_shape_value(true);
    lesson["blocks"][2]["citations"] = json!([
        {"sentence":"The file reader shows which file is open.","sourceIndex":1,"quote":STRAIGHT}
    ]);

    let (prepared, findings) = assemble(&lesson, &[source(), curly_source()]).unwrap();

    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(prepared.blocks[2].source_ids, ["source-a", "source-b"]);
}

#[test]
fn a_part_quotation_differing_from_its_source_only_in_typography_is_confirmed() {
    let mut lesson = off_shape_value(true);
    lesson["blocks"][2]["sourceIndex"] = json!(1);
    lesson["blocks"][2]["quote"] = json!(STRAIGHT);
    lesson["questions"][1]["sourceIndex"] = json!(1);
    lesson["questions"][1]["quote"] = json!(STRAIGHT);

    let (prepared, findings) = assemble(&lesson, &[source(), curly_source()]).unwrap();

    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(prepared.blocks[2].source_ids, ["source-b"]);
    assert_eq!(prepared.questions[1].source_ids, ["source-b"]);
}

#[test]
fn a_quotation_with_different_words_is_still_a_finding_beside_a_curly_source() {
    let mut lesson = off_shape_value(true);
    lesson["blocks"][2]["citations"] = json!([
        {"sentence":"The file reader closes files.","sourceIndex":1,
         "quote":"If you're ever unsure, the file reader will close exactly which file is open."}
    ]);

    let (prepared, findings) = assemble(&lesson, &[source(), curly_source()]).unwrap();

    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].place().id(), "quotation:section-2");
    assert_eq!(prepared.blocks[2].source_ids, ["source-a"]);
}

const MARKED: &str =
    "Start by using the **F**ile **R**eader (FR) tool, then open the `config` file to check it.";
const PLAIN: &str = "using the File Reader (FR) tool, then open the config file to check it.";
const DASHED: &str = "The reader \u{2013} unlike the writer \u{2014} never changes a file on disk.";

fn source_b(excerpt: &str) -> LearningSourceDto {
    LearningSourceDto {
        id: "source-b".into(),
        title: "Reader notes".into(),
        url: None,
        excerpt: excerpt.into(),
        acquired_at: 2,
    }
}

fn confirmed_as_part_quote(excerpt: &str, quote: &str) {
    let mut lesson = off_shape_value(true);
    lesson["blocks"][2]["sourceIndex"] = json!(1);
    lesson["blocks"][2]["quote"] = json!(quote);
    let (_, findings) = assemble(&lesson, &[source(), source_b(excerpt)]).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
}

fn confirmed_as_sentence_citation(excerpt: &str, quote: &str) {
    let mut lesson = off_shape_value(true);
    lesson["blocks"][2]["citations"] = json!([
        {"sentence":"The file reader behaves as described.","sourceIndex":1,"quote":quote}
    ]);
    let (prepared, findings) = assemble(&lesson, &[source(), source_b(excerpt)]).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(prepared.blocks[2].source_ids, ["source-a", "source-b"]);
}

#[test]
fn a_part_quotation_omitting_markdown_markers_of_its_source_is_confirmed() {
    confirmed_as_part_quote(MARKED, PLAIN);
}

#[test]
fn a_sentence_citation_omitting_markdown_markers_of_its_source_is_confirmed() {
    confirmed_as_sentence_citation(MARKED, PLAIN);
}

#[test]
fn a_quotation_writing_a_hyphen_for_a_source_dash_is_confirmed() {
    let hyphens = "The reader - unlike the writer - never changes a file on disk.";
    confirmed_as_part_quote(DASHED, hyphens);
    confirmed_as_sentence_citation(DASHED, hyphens);
}

#[test]
fn a_quotation_with_a_different_word_is_still_a_finding_beside_a_marked_source() {
    for (excerpt, quote) in [
        (MARKED, PLAIN.replace("open", "close")),
        (
            DASHED,
            "The reader - unlike the writer - always changes a file on disk.".to_owned(),
        ),
    ] {
        let mut lesson = off_shape_value(true);
        lesson["blocks"][2]["citations"] = json!([
            {"sentence":"The file reader behaves as described.","sourceIndex":1,"quote":quote}
        ]);
        let (prepared, findings) = assemble(&lesson, &[source(), source_b(excerpt)]).unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(prepared.blocks[2].source_ids, ["source-a"]);
    }
}

#[test]
fn the_schema_asks_for_a_citation_list_per_part_and_none_without_sources() {
    let pointer = "/properties/blocks/items/properties/citations/maxItems";
    assert_eq!(lesson_schema(2).pointer(pointer), None);
    assert_eq!(lesson_schema(0).pointer(pointer), Some(&json!(0)));
    for part in ["blocks", "questions"] {
        let required = lesson_schema(2)
            .pointer(&format!("/properties/{part}/items/required"))
            .cloned()
            .unwrap();
        assert!(required.as_array().unwrap().contains(&json!("citations")));
    }
}

#[test]
fn an_invented_citation_in_a_course_without_sources_is_dropped_and_reported() {
    let mut lesson = off_shape_value(false);
    lesson["questions"][0]["sourceIndex"] = json!(0);
    lesson["questions"][0]["quote"] = json!("An imaginary textbook says this is true.");
    let (prepared, citations) = assemble(&lesson, &[]).unwrap();
    assert!(prepared.questions[0].source_ids.is_empty());
    assert_eq!(citations[0].place().id(), "quotation:question-0");
}

#[test]
fn the_lesson_schema_bounds_no_text_but_a_blank() {
    for sources in [0, 2] {
        let bounds = length_bounds(&lesson_schema(sources));
        assert!(bounds.is_empty(), "{sources} sources: {bounds:?}");
    }
}

#[test]
fn a_lessons_text_of_any_length_is_no_schema_finding() {
    let policy = crate::lessons::shape::policy();
    let schema = policy.schema(crate::lessons::shape::Phase::Draft, 1);
    let kinds = [
        "explanation",
        "worked_example",
        "contrast",
        "check",
        "explanation",
        "worked_example",
        "check",
        "guided_practice",
        "independent_practice",
        "reflection",
        "recap",
    ];
    let blocks: Vec<_> = kinds
        .iter()
        .enumerate()
        .map(|(i, kind)| {
            let body = "A substantive explanation. ".repeat(30);
            block(kind, &format!("Part {i}"), &body, true)
        })
        .collect();
    let questions: Vec<_> = ["practice", "practice", "quiz", "quiz", "test", "test"]
        .iter()
        .enumerate()
        .map(|(i, kind)| question(kind, &format!("Question {i}?"), true))
        .collect();
    let mut lesson = json!({"blocks":blocks,"questions":questions});
    let schema_findings = |lesson: &Value| -> Vec<String> {
        crate::teaching::structural_findings(
            crate::teaching::ReviewSchema::Lesson(crate::lessons::shape::LessonShape::new(
                &schema, policy,
            )),
            &lesson.to_string(),
            &Default::default(),
        )
        .unwrap()
        .into_iter()
        .map(|finding| finding.note)
        .filter(|note| note.starts_with("Fix the schema violation"))
        .collect()
    };
    let found = schema_findings(&lesson);
    assert!(found.is_empty(), "the fixture is not a lesson: {found:?}");

    lesson["blocks"][0]["title"] = json!("A title that runs on and on. ".repeat(10));
    lesson["blocks"][1]["body"] = json!("Short.");
    lesson["blocks"][2]["quote"] = json!(EXCERPT.repeat(20));
    lesson["blocks"][3]["citations"] = json!([
        {"sentence":"A cited sentence that runs on. ".repeat(30),"sourceIndex":0,"quote":EXCERPT},
        {"sentence":"No","sourceIndex":0,"quote":EXCERPT}
    ]);
    lesson["questions"][0]["prompt"] = json!("Which choice follows from the premise? ".repeat(40));
    lesson["questions"][0]["options"][0] = json!("A long answer choice. ".repeat(40));
    lesson["questions"][1]["explanation"] =
        json!("Because the premise fixes the outcome. ".repeat(60));
    let found = schema_findings(&lesson);
    assert!(found.is_empty(), "{found:?}");
}

#[tokio::test]
async fn a_lesson_with_no_reference_material_asks_for_it_in_plain_words() {
    use crate::lessons::course_generation_tests::outline;
    let program = crate::tests::fixture();
    let lesson = &program.modules[0].lessons[0];
    let references = ReferenceCollection::lexical(&[]).unwrap();

    let error = prepare_lesson_with_references(
        &outline(1, 1),
        &BuiltinRuntimes::for_tests(),
        &program,
        lesson,
        &CoursePlan::blank(&program),
        &references,
    )
    .await
    .err()
    .map(|error| error.to_string())
    .unwrap_or_default();

    assert!(
        error.contains("Add reference material in Sources before preparing a lesson."),
        "{error}"
    );
    assert!(!error.contains("MVP"), "{error}");
}

/// The prompt `lesson` of `program` is written from, before any evidence.
fn writer_lesson_prompt(program: &LearningProgramDto, lesson: &LearningLessonDto) -> LessonPrompt {
    use crate::lessons::course_generation_tests::outline;
    let references = ReferenceCollection::lexical(&[]).unwrap();
    LessonPrompt::of(
        &outline(1, 1),
        program,
        lesson,
        &CoursePlan::blank(program),
        &references,
        crate::lessons::shape::policy(),
    )
}

/// The prompt `lesson` of `program` is written from, as it is saved.
fn writer_prompt(program: &LearningProgramDto, lesson: &LearningLessonDto) -> Value {
    serde_json::from_str(&writer_lesson_prompt(program, lesson).stored().unwrap()).unwrap()
}

#[test]
fn the_writer_is_told_the_courses_depth_in_words() {
    use crate::planning::course_depth::tests::{assert_told_as_guidance, every_depth};
    for depth in every_depth() {
        let mut program = crate::tests::fixture();
        program.course_depth = depth;
        let lesson = program.modules[0].lessons[0].clone();
        let prompt = writer_prompt(&program, &lesson);
        assert_told_as_guidance(&prompt["courseDepth"], depth);

        let lengths = crate::lessons::shape::policy().lengths();
        let input = answer::Input::of(&writer_lesson_prompt(&program, &lesson), &[], lengths);
        let task: Value = serde_json::from_str(&answer::request(&input).unwrap().task).unwrap();
        assert_told_as_guidance(&task["courseDepth"], depth);
    }
}

#[test]
fn the_writer_is_given_the_course_plan_and_no_recaps() {
    let program = crate::tests::fixture();
    let lesson = program.modules[0].lessons[0].clone();
    let prompt = writer_prompt(&program, &lesson);

    assert!(prompt["courseSequence"]["coursePlan"].is_array());
    assert!(prompt["courseSequence"].get("recentTeaching").is_none());
    let whole = prompt.to_string();
    assert!(!whole.contains("recentTeaching"), "{whole}");
    assert!(!whole.contains("earlier recaps"), "{whole}");
}

#[test]
fn the_writer_teaches_exactly_its_lessons_planned_ideas_and_never_a_later_lessons() {
    let requirements = writer_requirements();

    assert!(
        requirements.contains("Teach exactly that lesson's planned ideas, terms and actions"),
        "{requirements}"
    );
    assert!(
        requirements.contains("Never teach a later lesson's planned ideas"),
        "{requirements}"
    );
    assert!(
        requirements.contains("an earlier lesson's planned ideas in coursePlan"),
        "the last check mixes in an earlier lesson's planned ideas"
    );
    assert!(
        requirements.contains("an earlier lesson's planned actions in coursePlan"),
        "actions an earlier lesson plans are not taught again"
    );
    assert!(
        requirements.contains("the ideas coursePlan lists for earlier lessons"),
        "recall questions draw on earlier lessons' planned ideas"
    );
    assert!(
        requirements.contains("the next lesson's planned ideas in coursePlan"),
        "the recap bridges to the next lesson's plan"
    );
}

#[test]
fn the_writer_has_the_learner_prepare_what_an_action_needs_with_steps_it_teaches() {
    let requirements = writer_requirements();

    assert!(
        requirements.contains("When an action needs something prepared first"),
        "{requirements}"
    );
    assert!(
        requirements.contains("teaches them where they are first used"),
        "{requirements}"
    );
}

#[test]
fn the_writer_asks_for_what_an_action_needs_in_no_subjects_terms() {
    let text = writer_requirements();
    let rule = text
        .lines()
        .find(|line| line.contains("teach every action a practice or check asks"))
        .unwrap();
    for word in ["command", "option", "folder", "file", "path"] {
        assert!(
            !rule.contains(word),
            "the action rule mentions \"{word}\": {rule}"
        );
    }
    assert!(
        rule.contains("the lesson has the learner prepare it with steps the lesson teaches"),
        "{rule}"
    );
    let question = text
        .lines()
        .find(|line| line.contains("Every rationale and the explanation say what is true"))
        .unwrap();
    assert!(!question.contains("paths"), "{question}");
    assert!(
        question.contains("using the names and values its prompt gives"),
        "{question}"
    );
}

#[test]
fn the_writer_is_told_a_section_never_says_the_same_thing_twice() {
    let text = writer_requirements();
    assert!(
        text.contains("a section never says the same thing twice"),
        "{text}"
    );
}

#[test]
fn the_requirements_scale_depth_to_the_courses_description_and_name_no_depth() {
    for answering in [Answering::Stored { grounded: true }, Answering::Writer] {
        let text = requirements(answering).to_string();
        assert!(text.contains("courseDepth"), "{text}");
        let name = crate::dto::LearningCourseDepth::DeepDive.as_str();
        assert!(!text.contains(name), "{name} is named in {text}");
    }
}

fn writer_requirements() -> String {
    let program = crate::tests::fixture();
    let lesson = program.modules[0].lessons[0].clone();
    writer_prompt(&program, &lesson)["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_writer_writes_a_cases_own_values_plainly_and_is_not_asked_for_hypotheticals() {
    for text in [
        writer_requirements(),
        lesson_system_with(&writer_grounding()),
    ] {
        assert!(!text.contains("explicit hypotheticals"), "{text}");
        assert!(!text.contains("Suppose…"), "{text}");
        assert!(
            text.contains("own names, values and details are made up for its case"),
            "{text}"
        );
        assert!(text.contains("write them plainly"), "{text}");
    }
}

#[test]
fn the_writer_is_not_told_how_practice_is_reviewed_but_may_not_promise_execution() {
    let text = writer_requirements();
    assert!(!text.contains("review submitted text"), "{text}");
    assert!(!text.contains("do not execute code"), "{text}");
    assert!(
        text.contains("Do not describe how practice is reviewed."),
        "{text}"
    );
    assert!(
        text.contains(
            "Never promise automatic code execution, external peer review or expert certification."
        ),
        "{text}"
    );
    assert!(
        text.contains("A learner may run code in a lab after starting a supported runtime."),
        "{text}"
    );
}

#[test]
fn the_writer_teaches_the_learners_setup_and_every_step_it_asks_for() {
    let text = writer_requirements();
    assert!(
        text.contains(
            "Teach for the learner's own situation, systems and tools as programGoal and priorKnowledge describe them."
        ),
        "{text}"
    );
    assert!(
        text.contains("name that system instead of presenting what it says as the learner's"),
        "{text}"
    );
    assert!(
        text.contains(
            "Within this lesson, teach every action a practice or check asks the learner to perform"
        ),
        "{text}"
    );
}

#[test]
fn the_writer_keeps_to_its_own_lesson_and_writes_steps_and_questions_well() {
    let text = writer_requirements();
    assert!(
        text.contains("Teach this lesson's objective. What another lesson's objective"),
        "{text}"
    );
    assert!(text.contains("at most a one-line pointer"), "{text}");
    assert!(
        text.contains(
            "Write a worked_example's steps as a numbered Markdown list, one step per item; where a step has the learner type or enter something"
        ),
        "{text}"
    );
    assert!(
        text.contains("Spread the questions across the lesson's ideas; no two test the same fact."),
        "{text}"
    );
}

#[test]
fn the_writers_lesson_sequence_gives_each_lessons_objective_and_marks_the_current_one() {
    let mut program = crate::tests::fixture();
    program.modules[0].lessons.truncate(1);
    let template = program.modules[0].lessons[0].clone();
    let mut other = template.clone();
    other.id = "other-lesson".into();
    other.title = "Paths and cd".into();
    other.objective = "Move between directories with cd.".into();
    program.modules[0].lessons.push(other);
    let lesson = program.modules[0].lessons[0].clone();

    let prompt = writer_prompt(&program, &lesson);
    let sequence = prompt["currentModule"]["lessonSequence"]
        .as_array()
        .unwrap();

    assert_eq!(sequence.len(), 2);
    assert_eq!(sequence[0]["title"], json!(template.title));
    assert_eq!(sequence[0]["objective"], json!(template.objective));
    assert_eq!(sequence[0]["current"], json!(true));
    assert_eq!(sequence[1]["title"], json!("Paths and cd"));
    assert_eq!(
        sequence[1]["objective"],
        json!("Move between directories with cd.")
    );
    assert_eq!(sequence[1]["current"], json!(false));
}

#[test]
fn the_lesson_writers_prompt_says_to_name_a_choice_by_its_words() {
    let text = writer_requirements();

    assert!(text.contains(
        "An explanation names each choice by its words, never by its number, letter or position, because the choices are shuffled before learners see them."
    ));
}

#[test]
fn the_schema_asks_for_one_reason_per_choice_after_the_right_choice() {
    let schema = lesson_schema(1);
    let question = schema.pointer("/properties/questions/items").unwrap();
    let required: Vec<_> = question["required"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(required.contains(&"rationales"), "{required:?}");
    let reasons = &question["properties"]["rationales"];
    assert_eq!(reasons["type"], "array");
    assert_eq!(reasons["minItems"], 4);
    assert_eq!(reasons["maxItems"], 4);
    assert_eq!(reasons["items"]["type"], "string");
    let keys: Vec<_> = question["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let at = |name: &str| keys.iter().position(|key| *key == name).unwrap();
    assert!(at("correctIndex") < at("rationales"), "{keys:?}");
}

#[test]
fn a_questions_reasons_are_trimmed_and_kept_with_its_key_in_the_writers_order() {
    let mut value = off_shape_value(true);
    value["questions"][0]["rationales"] = json!([
        "",
        "  Two is wrong because it reverses the order.  ",
        "Three confuses the cause with the effect.",
        "Four is the cause stated backwards."
    ]);
    value["questions"][1]
        .as_object_mut()
        .unwrap()
        .remove("rationales");

    let (prepared, _) = assemble(&value, &[source()]).unwrap();

    assert_eq!(
        prepared.keys[0].rationales,
        [
            "",
            "Two is wrong because it reverses the order.",
            "Three confuses the cause with the effect.",
            "Four is the cause stated backwards."
        ]
    );
    assert!(prepared.keys[1].rationales.is_empty());
}

#[test]
fn the_writer_writes_only_what_the_learner_sees() {
    let text = writer_requirements();
    for expected in [
        "The learner reads only this lesson, never the sources' excerpts, the course plan (coursePlan) or these requirements.",
        "say what a source states in the lesson's own words",
        "never point at an excerpt, passage, tutorial, plan or requirement the learner cannot see",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in {text}");
    }
    assert!(!text.contains("When an excerpt describes"), "{text}");
}

#[test]
fn the_writer_asks_questions_only_about_what_the_learner_was_taught() {
    let text = writer_requirements();
    assert!(
        text.contains("Every question, its choices, its rationales and its explanation rest only on what this lesson teaches or on an earlier lesson's planned ideas, terms and actions in coursePlan; a learner who studied only those can answer it."),
        "{text}"
    );
}

#[tokio::test]
async fn prompt_snapshot_lesson_writer() -> Result<()> {
    use crate::curriculum::LearningGenerationJobKind;
    use crate::curriculum_repository::LearningCurriculumRepository;
    use crate::dto::{AcceptLearningProgramRequestDto, LearningCourseDepth};
    use crate::lessons::course_generation_tests::{
        lesson_response, outline, request, Model, RequestLog, REFERENCE,
    };
    use crate::plan_dto::StartLearningGenerationJobRequestDto;
    use crate::repository::LearningRepository;
    use lattice_core::shared::persistence::Database;
    use lattice_core::shared::runtime::jobs::{JobContext, JobStore};
    let pool = crate::tests::pool().await?;
    let db = Database::new(pool.clone());
    let repo = LearningRepository::new(db.clone());
    let drafts = crate::outline_draft::DraftRunRegistry::new();
    let draft = crate::service::generate(
        &repo,
        &drafts,
        &outline(4, 3),
        request(LearningCourseDepth::Course),
        vec![],
    )
    .await?;
    let accepted = crate::service::accept(
        &repo,
        &drafts,
        AcceptLearningProgramRequestDto {
            program_id: draft.summary.id.clone(),
            expected_revision: draft.summary.revision,
            title: "Experimental design".into(),
        },
    )
    .await?;
    crate::content_verification::tests::install_source_as(
        &db,
        &draft.summary.id,
        REFERENCE,
        (
            "11111111-1111-4111-8111-111111111111",
            "22222222-2222-4222-8222-222222222222",
        ),
    )
    .await?;
    let mut program = repo.get(&draft.summary.id).await?;
    program.sources = repo.verification_sources(&draft.summary.id).await?;
    // The prompt shows module ids, which are minted at random.
    let minted: Vec<String> = program.modules.iter().map(|m| m.id.clone()).collect();
    for module in &mut program.modules {
        for id in &mut module.prerequisite_module_ids {
            if let Some(position) = minted.iter().position(|known| known == id) {
                *id = format!("module-{position}");
            }
        }
    }
    let lesson = &program.modules[0].lessons[0];
    let mut candidate = lesson_response();
    for field in ["blocks", "questions"] {
        for item in candidate[field].as_array_mut().unwrap() {
            item["sourceIndex"] = json!(0);
            item["quote"] = json!("A randomized comparison isolates the intervention.");
        }
    }
    let inner = Model(candidate.to_string());
    let llm = RequestLog::new(&inner);
    let jobs = LearningCurriculumRepository::new(db.clone());
    jobs.plan(&program.summary.id).await?;
    let job = jobs
        .start_job(&StartLearningGenerationJobRequestDto {
            operation_id: uuid::Uuid::new_v4().to_string(),
            program_id: program.summary.id.clone(),
            expected_revision: accepted.summary.revision,
            kind: LearningGenerationJobKind::LessonPreparation,
            request_json: json!({"lessonIds":[lesson.id]}).to_string(),
            progress_total: 1,
        })
        .await?;
    JobStore::new(db.clone()).claim(&job.id).await?;
    let runtimes = crate::embedded_runtime::BuiltinRuntimes::for_tests();
    crate::lesson_progress::run(
        &JobContext::detached(&JobStore::new(db.clone()), &job.id).await?,
        crate::lesson_drafts::run(
            &db,
            &jobs,
            &job.id,
            &lesson.id,
            prepare_lesson(
                &llm,
                &runtimes,
                &program,
                lesson,
                &CoursePlan::blank(&program),
            ),
        ),
    )
    .await?;

    // Inside a job every reason-first call carries the course's cache key, so
    // each stage's Step 1 and Step 2 return to the slot that holds the course.
    for (id, mut sent) in [
        (
            LessonTeachingWriter::ID.as_str(),
            llm.sent_for::<LessonTeachingWriter>(),
        ),
        (
            LessonClosingWriter::ID.as_str(),
            llm.sent_for::<LessonClosingWriter>(),
        ),
        (
            LessonQuestionsWriter::ID.as_str(),
            llm.sent_for::<LessonQuestionsWriter>(),
        ),
    ] {
        for request in &mut sent {
            assert_eq!(
                request.cache_key.as_deref(),
                Some(program.summary.id.as_str()),
                "{id} requests carry the course's cache key"
            );
            request.cache_key = Some("course-0".into());
        }
        lattice_core::application::services::model_contract::test_support::snapshot::assert_requests(
            env!("CARGO_MANIFEST_DIR"),
            id,
            &sent,
        );
    }
    Ok(())
}

#[test]
fn the_writer_is_told_question_reasons_say_what_is_true() {
    let text = writer_requirements();
    let sentence = "Every rationale and the explanation say what is true about this question's own case, using the names and values its prompt gives; never give what a source, an excerpt, a passage or a tutorial says or does not say as the reason.";
    assert!(text.contains(sentence), "missing {sentence:?} in {text}");
}

#[test]
fn the_writer_teaches_how_a_deliverable_is_recorded() {
    let text = writer_requirements();
    let expected = "every step a deliverable needs, including how the learner records or saves their work. Writing in the learner's own notes, on paper or wherever they already keep notes, needs nothing taught. A record the lesson asks for anywhere else needs the way to make it taught. Teach the way to keep a record anywhere else here, unless an earlier lesson's planned actions teach it, or ask for the record in the learner's own notes.";
    assert!(text.contains(expected), "missing {expected:?} in {text}");
}

#[test]
fn the_writer_is_asked_for_choices_alike_in_form() {
    let text = writer_requirements();
    assert!(
        text.contains(
            "Write all the choices of a question alike in form: close in length and detail, the same grammatical shape and opening, none alone hedged or absolute, none alone carrying a reason or an example, and none repeating the question's distinctive words, so that the right one cannot be told from the others without knowing the material."
        ),
        "{text}"
    );
}

#[test]
fn the_writer_is_told_a_step_starts_from_what_the_steps_before_it_left() {
    let text = writer_requirements();
    assert!(text.contains(STEPS_IN_ORDER), "{text}");
}

#[test]
fn the_writer_is_told_the_lesson_s_shape_under_its_own_key() {
    let program = crate::tests::fixture();
    let lesson = program.modules[0].lessons[0].clone();
    let prompt = writer_prompt(&program, &lesson);

    let lines = prompt["lessonShape"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(!lines.is_empty(), "the request has no lessonShape");
    let words: Vec<&str> = lines.iter().filter_map(Value::as_str).collect();
    let words = words.join("\n");
    assert!(
        words.contains("core ideas the objective depends on"),
        "{words}"
    );
    assert!(
        words.contains("multiple-choice items of each kind"),
        "{words}"
    );
    for requirement in prompt["requirements"].as_array().unwrap() {
        let requirement = requirement.as_str().unwrap_or_default();
        assert!(!requirement.contains("core ideas the objective depends on"));
        assert!(!requirement.contains("multiple-choice items of each kind"));
    }
}

#[test]
fn the_writer_s_shape_is_the_draft_s_in_the_policy_s_words() {
    use crate::lessons::shape::{self, Phase};
    let program = crate::tests::fixture();
    let lesson = program.modules[0].lessons[0].clone();
    assert_eq!(
        writer_prompt(&program, &lesson)[shape::WORDS],
        json!(shape::policy().asked(Phase::Draft))
    );
}

fn sweep_baseline(cited: bool) -> Value {
    let kinds = [
        "explanation",
        "worked_example",
        "contrast",
        "check",
        "explanation",
        "worked_example",
        "check",
        "guided_practice",
        "independent_practice",
        "reflection",
        "recap",
    ];
    let blocks: Vec<_> = kinds
        .iter()
        .enumerate()
        .map(|(i, kind)| {
            let title = format!("Part {i}");
            let mut section = block(kind, &title, &format!("Body of part {i}."), cited);
            if kind.ends_with("practice") {
                section["rubric"] = json!([
                    {"title":"One","description":"Observable.","dimension":"recall"},
                    {"title":"Two","description":"Observable.","dimension":"application"}
                ]);
            }
            section
        })
        .collect();
    let questions: Vec<_> = ["practice", "practice", "quiz", "quiz", "test", "test"]
        .iter()
        .enumerate()
        .map(|(i, kind)| question(kind, &format!("Question {i}?"), cited))
        .collect();
    json!({"blocks":blocks,"questions":questions})
}

fn kept_rules(lesson: &Value) -> Vec<Rule> {
    let policy = crate::lessons::shape::policy();
    let schema = policy.schema(crate::lessons::shape::Phase::Kept, 0);
    crate::teaching::structural_findings(
        crate::teaching::ReviewSchema::Lesson(crate::lessons::shape::LessonShape::new(
            &schema, policy,
        )),
        &lesson.to_string(),
        &Default::default(),
    )
    .unwrap()
    .into_iter()
    .filter_map(|finding| match finding.origin {
        crate::review_findings::Origin::Rule { rule, .. } => Some(rule),
        _ => None,
    })
    .collect()
}

/// One row for each rule a lesson can break: the defect and the rule that reports it.
#[test]
fn a_lesson_whose_findings_wait_is_still_saved_and_passes_the_save_gate() {
    type Mutation = fn(&mut Value);
    let rows: [(&str, Mutation, Rule); 18] = [
        (
            "blank block title",
            |l| l["blocks"][0]["title"] = json!("  "),
            Rule::TitleMissing,
        ),
        (
            "repeated block title",
            |l| l["blocks"][1]["title"] = json!("Part 0"),
            Rule::TitleRepeated,
        ),
        (
            "blank block body",
            |l| l["blocks"][0]["body"] = json!("  "),
            Rule::BlockBody,
        ),
        (
            "blank question prompt",
            |l| l["questions"][0]["prompt"] = json!("  "),
            Rule::PromptMissing,
        ),
        (
            "repeated question prompt",
            |l| l["questions"][1]["prompt"] = json!("Question 0?"),
            Rule::PromptRepeated,
        ),
        (
            "three choices",
            |l| l["questions"][0]["options"] = json!(["One", "Two", "Three"]),
            Rule::Choices,
        ),
        (
            "an identical choice twice",
            |l| l["questions"][0]["options"] = json!(["One", "Two", "Two", "Four"]),
            Rule::Choices,
        ),
        (
            "a blank choice",
            |l| l["questions"][0]["options"] = json!(["One", "Two", "  ", "Four"]),
            Rule::Choices,
        ),
        (
            "correctIndex out of range",
            |l| l["questions"][0]["correctIndex"] = json!(7),
            Rule::Schema,
        ),
        (
            "blank explanation",
            |l| l["questions"][0]["explanation"] = json!("  "),
            Rule::ExplanationMissing,
        ),
        (
            "reasons count differs from the choices",
            |l| {
                l["questions"][0]["rationales"] =
                    json!(["One fails here.", "", "Three fails here."])
            },
            Rule::RationaleCount,
        ),
        (
            "a wrong choice with no reason",
            |l| {
                l["questions"][0]["rationales"] =
                    json!(["", "", "Three fails here.", "Four fails here."])
            },
            Rule::RationaleMissing,
        ),
        (
            "a question kind missing",
            |l| {
                l["questions"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|q| q["kind"] != "test")
            },
            Rule::QuestionKinds,
        ),
        (
            "no questions at all",
            |l| l["questions"] = json!([]),
            Rule::QuestionKinds,
        ),
        (
            "no explanation",
            |l| {
                l["blocks"][0]["kind"] = json!("contrast");
                l["blocks"][4]["kind"] = json!("contrast");
            },
            Rule::NoExplanation,
        ),
        (
            "a code fence the body never closes",
            |l| l["blocks"][1]["body"] = json!("Run it:\n```python\nprint(1)\n"),
            Rule::FenceUnclosed,
        ),
        (
            "a rubric with a repeated criterion",
            |l| {
                let criterion = json!({"title":"Names the step","description":"Says which step comes next.","dimension":"recall"});
                l["blocks"][7]["rubric"] = json!([criterion.clone(), criterion]);
            },
            Rule::PracticeRubric,
        ),
        (
            "a rubric with no criteria",
            |l| l["blocks"][7]["rubric"] = json!([]),
            Rule::PracticeRubric,
        ),
    ];
    let mut program = crate::test_support::fixture();
    program.sources.clear();
    for (name, mutate, rule) in rows {
        assert!(
            !kept_rules(&sweep_baseline(false)).contains(&rule),
            "{name}: the baseline already breaks {rule:?}"
        );
        let mut lesson = sweep_baseline(false);
        mutate(&mut lesson);
        assert!(
            kept_rules(&lesson).contains(&rule),
            "{name}: {rule:?} is not reported"
        );
        let (prepared, _) = match assemble(&lesson, &[]) {
            Ok(assembled) => assembled,
            Err(error) => panic!("{name}: the lesson is not saved: {error:?}"),
        };
        let checked = crate::service::validate_generated(&prepared, &program);
        assert!(
            checked.is_ok(),
            "{name}: the save gate refuses it: {checked:?}"
        );
    }
}

fn open_fences(lesson: &Value) -> Vec<(FindingSite, String, String)> {
    crate::generation::lesson_rules(lesson, Vec::new())
        .into_iter()
        .filter(|finding| {
            matches!(
                finding.origin,
                crate::review_findings::Origin::Rule {
                    rule: Rule::FenceUnclosed,
                    ..
                }
            )
        })
        .map(|finding| (finding.site.unwrap(), finding.summary, finding.note))
        .collect()
}

#[test]
fn a_section_that_opens_a_fence_it_never_closes_is_reported_at_its_section() {
    for (kind, index) in [("worked_example", 1), ("explanation", 0), ("recap", 10)] {
        let mut lesson = sweep_baseline(false);
        lesson["blocks"][index]["kind"] = json!(kind);
        lesson["blocks"][index]["body"] = json!("Run it:\n```python\nprint(1)\n");
        let found = open_fences(&lesson);
        assert_eq!(found.len(), 1, "{kind}");
        let (site, summary, note) = &found[0];
        assert_eq!(*site, FindingSite::Section(index));
        assert_eq!(
            *summary,
            format!("Section {} opens a code fence it never closes.", index + 1)
        );
        assert!(note.starts_with(&format!(
            "Section {} (candidate blocks-{index}) opens a code fence it never closes",
            index + 1
        )));
        assert!(note.contains("shown as code"), "{note}");
        assert!(note.contains("line of the same marks"), "{note}");
    }
}

#[test]
fn closed_fences_are_never_reported() {
    for body in [
        "```python\nprint(1)\n```\n",
        "~~~\nplain\n~~~\n",
        "```\nplain\n````\n",
        "````markdown\n```\ninner\n```\n````\n",
        "No fence at all.",
    ] {
        let mut lesson = sweep_baseline(false);
        lesson["blocks"][1]["body"] = json!(body);
        assert!(open_fences(&lesson).is_empty(), "{body:?}");
    }
}

#[test]
fn a_part_of_a_sourced_course_naming_no_source_is_saved_with_none_and_waits() {
    type Mutation = fn(&mut Value);
    let rows: [(&str, Mutation, FindingSite); 4] = [
        (
            "a block whose sourceIndex is out of range",
            |l| l["blocks"][0]["sourceIndex"] = json!(9),
            FindingSite::Section(0),
        ),
        (
            "a block with no sourceIndex",
            |l| l["blocks"][0]["sourceIndex"] = Value::Null,
            FindingSite::Section(0),
        ),
        (
            "a question whose sourceIndex is out of range",
            |l| l["questions"][0]["sourceIndex"] = json!(9),
            FindingSite::Question(0),
        ),
        (
            "a question with no sourceIndex",
            |l| l["questions"][0]["sourceIndex"] = Value::Null,
            FindingSite::Question(0),
        ),
    ];
    let sources = [source()];
    let mut program = crate::test_support::fixture();
    program.sources = vec![source()];
    for (name, mutate, site) in rows {
        let mut lesson = sweep_baseline(true);
        mutate(&mut lesson);
        let (prepared, findings) = match assemble(&lesson, &sources) {
            Ok(assembled) => assembled,
            Err(error) => panic!("{name}: the lesson is not saved: {error:?}"),
        };
        assert!(
            findings.iter().any(|finding| finding.site == Some(site)
                && matches!(
                    finding.origin,
                    crate::review_findings::Origin::Rule {
                        rule: Rule::Quotation,
                        ..
                    }
                )),
            "{name}: no finding waits for it: {findings:?}"
        );
        let saved = match site {
            FindingSite::Question(at) => &prepared.questions[at].source_ids,
            _ => &prepared.blocks[0].source_ids,
        };
        assert!(saved.is_empty(), "{name}: {saved:?}");
        let checked = crate::service::validate_generated(&prepared, &program);
        assert!(
            checked.is_ok(),
            "{name}: the save gate refuses it: {checked:?}"
        );
    }
}

#[test]
fn a_candidate_with_no_sections_does_not_read_as_a_lesson() {
    assert!(crate::generation::reads_as_lesson(&sweep_baseline(false)));
    let mut lesson = sweep_baseline(false);
    lesson["blocks"] = json!([]);
    assert!(!crate::generation::reads_as_lesson(&lesson));
    assert!(!crate::generation::reads_as_lesson(
        &json!({"blocks": [], "questions": []})
    ));
}

#[test]
fn a_practice_section_with_repeated_criteria_is_published_without_them() {
    let mut lesson = sweep_baseline(false);
    let criterion = json!({"title":"Names the step","description":"Says which step comes next.","dimension":"recall"});
    lesson["blocks"][7]["rubric"] = json!([criterion.clone(), criterion]);
    assert!(kept_rules(&lesson).contains(&Rule::PracticeRubric));

    let (prepared, _) = assemble(&lesson, &[]).unwrap();

    assert!(
        prepared.blocks[7].rubric.is_empty(),
        "{:?}",
        prepared.blocks[7].rubric
    );
}

#[test]
fn a_practice_section_with_one_criterion_keeps_it() {
    let mut lesson = sweep_baseline(false);
    lesson["blocks"][7]["rubric"] = json!([
        {"title":"Names the step","description":"Says which step comes next.","dimension":"recall"}
    ]);
    assert!(!kept_rules(&lesson).contains(&Rule::PracticeRubric));

    let (prepared, _) = assemble(&lesson, &[]).unwrap();

    assert_eq!(
        prepared.blocks[7].rubric.len(),
        1,
        "{:?}",
        prepared.blocks[7].rubric
    );
}

#[test]
fn lesson_drafts_are_keyed_by_versioned_protocols() {
    assert_eq!(
        json!({"policy": DRAFT_POLICY})["policy"],
        json!("lesson-draft-v5")
    );
}

#[test]
fn a_draft_written_under_another_policy_is_never_reused_or_resumed() {
    use crate::lessons::course_generation_tests::outline;
    let program = crate::tests::fixture();
    let lesson = program.modules[0].lessons[0].clone();
    let llm = outline(1, 1);
    let prompt = writer_lesson_prompt(&program, &lesson);
    let lengths = shape::policy().lengths();
    let scope = || AuthoringScope::of(&llm, &prompt, lengths, program.summary.revision).unwrap();
    let current = scope();
    let earlier = AuthoringScope {
        policy: lattice_core::protocol!("lesson-draft", 4),
        ..scope()
    };

    // The saved authoring context is found by the scope's hash, and the draft
    // and its stages' checkpoints by the input hash.
    assert_ne!(current.hash().unwrap(), earlier.hash().unwrap());
    let stored = prompt.stored().unwrap();
    let schema = shape::policy()
        .schema(shape::Phase::Draft, program.sources.len())
        .into_value();
    assert_ne!(
        current
            .input_hash(&stored, &schema, &program.sources)
            .unwrap(),
        earlier
            .input_hash(&stored, &schema, &program.sources)
            .unwrap()
    );
}

#[test]
fn a_rendered_lesson_meets_the_writers_schema() {
    let cited = || json!([{"sentence":"Water boils.","sourceIndex":0,"quote":EXCERPT}]);
    let rubric = json!([{"title":"Clear","description":"States the result.","dimension":"recall"}]);
    let blocks: Vec<Value> = [
        "explanation",
        "worked_example",
        "contrast",
        "check",
        "guided_practice",
        "independent_practice",
        "recap",
        "reflection",
    ]
    .iter()
    .map(|kind| {
        let practice = kind.ends_with("practice");
        json!({"kind":kind,"title":"A section","body":"Its body.",
            "rubric":if practice { rubric.clone() } else { json!([]) },
            "sourceIndex":0,"quote":EXCERPT,"citations":cited()})
    })
    .collect();
    let questions: Vec<Value> = ["practice", "quiz", "test"]
        .iter()
        .map(|kind| {
            json!({"kind":kind,"prompt":"Which one?",
                "options":vec!["One"; CHOICES_PER_QUESTION],
                "correctIndex":1,
                "rationales":vec!["Fails."; CHOICES_PER_QUESTION],
                "explanation":"Two follows.","sourceIndex":0,"quote":EXCERPT,"citations":cited()})
        })
        .collect();
    let lesson: GeneratedLesson =
        serde_json::from_value(json!({"blocks":blocks,"questions":questions})).unwrap();
    let rendered = json!(lesson);
    let schema = lesson_schema_counting(1, (1, 20), (1, 20));
    let validator = jsonschema::JSONSchema::compile(&schema).unwrap();
    let errors: Vec<String> = validator
        .validate(&rendered)
        .err()
        .into_iter()
        .flatten()
        .map(|error| error.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        rendered["blocks"][0]["citations"][0]["sentence"],
        "Water boils."
    );
}

#[test]
fn lesson_writer_prompts_forbid_inventing_company_internals_and_quiz_meta_talk() {
    let reqs = writer_requirements();
    let system = lesson_system_with(&writer_grounding());
    assert!(
        reqs.contains("real external company or organisation"),
        "{reqs}"
    );
    assert!(reqs.contains("meta-talk"), "{reqs}");
    assert!(
        system.contains("neutral scenario entities rather than to a real organization"),
        "{system}"
    );
}

#[test]
fn evidence_ceiling_scales_with_topic_count_between_floor_and_cap() {
    assert_eq!(evidence_ceiling(0), MIN_EVIDENCE_CEILING);
    assert_eq!(evidence_ceiling(1), MIN_EVIDENCE_CEILING);
    assert_eq!(evidence_ceiling(2), MIN_EVIDENCE_CEILING);
    assert_eq!(evidence_ceiling(3), 20_480);
    assert_eq!(evidence_ceiling(4), 24_576);
    assert_eq!(evidence_ceiling(6), 32_768);
    assert_eq!(evidence_ceiling(8), MAX_EVIDENCE_CEILING);
    assert_eq!(evidence_ceiling(20), MAX_EVIDENCE_CEILING);
    assert_eq!(evidence_ceiling(usize::MAX), MAX_EVIDENCE_CEILING);
}

#[test]
fn the_lesson_prompts_describe_depth_without_a_subject() {
    for answering in [
        Answering::Stored { grounded: true },
        Answering::Stored { grounded: false },
        Answering::Writer,
    ] {
        crate::tests::assert_subject_neutral(&requirements(answering).to_string());
    }
    crate::tests::assert_subject_neutral(&lesson_system_with(&writer_grounding()));
}
