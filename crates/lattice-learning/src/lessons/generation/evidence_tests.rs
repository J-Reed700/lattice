use lattice_core::application::ports::TokenCounting as _;

use super::*;
use crate::content_verification::research::{self, tests as research_tests};
use crate::lessons::course_generation_tests::ScriptedModel;
use crate::lessons::course_plan::CoursePlan;
use crate::lessons::structured_call::is_draft_request;
use crate::reference_collection::PASSAGE_CHARS;
use crate::repository::LearningRepository;
use futures::future::BoxFuture;
use lattice_core::application::ports::llm_port::CompletionResponse;
use lattice_core::application::services::model_contract::packed::Packed;
use lattice_core::application::services::model_contract::test_support::taint::{holds, Marks};
use lattice_core::application::services::model_contract::test_support::{
    ScriptedModel as Scripted, Sent,
};
use lattice_core::shared::persistence::Database;
use serde_json::json;
use std::sync::Mutex;

fn scripted(outputs: Vec<String>) -> ScriptedModel {
    ScriptedModel {
        outputs: Mutex::new(outputs.into()),
        prompts: Mutex::new(Vec::new()),
    }
}

fn source(id: &str, excerpt: &str) -> LearningSourceDto {
    LearningSourceDto {
        id: id.into(),
        title: format!("Source {id}"),
        url: None,
        excerpt: excerpt.into(),
        acquired_at: 1,
    }
}

fn passage(source_id: &str, start: usize, text: &str) -> ReferencePassage {
    ReferencePassage {
        source_id: source_id.into(),
        text: text.into(),
        start_byte: start,
        end_byte: start + text.len(),
        retrieval_kind: "lexical_fallback".into(),
        score: 1.0,
    }
}

fn reply(text: String) -> BoxFuture<'static, Result<CompletionResponse>> {
    Box::pin(std::future::ready(Ok(CompletionResponse::from_text(text))))
}

/// The task of a coverage request: its topics and passages.
fn task_of(sent: &Sent) -> Value {
    sent.tasks()
        .into_iter()
        .find(|task| task.get("topics").is_some())
        .unwrap_or(Value::Null)
}

