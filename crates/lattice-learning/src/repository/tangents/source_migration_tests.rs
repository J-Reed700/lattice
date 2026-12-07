//! The migration that removes the course's documents and web pages creating a
//! tangent linked to it, over a database from before it: a course tangent and
//! its copies lose exactly those links, and the course's space loses exactly the
//! memberships creating it added that no chat of the space still needs.
use super::migration_harness::{database_before, exec, tides_course};
use sqlx::SqlitePool;

/// The migration under test.
const COURSE_TANGENT_SOURCES: i64 = 20_261_205_050_000;

/// When creating the tangent wrote its conversation and every row it linked.
const CREATED: &str = "2026-11-20T09:00:00.123456789+00:00";
/// When a copy of the tangent was made.
const COPIED: &str = "2026-11-21T10:00:00.234567891+00:00";
/// When one of the tangent's turns linked a page or cited a passage.
const LATER: &str = "2026-11-22T11:00:00.345678912+00:00";
/// When the learner put a document in the course's space.
const PLACED: &str = "2026-11-23T12:00:00.456789123+00:00";

const NEAP: &str = "https://tides.example/neap";
const SPRING: &str = "https://tides.example/spring";
const EBB: &str = "https://tides.example/ebb";
const ALMANAC: &str = "https://harbour.example/almanac";

/// A document of the course's library.
async fn course_document(pool: &SqlitePool, id: &str) {
    exec(pool, &format!("INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum) VALUES ('{id}', '/notes/{id}.pdf', '{id}.pdf', 1024, '2026-01-01T00:00:00Z', 'sum-{id}')")).await;
    exec(pool, &format!("INSERT INTO learning_source_library (id, program_id, kind, origin, requested_url, freshness_policy, active_version_id, pending_version_id, revision, created_at, updated_at) VALUES ('library-{id}', 'p1', 'document', '{id}', NULL, 'fixed', NULL, NULL, 0, 100, 100)")).await;
}

/// A web page of the course's sources.
async fn course_page(pool: &SqlitePool, url: &str) {
    sqlx::query("INSERT INTO learning_sources (id, program_id, title, url, excerpt, acquired_at) VALUES (?, 'p1', 'Tide notes', ?, 'How the tide turns', 100)")
        .bind(format!("version-{url}"))
        .bind(url)
        .execute(pool)
        .await
        .unwrap();
}

/// A chat of the course's space that is no course tangent.
async fn chat(pool: &SqlitePool, id: &str, created_at: &str) {
    sqlx::query("INSERT INTO conversations (id, title, space_id, created_at) VALUES (?, ?, 'space_learning_p1', ?)")
        .bind(id)
        .bind(id)
        .bind(created_at)
        .execute(pool)
        .await
        .unwrap();
}

/// A course tangent of the course's lesson.
async fn tangent(pool: &SqlitePool, id: &str, created_at: &str) {
    chat(pool, id, created_at).await;
    exec(
        pool,
        &format!("INSERT INTO learning_tangents (conversation_id, program_id, module_id, lesson_id, selected_text, created_at) VALUES ('{id}', 'p1', 'm1', 'l1', 'High water comes later each day.', 1000)"),
    )
    .await;
}

/// A web page linked to the conversation, not yet opened.
async fn linked_page(pool: &SqlitePool, conversation: &str, url: &str, added_at: &str) {
    sqlx::query("INSERT INTO conversation_web_sources (id, conversation_id, url, normalized_url, title, excerpt, added_at) VALUES (?, ?, ?, ?, 'Tide notes', 'How the tide turns', ?)")
        .bind(format!("{conversation}-{url}"))
        .bind(conversation)
        .bind(url)
        .bind(url.to_lowercase())
        .bind(added_at)
        .execute(pool)
        .await
        .unwrap();
}

/// A document linked to the conversation: whole, or by the passage it cited.
async fn linked_document(
    pool: &SqlitePool,
    conversation: &str,
    document: &str,
    chunk: Option<&str>,
    added_at: &str,
) {
    sqlx::query("INSERT INTO conversation_documents (conversation_id, document_id, chunk_id, added_at) VALUES (?, ?, ?, ?)")
        .bind(conversation)
        .bind(document)
        .bind(chunk)
        .bind(added_at)
        .execute(pool)
        .await
        .unwrap();
}

/// A membership of the document in the course's space.
async fn member(pool: &SqlitePool, document: &str, created_at: &str) {
    sqlx::query("INSERT INTO document_space_memberships (document_id, space_id, created_at) VALUES (?, 'space_learning_p1', ?)")
        .bind(document)
        .bind(created_at)
        .execute(pool)
        .await
        .unwrap();
}

