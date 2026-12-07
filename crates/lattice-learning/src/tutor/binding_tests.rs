//! Making a tutor chat reads the course and writes the chat in one transaction:
//! no other writer gets in between, and a refused chat leaves no conversation.
//! A conversation's role in its course is derived from what is stored.
use super::binding::{create_tutor_chat, CourseBinding, CourseRole, CreateTutorChatRequestDto};
use super::course_turn::CourseTurn;
use super::repository::conversation_course;
use crate::dto::{CreateLearningTangentRequestDto, LearningProgramDto, LearningProgramStatus};
use crate::repository::LearningRepository;
use crate::test_support::file_options;
use crate::tests::fixture;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::shared::error::AppError;
use lattice_core::shared::persistence::Database;
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::SqlitePool;
use std::sync::Arc;
use std::time::Duration;

const HELD: Duration = Duration::from_millis(300);

/// A course on reading the tides, laid out as the fixture lays out any course.
fn tides() -> LearningProgramDto {
    let mut program = fixture();
    program.summary.title = "Reading the tides".into();
    program.summary.goal = "Predict high water at a harbour".into();
    program
}

/// A tutor chat of `program`, opened from `lesson_id` when one is named.
fn tutor_chat(
    program: &LearningProgramDto,
    lesson_id: Option<String>,
) -> CreateTutorChatRequestDto {
    CreateTutorChatRequestDto {
        program_id: program.summary.id.clone(),
        lesson_id,
        title: "Neap and spring tides · Nov 3".into(),
    }
}

/// How many conversations are stored.
async fn conversations(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM conversations")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn making_a_tutor_chat_decides_on_the_course_as_the_other_writer_left_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    lattice_core::shared::testing::sqlite::write_migrated(&path)
        .await
        .unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(file_options(path))
        .await
        .unwrap();
    let db = Database::new(pool.clone());
    let mut program = tides();
    program.summary.status = LearningProgramStatus::Active;
    LearningRepository::new(db.clone())
        .create(&program)
        .await
        .unwrap();
    let before = conversations(&pool).await;

    let mut writer = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("UPDATE learning_programs SET status='draft' WHERE id=?")
        .bind(&program.summary.id)
        .execute(&mut *writer)
        .await
        .unwrap();
    let other = tokio::spawn(async move {
        tokio::time::sleep(HELD).await;
        writer.commit().await.unwrap();
    });
    let made = create_tutor_chat(&db, &tutor_chat(&program, None)).await;
    other.await.unwrap();

    assert!(
        matches!(made, Err(AppError::InvalidInput(_))),
        "the course was taken back to a draft before the chat was made: {made:?}"
    );
    assert_eq!(
        conversations(&pool).await,
        before,
        "a refused tutor chat leaves no conversation behind"
    );
}

/// An accepted course with a tutor chat opened from its first lesson and a
/// tangent started from its second.
struct Chats {
    pool: SqlitePool,
    db: Database,
    program: LearningProgramDto,
    tutor: String,
    tangent: String,
}

impl Chats {
    fn lesson(&self, index: usize) -> String {
        self.program.modules[0].lessons[index].id.clone()
    }

    async fn course_of(&self, conversation: &str) -> Option<CourseBinding> {
        conversation_course(&self.db, conversation)
            .await
            .expect("the binding reads")
    }
}

async fn chats() -> Chats {
    let pool = crate::tests::pool().await.unwrap();
    let db = Database::new(pool.clone());
    let mut program = tides();
    program.summary.status = LearningProgramStatus::Active;
    let repository = LearningRepository::new(db.clone());
    repository.create(&program).await.unwrap();
    let first_lesson = program.modules[0].lessons[0].id.clone();
    let tutor = create_tutor_chat(&db, &tutor_chat(&program, Some(first_lesson)))
        .await
        .unwrap();
    let tangent = repository
        .create_tangent(&CreateLearningTangentRequestDto {
            program_id: program.summary.id.clone(),
            module_id: program.modules[0].id.clone(),
            lesson_id: program.modules[0].lessons[1].id.clone(),
            section_index: None,
            section_title: None,
            selected_text: "What decides the pace of a tide?".into(),
        })
        .await
        .unwrap()
        .conversation_id;
    Chats {
        pool,
        db,
        program,
        tutor,
        tangent,
    }
}

