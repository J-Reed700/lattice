use super::*;
use crate::features::conversation::code_tangent::{CodeAnchor, CodeAnchorParts, CodeSurface};
use crate::features::conversation::repository::ConversationRepository;
use crate::features::conversation::tangent_dto::CreateTangentRequestDto;
use lattice_core::shared::error::AppError;
use lattice_core::shared::persistence::Database;

const ROOT: &str = "/work/lattice";
const COMMIT: &str = "3fa9c1d0e7b2a8c4d5e6f7a8b9c0d1e2f3a4b5c6";

fn anchor(path: &str, start_line: u32, line_count: u32, revision: Option<&str>) -> CodeAnchor {
    CodeAnchor::new(CodeAnchorParts {
        root: ROOT.into(),
        path: path.into(),
        start_line,
        line_count,
        revision: revision.map(str::to_owned),
        excerpt: "fn main() {\n    run();\n}\n".into(),
        surface: CodeSurface::Review,
        review_id: Some("review-1".into()),
    })
    .unwrap()
}

/// The seeded thread, reading the folder the anchors are in, and the review
/// the anchors say they were asked in.
async fn bound_thread(pool: &sqlx::SqlitePool) -> String {
    sqlx::query(
        "INSERT INTO git_reviews (id, root, title, comparison_json, created_at, updated_at)
         VALUES ('review-1', ?, 'Review', '{}', 1, 1)",
    )
    .bind(ROOT)
    .execute(pool)
    .await
    .unwrap();
    let parent = seed_thread(pool).await;
    sqlx::query("UPDATE conversations SET explorer_root = ? WHERE id = ?")
        .bind(ROOT)
        .bind(&parent)
        .execute(pool)
        .await
        .unwrap();
    parent
}

async fn count(pool: &sqlx::SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_code_tangent_is_a_side_thread_that_opens_with_the_quoted_lines() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let before = repo.find_by_id(&parent).await.unwrap().unwrap();
    let asked = anchor("src/app.rs", 40, 3, None);

    let tangent = repo.create_code_tangent(&parent, &asked).await.unwrap();

    assert_eq!(tangent.parent_conversation_id, parent);
    assert_eq!(tangent.source_conversation_id, parent);
    assert_eq!(tangent.source_message_id, None);
    assert_eq!(tangent.title, "app.rs · lines 40–42");
    assert_eq!(tangent.context_message_count, 1);
    assert_eq!(tangent.reply_count, 0);
    assert_eq!(tangent.selected_text, asked.excerpt());
    let code = tangent.code.expect("a code tangent carries its anchor");
    assert_eq!(
        (
            code.root.as_str(),
            code.path.as_str(),
            code.start_line,
            code.line_count
        ),
        (ROOT, "src/app.rs", 40, 3)
    );
    assert_eq!(code.revision, None);
    assert_eq!(code.review_id.as_deref(), Some("review-1"));

    // Its transcript opens with the lines, quoted as data, and nothing else.
    let messages = repo.get_messages(&tangent.conversation_id).await.unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].content, asked.quotation());
    assert_eq!(
        conversation_counts(&pool, &tangent.conversation_id).await.0,
        1
    );

    // The parent is untouched, and the tangent is in no conversation list.
    let after = repo.find_by_id(&parent).await.unwrap().unwrap();
    assert_eq!(before.updated_at, after.updated_at);
    assert_eq!(
        message_ids(&pool, &parent).await,
        vec!["m1", "m2", "m3", "m4"]
    );
    assert_eq!(repo.find_all(None, None).await.unwrap().len(), 1);
    assert_eq!(repo.count().await.unwrap(), 1);

    // It reads the repository's folder, like an Explorer thread, and not a review.
    let (root, review): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT explorer_root, review_id FROM conversations WHERE id = ?")
            .bind(&tangent.conversation_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((root.as_deref(), review), (Some(ROOT), None));
}

#[tokio::test]
async fn a_code_tangent_is_listed_beside_the_tangents_of_replies_and_tells_them_apart() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let branches = branching(&pool);
    let of_a_reply = branches
        .create_tangent(CreateTangentRequestDto {
            conversation_id: parent.clone(),
            message_id: "m2".into(),
            selected_text: "first answer".into(),
        })
        .await
        .unwrap();
    let of_code = repo
        .create_code_tangent(&parent, &anchor("src/app.rs", 1, 1, None))
        .await
        .unwrap();

    let listed = repo.list_tangents(&parent).await.unwrap();

    assert_eq!(listed.len(), 2);
    let reply = listed
        .iter()
        .find(|t| t.conversation_id == of_a_reply.conversation_id)
        .unwrap();
    assert!(reply.code.is_none());
    assert_eq!(reply.source_message_id.as_deref(), Some("m2"));
    let code = listed
        .iter()
        .find(|t| t.conversation_id == of_code.conversation_id)
        .unwrap();
    assert!(code.code.is_some());
}

