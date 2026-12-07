#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::concerns::{CheckConcern, IssueConcern};
use super::tests::{defect, issue, items, passage, reviewer, run};
use super::*;
use lattice_core::application::services::model_contract::shape::Vocabulary;

fn concerned(at: &str, concerns: &[&str]) -> Value {
    let concerns: Vec<Value> = concerns.iter().map(|c| json!({"concern":c})).collect();
    json!({"kind":"sectionDefect","passageId":at,"finding":"The section fails.","concerns":concerns,"continues":"none"})
}

fn kinds() -> Value {
    json!({"blocks":[
        {"kind":"explanation","body":"A plain idea is stated here."},
        {"kind":"worked_example","body":"Adding two and three gives five."}
    ]})
}

async fn lesson(answer: impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static) -> Judged {
    let model = reviewer::<Concerns>(move |task, _| items(answer(task)));
    review(
        &model,
        "Review instructional quality.",
        json!({}),
        &kinds(),
        Scope::default(),
        Remit::Lesson,
    )
    .await
    .unwrap()
}

#[test]
fn the_issue_vocabulary_is_the_concerns_no_section_holds() {
    let words: Vec<LessonConcern> = IssueConcern::WORDS.iter().map(|(_, c)| c.0).collect();
    let expected: Vec<LessonConcern> = LessonConcern::ALL
        .into_iter()
        .filter(|concern| {
            !LearningBlockKind::ALL.iter().any(|k| concern.applies_to(k))
                || LearningBlockKind::ALL.iter().all(|k| concern.applies_to(k))
        })
        .collect();
    assert_eq!(words, expected);
    assert!(IssueConcern::WORDS
        .iter()
        .all(|(word, c)| *word == c.0.id()));
}

#[test]
fn the_check_vocabulary_is_the_concerns_some_section_kind_takes() {
    let words: Vec<LessonConcern> = CheckConcern::WORDS.iter().map(|(_, c)| c.0).collect();
    let expected: Vec<LessonConcern> = LessonConcern::ALL
        .into_iter()
        .filter(|concern| LearningBlockKind::ALL.iter().any(|k| concern.applies_to(k)))
        .collect();
    assert_eq!(words, expected);
    assert!(CheckConcern::WORDS
        .iter()
        .all(|(word, c)| *word == c.0.id()));
}

#[tokio::test]
async fn a_lesson_section_defect_keeps_only_a_concern_its_kind_takes() {
    let judged = lesson(|task| {
        vec![
            concerned(&passage(task, 0, 0), &["worked_example"]),
            concerned(&passage(task, 1, 0), &["worked_example"]),
        ]
    })
    .await;
    assert_eq!(judged.reported.len(), 1);
    assert_eq!(judged.reported[0].site, Some(FindingSite::Section(1)));
}

#[tokio::test]
async fn explanation_depth_is_accepted_on_explanations_and_worked_examples_only() {
    let model = reviewer::<Concerns>(|task, _| {
        items(vec![
            concerned(&passage(task, 0, 0), &["explanation_depth"]),
            concerned(&passage(task, 1, 0), &["explanation_depth"]),
            concerned(&passage(task, 2, 0), &["explanation_depth"]),
        ])
    });
    let candidate = json!({"blocks":[
        {"kind":"explanation","body":"Surface summary."},
        {"kind":"worked_example","body":"Steps skipped."},
        {"kind":"recap","body":"Key points."}
    ]});
    let judged = review(
        &model,
        "Review instructional quality.",
        json!({}),
        &candidate,
        Scope::default(),
        Remit::Lesson,
    )
    .await
    .unwrap();
    assert_eq!(judged.reported.len(), 2);
    assert_eq!(judged.reported[0].site, Some(FindingSite::Section(0)));
    assert_eq!(judged.reported[1].site, Some(FindingSite::Section(1)));
}