#[tokio::test]
async fn a_conversation_is_a_tutor_chat_a_course_tangent_or_neither() {
    let chats = chats().await;
    sqlx::query("INSERT INTO conversations (id,title) VALUES ('plain','Plain')")
        .execute(&chats.pool)
        .await
        .unwrap();
    let program_id = chats.program.summary.id.clone();

    assert_eq!(chats.course_of("plain").await, None);
    assert_eq!(chats.course_of("nobody").await, None);
    assert_eq!(
        chats.course_of(&chats.tutor).await,
        Some(CourseBinding {
            program_id: program_id.clone(),
            lesson_id: Some(chats.lesson(0)),
            role: CourseRole::Tutor,
        })
    );
    assert_eq!(
        chats.course_of(&chats.tangent).await,
        Some(CourseBinding {
            program_id,
            lesson_id: Some(chats.lesson(1)),
            role: CourseRole::Tangent,
        })
    );
}

/// A course's tangent is bound by its row; the conversation's own columns do
/// not change that.
#[tokio::test]
async fn a_tangents_row_wins_over_the_conversations_own_binding() {
    let chats = chats().await;
    let other = fixture();
    LearningRepository::new(chats.db.clone())
        .create(&other)
        .await
        .unwrap();
    sqlx::query("UPDATE conversations SET program_id=?, lesson_id=? WHERE id=?")
        .bind(&other.summary.id)
        .bind(&other.modules[0].lessons[0].id)
        .bind(&chats.tangent)
        .execute(&chats.pool)
        .await
        .unwrap();

    assert_eq!(
        chats.course_of(&chats.tangent).await,
        Some(CourseBinding {
            program_id: chats.program.summary.id.clone(),
            lesson_id: Some(chats.lesson(1)),
            role: CourseRole::Tangent,
        })
    );
}

/// A side thread branched from a tutor chat's message keeps the chat's course
/// and lesson, as the conversation feature copies them, and is listed with the
/// chat rather than in the Tutor tab. It runs as a side chat of the course until
/// it is promoted to a chat of its own.
#[tokio::test]
async fn a_side_thread_of_a_tutor_chat_is_a_tangent_of_the_course_until_it_is_promoted() {
    let chats = chats().await;
    sqlx::query(
        "INSERT INTO conversations \
             (id, title, program_id, lesson_id, tangent_parent_id, tangent_selection, \
              tangent_context_message_count) \
         SELECT 'side', 'the moon', program_id, lesson_id, id, 'the moon', 2 \
         FROM conversations WHERE id = ?",
    )
    .bind(&chats.tutor)
    .execute(&chats.pool)
    .await
    .unwrap();
    let bound_as = |role| {
        Some(CourseBinding {
            program_id: chats.program.summary.id.clone(),
            lesson_id: Some(chats.lesson(0)),
            role,
        })
    };

    assert_eq!(
        chats.course_of("side").await,
        bound_as(CourseRole::Tangent),
        "a side thread of a tutor chat is a side chat of the course"
    );

    sqlx::query("UPDATE conversations SET tangent_parent_id = NULL WHERE id = 'side'")
        .execute(&chats.pool)
        .await
        .unwrap();

    assert_eq!(
        chats.course_of("side").await,
        bound_as(CourseRole::Tutor),
        "a promoted side thread is a tutor chat of the course"
    );
}

#[tokio::test]
async fn a_course_tangent_does_not_bind_its_conversation_to_the_course() {
    let chats = chats().await;

    let bound: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT program_id, lesson_id FROM conversations WHERE id=?")
            .bind(&chats.tangent)
            .fetch_one(&chats.pool)
            .await
            .unwrap();

    assert_eq!(bound, (None, None));
}

