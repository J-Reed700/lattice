//! A ready lesson: its sections, what it says of one that is not there or has no text, and which
//! of them can take a deep dive.

use super::deepening::deepenable;
use super::*;
use crate::dto::{LearningBlockKind, LearningSectionDeepDiveDto};
use crate::tests::fixture;

fn section(title: &str, verified: &str, dive: Option<&str>) -> ReadySection {
    ReadySection {
        block: LearningBlockDto::new(
            LearningBlockKind::Explanation,
            title.into(),
            "The raw text.".into(),
            vec![],
            vec![],
        ),
        verified: verified.into(),
        deep_dive: dive.map(|content| LearningDeepDiveDto {
            content: content.into(),
            source_ids: vec![],
        }),
    }
}

fn lesson(sections: Vec<ReadySection>) -> ReadyLesson {
    ReadyLesson {
        status: LearningProgramStatus::Active,
        preparation: LearningPreparation::Ready,
        goal: "Understand tides".into(),
        prior_knowledge: "None".into(),
        course_depth: None,
        module_title: "The sea".into(),
        title: "Why tides rise".into(),
        objective: "Explain tides".into(),
        sections,
    }
}

fn accepted_course() -> CourseHeading {
    CourseHeading {
        status: LearningProgramStatus::Active,
        goal: "Understand tides".into(),
        prior_knowledge: "None".into(),
        course_depth: None,
    }
}

/// A prepared lesson on tides whose sections are titled `titles`.
fn prepared_lesson(titles: &[&str]) -> LearningLessonDto {
    let mut lesson = fixture().modules.remove(0).lessons.remove(0);
    lesson.preparation = LearningPreparation::Ready;
    lesson.blocks = titles
        .iter()
        .map(|title| {
            LearningBlockDto::new(
                LearningBlockKind::Explanation,
                (*title).into(),
                "The raw text.".into(),
                vec![],
                vec![],
            )
        })
        .collect();
    lesson
}

#[test]
fn a_section_the_lesson_lacks_is_not_found() {
    let ready = lesson(vec![section("Springs", "Text.", None)]);
    assert!(ready.section(0).is_ok());
    for past_the_end in [1, 40, u32::MAX] {
        let refused = ready.section(past_the_end).unwrap_err();
        assert!(
            matches!(&refused, AppError::NotFound(message) if message == "Lesson section not found."),
            "{refused:?}"
        );
    }
}

#[test]
fn a_section_whose_verified_text_is_blank_has_no_text_to_read() {
    let ready = lesson(vec![
        section("Springs", "Spring tides come twice a month.", None),
        section("Neaps", "  \n ", None),
        section("Marks", "", None),
    ]);
    assert_eq!(
        ready.section(0).unwrap().verified_text(),
        Some("Spring tides come twice a month.")
    );
    assert_eq!(ready.section(1).unwrap().verified_text(), None);
    assert_eq!(ready.section(2).unwrap().verified_text(), None);
}

#[test]
fn each_section_is_read_with_its_own_deep_dive_and_verified_text() {
    let mut lesson = prepared_lesson(&["Springs", "Neaps"]);
    lesson.deep_dives = vec![LearningSectionDeepDiveDto {
        section_index: 1,
        deep_dive: LearningDeepDiveDto {
            content: "Why neaps are small.".into(),
            source_ids: vec![],
        },
    }];

    let ready = ReadyLesson::of(
        accepted_course(),
        "The sea".into(),
        lesson,
        vec!["Springs text.".into(), "Neaps text.".into()],
        "reading it",
    )
    .unwrap();

    assert!(ready.section(0).unwrap().deep_dive.is_none());
    assert_eq!(
        ready
            .section(1)
            .unwrap()
            .deep_dive
            .as_ref()
            .map(|dive| dive.content.as_str()),
        Some("Why neaps are small.")
    );
    assert_eq!(ready.section(1).unwrap().verified, "Neaps text.");
    assert_eq!(ready.module_title, "The sea");
}

#[test]
fn verified_text_that_does_not_cover_the_sections_is_refused_not_paired_by_position() {
    let refused = ReadyLesson::of(
        accepted_course(),
        "The sea".into(),
        prepared_lesson(&["Springs", "Neaps"]),
        vec!["Springs text.".into()],
        "reading it",
    )
    .unwrap_err();

    assert!(matches!(refused, AppError::Database(_)), "{refused:?}");
}