#[tokio::test]
async fn a_tangents_replies_do_not_count_what_it_inherited() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let branches = branching(&pool);
    let of_a_reply = branches
        .create_tangent(CreateTangentRequestDto {
            conversation_id: parent.clone(),
            message_id: "m2".into(),
            selected_text: "first answer".into(),
        })
        .await
        .unwrap();
    let of_code = repo
        .create_code_tangent(&parent, &anchor("src/app.rs", 1, 1, None))
        .await
        .unwrap();
    for (id, tangent) in [("r1", &of_a_reply), ("r2", &of_code)] {
        seed_message(
            &pool,
            &tangent.conversation_id,
            id,
            "assistant",
            "an answer",
            3,
            "2026-12-12T01:00:00Z",
        )
        .await;
    }

    let listed = repo.list_tangents(&parent).await.unwrap();

    for tangent in listed {
        assert_eq!(tangent.reply_count, 1, "{}", tangent.title);
    }
}

#[tokio::test]
async fn the_tangents_of_a_file_are_listed_in_file_order_and_of_that_file_only() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    for (path, line) in [("src/a.rs", 30), ("src/a.rs", 10), ("src/b.rs", 5)] {
        repo.create_code_tangent(&parent, &anchor(path, line, 2, None))
            .await
            .unwrap();
    }

    let on_a = repo.list_code_tangents(ROOT, "src/a.rs").await.unwrap();
    let starts: Vec<u32> = on_a
        .iter()
        .map(|t| t.code.as_ref().unwrap().start_line)
        .collect();

    assert_eq!(starts, vec![10, 30]);
    assert_eq!(
        repo.list_code_tangents(ROOT, "src/b.rs")
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(repo
        .list_code_tangents(ROOT, "src/c.rs")
        .await
        .unwrap()
        .is_empty());
    assert!(repo
        .list_code_tangents("/work/other", "src/a.rs")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn the_tangents_of_a_folder_are_counted_by_file_and_version() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    for (path, line, revision) in [
        ("src/a.rs", 30, None),
        ("src/a.rs", 10, None),
        ("src/a.rs", 10, Some(COMMIT)),
        ("src/b.rs", 5, None),
    ] {
        repo.create_code_tangent(&parent, &anchor(path, line, 2, revision))
            .await
            .unwrap();
    }

    let counted = repo.code_tangent_summaries(ROOT).await.unwrap();

    let counts: Vec<(&str, Option<&str>, u32)> = counted
        .iter()
        .map(|summary| {
            (
                summary.path.as_str(),
                summary.revision.as_deref(),
                summary.count,
            )
        })
        .collect();
    assert_eq!(
        counts,
        vec![
            ("src/a.rs", None, 2),
            ("src/a.rs", Some(COMMIT), 1),
            ("src/b.rs", None, 1),
        ]
    );
    assert!(repo
        .code_tangent_summaries("/work/other")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_tangent_is_stored_under_the_folder_as_its_thread_names_it() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let spelled_otherwise = CodeAnchor::new(CodeAnchorParts {
        root: format!("{ROOT}/"),
        path: "src/a.rs".into(),
        start_line: 10,
        line_count: 2,
        revision: None,
        excerpt: "fn main() {}\n".into(),
        surface: CodeSurface::Explorer,
        review_id: None,
    })
    .unwrap();

    let tangent = repo
        .create_code_tangent(&parent, &spelled_otherwise)
        .await
        .unwrap();

    assert_eq!(tangent.code.unwrap().root, ROOT);
    assert_eq!(
        repo.list_code_tangents(ROOT, "src/a.rs")
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_code_tangent_copied_to_a_conversation_keeps_its_code_anchor_and_creates_a_standalone_thread(
) {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let branches = branching(&pool);
    let tangent = repo
        .create_code_tangent(&parent, &anchor("src/a.rs", 10, 2, None))
        .await
        .unwrap();

    let copied_id = branches
        .promote_tangent(&tangent.conversation_id)
        .await
        .unwrap();
    assert_ne!(copied_id, tangent.conversation_id);

    // Original code tangent stays anchored on the code with its gutter mark and focus.
    assert_eq!(
        repo.list_code_tangents(ROOT, "src/a.rs")
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(repo.code_tangent_summaries(ROOT).await.unwrap().len(), 1);
    assert!(repo
        .code_tangent_focus(&tangent.conversation_id)
        .await
        .unwrap()
        .is_some());
    assert_eq!(repo.list_tangents(&parent).await.unwrap().len(), 1);

    // The standalone copy is a top-level Explorer thread whose turns follow the
    // screen again and carries the quoted code lines in its transcript.
    assert_eq!(repo.find_all(None, None).await.unwrap().len(), 2);
    assert!(repo.code_tangent_focus(&copied_id).await.unwrap().is_none());
    assert!(repo.tangent_focus(&copied_id).await.unwrap().is_none());
    assert_eq!(repo.get_messages(&copied_id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn deleting_the_thread_deletes_its_code_tangents_and_what_they_recorded() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let tangent = repo
        .create_code_tangent(&parent, &anchor("src/a.rs", 10, 2, None))
        .await
        .unwrap();
    assert_eq!(count(&pool, "code_tangents").await, 1);

    repo.delete(&parent).await.unwrap();

    assert!(repo
        .find_by_id(&tangent.conversation_id)
        .await
        .unwrap()
        .is_none());
    assert_eq!(count(&pool, "code_tangents").await, 0);
    assert!(repo
        .list_code_tangents(ROOT, "src/a.rs")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_tangent_asked_inside_a_tangent_hangs_from_the_thread_that_holds_it() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let first = repo
        .create_code_tangent(&parent, &anchor("src/a.rs", 10, 2, None))
        .await
        .unwrap();

    let nested = repo
        .create_code_tangent(&first.conversation_id, &anchor("src/a.rs", 20, 2, None))
        .await
        .unwrap();

    assert_eq!(nested.parent_conversation_id, parent);
}

#[tokio::test]
async fn a_thread_that_is_not_there_gets_no_tangent_and_nothing_is_written() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));

    let error = repo
        .create_code_tangent("nowhere", &anchor("src/a.rs", 10, 2, None))
        .await
        .unwrap_err();

    assert!(error.to_string().contains("not found"), "{error}");
    assert_eq!(count(&pool, "conversations").await, 0);
    assert_eq!(count(&pool, "code_tangents").await, 0);
}

#[tokio::test]
async fn a_tangent_keeps_the_threads_space_and_model() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    sqlx::query("UPDATE conversations SET model_choice = 'local:qwen', system_prompt = 'Be brief.' WHERE id = ?")
        .bind(&parent)
        .execute(&pool)
        .await
        .unwrap();
    let repo = ConversationRepository::new(Database::new(pool.clone()));

    let tangent = repo
        .create_code_tangent(&parent, &anchor("src/a.rs", 10, 2, None))
        .await
        .unwrap();

    let (space, model, prompt): (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT space_id, model_choice, system_prompt FROM conversations WHERE id = ?",
    )
    .bind(&tangent.conversation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(space, "space_general");
    assert_eq!(model.as_deref(), Some("local:qwen"));
    assert_eq!(prompt.as_deref(), Some("Be brief."));
}

#[tokio::test]
async fn a_tangents_turns_look_at_its_lines_in_the_working_tree_and_at_no_file_for_a_commit() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = bound_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let working_tree = repo
        .create_code_tangent(&parent, &anchor("src/a.rs", 10, 3, None))
        .await
        .unwrap();
    let at_a_commit = repo
        .create_code_tangent(&parent, &anchor("src/a.rs", 10, 3, Some(COMMIT)))
        .await
        .unwrap();

    let focus = repo
        .code_tangent_focus(&working_tree.conversation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(focus.open_path.as_deref(), Some("src/a.rs"));
    let range = focus.selection.unwrap();
    assert_eq!((range.start_line, range.end_line), (10, 12));

    let focus = repo
        .code_tangent_focus(&at_a_commit.conversation_id)
        .await
        .unwrap()
        .unwrap();
    assert!(focus.open_path.is_none() && focus.selection.is_none());

    assert!(repo.code_tangent_focus(&parent).await.unwrap().is_none());
}

#[tokio::test]
async fn lines_from_a_folder_the_thread_does_not_read_get_no_tangent() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let unbound = seed_thread(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));

    let error = repo
        .create_code_tangent(&unbound, &anchor("src/app.rs", 1, 1, None))
        .await
        .unwrap_err();

    assert!(matches!(error, AppError::InvalidInput(_)), "{error:?}");
    assert_eq!(count(&pool, "code_tangents").await, 0);
}
