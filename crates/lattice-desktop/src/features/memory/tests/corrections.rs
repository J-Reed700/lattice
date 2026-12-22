//! Where a correction made on the Memory page is kept, and who can read it.
use super::*;

/// A memory learned from `text`, a message of its own in `chat`.
async fn learn(pool: &SqlitePool, id: &str, chat: &str, kind: &str, text: &str) {
    insert_chat_memory(pool, id, chat, kind).await;
    let message = format!("said_{id}");
    sqlx::query(
        "INSERT INTO conversation_messages \
            (id, conversation_id, role, content, tokens, status, sequence, content_digest, created_at) \
         SELECT ?, ?, 'user', ?, 1, 'completed', COALESCE(MAX(sequence), 0) + 1, ?, \
                '2026-12-01T00:00:00Z' \
         FROM conversation_messages WHERE conversation_id = ?",
    )
    .bind(&message)
    .bind(chat)
    .bind(text)
    .bind(&message)
    .bind(chat)
    .execute(pool)
    .await
    .unwrap();
    cite(pool, id, &message, 0, text.len()).await;
}

/// Rests a memory on some of the words of a message.
async fn cite(pool: &SqlitePool, id: &str, message: &str, start: usize, end: usize) {
    sqlx::query(
        "INSERT INTO conversation_memory_evidence \
            (item_id, ordinal, message_id, sequence, role, start_byte, end_byte, \
             content_digest, purpose) \
         SELECT ?, 0, id, sequence, role, ?, ?, content_digest, 'assertion' \
         FROM conversation_messages WHERE id = ?",
    )
    .bind(id)
    .bind(start as i64)
    .bind(end as i64)
    .bind(message)
    .execute(pool)
    .await
    .unwrap();
}

async fn correct(db: &Database, id: &str, text: &str) -> String {
    let mut request = command("correct", id);
    request.text = Some(text.into());
    commands::memory_apply_command_impl(db, &NoopHubSpokeTrigger, request)
        .await
        .unwrap()
        .item_id
}

async fn count(pool: &SqlitePool, sql: &'static str, id: &str) -> i64 {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

const MESSAGES: &str = "SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ?";
const SUPPRESSED: &str =
    "SELECT COUNT(*) FROM conversation_memory_suppressions WHERE message_id = ?";

#[tokio::test]
async fn a_correction_adds_nothing_to_the_chat_and_outlives_its_messages() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    insert_chat(&pool, "chat", "sp_work").await;
    learn(&pool, "tea", "chat", "preference", "I like tea").await;

    let corrected = correct(&db, "tea", "Prefers coffee").await;

    assert_eq!(count(&pool, MESSAGES, "chat").await, 1);
    let saved = item(&db, &corrected).await;
    assert!(saved.is_system_ledger);
    assert_eq!(
        (saved.scope, saved.space_id),
        shared_with("space", Some("sp_work"))
    );
    assert_eq!(
        item(&db, "tea").await.superseded_by,
        Some(corrected.clone())
    );
    assert_eq!(
        count(&pool, SUPPRESSED, "said_tea").await,
        1,
        "the chat must not learn the old statement again"
    );

    sqlx::query("DELETE FROM conversation_messages WHERE conversation_id = 'chat'")
        .execute(&pool)
        .await
        .unwrap();
    let kept = item(&db, &corrected).await;
    assert_eq!(kept.state, "active");
    assert_eq!(kept.evidence.len(), 1);
}

#[tokio::test]
async fn a_correction_keeps_the_audience_of_what_it_corrects() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    insert_chat(&pool, "plain", "space_general").await;
    insert_chat(&pool, "folder", "space_general").await;
    insert_chat(&pool, "tutor", "space_general").await;
    let course = "0b0e4a43-6a40-4c7e-9a55-0c8f7a2f6f11";
    sqlx::query(
        "INSERT INTO learning_programs \
            (id, title, goal, status, revision, prior_knowledge, minutes_per_session, model_name, created_at) \
         VALUES (?, 'Course', 'Learn it', 'active', 1, '', 30, 'test', 1)",
    )
    .bind(course)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE conversations SET program_id = ? WHERE id = 'tutor'")
        .bind(course)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE conversations SET explorer_root = '/work/app' WHERE id = 'folder'")
        .execute(&pool)
        .await
        .unwrap();
    for (id, chat) in [
        ("everywhere", "plain"),
        ("shared", "plain"),
        ("in_folder", "folder"),
        ("in_course", "tutor"),
    ] {
        learn(&pool, id, chat, "preference", "I like tea").await;
    }
    set_scope(&db, "everywhere", "personal", None).await;
    set_scope(&db, "shared", "space", Some("sp_work")).await;

    for (id, kind, key) in [
        ("everywhere", "personal", None),
        ("shared", "space", Some("sp_work")),
        ("in_folder", "folder", Some("/work/app")),
        ("in_course", "course", Some(course)),
    ] {
        let corrected = correct(&db, id, "Prefers coffee").await;
        let scope: (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT scope_kind, scope_key FROM conversation_memory_attributes WHERE item_id = ?",
        )
        .bind(&corrected)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (scope.0.as_deref(), scope.1.as_deref()),
            (Some(kind), key),
            "{id}"
        );
        assert!(item(&db, &corrected).await.is_system_ledger, "{id}");
    }
}

#[tokio::test]
async fn a_memory_only_its_chat_can_read_is_corrected_in_that_chat() {
    let (db, pool) = setup().await;
    insert_chat(&pool, "chat", "space_general").await;
    learn(&pool, "decision", "chat", "decision", "Use Postgres").await;
    learn(&pool, "private", "chat", "preference", "I like tea").await;
    set_scope(&db, "private", "conversation", None).await;

    for id in ["decision", "private"] {
        let corrected = item(&db, &correct(&db, id, "Something else").await).await;
        assert_eq!(corrected.conversation_id, "chat", "{id}");
        assert_eq!(corrected.scope, "conversation", "{id}");
    }
}

#[tokio::test]
async fn correcting_a_memory_spares_the_words_another_one_rests_on() {
    let (db, pool) = setup().await;
    insert_chat(&pool, "chat", "space_general").await;
    let said = "I like tea and I live in Oslo";
    learn(&pool, "tea", "chat", "preference", said).await;
    insert_chat_memory(&pool, "home", "chat", "user_fact").await;
    cite(&pool, "home", "said_tea", 15, said.len()).await;

    correct(&db, "tea", "Prefers coffee").await;
    assert_eq!(count(&pool, SUPPRESSED, "said_tea").await, 0);

    correct(&db, "home", "Lives in Bergen").await;
    assert_eq!(count(&pool, SUPPRESSED, "said_tea").await, 1);
}