/// The names of the topics a coverage request lists.
fn topics_of(task: &Value) -> Vec<String> {
    task["topics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|topic| topic["id"].as_str().map(str::to_owned))
        .collect()
}

/// A model that answers each coverage ask with `answer(task, number of earlier asks)`, and a draft step with prose.
fn judging(answer: impl Fn(&Value, usize) -> String + Send + Sync + 'static) -> Scripted {
    let asked = std::sync::atomic::AtomicUsize::new(0);
    Scripted::new().on_request::<EvidenceCoverage>(move |sent, _| {
        if is_draft_request(&sent.request) {
            return reply("The topics are weighed.".to_owned());
        }
        let earlier = asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        reply(answer(&task_of(sent), earlier))
    })
}

fn topic(name: &str) -> Topic {
    Topic {
        topic: name.into(),
        queries: vec![name.into()],
    }
}

/// Every reply cut off at the output limit.
struct CutOff;

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for CutOff {
    async fn complete(
        &self,
        _: &lattice_core::application::ports::llm_port::CompletionRequest,
    ) -> Result<lattice_core::application::ports::llm_port::CompletionResponse> {
        Ok(
            lattice_core::application::ports::llm_port::CompletionResponse {
                finish_reason: "length".into(),
                ..lattice_core::application::ports::llm_port::CompletionResponse::from_text(
                    "{\"topics\":[{\"topic\":",
                )
            },
        )
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for CutOff {
    fn model_name(&self) -> &str {
        "cut-off"
    }

    fn max_context_tokens(&self) -> usize {
        32_768
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for CutOff {}

impl lattice_core::application::ports::BackendTelemetry for CutOff {}

impl lattice_core::application::ports::PromptCacheControl for CutOff {}

#[tokio::test]
async fn a_plan_cut_off_falls_back_to_one_topic_and_coverage_to_none() -> Result<()> {
    let program = crate::tests::fixture();
    let lesson = &program.modules[0].lessons[0];
    let references = ReferenceCollection::lexical(&program.sources)?;
    let topics = plan(
        &CutOff,
        &program,
        lesson,
        &CoursePlan::blank(&program),
        &references,
    )
    .await?;
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].topic, lesson.title);
    let store = vec![passage("s1", 0, "Aggregate roots enforce invariants.")];
    let covering = judge(&CutOff, &topics, &store, &[vec![0]], &references).await?;
    assert_eq!(covering, vec![None]);
    Ok(())
}

#[tokio::test]
async fn an_unusable_plan_falls_back_to_one_topic_from_the_lesson() -> Result<()> {
    let program = crate::tests::fixture();
    let lesson = &program.modules[0].lessons[0];
    let references = ReferenceCollection::lexical(&program.sources)?;
    // The first answer, and the one its correction draws.
    let llm = scripted(vec!["Here are some topics: aggregates, CQRS.".into(); 2]);

    let topics = plan(
        &llm,
        &program,
        lesson,
        &CoursePlan::blank(&program),
        &references,
    )
    .await?;

    assert_eq!(
        topics,
        vec![Topic {
            topic: lesson.title.clone(),
            queries: vec![format!("{} {}", lesson.title, lesson.objective)],
        }]
    );
    // A partly usable answer keeps only its usable topics, each search once.
    let partial = json!({"topics":[
        {"topic":"Aggregates","queries":[]},
        {"topic":"Aggregate roots","queries":["aggregate root invariants","aggregate root invariants"]},
        {"name":"stray"},
        {"topic":"aggregate roots","queries":["duplicate topic"]}
    ]});
    assert_eq!(
        parse_plan(&partial.to_string()),
        Some(vec![Topic {
            topic: "Aggregate roots".into(),
            queries: vec!["aggregate root invariants".into()],
        }])
    );
    assert_eq!(parse_plan(&json!({"topics":[]}).to_string()), None);
    Ok(())
}

fn two_sources() -> Vec<LearningSourceDto> {
    vec![
        source(
            "a",
            "Aggregates protect invariants inside one consistency boundary.",
        ),
        source(
            "b",
            "Command handlers change state; query handlers only read it.",
        ),
    ]
}

#[tokio::test]
async fn coverage_ignores_unknown_handles_and_a_missing_topic_is_asked_again_alone() -> Result<()> {
    let sources = two_sources();
    let references = ReferenceCollection::lexical(&sources)?;
    let store = vec![
        passage("a", 0, &sources[0].excerpt),
        passage("b", 0, &sources[1].excerpt),
    ];
    let topics = vec![topic("Aggregates"), topic("CQRS")];
    let lists = vec![vec![0], vec![1]];
    // t2 is never answered; an entry that names nothing shown is no entry, an
    // unknown passage is only a lost cite, and a passage listed for the other
    // topic still counts.
    let llm = judging(|task, _| {
        let mut entries = vec![json!({"of":"t7","covering":["p2"]})];
        if topics_of(task).contains(&"t1".to_owned()) {
            entries.push(json!({"of":"t1","covering":["p9","p2","bogus","p1"]}));
        }
        json!({ "entries": entries }).to_string()
    });

    let covering = judge(&llm, &topics, &store, &lists, &references).await?;

    assert_eq!(covering, vec![Some(vec![1, 0]), None]);
    let asked: Vec<Vec<String>> = llm
        .sent()
        .iter()
        .filter(|sent| !is_draft_request(&sent.request))
        .map(|sent| topics_of(&task_of(sent)))
        .collect();
    assert_eq!(asked[0], ["t1", "t2"]);
    assert!(asked.len() > 1 && asked[1..].iter().all(|topics| topics == &["t2"]));
    // An unreadable answer leaves every topic unjudged and never fails.
    let llm = judging(|_, _| "not a judgement".to_owned());
    let covering = judge(&llm, &topics, &store, &lists, &references).await?;
    assert_eq!(covering, vec![None, None]);
    Ok(())
}

#[tokio::test]
async fn a_topic_decided_twice_differently_is_asked_again_alone_and_the_others_stand() -> Result<()>
{
    let sources = two_sources();
    let references = ReferenceCollection::lexical(&sources)?;
    let store = vec![
        passage("a", 0, &sources[0].excerpt),
        passage("b", 0, &sources[1].excerpt),
    ];
    let topics = vec![topic("Aggregates"), topic("CQRS")];
    let lists = vec![vec![0], vec![1]];
    let llm = judging(|task, _| {
        if topics_of(task) == ["t2"] {
            return json!({"entries":[{"of":"t2","covering":["p2"]}]}).to_string();
        }
        json!({"entries":[
            {"of":"t1","covering":["p1"]},
            {"of":"t2","covering":["p2"]},
            {"of":"t2","covering":[]}
        ]})
        .to_string()
    });

    let covering = judge(&llm, &topics, &store, &lists, &references).await?;

    assert_eq!(covering, vec![Some(vec![0]), Some(vec![1])]);
    Ok(())
}

#[tokio::test]
async fn a_topic_with_no_candidate_is_uncovered_without_being_asked() -> Result<()> {
    let sources = two_sources();
    let references = ReferenceCollection::lexical(&sources)?;
    let store = vec![passage("a", 0, &sources[0].excerpt)];
    let topics = vec![topic("Aggregates"), topic("CQRS")];
    let llm = judging(|_, _| json!({"entries":[{"of":"t1","covering":["p1"]}]}).to_string());

    let covering = judge(&llm, &topics, &store, &[vec![0], vec![]], &references).await?;

    assert_eq!(covering, vec![Some(vec![0]), Some(vec![])]);
    assert_eq!(llm.sent().len(), 1);
    Ok(())
}

#[tokio::test]
async fn an_uncovered_topic_triggers_one_research_round_before_writing() -> Result<()> {
    let db = Database::new(crate::tests::pool().await?);
    let repo = LearningRepository::new(db.clone());
    let mut program = crate::tests::fixture();
    program.summary.status = crate::dto::LearningProgramStatus::Active;
    program.sources[0].excerpt = "Random numbers decide the lottery draws in this course.".into();
    repo.create(&program).await?;
    let sources = repo.verification_sources(&program.summary.id).await?;
    let references = ReferenceCollection::lexical(&sources)?;
    let topics = vec![Topic {
        topic: "Random assignment".into(),
        queries: vec!["random assignment confounding".into()],
    }];
    let llm = scripted(vec![
        // The saved lottery passage does not cover the topic.
        json!({"entries":[{"of":"t1","covering":[]}]}).to_string(),
        crate::references::web_research::needs_answer(json!([{"gap":0,"query":"random assignment confounding official guidance","kind":"web"}])).to_string(),
        research_tests::selection(&[0]),
        // Only the newly captured passage is judged again, and covers it.
        json!({"entries":[{"of":"t1","covering":["p1"]}]}).to_string(),
    ]);

    let gathered = research::run(
        db.clone(),
        program.summary.id.clone(),
        program.summary.goal.clone(),
        Some(research_tests::web(false)),
        gather(&llm, &references, &topics, 50_000),
    )
    .await?;

    let expanded = gathered
        .expanded
        .as_ref()
        .expect("research saved a reference");
    assert_eq!(expanded.sources.len(), sources.len() + 1);
    let covered: Vec<_> = gathered.covering[0]
        .iter()
        .map(|index| gathered.passages[*index].text.as_str())
        .collect();
    assert_eq!(covered, vec![research_tests::CAPTURE]);
    assert_eq!(gathered.candidates[0].len(), 2);
    assert!(llm.outputs.lock().unwrap().is_empty());
    let prompts = llm.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 4);
    assert!(prompts[3].contains(research_tests::CAPTURE));
    assert!(!prompts[3].contains("lottery"));
    Ok(())
}

#[tokio::test]
async fn the_evidence_plan_request_sends_the_depth_in_words_and_never_its_serialized_name(
) -> Result<()> {
    use crate::planning::course_depth::tests::{assert_told_as_guidance, every_depth};
    for depth in every_depth() {
        let mut program = crate::tests::fixture();
        program.course_depth = depth;
        let lesson = &program.modules[0].lessons[0];
        let references = ReferenceCollection::lexical(&program.sources)?;
        let model = Scripted::new().on_request::<EvidencePlan>(|_, _| {
            reply(
                json!({"topics":[{"topic":"Aggregates","queries":["aggregate root invariants"]}]})
                    .to_string(),
            )
        });

        plan(
            &model,
            &program,
            lesson,
            &CoursePlan::blank(&program),
            &references,
        )
        .await?;

        let sent = model.sent();
        let tasks = sent[0].tasks();
        assert_told_as_guidance(&tasks[0]["courseDepth"], depth);
    }
    Ok(())
}

#[tokio::test]
async fn prompt_snapshot_evidence_plan() -> Result<()> {
    let mut program = crate::tests::fixture();
    crate::lessons::course_generation_tests::fixed_ids(&mut program);
    let lesson = &program.modules[0].lessons[0];
    let references = ReferenceCollection::lexical(&program.sources)?;
    let inner = scripted(vec![json!({"topics":[
        {"topic":"Aggregates","queries":["aggregate root invariants"]},
        {"topic":"Command handlers","queries":["command handler state change"]}
    ]})
    .to_string()]);
    let llm = crate::lessons::course_generation_tests::RequestLog::new(&inner);

    plan(
        &llm,
        &program,
        lesson,
        &CoursePlan::blank(&program),
        &references,
    )
    .await?;

    llm.assert_snapshot::<EvidencePlan>();
    Ok(())
}

#[tokio::test]
async fn prompt_snapshot_evidence_coverage() -> Result<()> {
    let sources = vec![
        source(
            "a",
            "Aggregates protect invariants inside one consistency boundary.",
        ),
        source(
            "b",
            "Command handlers change state; query handlers only read it.",
        ),
    ];
    let references = ReferenceCollection::lexical(&sources)?;
    let store = vec![
        passage("a", 0, &sources[0].excerpt),
        passage("b", 0, &sources[1].excerpt),
    ];
    let topics = vec![topic("Aggregates"), topic("CQRS")];
    let lists = vec![vec![0, 1], vec![1]];
    let answer = json!({"entries":[
        {"of":"t1","covering":["p1"]},
        {"of":"t2","covering":["p2"]}
    ]});
    let inner = scripted(vec![answer.to_string()]);
    let llm = crate::lessons::course_generation_tests::RequestLog::new(&inner);

    judge(&llm, &topics, &store, &lists, &references).await?;

    llm.assert_snapshot::<EvidenceCoverage>();
    Ok(())
}

#[test]
fn the_pack_goes_round_robin_across_topics_within_the_room_without_cutting_passages() {
    let long = |tag: &str| format!("{tag} {}", "evidence ".repeat(375));
    let texts: Vec<String> = ["a0", "a1", "a2", "b0", "c0"]
        .iter()
        .map(|tag| long(tag))
        .collect();
    assert!(texts.iter().all(|text| text.len() > 3000));
    let sources = vec![
        source("a", &texts[..3].join("\n")),
        source("b", &texts[3]),
        source("c", &texts[4]),
    ];
    let references = ReferenceCollection::lexical(&sources).unwrap();
    let store = vec![
        passage("a", 0, &texts[0]),
        passage("a", 4000, &texts[1]),
        passage("a", 8000, &texts[2]),
        passage("b", 0, &texts[3]),
        passage("c", 0, &texts[4]),
    ];
    let gathered = Gathered {
        expanded: None,
        passages: store,
        // Topic 0 is covered by its third passage; topic 1 shares a passage
        // with topic 0; topic 2 is uncovered.
        candidates: vec![vec![0, 1, 2], vec![0, 3], vec![4]],
        covering: vec![vec![2], vec![3], vec![]],
    };
    let topics = vec![topic("First"), topic("Second"), topic("Third")];
    let llm = scripted(Vec::new());
    let passage_tokens = llm.count_tokens(&json!(texts[0]).to_string()) + 1;

    // Room for four passages and their sources, not five.
    let added = pack(&llm, &gathered, &references, 4 * passage_tokens + 100);

    assert_eq!(added, vec![2, 3, 4, 0]);
    let (packed, map) = assemble(&gathered, &topics, &references, &added);
    assert_eq!(
        packed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
    // Whole passages, in document order, with no excerpt cap.
    assert_eq!(packed[0].excerpt, format!("{}\n\n{}", texts[0], texts[2]));
    let covered = |topic: &str, indexes: &[usize]| Covered {
        topic: topic.into(),
        covering_source_indexes: indexes.to_vec(),
    };
    assert_eq!(
        map,
        vec![
            covered("First", &[0]),
            covered("Second", &[1]),
            covered("Third", &[]),
        ]
    );
    // A larger room packs every passage once.
    assert_eq!(
        pack(&llm, &gathered, &references, 10 * passage_tokens).len(),
        5
    );
}

#[test]
fn the_lesson_pack_charges_one_separator_token_per_item() {
    let sources = vec![
        source("a", "Aggregate roots enforce invariants."),
        source("b", "Command handlers change state."),
    ];
    let references = ReferenceCollection::lexical(&sources).unwrap();
    let gathered = Gathered {
        expanded: None,
        passages: vec![
            passage("a", 0, &sources[0].excerpt),
            passage("b", 0, &sources[1].excerpt),
        ],
        candidates: vec![vec![0, 1]],
        covering: vec![vec![0, 1]],
    };
    let llm = scripted(Vec::new());
    let cost = |value: Value| llm.count_tokens(&value.to_string()) + 1;
    let room: usize = sources
        .iter()
        .enumerate()
        .map(|(at, source)| {
            cost(json!(source.excerpt))
                + cost(json!({"sourceIndex":at,"title":source.title,"url":null,"excerpt":""}))
        })
        .sum();
    assert_eq!(pack(&llm, &gathered, &references, room), vec![0, 1]);
}

#[test]
fn topic_evidence_plans_are_keyed_by_a_versioned_protocol() {
    assert_eq!(POLICY.to_string(), "lesson-topic-evidence-v3");
}

#[test]
fn a_short_collection_is_measured_per_character_not_as_one_passage() {
    let llm = scripted(Vec::new());
    let short =
        ReferenceCollection::lexical(&[source("a", "Forty characters of saved reference text.")])
            .unwrap();
    let long_text = "Saved reference text. ".repeat(PASSAGE_CHARS);
    let long = ReferenceCollection::lexical(&[source("b", &long_text)]).unwrap();
    // A full passage of either text costs about the same tokens.
    let full = llm.count_tokens(&"x".repeat(PASSAGE_CHARS));
    assert!(passage_tokens(&llm, &short).abs_diff(full) <= full / 20);
    assert!(passage_tokens(&llm, &long).abs_diff(full) <= full / 20);
    let topics = vec![topic("Saved reference")];
    assert_eq!(depth(&llm, &short, &topics, 10 * full), 10);
}

#[test]
fn the_plan_schema_bounds_no_text_but_a_blank() {
    let bounds = crate::lessons::course_generation_tests::length_bounds(&plan_schema());
    assert!(bounds.is_empty(), "{bounds:?}");
}

#[test]
fn the_evidence_plan_contract_reads_what_it_renders() {
    lattice_core::application::services::model_contract::test_support::assert_round_trip::<
        EvidencePlan,
    >(&vec![
        PlannedTopic {
            topic: "A topic".into(),
            queries: vec!["a search".into(), "another search".into()],
        },
        PlannedTopic {
            topic: "Another topic".into(),
            queries: vec![],
        },
    ]);
}

#[test]
fn the_coverage_request_shows_what_the_model_is_told_and_nothing_internal() {
    let mut marks = Marks::new();
    let at = ("source-harbour".to_owned(), 100_001_usize, 100_002_usize);
    let input = Input {
        topics: vec![Subject {
            at: marks.reference(100_003_usize),
            name: marks.told("Tide tables".to_owned()),
            candidates: marks.internal(vec![at.clone()]),
        }],
        passages: Packed::new(
            vec![Passage {
                at: marks.reference(at),
                title: marks.told("Harbour almanac".to_owned()),
                text: marks.told("Tide tables are revised each spring.".to_owned()),
            }],
            |_| 1,
        ),
    };
    holds::<EvidenceCoverage>(&input, &marks);
}

#[tokio::test]
async fn an_unjudged_topic_is_not_researched_on_a_guess() -> Result<()> {
    let db = Database::new(crate::tests::pool().await?);
    let repo = LearningRepository::new(db.clone());
    let mut program = crate::tests::fixture();
    program.summary.status = crate::dto::LearningProgramStatus::Active;
    program.sources[0].excerpt = "Random numbers decide the lottery draws in this course.".into();
    repo.create(&program).await?;
    let sources = repo.verification_sources(&program.summary.id).await?;
    let references = ReferenceCollection::lexical(&sources)?;
    let topics = vec![
        Topic {
            topic: "Random assignment".into(),
            queries: vec!["random assignment confounding".into()],
        },
        Topic {
            topic: "Allocation concealment".into(),
            queries: vec!["random allocation concealment".into()],
        },
    ];
    let llm = scripted(vec![
        // The first topic is judged uncovered; the second is never answered,
        // not when asked again alone and not when corrected.
        json!({"entries":[{"of":"t1","covering":[]}]}).to_string(),
        json!({"entries":[]}).to_string(),
        json!({"entries":[]}).to_string(),
        crate::references::web_research::needs_answer(json!([{"gap":0,"query":"random assignment confounding official guidance","kind":"web"}])).to_string(),
        research_tests::selection(&[0]),
        json!({"entries":[{"of":"t1","covering":["p1"]}]}).to_string(),
    ]);

    let gathered = research::run(
        db.clone(),
        program.summary.id.clone(),
        program.summary.goal.clone(),
        Some(research_tests::web(false)),
        gather(&llm, &references, &topics, 50_000),
    )
    .await?;

    assert!(!gathered.covering[0].is_empty());
    assert!(gathered.covering[1].is_empty());
    let prompts = llm.prompts.lock().unwrap();
    let planner = &prompts[3];
    assert!(planner.contains("Random assignment"));
    assert!(
        planner.contains("random assignment confounding"),
        "{planner}"
    );
    assert!(!planner.contains("Allocation concealment"));
    Ok(())
}

/// A page of glaze links: every line sends the reader elsewhere.
const GLAZE_LINKS: &str = "# Glaze firing resources
* Check out our [glaze firing chart](https://pottery.example.com/chart)
* Review our [glaze firing recipes](https://pottery.example.com/recipes)
* Dive right into [glaze firing schedules](https://pottery.example.com/schedules)
* See our [glaze firing defects gallery](https://pottery.example.com/defects)";

/// A passage that teaches glaze firing.
const GLAZE_FIRING: &str = "Glaze firing takes stoneware to about 1220 degrees Celsius, and the kiln cools slowly so the glaze does not craze.";

#[tokio::test]
async fn a_page_of_links_is_never_gathered_as_evidence() -> Result<()> {
    let sources = vec![source("links", GLAZE_LINKS), source("firing", GLAZE_FIRING)];
    let references = ReferenceCollection::lexical(&sources)?;
    let answer = json!({"entries": [{"of": "t1", "covering": ["p1"]}]});
    let llm = scripted(vec![answer.to_string()]);

    let gathered = gather(&llm, &references, &[topic("Glaze firing")], 50_000).await?;

    let texts: Vec<&str> = gathered.passages.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(texts, vec![GLAZE_FIRING]);
    assert_eq!(gathered.covering, vec![vec![0]]);
    let prompts = llm.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(
        !prompts[0].contains("pottery.example.com"),
        "{}",
        prompts[0]
    );
    Ok(())
}

#[tokio::test]
async fn references_that_are_only_pages_of_links_gather_nothing() -> Result<()> {
    let references = ReferenceCollection::lexical(&[source("links", GLAZE_LINKS)])?;
    let llm = scripted(Vec::new());

    let gathered = gather(&llm, &references, &[topic("Glaze firing")], 50_000).await?;

    assert!(gathered.is_empty());
    assert!(llm.prompts.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn assemble_merges_nearby_passages_and_prepends_enclosing_heading() {
    let doc = concat!(
        "# MVCC Internals\n\n",
        "Intro paragraph before the detailed section.\n\n",
        "## Snapshot Visibility\n\n",
        "First chunk explains transaction ID assignment and snapshot boundaries.",
        " Bridging explanation sentence linking the two chunks together.",
        "Second chunk explains why readers never block writers under MVCC.",
        " Followed by many unrelated paragraphs far away from the snapshot section.",
    );
    let intro_padding =
        " Additional background detail about unrelated storage internals.".repeat(12);
    let distant_text = "Vacuum reclaims dead tuples once no active snapshot can see them.";
    let full_doc = format!("{doc}\n\n{intro_padding}\n\n## Garbage Collection\n\n{distant_text}");

    let first_str = "First chunk explains transaction ID assignment and snapshot boundaries.";
    let second_str = "Second chunk explains why readers never block writers under MVCC.";
    let first_start = full_doc.find(first_str).unwrap();
    let second_start = full_doc.find(second_str).unwrap();
    let distant_start = full_doc.find(distant_text).unwrap();

    let sources = vec![source("mvcc", &full_doc)];
    let references = ReferenceCollection::lexical(&sources).unwrap();
    let store = vec![
        passage("mvcc", first_start, first_str),
        passage("mvcc", second_start, second_str),
        passage("mvcc", distant_start, distant_text),
    ];
    let gathered = Gathered {
        expanded: None,
        passages: store,
        candidates: vec![vec![0, 1, 2]],
        covering: vec![vec![0, 1, 2]],
    };
    let topics = vec![topic("MVCC")];
    let (packed, _) = assemble(&gathered, &topics, &references, &[0, 1, 2]);
    assert_eq!(packed.len(), 1);
    let excerpt = &packed[0].excerpt;
    // Nearby first & second chunks merged contiguously including the bridging sentence and heading.
    assert!(
        excerpt.contains("## Snapshot Visibility\n\nFirst chunk explains transaction ID assignment and snapshot boundaries. Bridging explanation sentence linking the two chunks together.Second chunk explains why readers never block writers under MVCC."),
        "{excerpt}"
    );
    // Distant chunk stays separated and retains its own enclosing heading.
    assert!(
        excerpt.contains("## Garbage Collection\n\nVacuum reclaims dead tuples once no active snapshot can see them."),
        "{excerpt}"
    );
    assert!(!excerpt.contains("Additional background detail"));
}

/// The one excerpt `assemble` sends for `doc` when the passages named by
/// their text are packed, in the order given.
fn assembled_excerpt(doc: &str, texts: &[&str]) -> String {
    let sources = vec![source("doc", doc)];
    let references = ReferenceCollection::lexical(&sources).unwrap();
    let store: Vec<ReferencePassage> = texts
        .iter()
        .map(|text| passage("doc", doc.find(text).unwrap(), text))
        .collect();
    let indexes: Vec<usize> = (0..store.len()).collect();
    let gathered = Gathered {
        expanded: None,
        passages: store,
        candidates: vec![indexes.clone()],
        covering: vec![indexes.clone()],
    };
    let (packed, _) = assemble(&gathered, &[topic("Topic")], &references, &indexes);
    assert_eq!(packed.len(), 1);
    packed[0].excerpt.clone()
}

#[test]
fn assembled_recipe_passages_keep_their_headings() {
    let padding = " Notes on storing flour and choosing a mixing bowl.".repeat(12);
    let doc = format!(
        "# Country loaf\n\n## Kneading\n\nKnead the dough for ten minutes until it is smooth. \
         Rest it covered while the gluten relaxes. Shape it into a tight round.\n\n{padding}\n\n\
         ## Baking\n\nBake the loaf in a preheated oven until the crust is deep brown."
    );
    let excerpt = assembled_excerpt(
        &doc,
        &[
            "Knead the dough for ten minutes until it is smooth.",
            "Shape it into a tight round.",
            "Bake the loaf in a preheated oven until the crust is deep brown.",
        ],
    );
    assert!(
        excerpt.contains(
            "## Kneading\n\nKnead the dough for ten minutes until it is smooth. Rest it covered \
             while the gluten relaxes. Shape it into a tight round."
        ),
        "{excerpt}"
    );
    assert!(
        excerpt.contains(
            "## Baking\n\nBake the loaf in a preheated oven until the crust is deep brown."
        ),
        "{excerpt}"
    );
    assert!(!excerpt.contains("storing flour"), "{excerpt}");
}

#[test]
fn a_hash_line_inside_a_code_fence_is_not_a_heading() {
    let padding = " The ward keeps its charts in the nurses' station.".repeat(12);
    let doc = format!(
        "## Recording observations\n\n```\n# hourly chart\npulse 72, temperature 37.1\n```\n\n\
         {padding}\n\nRecord the respiratory rate over a full minute."
    );
    let excerpt = assembled_excerpt(&doc, &["Record the respiratory rate over a full minute."]);
    assert_eq!(
        excerpt,
        "## Recording observations\n\nRecord the respiratory rate over a full minute."
    );
}

#[test]
fn a_span_that_opens_with_a_heading_is_not_led_by_the_one_above() {
    let padding = " Background on the treaty's signatories.".repeat(12);
    let doc = format!(
        "# The Congress of Vienna\n\n{padding}\n\n## The balance of power\n\n\
         The settlement restored a balance among the great powers."
    );
    let excerpt = assembled_excerpt(
        &doc,
        &["## The balance of power\n\nThe settlement restored a balance among the great powers."],
    );
    assert_eq!(
        excerpt,
        "## The balance of power\n\nThe settlement restored a balance among the great powers."
    );
}

#[test]
fn the_evidence_instructions_describe_depth_without_a_subject() {
    for prompt in [
        coverage::COVERAGE_SYSTEM,
        coverage::COVERAGE_BRIEF,
        plan::PLAN_SYSTEM,
    ] {
        crate::tests::assert_subject_neutral(prompt);
    }
}
