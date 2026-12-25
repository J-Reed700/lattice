use crate::features::conversation::repository::ConversationRepository;
use crate::features::conversation::tangent_dto::CreateTangentRequestDto;
use lattice_core::shared::persistence::Database;
use sqlx::SqlitePool;

use crate::features::conversation::repository::BranchRepository;

fn branching(pool: &SqlitePool) -> BranchRepository {
    BranchRepository::new(
        Database::new(pool.clone()),
        std::sync::Arc::new(lattice_core::application::ports::conversation_copies::NothingKept),
    )
}

async fn setup_schema(pool: &SqlitePool) {
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(pool)
        .await
        .unwrap();
}

async fn seed_documents(pool: &SqlitePool, ids: &[&str]) {
    for id in ids {
        sqlx::query(
            "INSERT OR IGNORE INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum) VALUES (?, ?, ?, 1, '2026-09-01T10:00:00Z', ?)",
        )
        .bind(id)
        .bind(format!("/fixtures/{id}.md"))
        .bind(format!("{id}.md"))
        .bind(format!("checksum-{id}"))
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn seed_thread(pool: &SqlitePool) -> String {
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) VALUES ('conv-1', 'Thread', 'space_general', '2026-09-01T10:00:00Z', '2026-09-01T10:00:00Z')",
    )
    .execute(pool)
    .await
    .unwrap();
    for (id, role, content, seq, tokens) in [
        ("m1", "user", "first question", 1_i64, 3_i64),
        ("m2", "assistant", "first answer", 2, 4),
        ("m3", "user", "second question", 3, 4),
        ("m4", "assistant", "second answer", 4, 4),
    ] {
        sqlx::query(
            "INSERT INTO conversation_messages (id, conversation_id, role, content, tokens, created_at, status, sequence) VALUES (?, 'conv-1', ?, ?, ?, '2026-09-01T10:00:00Z', 'completed', ?)",
        )
        .bind(id)
        .bind(role)
        .bind(content)
        .bind(tokens)
        .bind(seq)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "UPDATE conversations SET message_count = 4, total_tokens = 15 WHERE id = 'conv-1'",
    )
    .execute(pool)
    .await
    .unwrap();
    "conv-1".to_string()
}

fn request(conversation_id: &str, message_id: &str) -> CreateTangentRequestDto {
    CreateTangentRequestDto {
        conversation_id: conversation_id.into(),
        message_id: message_id.into(),
        selected_text: "first answer".into(),
    }
}

async fn create_test_pool() -> SqlitePool {
    lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .expect("migrated in-memory test db")
}

#[tokio::test]
async fn the_explorer_root_round_trips_through_the_conversation_projections() {
    use crate::features::conversation::space_dto::ListConversationsExplorerQueryDto;
    use crate::features::explorer::repository::{conversation_root, set_conversation_root};

    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let conversation = repo.create_conversation("Folder", None).await.unwrap();
    let id = conversation.id.to_string();

    set_conversation_root(&db, &id, Some("/Users/me/Code/project"))
        .await
        .unwrap();
    assert_eq!(
        conversation_root(&db, &id).await.unwrap().as_deref(),
        Some("/Users/me/Code/project")
    );
    let projected = repo.project_conversation(&conversation).await.unwrap();
    assert_eq!(
        projected.explorer_root.as_deref(),
        Some("/Users/me/Code/project")
    );
    let listed = repo
        .list_conversations_explorer(ListConversationsExplorerQueryDto {
            space_id: None,
            program_id: None,
            query: None,
            saved_only: None,
            bookmarked_only: None,
            pinned_only: None,
            has_message_bookmarks: None,
            include_archived: None,
            limit: None,
            offset: None,
        })
        .await
        .unwrap();
    assert_eq!(
        listed.conversations[0].explorer_root.as_deref(),
        Some("/Users/me/Code/project")
    );

    set_conversation_root(&db, &id, None).await.unwrap();
    assert_eq!(conversation_root(&db, &id).await.unwrap(), None);
    assert!(set_conversation_root(&db, "missing", Some("/x"))
        .await
        .is_err());
}