#[tokio::test]
async fn a_defect_that_names_only_depth_is_a_gap_and_one_that_names_more_is_a_flaw() {
    let judged = lesson(|task| {
        vec![
            concerned(&passage(task, 0, 0), &["explanation_depth"]),
            concerned(
                &passage(task, 1, 0),
                &["explanation_depth", "worked_example"],
            ),
        ]
    })
    .await;
    let found: Vec<(Option<FindingSite>, Shortcoming)> = judged
        .reported
        .iter()
        .map(|reported| (reported.site, reported.shortcoming))
        .collect();
    assert_eq!(
        found,
        [
            (Some(FindingSite::Section(0)), Shortcoming::Gap),
            (Some(FindingSite::Section(1)), Shortcoming::Flaw),
        ]
    );
}

#[tokio::test]
async fn a_concern_the_section_does_not_take_does_not_turn_a_gap_into_a_flaw() {
    let judged = lesson(|task| {
        vec![concerned(
            &passage(task, 0, 0),
            &["explanation_depth", "exercise"],
        )]
    })
    .await;
    assert_eq!(judged.reported.len(), 1);
    assert_eq!(judged.reported[0].shortcoming, Shortcoming::Gap);
}

#[test]
fn a_defect_is_a_gap_only_when_every_concern_it_names_asks_for_missing_teaching() {
    for concern in LessonConcern::ALL {
        let gap = concern == LessonConcern::ExplanationDepth;
        assert_eq!(
            shortcoming_of(&[concern]) == Shortcoming::Gap,
            gap,
            "{}",
            concern.id()
        );
        assert_eq!(concern.shortcoming().adds(), gap, "{}", concern.id());
    }
    assert_eq!(shortcoming_of(&[]), Shortcoming::Flaw);
}

#[tokio::test]
async fn an_open_review_names_no_concern_so_its_defects_are_flaws() {
    let model = reviewer::<Anything>(|task, _| {
        items(vec![defect(&passage(task, 0, 0), "The section fails.")])
    });
    let judged = run(&model, Scope::default(), Remit::Open).await.unwrap();
    assert_eq!(judged.reported.len(), 1);
    assert_eq!(judged.reported[0].shortcoming, Shortcoming::Flaw);
}

#[tokio::test]
async fn a_lesson_defect_that_names_no_concern_raises_no_finding() {
    let judged = lesson(|task| vec![concerned(&passage(task, 1, 0), &[])]).await;
    assert!(judged.reported.is_empty());
}

#[tokio::test]
async fn a_lesson_issue_is_read_with_the_concern_outside_every_section() {
    let judged = lesson(|_| {
        let mut promised = issue("The lesson promises that its tutor runs the learner's code.");
        promised["concern"] = json!("promise");
        vec![promised]
    })
    .await;
    assert_eq!(judged.reported.len(), 1);
    assert_eq!(judged.reported[0].site, None);
}

#[tokio::test]
async fn an_open_review_form_has_no_concern_field() {
    let model = reviewer::<Anything>(|_, _| items(vec![]));
    run(&model, Scope::default(), Remit::Open).await.unwrap();
    let sent = model.sent();
    let schema = sent
        .iter()
        .find_map(|s| {
            s.request
                .schema()
                .map(|schema| schema.as_json().to_string())
        })
        .unwrap();
    assert!(!schema.contains("concern"));
}

#[test]
fn the_reviewers_instructions_describe_depth_without_a_subject() {
    for concern in LessonConcern::ALL {
        crate::tests::assert_subject_neutral(concern.asks());
    }
    crate::tests::assert_subject_neutral(REVIEW_DRAFT_BRIEF);
}

#[test]
fn the_depth_concern_is_asked_in_the_words_the_writer_is_told_depth_in() {
    assert!(LessonConcern::ExplanationDepth
        .asks()
        .contains(crate::lessons::generation::depth_layers!()));
}

#[test]
fn the_review_brief_names_depth_in_the_words_the_writer_is_told_it_in() {
    assert!(REVIEW_DRAFT_BRIEF.contains(crate::lessons::generation::depth_layers!()));
}