#[tokio::test]
async fn deleting_a_course_leaves_its_tangents_as_ordinary_chats() {
    let chats = chats().await;

    LearningRepository::new(chats.db.clone())
        .delete(&chats.program.summary.id)
        .await
        .unwrap();

    assert_eq!(chats.course_of(&chats.tangent).await, None);
}

#[tokio::test]
async fn a_binding_that_cannot_be_read_fails_the_turn_instead_of_making_it_a_plain_chat() {
    let chats = chats().await;
    chats.pool.close().await;

    let turn = CourseTurn::resolve(
        &chats.db,
        None,
        &chats.tutor,
        Arc::new(|| {}),
        Arc::new(TurnNames::unstored()),
    )
    .await;

    assert!(turn.is_err(), "an unreadable binding gave {turn:?}");
}

#[tokio::test]
async fn a_tutor_chat_is_made_bound_to_its_course_and_the_lesson_it_was_opened_from() {
    let chats = chats().await;

    let course_wide = create_tutor_chat(&chats.db, &tutor_chat(&chats.program, None))
        .await
        .unwrap();

    let bound_to = |lesson_id| {
        Some(CourseBinding {
            program_id: chats.program.summary.id.clone(),
            lesson_id,
            role: CourseRole::Tutor,
        })
    };
    assert_eq!(
        chats.course_of(&chats.tutor).await,
        bound_to(Some(chats.lesson(0)))
    );
    assert_eq!(chats.course_of(&course_wide).await, bound_to(None));
    let title: String = sqlx::query_scalar("SELECT title FROM conversations WHERE id=?")
        .bind(&course_wide)
        .fetch_one(&chats.pool)
        .await
        .unwrap();
    assert_eq!(title, "Neap and spring tides · Nov 3");
}

#[tokio::test]
async fn a_tutor_chat_on_a_course_not_accepted_is_refused_and_leaves_no_conversation() {
    let chats = chats().await;
    let draft = tides();
    LearningRepository::new(chats.db.clone())
        .create(&draft)
        .await
        .unwrap();
    let before = conversations(&chats.pool).await;

    let request = tutor_chat(&draft, None);
    let made = create_tutor_chat(&chats.db, &request).await;

    assert!(matches!(made, Err(AppError::InvalidInput(_))), "{made:?}");
    assert_eq!(
        conversations(&chats.pool).await,
        before,
        "a refused tutor chat leaves no conversation behind"
    );
}

#[tokio::test]
async fn a_tutor_chat_on_a_lesson_of_another_course_is_refused_and_leaves_no_conversation() {
    let chats = chats().await;
    let other = tides();
    LearningRepository::new(chats.db.clone())
        .create(&other)
        .await
        .unwrap();
    let before = conversations(&chats.pool).await;
    let foreign_lesson = other.modules[0].lessons[0].id.clone();

    let request = tutor_chat(&chats.program, Some(foreign_lesson));
    let made = create_tutor_chat(&chats.db, &request).await;

    assert!(matches!(made, Err(AppError::NotFound(_))), "{made:?}");
    assert_eq!(
        conversations(&chats.pool).await,
        before,
        "a refused tutor chat leaves no conversation behind"
    );
}

#[tokio::test]
async fn a_tutor_chat_with_a_blank_title_is_refused_as_any_conversation_is() {
    let chats = chats().await;
    let before = conversations(&chats.pool).await;

    let made = create_tutor_chat(
        &chats.db,
        &CreateTutorChatRequestDto {
            title: "  ".into(),
            ..tutor_chat(&chats.program, None)
        },
    )
    .await;

    assert!(
        matches!(&made, Err(AppError::InvalidInput(reason)) if reason.contains("title")),
        "a blank title is refused by the conversation's own rule: {made:?}"
    );
    assert_eq!(conversations(&chats.pool).await, before);
}