async fn pages_of(pool: &SqlitePool, conversation: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT url FROM conversation_web_sources WHERE conversation_id = ? ORDER BY url",
    )
    .bind(conversation)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn documents_of(pool: &SqlitePool, conversation: &str) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT document_id, chunk_id FROM conversation_documents WHERE conversation_id = ? ORDER BY document_id, chunk_id",
    )
    .bind(conversation)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn members_of_the_course_space(pool: &SqlitePool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT document_id FROM document_space_memberships WHERE space_id = 'space_learning_p1' ORDER BY document_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_tangent_and_its_copy_lose_what_creating_it_linked_and_keep_what_their_turns_linked() {
    let (pool, migrator) = database_before(COURSE_TANGENT_SOURCES).await;
    tides_course(&pool).await;
    for document in ["tide-tables", "moon-phases", "harbour-chart"] {
        course_document(&pool, document).await;
    }
    for url in [NEAP, SPRING, EBB] {
        course_page(&pool, url).await;
    }
    tangent(&pool, "tangent", CREATED).await;
    // What creating the tangent linked.
    for url in [NEAP, SPRING, EBB] {
        linked_page(&pool, "tangent", url, CREATED).await;
    }
    for document in ["tide-tables", "moon-phases"] {
        linked_document(&pool, "tangent", document, None, CREATED).await;
        member(&pool, document, CREATED).await;
    }
    // What its turns did since: opened one of those pages, found another again,
    // read a page that is no course source, and cited a passage.
    exec(&pool, &format!("UPDATE conversation_web_sources SET content = 'Spring tides come at new and full moon.' WHERE url = '{SPRING}'")).await;
    exec(
        &pool,
        &format!("UPDATE conversation_web_sources SET added_at = '{LATER}' WHERE url = '{EBB}'"),
    )
    .await;
    linked_page(&pool, "tangent", ALMANAC, LATER).await;
    linked_document(
        &pool,
        "tangent",
        "moon-phases",
        Some("moon-phases-3"),
        LATER,
    )
    .await;
    // What the learner put in the course's space.
    member(&pool, "harbour-chart", PLACED).await;
    // A copy of the tangent, with the links it copied and their times.
    tangent(&pool, "copy", COPIED).await;
    linked_page(&pool, "copy", NEAP, CREATED).await;
    linked_document(&pool, "copy", "tide-tables", None, CREATED).await;

    migrator.run(&pool).await.unwrap();

    assert_eq!(
        pages_of(&pool, "tangent").await,
        vec![ALMANAC, EBB, SPRING],
        "a course tangent keeps only the pages its turns read"
    );
    assert_eq!(
        documents_of(&pool, "tangent").await,
        vec![("moon-phases".to_string(), Some("moon-phases-3".to_string()))],
        "a course tangent keeps only the passages its turns cited"
    );
    assert_eq!(pages_of(&pool, "copy").await, Vec::<String>::new());
    assert_eq!(
        documents_of(&pool, "copy").await,
        Vec::<(String, Option<String>)>::new()
    );
    assert_eq!(
        members_of_the_course_space(&pool).await,
        vec!["harbour-chart", "moon-phases"],
        "the course's space keeps the documents the learner put there and the ones its chats cite"
    );
}

#[tokio::test]
async fn a_chat_that_is_no_course_tangent_keeps_its_links_and_the_space_keeps_their_documents() {
    let (pool, migrator) = database_before(COURSE_TANGENT_SOURCES).await;
    tides_course(&pool).await;
    course_document(&pool, "tide-tables").await;
    course_page(&pool, NEAP).await;
    tangent(&pool, "tangent", CREATED).await;
    linked_page(&pool, "tangent", NEAP, CREATED).await;
    linked_document(&pool, "tangent", "tide-tables", None, CREATED).await;
    member(&pool, "tide-tables", CREATED).await;
    // A branch of the tangent that is no course tangent, with the links it
    // copied and their times.
    chat(&pool, "branch", COPIED).await;
    linked_page(&pool, "branch", NEAP, CREATED).await;
    linked_document(&pool, "branch", "tide-tables", None, CREATED).await;

    migrator.run(&pool).await.unwrap();

    assert_eq!(pages_of(&pool, "tangent").await, Vec::<String>::new());
    assert_eq!(
        documents_of(&pool, "tangent").await,
        Vec::<(String, Option<String>)>::new()
    );
    assert_eq!(
        pages_of(&pool, "branch").await,
        vec![NEAP],
        "only a course tangent's links are the migration's"
    );
    assert_eq!(
        documents_of(&pool, "branch").await,
        vec![("tide-tables".to_string(), None)]
    );
    assert_eq!(
        members_of_the_course_space(&pool).await,
        vec!["tide-tables"],
        "a document a chat of the space links stays a member of the space"
    );
}
