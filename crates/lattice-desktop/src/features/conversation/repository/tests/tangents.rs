use super::*;
use crate::features::conversation::repository::ConversationRepository;
use crate::features::conversation::space_dto::ListConversationsExplorerQueryDto;
use crate::features::conversation::tangent_dto::CreateTangentRequestDto;
use lattice_core::shared::persistence::Database;

fn request(conversation_id: &str, message_id: &str) -> CreateTangentRequestDto {
    CreateTangentRequestDto {
        conversation_id: conversation_id.into(),
        message_id: message_id.into(),
        selected_text: "first answer".into(),
    }
}

#[tokio::test]
async fn tangent_captures_context_without_changing_parent_or_entering_lists() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);
    let before = repo.find_by_id(&parent).await.unwrap().unwrap();
    let tangent = branches
        .create_tangent(request(&parent, "m2"))
        .await
        .unwrap();
    assert_eq!(tangent.parent_conversation_id, parent);
    assert_eq!(tangent.context_message_count, 2);
    let messages = repo.get_messages(&tangent.conversation_id).await.unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].content, "first question");
    assert!(messages[1].content.contains("selected this passage"));
    assert!(messages[1].content.ends_with("> first answer"));
    assert_eq!(
        message_ids(&pool, &parent).await,
        vec!["m1", "m2", "m3", "m4"]
    );
    let after = repo.find_by_id(&parent).await.unwrap().unwrap();
    assert_eq!(before.updated_at, after.updated_at);
    assert_eq!((after.message_count, after.total_tokens), (4, 15));
    assert_eq!(
        repo.get_messages(&parent).await.unwrap()[1].content,
        "first answer"
    );
    assert_eq!(repo.find_all(None, None).await.unwrap().len(), 1);
    assert_eq!(repo.count().await.unwrap(), 1);
    let listed = repo
        .list_conversations_explorer(
            serde_json::from_value::<ListConversationsExplorerQueryDto>(serde_json::json!({}))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.conversations.len(), 1);
    let reopened = ConversationRepository::new(db.clone());
    assert_eq!(
        reopened.list_tangents(&parent).await.unwrap()[0].selected_text,
        "first answer"
    );
}

#[tokio::test]
async fn tangent_promotion_deep_copies_transcript_keeps_tangent_and_survives_parent_deletion() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);
    let tangent = branches
        .create_tangent(request(&parent, "m2"))
        .await
        .unwrap();
    let child = branches
        .create_tangent(request(&parent, "m4"))
        .await
        .unwrap();
    seed_message(
        &pool,
        &tangent.conversation_id,
        "tangent-question",
        "user",
        "Why?",
        3,
        "2026-10-06T01:00:00Z",
    )
    .await;
    let original_messages = repo.get_messages(&tangent.conversation_id).await.unwrap();
    let original_contents: Vec<String> = original_messages
        .iter()
        .map(|m| m.content.clone())
        .collect();
    let original_ids = message_ids(&pool, &tangent.conversation_id).await;

    let first_copy_id = branches
        .promote_tangent(&tangent.conversation_id)
        .await
        .unwrap();
    assert_ne!(first_copy_id, tangent.conversation_id);
    let second_copy_id = branches
        .promote_tangent(&tangent.conversation_id)
        .await
        .unwrap();
    assert_ne!(second_copy_id, tangent.conversation_id);
    assert_ne!(second_copy_id, first_copy_id);

    // Top-level conversations now include parent + both deep copies, while BOTH
    // original tangents remain attached to the parent conversation.
    assert_eq!(repo.find_all(None, None).await.unwrap().len(), 3);
    assert_eq!(repo.list_tangents(&parent).await.unwrap().len(), 2);

    // The copied conversation has the full transcript with fresh message IDs.
    let copied_messages = repo.get_messages(&first_copy_id).await.unwrap();
    let copied_contents: Vec<String> = copied_messages.iter().map(|m| m.content.clone()).collect();
    assert_eq!(copied_contents, original_contents);
    let copied_ids = message_ids(&pool, &first_copy_id).await;
    assert_eq!(copied_ids.len(), original_ids.len());
    assert!(copied_ids.iter().all(|id| !original_ids.contains(id)));

    // Deleting the parent removes its attached tangents, while the deep-copied
    // standalone conversations survive intact.
    repo.delete(&parent).await.unwrap();
    assert!(repo
        .find_by_id(&tangent.conversation_id)
        .await
        .unwrap()
        .is_none());
    assert!(repo
        .find_by_id(&child.conversation_id)
        .await
        .unwrap()
        .is_none());
    assert!(repo
        .get_messages(&child.conversation_id)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(message_ids(&pool, &first_copy_id).await, copied_ids);
    assert_eq!(
        repo.get_messages(&first_copy_id)
            .await
            .unwrap()
            .into_iter()
            .map(|m| m.content)
            .collect::<Vec<_>>(),
        original_contents
    );
}