#[test]
fn a_lesson_is_not_ready_in_a_course_not_yet_accepted_or_before_it_is_prepared() {
    let draft = CourseHeading {
        status: LearningProgramStatus::Draft,
        ..accepted_course()
    };
    let unaccepted = ReadyLesson::of(
        draft,
        "The sea".into(),
        prepared_lesson(&["Springs"]),
        vec!["Springs text.".into()],
        "reading it",
    )
    .unwrap_err();
    assert!(
        unaccepted
            .to_string()
            .contains("Accept this course before reading it"),
        "{unaccepted}"
    );

    let mut outline = prepared_lesson(&[]);
    outline.preparation = LearningPreparation::Outline;
    let unprepared = ReadyLesson::of(
        accepted_course(),
        "The sea".into(),
        outline,
        vec![],
        "reading it",
    )
    .unwrap_err();
    assert!(
        unprepared
            .to_string()
            .contains("Prepare the lesson before reading it"),
        "{unprepared}"
    );
}

#[test]
fn only_an_explaining_section_of_a_ready_lesson_in_an_accepted_course_takes_a_deep_dive() {
    let mut recap = section("Takeaways", "- Two pulls.", None);
    recap.block.kind = LearningBlockKind::Recap;
    let ready = lesson(vec![section("Springs", "Text.", None), recap]);
    let (explaining, text) = ready.deepenable_section(0).unwrap();
    assert_eq!(explaining.block.title, "Springs");
    assert_eq!(text, "Text.");
    let not_explaining = ready.deepenable_section(1).unwrap_err();
    assert!(
        matches!(&not_explaining, AppError::InvalidInput(message) if message.contains("explains an idea")),
        "{not_explaining:?}"
    );
    assert!(matches!(
        ready.deepenable_section(2),
        Err(AppError::NotFound(_))
    ));

    let mut unaccepted = ready.clone();
    unaccepted.status = LearningProgramStatus::Draft;
    let refused = unaccepted.deepenable_section(0).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("Accept this course before deepening"),
        "{refused}"
    );
}

#[test]
fn an_explaining_section_with_no_verified_text_takes_no_deep_dive() {
    let ready = lesson(vec![
        section("Springs", "Spring tides come twice a month.", None),
        section("Neaps", " \n ", None),
    ]);
    assert!(ready.deepenable_section(0).is_ok());
    let blank = ready.deepenable_section(1).unwrap_err();
    assert!(
        matches!(&blank, AppError::InvalidInput(message) if message.contains("no verified text")),
        "{blank:?}"
    );
}

#[test]
fn the_sections_listed_as_deepenable_are_exactly_those_a_deep_dive_is_accepted_for() {
    let mut recap = section("Takeaways", "- Two pulls.", None);
    recap.block.kind = LearningBlockKind::Recap;
    let sections = vec![
        section("Springs", "Spring tides come twice a month.", None),
        section("Neaps", "", None),
        recap,
        section("Marks", "The high-water mark shifts with the season.", None),
    ];
    let blocks: Vec<LearningBlockDto> = sections.iter().map(|s| s.block.clone()).collect();
    let verified: Vec<String> = sections.iter().map(|s| s.verified.clone()).collect();
    let mut ready = lesson(sections);

    for (status, preparation) in [
        (LearningProgramStatus::Active, LearningPreparation::Ready),
        (LearningProgramStatus::Draft, LearningPreparation::Ready),
        (LearningProgramStatus::Active, LearningPreparation::Outline),
    ] {
        ready.status = status;
        ready.preparation = preparation;
        let accepted: Vec<u32> = (0..4)
            .filter(|index| ready.deepenable_section(*index).is_ok())
            .collect();
        assert_eq!(
            deepenable(status, preparation, &blocks, &verified).unwrap(),
            accepted,
            "{status:?} {preparation:?}"
        );
    }
    assert_eq!(
        deepenable(
            LearningProgramStatus::Active,
            LearningPreparation::Ready,
            &blocks,
            &verified
        )
        .unwrap(),
        [0, 3],
        "a blank section is not offered"
    );
}

#[tokio::test]
async fn a_lesson_is_read_only_from_a_course_that_has_it() -> Result<()> {
    let seeded = crate::lessons::depth_tests::bread().await?;
    let repo = seeded.repo();
    let elsewhere = repo
        .ready_lesson(
            &seeded.program_id,
            "a-lesson-of-another-course",
            "reading it",
        )
        .await
        .unwrap_err();
    assert!(matches!(elsewhere, AppError::NotFound(_)), "{elsewhere:?}");
    let no_course = repo
        .ready_lesson(
            "a-course-that-is-not-there",
            &seeded.lesson_id,
            "reading it",
        )
        .await
        .unwrap_err();
    assert!(matches!(no_course, AppError::NotFound(_)), "{no_course:?}");
    assert_eq!(seeded.ready().await?.sections().len(), 3);
    Ok(())
}
