//! What the tutor reads in the database, and the tutor chats it writes.

use super::binding::{CourseBinding, CourseRole};
use super::cards::DueCard;
use futures::stream::BoxStream;
use futures::{StreamExt, TryStreamExt};
use lattice_core::domain::conversation::Conversation;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};
use sqlx::{Row, SqliteConnection};

pub(super) async fn lesson_in_program(
    conn: &mut SqliteConnection,
    lesson_id: &str,
    program_id: &str,
) -> Result<bool> {
    let owned: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM learning_lessons WHERE id=? AND program_id=?")
            .bind(lesson_id)
            .bind(program_id)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(owned.is_some())
}

/// Writes a new conversation as a tutor chat of a course, and of one of its
/// lessons when it has one. Needs the caller's write transaction, the one that
/// checked the course and the lesson. Learning writes the row itself, as a
/// course's tangent does (`crate::repository::tangents`); the columns and their
/// values are those the conversation feature writes for a new chat, taken from
/// the conversation as the domain makes it. A tutor chat has no system prompt:
/// its course turn supplies the instructions.
pub(super) async fn insert_tutor_chat(
    tx: &mut WriteTx,
    chat: &Conversation,
    program_id: &str,
    lesson_id: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO conversations \
             (id, title, created_at, updated_at, message_count, total_tokens, \
              program_id, lesson_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(chat.id.as_str())
    .bind(&chat.title)
    .bind(chat.created_at.to_rfc3339())
    .bind(chat.updated_at.to_rfc3339())
    .bind(chat.message_count)
    .bind(chat.total_tokens)
    .bind(program_id)
    .bind(lesson_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The stored facts a conversation's course is derived from: whether it is a
/// side chat, and the course and lesson its tangent registration or its own
/// columns name.
#[derive(sqlx::FromRow)]
struct CourseRow {
    is_tangent: bool,
    program_id: Option<String>,
    lesson_id: Option<String>,
}

/// The course a conversation is bound to and its role there, as the stored
/// facts give them. The one place that decides which of the two a conversation
/// is: a course's tangent is bound by its `learning_tangents` row alone, and
/// that row wins over the conversation's own `program_id` and `lesson_id`. A
/// side thread branched from a message of a tutor chat keeps the chat's
/// `program_id` and `lesson_id` and is a tangent too, as it is listed with the
/// chat it was branched from and not in the course's Tutor tab. Any other
/// conversation is a tutor chat when it has a `program_id`.
pub(super) async fn course_on(
    conn: &mut SqliteConnection,
    conversation_id: &str,
) -> Result<Option<CourseBinding>> {
    let row = sqlx::query_as::<_, CourseRow>(
        "SELECT (lt.conversation_id IS NOT NULL OR c.tangent_parent_id IS NOT NULL) AS is_tangent, \
                COALESCE(lt.program_id, c.program_id) AS program_id, \
                COALESCE(lt.lesson_id, c.lesson_id) AS lesson_id \
         FROM conversations c \
         LEFT JOIN learning_tangents lt ON lt.conversation_id = c.id \
         WHERE c.id=?",
    )
    .bind(conversation_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.and_then(|row| {
        let role = if row.is_tangent {
            CourseRole::Tangent
        } else {
            CourseRole::Tutor
        };
        row.program_id.map(|program_id| CourseBinding {
            program_id,
            lesson_id: row.lesson_id,
            role,
        })
    }))
}

pub(super) async fn conversation_course(
    database: &Database,
    conversation_id: &str,
) -> Result<Option<CourseBinding>> {
    let mut read = database.begin_read().await?;
    let binding = course_on(&mut read, conversation_id).await?;
    read.commit().await?;
    Ok(binding)
}

/// The completed tutor replies of a chat, newest first.
pub(super) fn assistant_replies<'a>(
    conn: &'a mut SqliteConnection,
    conversation_id: &'a str,
) -> BoxStream<'a, Result<String>> {
    sqlx::query_scalar::<_, String>(
        "SELECT content FROM conversation_messages WHERE conversation_id=? AND role='assistant' AND status='completed' ORDER BY sequence DESC",
    )
    .bind(conversation_id)
    .fetch(conn)
    .map_err(AppError::from)
    .boxed()
}

pub(super) async fn due_count(database: &Database, program_id: &str, at: i64) -> Result<i64> {
    let mut read = database.begin_read().await?;
    let due = sqlx::query_scalar(
        "SELECT count(*) FROM study_cards c JOIN learning_memory m ON m.deck_id=c.deck_id WHERE m.program_id=? AND c.suspended=0 AND c.due_at<=?",
    )
    .bind(program_id)
    .bind(at)
    .fetch_one(&mut *read)
    .await?;
    read.commit().await?;
    Ok(due)
}

/// The deck's cards due at `at`, soonest first.
pub(super) async fn due_cards(
    database: &Database,
    program_id: &str,
    at: i64,
) -> Result<Vec<DueCard>> {
    let mut read = database.begin_read().await?;
    let rows = sqlx::query(
        "SELECT c.id,c.question,c.options_json,COALESCE(l.module_id,c.topic) group_key FROM study_cards c JOIN learning_memory m ON m.deck_id=c.deck_id LEFT JOIN learning_card_origins o ON o.card_id=c.id AND o.program_id=m.program_id LEFT JOIN learning_lessons l ON l.id=o.lesson_id WHERE m.program_id=? AND c.suspended=0 AND c.due_at<=? ORDER BY c.due_at,c.id",
    )
    .bind(program_id)
    .bind(at)
    .fetch_all(&mut *read)
    .await?;
    read.commit().await?;
    rows.iter()
        .map(|row| {
            Ok(DueCard {
                id: row.get("id"),
                front: row.get("question"),
                options: serde_json::from_str(row.get("options_json")).map_err(|error| {
                    AppError::InvalidState(format!("Invalid recall options: {error}"))
                })?,
                group: row.get("group_key"),
            })
        })
        .collect()
}

/// A card of the course's deck, as a rating reads it.
pub(super) struct CardToRate {
    pub due_at: i64,
    pub review_count: i64,
    pub format: String,
    pub question: String,
    pub options: Vec<String>,
    pub suspended: bool,
}

pub(super) async fn card_to_rate(
    database: &Database,
    program_id: &str,
    card_id: &str,
) -> Result<Option<CardToRate>> {
    let mut read = database.begin_read().await?;
    let row = sqlx::query(
        "SELECT c.due_at,c.review_count,c.format,c.question,c.options_json,c.suspended FROM study_cards c JOIN learning_memory m ON m.deck_id=c.deck_id WHERE c.id=? AND m.program_id=?",
    )
    .bind(card_id)
    .bind(program_id)
    .fetch_optional(&mut *read)
    .await?;
    read.commit().await?;
    row.map(|row| {
        Ok(CardToRate {
            due_at: row.get("due_at"),
            review_count: row.get("review_count"),
            format: row.get("format"),
            question: row.get("question"),
            options: serde_json::from_str(row.get("options_json")).map_err(|error| {
                AppError::InvalidState(format!("Invalid recall options: {error}"))
            })?,
            suspended: row.get::<i64, _>("suspended") != 0,
        })
    })
    .transpose()
}

pub(super) async fn card_due_at(database: &Database, card_id: &str) -> Result<i64> {
    let mut read = database.begin_read().await?;
    let due_at = sqlx::query_scalar("SELECT due_at FROM study_cards WHERE id=?")
        .bind(card_id)
        .fetch_one(&mut *read)
        .await?;
    read.commit().await?;
    Ok(due_at)
}

/// A source version's title and saved text.
pub(super) async fn source_text(
    database: &Database,
    program_id: &str,
    version_id: &str,
) -> Result<Option<(String, String)>> {
    let mut read = database.begin_read().await?;
    let row = sqlx::query(
        "SELECT title, full_text FROM learning_source_versions WHERE program_id=? AND id=?",
    )
    .bind(program_id)
    .bind(version_id)
    .fetch_optional(&mut *read)
    .await?;
    read.commit().await?;
    Ok(row.map(|row| (row.get("title"), row.get("full_text"))))
}

/// Records that the tutor asked `card_id` at the review count it had.
pub(super) async fn record_asking(
    database: &Database,
    conversation_id: &str,
    card_id: &str,
    review_count: i64,
    at: i64,
) -> Result<()> {
    let mut tx = database.begin_write().await?;
    sqlx::query(
        "INSERT OR IGNORE INTO tutor_card_askings(conversation_id, card_id, review_count, asked_at) VALUES(?,?,?,?)",
    )
    .bind(conversation_id)
    .bind(card_id)
    .bind(review_count)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(AppError::from)
}

/// Whether the tutor asked `card_id` in this chat since the card's last review.
pub(super) async fn was_asked(
    database: &Database,
    conversation_id: &str,
    card_id: &str,
    review_count: i64,
) -> Result<bool> {
    let mut read = database.begin_read().await?;
    let asked: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM tutor_card_askings WHERE conversation_id=? AND card_id=? AND review_count=?",
    )
    .bind(conversation_id)
    .bind(card_id)
    .bind(review_count)
    .fetch_optional(&mut *read)
    .await?;
    read.commit().await?;
    Ok(asked.is_some())
}