#[tokio::test]
async fn tangent_anchor_deletion_retains_quote_and_nested_tangents_share_parent() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);
    let tangent = branches
        .create_tangent(request(&parent, "m2"))
        .await
        .unwrap();
    seed_message(
        &pool,
        &tangent.conversation_id,
        "followup",
        "assistant",
        "A tangent answer",
        4,
        "2026-10-06T01:00:00Z",
    )
    .await;
    let nested = branches
        .create_tangent(request(&tangent.conversation_id, "followup"))
        .await
        .unwrap();
    assert_eq!(nested.parent_conversation_id, parent);
    assert_eq!(nested.source_conversation_id, tangent.conversation_id);
    repo.truncate_after(&parent, "m1", false).await.unwrap();
    assert_eq!(repo.list_tangents(&parent).await.unwrap().len(), 2);
    assert_eq!(
        repo.list_tangents(&parent)
            .await
            .unwrap()
            .iter()
            .find(|t| t.conversation_id == tangent.conversation_id)
            .unwrap()
            .selected_text,
        "first answer"
    );
}

#[tokio::test]
async fn a_tangent_can_start_from_a_passage_of_any_length() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);
    let passage = "A long passage of the reply, quoted whole. ".repeat(300);
    let passage = passage.trim().to_string();

    let tangent = branches
        .create_tangent(CreateTangentRequestDto {
            selected_text: passage.clone(),
            ..request(&parent, "m2")
        })
        .await
        .unwrap();

    assert_eq!(tangent.selected_text, passage);
    let messages = repo.get_messages(&tangent.conversation_id).await.unwrap();
    assert!(messages[1].content.ends_with(&format!("> {passage}")));
}

#[tokio::test]
async fn invalid_tangent_requests_cannot_create_orphan_conversations() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);
    let other = repo.create_conversation("Other", None).await.unwrap();
    let cases = [
        request(&parent, "unknown"),
        request(&parent, "m1"),
        request(&other.id.to_string(), "m2"),
        CreateTangentRequestDto {
            selected_text: "  ".into(),
            ..request(&parent, "m2")
        },
    ];
    for case in cases {
        assert!(branches.create_tangent(case).await.is_err());
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM conversations")
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    sqlx::query("CREATE TRIGGER reject_tangent_copy BEFORE INSERT ON conversation_messages BEGIN SELECT RAISE(ABORT, 'copy failed'); END").execute(&pool).await.unwrap();
    assert!(branches
        .create_tangent(request(&parent, "m2"))
        .await
        .is_err());
    assert!(repo.list_tangents(&parent).await.unwrap().is_empty());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM conversations")
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
}

/// A tutor chat bound to a course and one of its lessons.
async fn seed_tutor_chat(pool: &SqlitePool) -> String {
    let parent = seed_thread(pool).await;
    sqlx::query("INSERT INTO learning_programs(id,title,goal,status,revision,prior_knowledge,minutes_per_session,model_name,created_at) VALUES('course','Search','Learn','active',0,'',20,'m',0)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO learning_modules(id,program_id,ordinal,title,summary,outcomes_json) VALUES('module','course',0,'Ranking','Summary','[]')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO learning_lessons(id,program_id,module_id,ordinal,title,objective,estimated_minutes,preparation) VALUES('lesson','course','module',0,'Fusion','Explain',20,'outline')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE conversations SET program_id='course', lesson_id='lesson' WHERE id=?")
        .bind(&parent)
        .execute(pool)
        .await
        .unwrap();
    parent
}

async fn projected_binding(
    repo: &ConversationRepository,
    id: &str,
) -> (Option<String>, Option<String>) {
    let conversation = repo.find_by_id(id).await.unwrap().unwrap();
    let projected = repo.project_conversation(&conversation).await.unwrap();
    (projected.program_id, projected.lesson_id)
}

/// A branch of a tutor chat, and the chat a handoff continues it in, teach from
/// the same course; without it they would surface in Chat as plain chats.
#[tokio::test]
async fn a_tutor_chat_s_branches_stay_on_its_course() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_tutor_chat(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);
    let bound = (Some("course".to_string()), Some("lesson".to_string()));
    assert_eq!(projected_binding(&repo, &parent).await, bound);

    branches
        .fork(&parent, None, "branch", "Branch")
        .await
        .unwrap();
    assert_eq!(projected_binding(&repo, "branch").await, bound);

    branches
        .create_continuation(&parent, "next", "Next", "Summary", "{}")
        .await
        .unwrap();
    assert_eq!(projected_binding(&repo, "next").await, bound);

    let tangent = branches
        .create_tangent(request(&parent, "m2"))
        .await
        .unwrap();
    assert_eq!(
        projected_binding(&repo, &tangent.conversation_id).await,
        bound
    );
}

