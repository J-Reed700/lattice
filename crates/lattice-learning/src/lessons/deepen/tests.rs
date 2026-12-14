//! Deepening a section: what it reads, refuses and saves.

use super::contract::{DeepDiveInput, SectionDeepDive};
use super::deepen_section;
use crate::dto::*;
use crate::lessons::content_verification::research::{self, ResearchQuery};
use crate::lessons::depth_tests::{
    block, bread, check_body, loaf, reply, seed, Seeded, HYDRATION, RISE,
};
use crate::planning::course_depth::tests::{assert_told_as_guidance, every_depth};
use crate::references::web_research::needs_answer;
use crate::source_library::LearningSourceLibraryRepository;
use lattice_core::application::ports::{MockWebService, WebServiceTrait};
use lattice_core::application::services::model_contract::ask::Answered;
use lattice_core::application::services::model_contract::shown::Scope;
use lattice_core::application::services::model_contract::test_support::{snapshot, ScriptedModel};
use lattice_core::application::services::model_contract::{Contract, ContractId};
use lattice_core::shared::error::{AppError, Result};
use serde_json::{json, Value};
use std::sync::Arc;

fn deep_dive_reply(text: &str, cited: &[&str]) -> String {
    json!({"deepDive": text, "citedIds": cited}).to_string()
}

fn request(
    seeded: &Seeded,
    section_index: u32,
    focus: Option<&str>,
) -> DeepenLearningSectionRequestDto {
    DeepenLearningSectionRequestDto {
        program_id: seeded.program_id.clone(),
        lesson_id: seeded.lesson_id.clone(),
        section_index,
        focus: focus.map(str::to_owned),
    }
}