#[tokio::test]
async fn explorer_tangent_preserves_folder_prompt_and_sources() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    sqlx::query("UPDATE conversations SET explorer_root = '/project', system_prompt = 'Keep answers concise' WHERE id = ?").bind(&parent).execute(&pool).await.unwrap();
    seed_documents(&pool, &["source"]).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);
    repo.add_document_reference(&parent, "source", None, Some(0.9))
        .await
        .unwrap();
    let tangent = branches
        .create_tangent(request(&parent, "m2"))
        .await
        .unwrap();
    let detail = repo
        .find_by_id(&tangent.conversation_id)
        .await
        .unwrap()
        .unwrap();
    let projected = repo.project_conversation(&detail).await.unwrap();
    assert_eq!(projected.explorer_root.as_deref(), Some("/project"));
    assert_eq!(
        projected.tangent_parent_id.as_deref(),
        Some(parent.as_str())
    );
    assert_eq!(
        projected.system_prompt.as_deref(),
        Some("Keep answers concise")
    );
    assert_eq!(
        repo.get_document_references(&tangent.conversation_id)
            .await
            .unwrap()
            .len(),
        1
    );
    let counts = crate::features::explorer::repository::thread_counts(&db)
        .await
        .unwrap();
    assert_eq!(counts.get("/project"), Some(&1));
    assert_eq!(
        crate::features::explorer::repository::folder_threads(&db, "/project")
            .await
            .unwrap(),
        vec![parent.clone()]
    );
    let copied_id = branches
        .promote_tangent(&tangent.conversation_id)
        .await
        .unwrap();
    assert_ne!(copied_id, tangent.conversation_id);
    // Original tangent stays attached to parent while the copy joins folder threads.
    assert_eq!(repo.list_tangents(&parent).await.unwrap().len(), 1);
    assert_eq!(
        repo.get_document_references(&copied_id)
            .await
            .unwrap()
            .len(),
        1
    );
    let counts = crate::features::explorer::repository::thread_counts(&db)
        .await
        .unwrap();
    assert_eq!(counts.get("/project"), Some(&2));
}

/// A review's thread branches into threads of the same review, so a tangent
/// never surfaces among the folder's Explorer threads; and Explorer counts and
/// removes only the threads that are its own.
#[tokio::test]
async fn a_review_tangent_stays_a_thread_of_its_review() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    sqlx::query(
        "INSERT INTO git_reviews (id, root, title, comparison_json, created_at, updated_at)
         VALUES ('review', '/project', 'Review', '{}', 1, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE conversations SET explorer_root = '/project', review_id = 'review' WHERE id = ?",
    )
    .bind(&parent)
    .execute(&pool)
    .await
    .unwrap();
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);

    let tangent = branches
        .create_tangent(request(&parent, "m2"))
        .await
        .unwrap();
    let copied_id = branches
        .promote_tangent(&tangent.conversation_id)
        .await
        .unwrap();
    assert_ne!(copied_id, tangent.conversation_id);
    assert_eq!(repo.list_tangents(&parent).await.unwrap().len(), 1);

    let detail = repo.find_by_id(&copied_id).await.unwrap().unwrap();
    let projected = repo.project_conversation(&detail).await.unwrap();
    assert_eq!(projected.review_id.as_deref(), Some("review"));
    assert_eq!(projected.explorer_root.as_deref(), Some("/project"));
    assert_eq!(projected.tangent_parent_id, None);
    let counts = crate::features::explorer::repository::thread_counts(&db)
        .await
        .unwrap();
    assert_eq!(
        counts.get("/project"),
        None,
        "a review's threads are not the folder's"
    );
    assert!(
        crate::features::explorer::repository::folder_threads(&db, "/project")
            .await
            .unwrap()
            .is_empty(),
        "removing the folder leaves a review's threads to the review"
    );
}