/// The Tutor tab lists only its own course's chats.
#[tokio::test]
async fn the_conversation_list_narrows_to_one_course() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let tutor = seed_tutor_chat(&pool).await;
    sqlx::query("INSERT INTO conversations (id, title, space_id, created_at, updated_at) VALUES ('plain', 'Plain', 'space_general', '2026-09-01T10:00:00Z', '2026-09-01T10:00:00Z')")
        .execute(&pool)
        .await
        .unwrap();
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let list = |program_id: Option<&str>| {
        let repo = repo.clone();
        let program_id = program_id.map(str::to_string);
        async move {
            repo.list_conversations_explorer(ListConversationsExplorerQueryDto {
                space_id: None,
                program_id,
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
            .unwrap()
            .conversations
        }
    };

    let course = list(Some("course")).await;
    assert_eq!(course.len(), 1);
    assert_eq!(course[0].id, tutor);
    assert_eq!(course[0].program_id.as_deref(), Some("course"));
    assert_eq!(course[0].lesson_id.as_deref(), Some("lesson"));
    assert_eq!(list(None).await.len(), 2);
    assert!(list(Some("another-course")).await.is_empty());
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

#[tokio::test]
async fn tangent_focus_reads_highlighted_passage_and_tracks_opening_turn() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let parent = seed_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let branches = branching(&pool);

    // Ordinary conversations have no tangent focus.
    assert_eq!(repo.tangent_focus(&parent).await.unwrap(), None);

    let tangent = branches
        .create_tangent(CreateTangentRequestDto {
            selected_text: "  the Hanseatic League controlled Baltic trade  ".into(),
            ..request(&parent, "m2")
        })
        .await
        .unwrap();

    let opening = repo
        .tangent_focus(&tangent.conversation_id)
        .await
        .unwrap()
        .expect("fresh message tangent has a focus");
    assert_eq!(
        opening.selected_text,
        "the Hanseatic League controlled Baltic trade"
    );
    assert!(opening.is_opening_turn);

    // Promoting an untouched tangent preserves the focus on the copy too.
    let copied_id = branches
        .promote_tangent(&tangent.conversation_id)
        .await
        .unwrap();
    let copied_focus = repo
        .tangent_focus(&copied_id)
        .await
        .unwrap()
        .expect("copied message tangent preserves its highlighted passage");
    assert_eq!(copied_focus, opening);

    // Once the tangent has a completed turn of its own beyond the inherited
    // context, is_opening_turn flips to false while keeping selected_text.
    seed_message(
        &pool,
        &tangent.conversation_id,
        "own-user",
        "user",
        "Can you go more into this?",
        3,
        "2026-10-06T01:00:00Z",
    )
    .await;
    seed_message(
        &pool,
        &tangent.conversation_id,
        "own-assistant",
        "assistant",
        "The Hanseatic League was a commercial confederation.",
        4,
        "2026-10-06T01:01:00Z",
    )
    .await;
    let followup = repo
        .tangent_focus(&tangent.conversation_id)
        .await
        .unwrap()
        .expect("tangent keeps its focus on later turns");
    assert_eq!(
        followup.selected_text,
        "the Hanseatic League controlled Baltic trade"
    );
    assert!(!followup.is_opening_turn);
}

#[tokio::test]
async fn fork_and_tangent_reject_hub_inbox_conversations() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let inbox = "hub_inbox:space_general";
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES (?, 'Memory Hub Inbox', 'space_general', '2026-10-06T00:00:00Z', '2026-10-06T00:00:00Z')",
    )
    .bind(inbox)
    .execute(&pool)
    .await
    .unwrap();
    seed_message(
        &pool,
        inbox,
        "inbox-m1",
        "assistant",
        "Imported memory note.",
        1,
        "2026-10-06T00:01:00Z",
    )
    .await;
    let branches = branching(&pool);

    assert!(matches!(
        branches.fork(inbox, None, "fork-of-inbox", "Fork").await,
        Err(lattice_core::shared::error::AppError::NotFound(_))
    ));
    assert!(matches!(
        branches.create_tangent(request(inbox, "inbox-m1")).await,
        Err(lattice_core::shared::error::AppError::NotFound(_))
    ));
    assert!(matches!(
        branches.promote_tangent(inbox).await,
        Err(lattice_core::shared::error::AppError::NotFound(_))
    ));
}