fn deepening(texts: [&'static str; 2]) -> ScriptedModel {
    planning_no_search(
        ScriptedModel::new().on_request::<SectionDeepDive>(move |_, nth| {
            reply(deep_dive_reply(
                texts.get(nth).copied().unwrap_or(texts[1]),
                &["r1"],
            ))
        }),
    )
}

/// The web a deep dive may search, here one that is never asked: no page is
/// searched for unless the research planner plans a search.
fn web() -> Arc<dyn WebServiceTrait> {
    Arc::new(MockWebService::new())
}

/// `model`, whose research planner plans no search: a deep dive rests on the
/// course's saved sources alone.
fn planning_no_search(model: ScriptedModel) -> ScriptedModel {
    model.on_request::<Planner>(|_, _| reply(needs_answer(json!([])).to_string()))
}

/// The prompts of the deep-dive requests `model` was sent, in order.
fn deep_dive_prompts(model: &ScriptedModel) -> Vec<String> {
    model
        .sent()
        .iter()
        .filter(|sent| sent.call.id == SectionDeepDive::ID)
        .map(|sent| sent.prompt())
        .collect()
}

#[tokio::test]
async fn a_deep_dive_is_saved_beside_its_section_with_the_sources_it_cites() -> Result<()> {
    let seeded = bread().await?;
    let revision = seeded.content_revision().await?;
    let model = deepening([
        "### Gas production\n\nYeast respiration slows as the dough cools, so less carbon dioxide forms.",
        "### Gluten structure\n\nThe network stretches until the cell walls thin and the gas escapes.",
    ]);

    let first = deepen_section(
        &seeded.db,
        &model,
        web(),
        &request(&seeded, 0, Some("a cold kitchen")),
    )
    .await?;
    assert_eq!(first.deep_dive.source_ids, seeded.source_ids);
    assert!(first.deep_dive.content.contains("Gas production"));

    let lesson = seeded.lesson().await?;
    assert_eq!(
        lesson.deep_dives,
        vec![LearningSectionDeepDiveDto {
            section_index: 0,
            deep_dive: first.deep_dive.clone(),
        }]
    );
    assert_eq!(
        lesson.deepenable,
        [0],
        "only the explaining section can be deepened"
    );
    assert_eq!(seeded.content_revision().await?, revision);
    let sent = deep_dive_prompts(&model);
    assert!(sent[0].contains("carbon dioxide, which the gluten"));
    assert!(sent[0].contains("a cold kitchen"));

    let second = deepen_section(&seeded.db, &model, web(), &request(&seeded, 0, None)).await?;
    assert!(second.deep_dive.content.contains("Gluten structure"));
    assert!(
        deep_dive_prompts(&model)[1].contains("Gas production"),
        "a second deep dive builds on the first"
    );
    assert_eq!(seeded.lesson().await?.deep_dives.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_that_cites_nothing_saves_no_sources() -> Result<()> {
    let seeded = bread().await?;
    let model = planning_no_search(ScriptedModel::new().on_request::<SectionDeepDive>(|_, _| {
        reply(deep_dive_reply(
            "### Gas production\n\nYeast respiration slows as the dough cools, so less carbon dioxide forms.",
            &[],
        ))
    }));
    let saved = deepen_section(&seeded.db, &model, web(), &request(&seeded, 0, None)).await?;
    assert!(saved.deep_dive.source_ids.is_empty());
    Ok(())
}

#[tokio::test]
async fn deepening_refuses_what_has_no_verified_text_instead_of_using_the_raw_text() -> Result<()> {
    let dose = "Divide the ordered dose by the concentration and multiply by sixty to get millilitres per hour.";
    let seeded = seed("Infusion rates", &[], |_| {
        vec![
            block(
                LearningBlockKind::WorkedExample,
                "Rate by formula",
                dose,
                &[],
            ),
            block(
                LearningBlockKind::Explanation,
                "Why the units matter",
                "A rate is a volume over a time, so the time unit must match the pump.",
                &[],
            ),
            block(
                LearningBlockKind::Recap,
                "Takeaways",
                "- Check the units.",
                &[],
            ),
        ]
    })
    .await?;
    seeded.leave_unverified(0, dose, dose).await?;
    let model = ScriptedModel::new();

    let empty = deepen_section(&seeded.db, &model, web(), &request(&seeded, 0, None))
        .await
        .unwrap_err();
    assert!(
        matches!(&empty, AppError::InvalidInput(m) if m.contains("no verified text")),
        "{empty:?}"
    );
    let recap = deepen_section(&seeded.db, &model, web(), &request(&seeded, 2, None))
        .await
        .unwrap_err();
    assert!(
        recap
            .to_string()
            .contains("Only a section that explains an idea"),
        "{recap}"
    );
    let past_the_end = deepen_section(&seeded.db, &model, web(), &request(&seeded, 9, None))
        .await
        .unwrap_err();
    assert!(
        matches!(past_the_end, AppError::NotFound(_)),
        "{past_the_end:?}"
    );
    assert!(model.sent().is_empty(), "nothing was asked of the model");
    Ok(())
}

#[tokio::test]
async fn deepening_accepts_long_focus_within_window_and_refuses_unprepared_lesson() -> Result<()> {
    let seeded = bread().await?;
    let model = deepening([
        "### Gas production\n\nYeast respiration slows as the dough cools, so less carbon dioxide forms.",
        "### Gluten structure\n\nThe network stretches until the cell walls thin and the gas escapes.",
    ]);
    let long = "a cold kitchen ".repeat(45);
    assert!(long.chars().count() > 500);
    let succeeded =
        deepen_section(&seeded.db, &model, web(), &request(&seeded, 0, Some(&long))).await?;
    assert!(succeeded.deep_dive.content.contains("Gas production"));

    let tiny_window = ScriptedModel::new().window(2_048);
    let huge = "a cold kitchen ".repeat(900);
    let overflowed = deepen_section(
        &seeded.db,
        &tiny_window,
        web(),
        &request(&seeded, 0, Some(&huge)),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(overflowed, AppError::WindowTooSmall(_)),
        "{overflowed:?}"
    );

    let program = seeded.repo().get(&seeded.program_id).await?;
    let unprepared = DeepenLearningSectionRequestDto {
        lesson_id: program.modules[0].lessons[1].id.clone(),
        ..request(&seeded, 0, None)
    };
    let refused = deepen_section(&seeded.db, &model, web(), &unprepared)
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("Prepare the lesson"),
        "{refused}"
    );
    Ok(())
}

#[tokio::test]
async fn the_sections_the_lesson_lists_as_deepenable_are_the_sections_deepening_accepts(
) -> Result<()> {
    let dose = "Divide the ordered dose by the concentration and multiply by sixty to get millilitres per hour.";
    let seeded = seed("Infusion rates", &[], |_| {
        vec![
            block(
                LearningBlockKind::WorkedExample,
                "Rate by formula",
                dose,
                &[],
            ),
            block(
                LearningBlockKind::Explanation,
                "Why the units matter",
                "A rate is a volume over a time, so the time unit must match the pump.",
                &[],
            ),
            block(
                LearningBlockKind::Check,
                "Check the pump",
                &check_body("Which unit?", "The unit of time the pump runs by."),
                &[],
            ),
            block(
                LearningBlockKind::Recap,
                "Takeaways",
                "- Check the units.",
                &[],
            ),
        ]
    })
    .await?;
    // The worked example explains, but it has no verified text to deepen, so the lesson does not
    // list it.
    seeded.leave_unverified(0, dose, dose).await?;
    let model = planning_no_search(ScriptedModel::new().on_request::<SectionDeepDive>(|_, _| {
        reply(deep_dive_reply(
            "### Units\n\nA rate carries the unit of time it was measured over.",
            &[],
        ))
    }));

    let mut can_take_one = Vec::new();
    for index in 0..4 {
        let outcome =
            deepen_section(&seeded.db, &model, web(), &request(&seeded, index, None)).await;
        if outcome.is_ok() {
            can_take_one.push(index);
        }
    }
    assert_eq!(seeded.lesson().await?.deepenable, can_take_one);
    assert_eq!(can_take_one, [1]);

    seeded.set_status("draft").await?;
    assert!(seeded.lesson().await?.deepenable.is_empty());
    for index in 0..4 {
        let outcome =
            deepen_section(&seeded.db, &model, web(), &request(&seeded, index, None)).await;
        assert!(
            outcome.is_err(),
            "section {index} of a course that is not accepted"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_is_not_built_on_once_a_claim_it_was_written_from_is_reopened() -> Result<()> {
    let seeded = loaf().await?;
    let body = format!("{RISE} {HYDRATION}");
    let claim = seeded.support(0, &body, HYDRATION, "version-1").await?;
    let first = "### Water and flour\n\nHydration is the weight of water over the weight of flour.";
    let second = "### Dough strength\n\nMore water makes a looser dough that proves faster.";
    let model = planning_no_search(ScriptedModel::new().on_request::<SectionDeepDive>(
        move |_, nth| reply(deep_dive_reply([first, second][nth.min(1)], &[])),
    ));

    deepen_section(&seeded.db, &model, web(), &request(&seeded, 0, None)).await?;
    assert_eq!(seeded.lesson().await?.deep_dives.len(), 1);

    seeded
        .reopen_for_deleted_source(&claim, "version-1")
        .await?;
    assert!(
        seeded.lesson().await?.deep_dives.is_empty(),
        "it was written from a sentence the lesson no longer verifies"
    );

    let saved = deepen_section(&seeded.db, &model, web(), &request(&seeded, 0, None)).await?;
    assert_eq!(saved.deep_dive.content, second);
    assert!(
        !deep_dive_prompts(&model)[1].contains("Hydration is the weight of water"),
        "the deep dive that went stale is not built on"
    );
    Ok(())
}

/// The research planner's contract, which web research keeps to itself: a scripted model tells it by its id.
struct Planner;

impl Contract for Planner {
    const ID: ContractId = ContractId::new("reference-needs");
    type Input = serde_json::Value;
}

fn researching(cited: [&'static [&'static str]; 2]) -> ScriptedModel {
    ScriptedModel::new()
        .on_request::<Planner>(|_, _| {
            reply(
                needs_answer(json!([
                    {"gap": 0, "query": "random assignment in trials", "kind": "web"}
                ]))
                .to_string(),
            )
        })
        .on_request::<ResearchQuery>(|_, _| reply(research::tests::selection(&[0])))
        .on_request::<SectionDeepDive>(move |_, nth| {
            reply(deep_dive_reply(
                "### Chance and groups\n\nRandom assignment spreads what was not measured evenly across the groups.",
                cited[nth.min(1)],
            ))
        })
}

async fn trials() -> Result<Seeded> {
    seed("Random assignment in trials", &[], |_| {
        vec![
            block(
                LearningBlockKind::Explanation,
                "Random assignment",
                "Random assignment places participants in the groups of a trial by chance.",
                &[],
            ),
            block(
                LearningBlockKind::Recap,
                "Takeaways",
                "- Chance spreads what was not measured.",
                &[],
            ),
        ]
    })
    .await
}

#[tokio::test]
async fn a_page_a_deep_dive_cites_is_not_offered_for_removal_and_its_usage_says_so() -> Result<()> {
    let seeded = trials().await?;
    let library = LearningSourceLibraryRepository::new(seeded.db.clone());
    let web: Arc<dyn WebServiceTrait> = research::tests::web(false);
    let model = researching([&[], &["r1"]]);

    deepen_section(&seeded.db, &model, web.clone(), &request(&seeded, 0, None)).await?;
    let unused = library.unused_research_sources(&seeded.program_id).await?;
    assert_eq!(
        unused.len(),
        1,
        "research saved a page that nothing cites yet: {unused:?}"
    );

    let cited = deepen_section(&seeded.db, &model, web, &request(&seeded, 0, None)).await?;
    let [version_id] = cited.deep_dive.source_ids.as_slice() else {
        panic!("the deep dive cites the page: {:?}", cited.deep_dive);
    };
    assert!(
        library
            .unused_research_sources(&seeded.program_id)
            .await?
            .is_empty(),
        "a page a deep dive cites is in use"
    );
    let workspace = library.workspace(&seeded.program_id).await?;
    let source_id = workspace
        .sources
        .iter()
        .find(|source| source.active_version_id.as_deref() == Some(version_id.as_str()))
        .map(|source| source.id.clone())
        .expect("the page is a source of the course");
    let version = library
        .get_version(&GetLearningSourceVersionRequestDto {
            program_id: seeded.program_id.clone(),
            source_id,
            version_id: version_id.clone(),
        })
        .await?;
    let uses: Vec<(&str, &str)> = version
        .usage
        .iter()
        .map(|usage| {
            (
                usage.reference_kind.as_str(),
                usage.reference_title.as_str(),
            )
        })
        .collect();
    assert_eq!(uses, [("deep_dive", "Random assignment")]);
    Ok(())
}

#[tokio::test]
async fn research_that_fails_for_a_reason_it_does_not_tolerate_fails_the_deep_dive() -> Result<()> {
    let seeded = bread().await?;
    let model = ScriptedModel::new()
        .on_request::<Planner>(|_, _| {
            Box::pin(std::future::ready(Err(AppError::Network(
                "the model server is not reachable".into(),
            ))))
        })
        .on_request::<SectionDeepDive>(|_, _| {
            reply(deep_dive_reply(
                "### Gas production\n\nYeast respiration slows as the dough cools.",
                &[],
            ))
        });
    let web: Arc<dyn WebServiceTrait> = research::tests::web(false);

    let failed = deepen_section(
        &seeded.db,
        &model,
        web,
        &request(&seeded, 0, Some("a cold kitchen")),
    )
    .await
    .unwrap_err();

    assert!(matches!(failed, AppError::Network(_)), "{failed:?}");
    assert_eq!(
        model.count::<SectionDeepDive>(),
        0,
        "no deep dive was written"
    );
    assert!(seeded.lesson().await?.deep_dives.is_empty());
    Ok(())
}

#[tokio::test]
async fn research_that_gets_no_usable_plan_leaves_the_deep_dive_to_the_saved_sources() -> Result<()>
{
    let seeded = bread().await?;
    let model = ScriptedModel::new()
        .on_request::<Planner>(|_, _| reply("There is nothing here to plan.".into()))
        .on_request::<SectionDeepDive>(|_, _| {
            reply(deep_dive_reply(
                "### Gas production\n\nYeast respiration slows as the dough cools.",
                &["r1"],
            ))
        });
    let web: Arc<dyn WebServiceTrait> = research::tests::web(false);

    let saved = deepen_section(
        &seeded.db,
        &model,
        web,
        &request(&seeded, 0, Some("a cold kitchen")),
    )
    .await?;

    assert!(model.count::<Planner>() > 0, "research was tried");
    assert_eq!(saved.deep_dive.source_ids, seeded.source_ids);
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_that_writes_a_passage_name_is_corrected_not_saved() -> Result<()> {
    let seeded = bread().await?;
    let model = planning_no_search(ScriptedModel::new().on_request::<SectionDeepDive>(|_, nth| {
        let text = if nth == 0 {
            "### Gas production\n\nAs passage [r1] says, yeast respiration slows as the dough cools."
        } else {
            "### Gas production\n\nYeast respiration slows as the dough cools, so less gas forms."
        };
        reply(deep_dive_reply(text, &["r1"]))
    }));

    let saved = deepen_section(&seeded.db, &model, web(), &request(&seeded, 0, None)).await?;

    assert_eq!(
        model.count::<SectionDeepDive>(),
        2,
        "the first was corrected"
    );
    assert!(
        !saved.deep_dive.content.contains("[r1]"),
        "{}",
        saved.deep_dive.content
    );
    assert_eq!(
        seeded.lesson().await?.deep_dives[0].deep_dive.content,
        saved.deep_dive.content
    );
    Ok(())
}

#[tokio::test]
async fn prompt_snapshot_lesson_section_deep_dive() -> Result<()> {
    let seeded = bread().await?;
    let model = deepening([
        "### Gas production\n\nYeast respiration slows as the dough cools, so less carbon dioxide forms.",
        "unused",
    ]);
    deepen_section(
        &seeded.db,
        &model,
        web(),
        &request(&seeded, 0, Some("a cold kitchen")),
    )
    .await?;
    let requests: Vec<_> = model
        .sent()
        .into_iter()
        .filter(|sent| sent.call.id == SectionDeepDive::ID)
        .map(|sent| sent.request)
        .collect();
    snapshot::assert_requests(
        env!("CARGO_MANIFEST_DIR"),
        "lesson-section-deep-dive",
        &requests,
    );
    Ok(())
}

#[tokio::test]
async fn the_deep_dive_request_tells_the_courses_depth_in_words() -> Result<()> {
    let mut ready = bread().await?.ready().await?;
    for depth in every_depth() {
        ready.course_depth = depth;
        let input = DeepDiveInput::of(&ready, ready.section(0)?, "The dough doubles.", None);
        let says = SectionDeepDive::says(&input, &mut Scope::for_question().request())?;
        let task: Value = serde_json::from_str(&says.task)?;
        assert_told_as_guidance(&task["courseDepth"], depth);
    }
    Ok(())
}

#[test]
fn the_deep_dive_instructions_describe_depth_without_a_subject() {
    crate::tests::assert_subject_neutral(super::contract::SYSTEM);
}

#[test]
fn a_deep_dive_goes_below_the_surface_by_the_lessons_own_layers() {
    assert!(
        super::contract::SYSTEM.contains(crate::lessons::generation::depth_layers!()),
        "{}",
        super::contract::SYSTEM
    );
}

/// A lesson on tides whose one explaining section is longer than a small window holds.
async fn long_tides() -> Result<Seeded> {
    let body = "High water comes about fifty minutes later each day because the moon moves on in its orbit. "
        .repeat(450);
    seed("Why the tide comes later", &[], move |_| {
        vec![block(
            LearningBlockKind::Explanation,
            "The lunar day",
            &body,
            &[],
        )]
    })
    .await
}

#[tokio::test]
async fn a_section_that_leaves_no_room_for_a_passage_is_refused_before_anything_is_searched_or_saved(
) -> Result<()> {
    let seeded = long_tides().await?;
    let recorder = research::tests::web(false);
    let web: Arc<dyn WebServiceTrait> = recorder.clone();
    let model = researching([&["r1"], &["r1"]]).window(8_192);

    let refused = deepen_section(
        &seeded.db,
        &model,
        web,
        &request(&seeded, 0, Some("why it is later each day")),
    )
    .await;

    assert!(
        recorder.recorded_inputs().is_empty(),
        "nothing was searched"
    );
    assert!(model.sent().is_empty(), "nothing was asked of the model");
    assert!(
        matches!(refused, Err(AppError::WindowTooSmall(_))),
        "{refused:?}"
    );
    assert!(seeded
        .repo()
        .verification_sources(&seeded.program_id)
        .await?
        .is_empty());
    assert!(seeded.lesson().await?.deep_dives.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_that_replaces_another_keeps_the_sources_the_first_cited() -> Result<()> {
    let seeded = bread().await?;
    let model = planning_no_search(ScriptedModel::new().on_request::<SectionDeepDive>(|_, nth| {
        let (text, cited): (&str, &[&str]) = if nth == 0 {
            (
                "### Gas production\n\nYeast respiration slows as the dough cools, so less carbon dioxide forms.",
                &["r1"],
            )
        } else {
            (
                "### Gas production in a cold kitchen\n\nBelow about twenty degrees the rise can take twice as long.",
                &[],
            )
        };
        reply(deep_dive_reply(text, cited))
    }));

    let first = deepen_section(&seeded.db, &model, web(), &request(&seeded, 0, None)).await?;
    assert_eq!(first.deep_dive.source_ids, seeded.source_ids);

    let refined = deepen_section(
        &seeded.db,
        &model,
        web(),
        &request(&seeded, 0, Some("a cold kitchen")),
    )
    .await?;

    assert_eq!(
        refined.deep_dive.source_ids, seeded.source_ids,
        "the refinement still rests on what the first deep dive cited"
    );
    assert_eq!(
        seeded.lesson().await?.deep_dives[0].deep_dive.source_ids,
        seeded.source_ids
    );
    Ok(())
}

/// Section `index` of the seeded lesson now reads `title` and `body`, as an edit, or the undoing
/// of one, stores it.
async fn rewrite(seeded: &Seeded, index: usize, title: &str, body: &str) -> Result<()> {
    let mut tx = seeded.db.begin_write().await?;
    crate::lessons::claim_reviews::repository::blocks::write_section(
        &mut tx,
        &seeded.lesson_id,
        index,
        title,
        body,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[tokio::test]
async fn editing_a_deepened_section_hides_its_deep_dive_and_leaves_the_others_and_their_sources(
) -> Result<()> {
    use crate::lessons::ready_lesson::deepening::section_sha256;
    use crate::repository::NewDeepDive;

    let seeded = seed(
        "Fermentation and shaping",
        &[(
            "Bakery handbook",
            "Yeast converts sugars into carbon dioxide and alcohol during bulk fermentation.",
        )],
        |_| {
            vec![
                block(
                    LearningBlockKind::Explanation,
                    "Fermentation",
                    "Yeast turns sugar into carbon dioxide and alcohol, leavening the dough.",
                    &[],
                ),
                block(
                    LearningBlockKind::Explanation,
                    "Shaping",
                    "Tension on the outer skin helps the loaf hold its shape in the oven.",
                    &[],
                ),
            ]
        },
    )
    .await?;
    let source_id = seeded.source_ids[0].clone();
    let ready = seeded.ready().await?;
    let sec0 = ready.section(0)?.block.clone();
    let sec1 = ready.section(1)?.block.clone();
    seeded
        .repo()
        .save_block_deep_dive(&NewDeepDive {
            program_id: &seeded.program_id,
            lesson_id: &seeded.lesson_id,
            section_index: 0,
            section_sha256: &section_sha256(&sec0.title, &sec0.body),
            content: "### Gas production\n\nYeast respiration slows as the dough cools.",
            source_ids: std::slice::from_ref(&source_id),
        })
        .await?;
    seeded
        .repo()
        .save_block_deep_dive(&NewDeepDive {
            program_id: &seeded.program_id,
            lesson_id: &seeded.lesson_id,
            section_index: 1,
            section_sha256: &section_sha256(&sec1.title, &sec1.body),
            content: "### Surface tension\n\nStretching the gluten sheath traps upward spring.",
            source_ids: &[],
        })
        .await?;

    let sources = LearningSourceLibraryRepository::new(seeded.db.clone());
    let before = sources
        .get_version(&GetLearningSourceVersionRequestDto {
            program_id: seeded.program_id.clone(),
            source_id: source_id.clone(),
            version_id: source_id.clone(),
        })
        .await?;
    assert_eq!(before.usage.len(), 1);
    assert_eq!(before.usage[0].reference_kind, "deep_dive");

    // Edit section 0: its deep dive no longer matches the section, while
    // section 1's still does.
    rewrite(
        &seeded,
        0,
        &sec0.title,
        "Yeast turns sugar into carbon dioxide.",
    )
    .await?;

    let mut read = seeded.db.begin_read().await?;
    let remaining: Vec<i64> = sqlx::query_scalar(
        "SELECT ordinal FROM learning_block_deep_dives WHERE lesson_id=? ORDER BY ordinal",
    )
    .bind(&seeded.lesson_id)
    .fetch_all(&mut *read)
    .await?;
    read.commit().await?;
    assert_eq!(
        remaining,
        vec![0, 1],
        "a deep dive stays stored after its section changes: an undo reads it again"
    );

    let after = sources
        .get_version(&GetLearningSourceVersionRequestDto {
            program_id: seeded.program_id.clone(),
            source_id: source_id.clone(),
            version_id: source_id.clone(),
        })
        .await?;
    assert_eq!(
        after.usage.len(),
        1,
        "the stored deep dive still cites its source: {:?}",
        after.usage
    );
    assert_eq!(after.usage[0].reference_kind, "deep_dive");

    let lesson = seeded.lesson().await?;
    assert_eq!(lesson.deep_dives.len(), 1);
    assert_eq!(lesson.deep_dives[0].section_index, 1);
    Ok(())
}
