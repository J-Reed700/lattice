//! A new tutor chat comes back as the conversation lists show it, bound to its
//! course and lesson, so the Tutor tab can show it before the lists are read again.
use super::made;
use crate::features::learning::repository::LearningRepository;
use crate::features::learning::tutor::CreateTutorChatRequestDto;
use crate::tests::common::setup_test_container;
use lattice_learning::dto::LearningProgramStatus;

#[tokio::test]
async fn a_tutor_chat_comes_back_bound_to_its_course_and_lesson_with_its_title_trimmed() {
    let container = setup_test_container().await.expect("the container opens");
    let mut program = lattice_learning::test_support::fixture();
    program.summary.title = "Reading the tides".into();
    program.summary.status = LearningProgramStatus::Active;
    LearningRepository::new(container.database().clone())
        .create(&program)
        .await
        .expect("the course saves");
    let lesson = program.modules[0].lessons[0].id.clone();

    let chat = made(
        CreateTutorChatRequestDto {
            program_id: program.summary.id.clone(),
            lesson_id: Some(lesson.clone()),
            title: "  Neap and spring tides · Nov 3  ".into(),
        },
        &container,
    )
    .await
    .expect("the chat is made");

    assert_eq!(
        chat.title, "Neap and spring tides · Nov 3",
        "the title is held to a new conversation's rule"
    );
    assert_eq!(
        chat.program_id.as_deref(),
        Some(program.summary.id.as_str())
    );
    assert_eq!(chat.lesson_id.as_deref(), Some(lesson.as_str()));
}
