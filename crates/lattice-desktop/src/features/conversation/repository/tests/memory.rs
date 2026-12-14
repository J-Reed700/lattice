//! Repository behaviour for the bounded memory ledger (design:
//! `docs/design/2026-09-19-conversation-memory.md` §16.4). These run on real
//! temporary SQLite databases from the production migration, since most of
//! what is tested is the schema: triggers, keys, constraints and transactions.

use super::*;
use crate::features::conversation::repository::ConversationRepository;
use lattice_core::application::ports::conversation_memory::{
    MemoryCommitCandidate, MemoryCommitPreconditions, SourceReadLimits, SourceSpanRef,
    SummaryUpdate,
};
use lattice_core::domain::conversation::memory::{
    compute_digest, EvidencePurpose, EvidenceSpan, MemoryCommit, MemoryId, MemoryItem, MemoryKind,
    MemoryReview, MemoryState, MemoryValidity, SourceRole,
};
use lattice_core::shared::persistence::Database;

async fn write_test_vector(
    repository: &ConversationRepository,
    conversation_id: &str,
    vector_id: &str,
    message_id: &str,
    content: &str,
) -> lattice_core::shared::error::Result<u64> {
    repository
        .persist_memory_vector(
            conversation_id,
            vector_id,
            message_id,
            "user",
            content,
            vec![1, 2, 3, 4],
            1,
            "model-a",
            "2026-09-28T00:00:00Z",
        )
        .await
}

/// A conversation with `user`/`assistant` turns whose text is predictable.
async fn seed_memory_thread(pool: &SqlitePool) -> String {
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('conv-mem', 'Memory', 'space_general', \
                 '2026-09-01T10:00:00Z', '2026-09-01T10:00:00Z')",
    )
    .execute(pool)
    .await
    .unwrap();

    // Deliberately identical timestamps: `created_at` is not an order, and this
    // is the fixture that proves sequence is what carries it.
    for (id, role, content) in [
        ("mm1", "user", "Do not deploy until I approve."),
        ("mm2", "assistant", "Understood, I will wait."),
        ("mm3", "user", "Budget is $120 for the importer."),
        ("mm4", "assistant", "Noted."),
    ] {
        seed_message(
            pool,
            "conv-mem",
            id,
            role,
            content,
            10,
            "2026-09-01T10:00:00Z",
        )
        .await;
    }
    "conv-mem".to_string()
}

#[tokio::test]
async fn memory_vector_write_skips_deleted_moved_or_edited_sources() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let other = ConversationRepository::new(db.clone())
        .create_conversation("Other", None)
        .await
        .unwrap();
    seed_message(
        &pool,
        &other.id.to_string(),
        "other-message",
        "user",
        "other thread text",
        3,
        "2026-09-01T10:00:00Z",
    )
    .await;
    let repository = ConversationRepository::new(db.clone());

    assert_eq!(
        write_test_vector(
            &repository,
            &conversation_id,
            "vector-mm1",
            "mm1",
            "Do not deploy until I approve."
        )
        .await
        .unwrap(),
        1
    );

    // The production trigger removes an existing vector on a source rewrite;
    // a slow embedding of the old snapshot must not put it back afterward.
    sqlx::query("UPDATE conversation_messages SET content = 'Edited source' WHERE id = 'mm1'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        write_test_vector(
            &repository,
            &conversation_id,
            "vector-mm1-old",
            "mm1",
            "Do not deploy until I approve."
        )
        .await
        .unwrap(),
        0
    );

    // Even a live message cannot be attached to a different conversation.
    assert_eq!(
        write_test_vector(
            &repository,
            &conversation_id,
            "vector-wrong-conversation",
            "other-message",
            "other thread text"
        )
        .await
        .unwrap(),
        0
    );

    sqlx::query("DELETE FROM conversation_messages WHERE id = 'mm2'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        write_test_vector(
            &repository,
            &conversation_id,
            "vector-deleted-message",
            "mm2",
            "Understood, I will wait."
        )
        .await
        .unwrap(),
        0
    );

    sqlx::query("DELETE FROM conversations WHERE id = ?")
        .bind(&conversation_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        write_test_vector(
            &repository,
            &conversation_id,
            "vector-deleted-conversation",
            "mm1",
            "Edited source"
        )
        .await
        .unwrap(),
        0
    );

    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_memory_vectors")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn memory_vector_write_propagates_unrelated_database_errors() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repository = ConversationRepository::new(db.clone());
    sqlx::query(
        "CREATE TRIGGER reject_memory_vector BEFORE INSERT ON conversation_memory_vectors BEGIN SELECT RAISE(ABORT, 'sentinel'); END",
    )
    .execute(&pool)
    .await
    .unwrap();

    let error = repository
        .persist_memory_vector(
            &conversation_id,
            "vector-error",
            "mm1",
            "user",
            "Do not deploy until I approve.",
            vec![1, 2, 3, 4],
            1,
            "model-a",
            "2026-09-28T00:00:00Z",
        )
        .await;
    assert!(error.is_err());
}

/// An evidence span over the whole of one seeded message.
async fn whole_message_span(
    pool: &SqlitePool,
    message_id: &str,
    purpose: EvidencePurpose,
) -> EvidenceSpan {
    #[derive(sqlx::FromRow)]
    struct Row {
        sequence: i64,
        role: String,
        content: String,
    }
    let row = sqlx::query_as::<_, Row>(
        "SELECT sequence, role, content FROM conversation_messages WHERE id = ?",
    )
    .bind(message_id)
    .fetch_one(pool)
    .await
    .unwrap();
    EvidenceSpan {
        message_id: message_id.to_string(),
        sequence: row.sequence,
        role: row.role.parse().unwrap(),
        start_byte: 0,
        end_byte: row.content.len() as u32,
        content_digest: compute_digest(&row.content),
        purpose,
    }
}

fn item(id: &MemoryId, conversation_id: &str, kind: MemoryKind, span: EvidenceSpan) -> MemoryItem {
    MemoryItem {
        id: id.clone(),
        conversation_id: conversation_id.to_string(),
        kind,
        state: MemoryState::Active,
        label: "Approval required before deploy".into(),
        created_at_sequence: span.sequence,
        changed_at_sequence: span.sequence,
        evidence: vec![span],
        superseded_by: None,
        revision: 0,
        review: MemoryReview::Supported,
        related_item_ids: Vec::new(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    }
}

fn candidate(
    commit: MemoryCommit,
    transcript_revision: i64,
    summary: Option<SummaryUpdate>,
) -> MemoryCommitCandidate {
    MemoryCommitCandidate {
        commit,
        summary,
        source_message_ids: vec!["mm1".into(), "mm2".into()],
        transcript_revision,
        extractor_model_identity: Some("test-utility".into()),
        extractor_prompt_version: Some("extract-v1".into()),
        validator_version: Some("validate-v1".into()),
        operation: "compact".into(),
    }
}

#[tokio::test]
async fn a_commit_retires_a_shared_item_in_the_chat_it_came_from() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let source = seed_memory_thread(&pool).await;
    let here = "conv-here".to_string();
    sqlx::query("INSERT INTO conversations (id, title, space_id) VALUES ('conv-here', 'Here', 'space_general')")
        .execute(&pool)
        .await
        .unwrap();
    seed_message(
        &pool,
        "conv-here",
        "hm1",
        "user",
        "Actually the budget is $150 now.",
        10,
        "2026-09-02T10:00:00Z",
    )
    .await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let old = MemoryId::new();
    let new = MemoryId::new();
    let old_span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    let new_span = whole_message_span(&pool, "hm1", EvidencePurpose::Assertion).await;
    let before = repo.load_memory_snapshot(&source).await.unwrap();
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: source.clone(),
            operation_id: "source".into(),
            expected_memory_revision: 0,
            expected_transcript_revision: before.transcript_revision,
        },
        &candidate(
            MemoryCommit {
                inserts: vec![item(&old, &source, MemoryKind::UserFact, old_span.clone())],
                processed_through_sequence: 1,
                ..Default::default()
            },
            before.transcript_revision,
            None,
        ),
    )
    .await
    .unwrap();

    let mut retired = item(&old, &source, MemoryKind::UserFact, old_span);
    retired.state = MemoryState::Superseded;
    retired.superseded_by = Some(new.clone());
    retired.evidence.push(new_span.clone());
    let transcript_revision = repo
        .load_memory_snapshot(&here)
        .await
        .unwrap()
        .transcript_revision;
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: here.clone(),
            operation_id: "here".into(),
            expected_memory_revision: 0,
            expected_transcript_revision: transcript_revision,
        },
        &candidate(
            MemoryCommit {
                inserts: vec![item(&new, &here, MemoryKind::UserFact, new_span)],
                updates: vec![retired],
                processed_through_sequence: 1,
                ..Default::default()
            },
            transcript_revision,
            None,
        ),
    )
    .await
    .unwrap();

    let snapshot = repo.load_memory_snapshot(&source).await.unwrap();
    assert!(snapshot.active_items.is_empty());
    assert_eq!(snapshot.state.memory_revision, 2);
    let evidence: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_memory_evidence WHERE item_id = ?")
            .bind(old.as_str())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(evidence, 1, "the source's evidence stays as it was");
    let replacement: Option<String> =
        sqlx::query_scalar("SELECT superseded_by FROM conversation_memory_items WHERE id = ?")
            .bind(old.as_str())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(replacement.as_deref(), Some(new.as_str()));
}

#[tokio::test]
async fn a_commit_makes_ledger_summary_watermark_and_revision_durable_together() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    let before = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(before.state.memory_revision, 0);
    assert_eq!(before.state.processed_through_sequence, 0);
    assert!(before.active_items.is_empty());
    assert!(before.summary.is_none());

    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    let commit = MemoryCommit {
        inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
        updates: Vec::new(),
        summary: Some("Working on the importer.".into()),
        processed_through_sequence: 2,
    };
    let committed = repo
        .commit_memory(
            &MemoryCommitPreconditions {
                conversation_id: conversation_id.clone(),
                expected_transcript_revision: before.transcript_revision,
                expected_memory_revision: 0,
                operation_id: "op-1".into(),
            },
            &candidate(
                commit,
                before.transcript_revision,
                Some(SummaryUpdate {
                    summary_text: "Working on the importer.".into(),
                    up_to_message_id: "mm2".into(),
                    original_message_count: 2,
                    original_tokens: 20,
                    summary_tokens: 5,
                }),
            ),
        )
        .await
        .expect("commit succeeds");

    assert_eq!(committed.memory_revision, 1);
    assert_eq!(committed.active_mandatory_count, 1);
    assert_eq!(committed.active_optional_count, 0);
    assert!(!committed.was_already_committed);

    // Reloaded from disk, every part of the commit arrived and they agree about
    // which revision they belong to.
    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.state.memory_revision, 1);
    assert_eq!(after.state.processed_through_sequence, 2);
    assert_eq!(after.state.validity, MemoryValidity::Ready);
    assert_eq!(
        after.state.extractor_prompt_version.as_deref(),
        Some("extract-v1")
    );
    assert_eq!(after.summary.as_deref(), Some("Working on the importer."));
    assert_eq!(after.active_items.len(), 1);
    let stored = &after.active_items[0];
    assert_eq!(stored.kind, MemoryKind::Constraint);
    assert_eq!(stored.evidence.len(), 1);

    let summary_revision: i64 = sqlx::query_scalar(
        "SELECT memory_revision FROM conversation_summaries WHERE conversation_id = ?",
    )
    .bind(&conversation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        summary_revision, 1,
        "summary must name the revision it belongs to"
    );
}

#[tokio::test]
async fn an_established_fact_round_trips_through_the_schema() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    let before = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    let id = MemoryId::new();
    // The authority for an established fact is the sourced passage itself,
    // which here lives in an assistant message.
    let span = whole_message_span(&pool, "mm2", EvidencePurpose::Assertion).await;
    let commit = MemoryCommit {
        inserts: vec![item(
            &id,
            &conversation_id,
            MemoryKind::EstablishedFact,
            span,
        )],
        updates: Vec::new(),
        summary: None,
        processed_through_sequence: 2,
    };
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: before.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-fact".into(),
        },
        &candidate(commit, before.transcript_revision, None),
    )
    .await
    .expect("the widened CHECK accepts established_fact");

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    let stored = after
        .active_items
        .iter()
        .find(|item| item.id == id)
        .expect("the fact survived the round trip");
    assert_eq!(stored.kind, MemoryKind::EstablishedFact);
    assert_eq!(stored.evidence[0].role, SourceRole::Assistant);
}

#[tokio::test]
async fn recompacting_updates_the_one_summary_row_in_place() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    // The memory commit is the only writer of `conversation_summaries`, so this
    // is where the one-row-per-conversation invariant has to hold.
    for (round, text) in [(0, "first summary"), (1, "second summary")] {
        let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();
        repo.commit_memory(
            &MemoryCommitPreconditions {
                conversation_id: conversation_id.clone(),
                expected_transcript_revision: snapshot.transcript_revision,
                // The round *is* the expected revision: each commit bumps it by one.
                expected_memory_revision: round,
                operation_id: format!("summary-{round}"),
            },
            &candidate(
                MemoryCommit {
                    processed_through_sequence: 4,
                    ..Default::default()
                },
                snapshot.transcript_revision,
                Some(SummaryUpdate {
                    summary_text: text.to_string(),
                    up_to_message_id: "mm2".into(),
                    original_message_count: 2,
                    original_tokens: 20,
                    summary_tokens: 4 + round,
                }),
            ),
        )
        .await
        .unwrap();
    }

    let rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_summaries WHERE conversation_id = ?")
            .bind(&conversation_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(rows, 1, "a conversation must keep at most one summary");

    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(snapshot.summary.as_deref(), Some("second summary"));
    // And the row names the revision it was written with, so a reader can never
    // pair this summary with a different ledger.
    let paired: i64 = sqlx::query_scalar(
        "SELECT memory_revision FROM conversation_summaries WHERE conversation_id = ?",
    )
    .bind(&conversation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(paired, snapshot.state.memory_revision);
}

#[tokio::test]
async fn the_snapshot_reports_where_the_summary_ends_and_a_commit_without_one_keeps_it() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let first_answer: i64 =
        sqlx::query_scalar("SELECT sequence FROM conversation_messages WHERE id = 'mm2'")
            .fetch_one(&pool)
            .await
            .unwrap();

    let empty = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(
        empty.summary_covers_through(),
        0,
        "no summary covers nothing"
    );

    // Extraction reaches the second exchange; the summary ends at the first.
    let precondition = |revision: i64, operation: &str| MemoryCommitPreconditions {
        conversation_id: conversation_id.clone(),
        expected_transcript_revision: empty.transcript_revision,
        expected_memory_revision: revision,
        operation_id: operation.to_string(),
    };
    repo.commit_memory(
        &precondition(0, "fold"),
        &candidate(
            MemoryCommit {
                processed_through_sequence: 4,
                ..Default::default()
            },
            empty.transcript_revision,
            Some(SummaryUpdate {
                summary_text: "Deployment waits for approval.".to_string(),
                up_to_message_id: "mm2".into(),
                original_message_count: 2,
                original_tokens: 20,
                summary_tokens: 4,
            }),
        ),
    )
    .await
    .unwrap();
    let folded = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(folded.state.processed_through_sequence, 4);
    assert_eq!(folded.summary_through_sequence, Some(first_answer));

    // The next consolidation extracts without refolding: the summary and its
    // end stay where they were, and it is carried into the new revision.
    repo.commit_memory(
        &precondition(1, "extract-only"),
        &candidate(
            MemoryCommit {
                processed_through_sequence: 4,
                ..Default::default()
            },
            empty.transcript_revision,
            None,
        ),
    )
    .await
    .unwrap();
    let later = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(later.state.memory_revision, 2);
    assert_eq!(
        later.summary.as_deref(),
        Some("Deployment waits for approval.")
    );
    assert_eq!(later.summary_through_sequence, Some(first_answer));
    let paired: i64 = sqlx::query_scalar(
        "SELECT memory_revision FROM conversation_summaries WHERE conversation_id = ?",
    )
    .bind(&conversation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(paired, later.state.memory_revision);
}

#[tokio::test]
async fn evidence_resolves_to_exact_source_text_and_stops_when_the_source_moves() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    let spans = [SourceSpanRef {
        message_id: "mm1".into(),
        start_byte: 0,
        end_byte: "Do not deploy".len() as u32,
    }];
    let resolved = repo
        .read_memory_source_spans(&conversation_id, &spans, SourceReadLimits::DEFAULT)
        .await
        .unwrap();
    assert_eq!(resolved[0].text.as_deref(), Some("Do not deploy"));
    assert_eq!(resolved[0].role, SourceRole::User);

    // Editing the message changes its digest, so the same offsets no longer
    // resolve. There is no cached copy of the old text to fall back to.
    sqlx::query("UPDATE conversation_messages SET content = ? WHERE id = 'mm1'")
        .bind("You may deploy whenever you like.")
        .execute(&pool)
        .await
        .unwrap();
    let resolved = repo
        .read_memory_source_spans(&conversation_id, &spans, SourceReadLimits::DEFAULT)
        .await
        .unwrap();
    assert_eq!(
        resolved[0].text, None,
        "a moved source must not hand back bytes the user never wrote"
    );
}

#[tokio::test]
async fn a_foreign_span_cannot_be_read_or_committed_through_another_conversation() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    // A second thread with a byte-identical message.
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('conv-other', 'Other', 'space_general', \
                 '2026-09-01T10:00:00Z', '2026-09-01T10:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    seed_message(
        &pool,
        "conv-other",
        "other1",
        "user",
        "Do not deploy until I approve.",
        10,
        "2026-09-01T10:00:00Z",
    )
    .await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    // Reading it through the wrong conversation yields no text at all.
    let resolved = repo
        .read_memory_source_spans(
            &conversation_id,
            &[SourceSpanRef {
                message_id: "other1".into(),
                start_byte: 0,
                end_byte: 13,
            }],
            SourceReadLimits::DEFAULT,
        )
        .await
        .unwrap();
    assert_eq!(resolved[0].text, None);

    // And committing an item whose evidence names it is rejected, even though
    // the quotation is genuinely present *somewhere* in the database.
    let foreign = whole_message_span(&pool, "other1", EvidencePurpose::Assertion).await;
    let id = MemoryId::new();
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    let error = repo
        .commit_memory(
            &MemoryCommitPreconditions {
                conversation_id: conversation_id.clone(),
                expected_transcript_revision: snapshot.transcript_revision,
                expected_memory_revision: 0,
                operation_id: "op-foreign".into(),
            },
            &candidate(
                MemoryCommit {
                    inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, foreign)],
                    processed_through_sequence: 4,
                    ..Default::default()
                },
                snapshot.transcript_revision,
                None,
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "unresolvable_evidence");
    assert!(repo
        .load_memory_snapshot(&conversation_id)
        .await
        .unwrap()
        .active_items
        .is_empty());
}

#[tokio::test]
async fn a_concurrent_append_makes_the_commit_conflict_rather_than_publish_stale_state() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    // The user says something else while extraction is running.
    seed_message(
        &pool,
        &conversation_id,
        "mm5",
        "user",
        "Actually, deploy staging is fine.",
        10,
        "2026-09-01T10:00:00Z",
    )
    .await;

    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    let error = repo
        .commit_memory(
            &MemoryCommitPreconditions {
                conversation_id: conversation_id.clone(),
                expected_transcript_revision: snapshot.transcript_revision,
                expected_memory_revision: 0,
                operation_id: "op-stale".into(),
            },
            &candidate(
                MemoryCommit {
                    inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
                    processed_through_sequence: 4,
                    ..Default::default()
                },
                snapshot.transcript_revision,
                None,
            ),
        )
        .await
        .unwrap_err();

    assert_eq!(error.code(), "transcript_conflict");
    assert!(
        error.is_retryable(),
        "the caller should retry from a fresh snapshot"
    );
    // Nothing was written, so the retry starts from a clean slate.
    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.state.memory_revision, 0);
    assert!(after.active_items.is_empty());
}

#[tokio::test]
async fn two_compactions_race_and_only_one_publishes() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    let build = |label: &str| {
        let mut memory_item = item(
            &MemoryId::new(),
            &conversation_id,
            MemoryKind::Constraint,
            span.clone(),
        );
        memory_item.label = label.to_string();
        memory_item
    };

    let first = build("winner");
    let second = build("loser");

    let preconditions = |operation: &str| MemoryCommitPreconditions {
        conversation_id: conversation_id.clone(),
        expected_transcript_revision: snapshot.transcript_revision,
        expected_memory_revision: 0,
        operation_id: operation.to_string(),
    };

    repo.commit_memory(
        &preconditions("op-a"),
        &candidate(
            MemoryCommit {
                inserts: vec![first],
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            None,
        ),
    )
    .await
    .expect("first commit wins");

    // The loser read the same snapshot, so its memory revision precondition is
    // now stale. It cannot overwrite the winner.
    let error = repo
        .commit_memory(
            &preconditions("op-b"),
            &candidate(
                MemoryCommit {
                    inserts: vec![second],
                    processed_through_sequence: 4,
                    ..Default::default()
                },
                snapshot.transcript_revision,
                None,
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "memory_conflict");

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.active_items.len(), 1);
    assert_eq!(after.active_items[0].label, "winner");
}

#[tokio::test]
async fn retrying_the_same_operation_id_returns_one_committed_result() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    let request = candidate(
        MemoryCommit {
            inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
            processed_through_sequence: 4,
            ..Default::default()
        },
        snapshot.transcript_revision,
        None,
    );
    let preconditions = MemoryCommitPreconditions {
        conversation_id: conversation_id.clone(),
        expected_transcript_revision: snapshot.transcript_revision,
        expected_memory_revision: 0,
        operation_id: "op-retry".into(),
    };

    let first = repo.commit_memory(&preconditions, &request).await.unwrap();
    assert!(!first.was_already_committed);

    // The caller crashed before seeing the response and retries. The second
    // call must recognize its own work, not apply it again — and must not fail
    // on the now-stale memory-revision precondition either.
    let second = repo.commit_memory(&preconditions, &request).await.unwrap();
    assert!(second.was_already_committed);
    assert_eq!(second.memory_revision, first.memory_revision);

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(
        after.active_items.len(),
        1,
        "the patch was applied exactly once"
    );
}

#[tokio::test]
async fn concurrent_retries_of_one_memory_operation_serialize_idempotently() {
    // File-backed WAL with more than one connection is deliberate: an
    // in-memory/single-connection fixture would accidentally serialize these
    // calls before SQLite's read-to-write upgrade race is exercised.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("memory-concurrency.db");
    lattice_core::shared::testing::sqlite::write_migrated(&path)
        .await
        .unwrap();
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(lattice_core::shared::testing::sqlite::file_options(&path))
        .await
        .unwrap();
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    let request = candidate(
        MemoryCommit {
            inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
            processed_through_sequence: 4,
            ..Default::default()
        },
        snapshot.transcript_revision,
        None,
    );
    let preconditions = MemoryCommitPreconditions {
        conversation_id: conversation_id.clone(),
        expected_transcript_revision: snapshot.transcript_revision,
        expected_memory_revision: 0,
        operation_id: "op-concurrent-retry".into(),
    };

    let (first, second) = tokio::join!(
        repo.commit_memory(&preconditions, &request),
        repo.commit_memory(&preconditions, &request),
    );
    let first = first.expect("first concurrent retry should commit");
    let second = second.expect("second concurrent retry should observe idempotency record");
    assert_ne!(
        first.was_already_committed, second.was_already_committed,
        "exactly one caller creates the event"
    );
    assert_eq!(first.memory_revision, second.memory_revision);

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.state.memory_revision, 1);
    assert_eq!(after.active_items.len(), 1);
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_memory_events WHERE conversation_id = ? AND operation_id = ?",
    )
    .bind(&conversation_id)
    .bind("op-concurrent-retry")
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(events, 1);
    pool.close().await;
}

#[tokio::test]
async fn deleting_a_source_message_takes_its_quotation_and_the_summary_with_it() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-del".into(),
        },
        &candidate(
            MemoryCommit {
                inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            Some(SummaryUpdate {
                summary_text: "The user forbade deploying.".into(),
                up_to_message_id: "mm2".into(),
                original_message_count: 2,
                original_tokens: 20,
                summary_tokens: 5,
            }),
        ),
    )
    .await
    .unwrap();

    repo.delete_messages(&conversation_id, &["mm1".to_string()])
        .await
        .unwrap();

    // The quotation is gone, and so is the summary that might have repeated it.
    // Precise dependency repair would be cheaper; this is the version that is
    // easy to be sure about.
    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert!(after.active_items.is_empty());
    assert!(after.summary.is_none());
    assert_eq!(after.state.validity, MemoryValidity::RebuildRequired);
    assert_eq!(after.state.processed_through_sequence, 0);
    assert!(
        !after.is_usable(),
        "memory must not be consulted until rebuilt"
    );

    let evidence: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_memory_evidence")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(evidence, 0);
}

#[tokio::test]
async fn editing_a_source_message_invalidates_memory_without_deleting_the_transcript() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm3", EvidencePurpose::Assertion).await;
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-edit".into(),
        },
        &candidate(
            MemoryCommit {
                inserts: vec![item(&id, &conversation_id, MemoryKind::Decision, span)],
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            None,
        ),
    )
    .await
    .unwrap();

    sqlx::query("UPDATE conversation_messages SET content = ? WHERE id = 'mm3'")
        .bind("Budget is $80 for the importer.")
        .execute(&pool)
        .await
        .unwrap();

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.state.validity, MemoryValidity::RebuildRequired);
    assert!(after.active_items.is_empty());
    // The original messages are all still there: invalidation clears *derived*
    // memory, never source material.
    let messages = repo.get_messages(&conversation_id).await.unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[2].content, "Budget is $80 for the importer.");
}

#[tokio::test]
async fn equal_timestamps_keep_a_deterministic_order_through_reload_and_vacuum() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    let expected: Vec<String> = vec!["mm1".into(), "mm2".into(), "mm3".into(), "mm4".into()];
    let ids: Vec<String> = repo
        .get_messages(&conversation_id)
        .await
        .unwrap()
        .into_iter()
        .map(|message| message.id)
        .collect();
    assert_eq!(
        ids, expected,
        "every created_at is identical in this fixture"
    );

    // rowid is not durable; sequence is. VACUUM is the operation that makes the
    // difference observable.
    sqlx::query("VACUUM").execute(&pool).await.unwrap();
    let ids: Vec<String> = repo
        .get_messages(&conversation_id)
        .await
        .unwrap()
        .into_iter()
        .map(|message| message.id)
        .collect();
    assert_eq!(ids, expected);

    let page = repo
        .page_memory_source_messages(&conversation_id, 0, 99, SourceReadLimits::DEFAULT)
        .await
        .unwrap();
    assert_eq!(
        page.messages.iter().map(|m| m.sequence).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
}

#[tokio::test]
async fn a_fork_gets_its_own_sequence_run_and_no_inherited_memory() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-fork".into(),
        },
        &candidate(
            MemoryCommit {
                inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            Some(SummaryUpdate {
                summary_text: "Parent summary.".into(),
                up_to_message_id: "mm2".into(),
                original_message_count: 2,
                original_tokens: 20,
                summary_tokens: 5,
            }),
        ),
    )
    .await
    .unwrap();

    let (fork_id, copied) = branching(&pool)
        .fork(&conversation_id, Some("mm2"), "conv-fork", "Branch")
        .await
        .unwrap();
    assert_eq!(copied, 2);

    let fork_memory = repo.load_memory_snapshot(&fork_id).await.unwrap();
    assert!(
        fork_memory.active_items.is_empty(),
        "a branch must not inherit the parent's ledger"
    );
    assert!(fork_memory.summary.is_none());
    assert_eq!(fork_memory.state.memory_revision, 0);

    // The branch's messages have fresh ids and a sequence run of their own,
    // so no parent evidence span can ever name one of them.
    let fork_page = repo
        .page_memory_source_messages(&fork_id, 0, 99, SourceReadLimits::DEFAULT)
        .await
        .unwrap();
    assert_eq!(
        fork_page
            .messages
            .iter()
            .map(|m| m.sequence)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    for message in &fork_page.messages {
        assert!(!["mm1", "mm2", "mm3", "mm4"].contains(&message.id.as_str()));
        assert!(
            message.digest_matches(),
            "a copied message carries its own digest"
        );
    }

    // A later correction in the parent does not reach the branch.
    seed_message(
        &pool,
        &conversation_id,
        "mm6",
        "user",
        "Correction: deploying is fine now.",
        10,
        "2026-09-01T10:00:00Z",
    )
    .await;
    let fork_page = repo
        .page_memory_source_messages(&fork_id, 0, 99, SourceReadLimits::DEFAULT)
        .await
        .unwrap();
    assert_eq!(fork_page.messages.len(), 2);
}

#[tokio::test]
async fn an_old_summary_without_a_ledger_does_not_claim_extraction_coverage() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    // Exactly the state an existing conversation is in before this feature: a
    // prose summary written by the old compaction path, and no ledger.
    sqlx::query(
        "INSERT INTO conversation_summaries \
            (id, conversation_id, summary_text, up_to_message_id, original_message_count, \
             original_tokens, summary_tokens, compression_ratio, created_at) \
         VALUES ('legacy', ?, 'The user said some things.', 'mm2', 2, 20, 5, 0.25, \
                 '2026-09-01T10:05:00Z')",
    )
    .bind(&conversation_id)
    .execute(&pool)
    .await
    .unwrap();

    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(
        snapshot.summary.as_deref(),
        Some("The user said some things.")
    );
    // The summary is carried as fallible working context; the watermark says
    // plainly that nothing has been extracted, so no constraint is claimed.
    assert_eq!(snapshot.state.processed_through_sequence, 0);
    assert!(snapshot.active_items.is_empty());
    assert!(snapshot.mandatory_items().is_empty());
}

#[tokio::test]
async fn a_supersession_keeps_the_old_item_readable_as_history() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let original = MemoryId::new();
    let original_span = whole_message_span(&pool, "mm3", EvidencePurpose::Assertion).await;
    let mut first = item(
        &original,
        &conversation_id,
        MemoryKind::Decision,
        original_span.clone(),
    );
    first.label = "Budget $120".into();
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-first".into(),
        },
        &candidate(
            MemoryCommit {
                inserts: vec![first.clone()],
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            None,
        ),
    )
    .await
    .unwrap();

    // The correction arrives as an ordinary new message.
    seed_message(
        &pool,
        &conversation_id,
        "mm7",
        "user",
        "Correction: $80 for the importer.",
        10,
        "2026-09-01T10:00:00Z",
    )
    .await;
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    let transition_span = whole_message_span(&pool, "mm7", EvidencePurpose::Transition).await;

    let replacement = MemoryId::new();
    let mut second = item(
        &replacement,
        &conversation_id,
        MemoryKind::Decision,
        whole_message_span(&pool, "mm7", EvidencePurpose::Assertion).await,
    );
    second.label = "Budget $80".into();

    let mut retired = snapshot.active_items[0].clone();
    retired.state = MemoryState::Superseded;
    retired.superseded_by = Some(replacement.clone());
    retired.changed_at_sequence = transition_span.sequence;
    retired.evidence.push(transition_span);

    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 1,
            operation_id: "op-correct".into(),
        },
        &candidate(
            MemoryCommit {
                inserts: vec![second],
                updates: vec![retired],
                summary: None,
                processed_through_sequence: 5,
            },
            snapshot.transcript_revision,
            None,
        ),
    )
    .await
    .expect("supersession commits");

    // Current state carries only the new decision...
    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.active_items.len(), 1);
    assert_eq!(after.active_items[0].label, "Budget $80");

    // ...and the old one is still on disk, answerable for "what was my original
    // budget?", with the passage that retired it attached.
    let history = repo
        .page_inactive_memory_items(&conversation_id, 0, 10)
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].label, "Budget $120");
    assert_eq!(history[0].state, MemoryState::Superseded);
    assert_eq!(history[0].superseded_by.as_ref(), Some(&replacement));
    assert_eq!(history[0].evidence.len(), 2);
    assert!(history[0]
        .evidence
        .iter()
        .any(|span| span.purpose == EvidencePurpose::Transition));
}

#[tokio::test]
async fn paging_is_bounded_by_bytes_as_well_as_message_count() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    // One pasted log file is larger than several ordinary turns put together.
    seed_message(
        &pool,
        &conversation_id,
        "mm-big",
        "user",
        &"x".repeat(50_000),
        10,
        "2026-09-01T10:00:00Z",
    )
    .await;

    let page = repo
        .page_memory_source_messages(&conversation_id, 0, 99, SourceReadLimits::new(256, 1_000))
        .await
        .unwrap();
    // The byte ceiling bound the page even though the message count did not.
    assert!(
        page.messages.len() < 5,
        "got {} messages",
        page.messages.len()
    );
    assert!(page.has_more);

    // Resumable: continuing from the cursor eventually reaches the end, and a
    // single oversized message is still delivered rather than blocking forever.
    let mut cursor = page.next_after_sequence;
    let mut seen = page.messages.len();
    for _ in 0..10 {
        let next = repo
            .page_memory_source_messages(
                &conversation_id,
                cursor,
                99,
                SourceReadLimits::new(256, 1_000),
            )
            .await
            .unwrap();
        if next.messages.is_empty() {
            break;
        }
        seen += next.messages.len();
        cursor = next.next_after_sequence;
    }
    assert_eq!(seen, 5, "every message is eventually paged");

    // The message limit binds on its own too.
    let page = repo
        .page_memory_source_messages(&conversation_id, 0, 99, SourceReadLimits::new(2, 1 << 20))
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 2);
    assert!(page.has_more);
}

#[tokio::test]
async fn recall_is_scoped_to_one_conversation_and_ignores_titles_and_bookmarks() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('conv-other', 'deploy approval notes', 'space_general', \
                 '2026-09-01T10:00:00Z', '2026-09-01T10:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    seed_message(
        &pool,
        "conv-other",
        "other1",
        "user",
        "Do not deploy until I approve.",
        10,
        "2026-09-01T10:00:00Z",
    )
    .await;
    // A bookmark note in *this* conversation, which the same FTS index holds.
    sqlx::query(
        "INSERT INTO conversation_message_bookmarks (id, conversation_id, message_id, title, note) \
         VALUES ('bk1', ?, 'mm2', 'deploy', 'a note mentioning deploy')",
    )
    .bind(&conversation_id)
    .execute(&pool)
    .await
    .unwrap();

    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let found = repo
        .search_memory_source_messages(&conversation_id, "deploy approve", &[], 24)
        .await
        .unwrap();

    assert!(found.lexical_ran);
    assert!(found.index_error.is_none());
    assert!(!found.candidates.is_empty());
    for candidate in &found.candidates {
        assert!(
            ["mm1", "mm2", "mm3", "mm4"].contains(&candidate.message_id.as_str()),
            "recall returned {} from outside this conversation or index source",
            candidate.message_id
        );
    }
    assert!(found.candidates.iter().any(|c| c.message_id == "mm1"));
}

#[tokio::test]
async fn exact_identifiers_are_case_sensitive_and_survive_a_truncated_lexical_query() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    seed_message(
        &pool,
        &conversation_id,
        "mm-id",
        "user",
        "Use src/Auth/Token.ts, version 4.12.0-rc.3, not authtoken.",
        10,
        "2026-09-01T10:00:00Z",
    )
    .await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    let found = repo
        .search_memory_source_messages(
            &conversation_id,
            "",
            &["src/Auth/Token.ts".into(), "4.12.0-rc.3".into()],
            24,
        )
        .await
        .unwrap();
    assert!(found.candidates.iter().any(|c| c.message_id == "mm-id"));
    assert!(found.candidates.iter().all(|c| c.exact_identifier));
    // An empty query has no lexical branch at all, and that is reported.
    assert!(!found.lexical_ran);

    // Case matters: `AuthToken` and `authtoken` are different identifiers.
    let found = repo
        .search_memory_source_messages(&conversation_id, "", &["src/auth/token.ts".into()], 24)
        .await
        .unwrap();
    assert!(found.candidates.is_empty());
}

#[tokio::test]
async fn an_unsupported_stored_schema_blocks_use_until_rebuilt() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    // A future build wrote this row.
    sqlx::query(
        "INSERT INTO conversation_memory_state (conversation_id, schema_version, memory_revision) \
         VALUES (?, 99, 7)",
    )
    .bind(&conversation_id)
    .execute(&pool)
    .await
    .unwrap();

    let snapshot_after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(snapshot_after.state.schema_version, 99);
    assert!(
        !snapshot_after.is_usable(),
        "an unknown layout must not be read as empty memory"
    );

    // And a commit against it is refused rather than silently downgrading it.
    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    let error = repo
        .commit_memory(
            &MemoryCommitPreconditions {
                conversation_id: conversation_id.clone(),
                expected_transcript_revision: snapshot.transcript_revision,
                expected_memory_revision: 7,
                operation_id: "op-future".into(),
            },
            &candidate(
                MemoryCommit {
                    inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
                    processed_through_sequence: 4,
                    ..Default::default()
                },
                snapshot.transcript_revision,
                None,
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "unsupported_schema");

    // A rebuild clears the unusable state and returns it to this build's layout.
    repo.mark_memory_rebuild_required(&conversation_id, "schema_upgrade")
        .await
        .unwrap();
    let rebuilt = repo.load_memory_state(&conversation_id).await.unwrap();
    assert_eq!(rebuilt.schema_version, 1);
    assert_eq!(rebuilt.validity, MemoryValidity::RebuildRequired);
}

#[tokio::test]
async fn a_recorded_error_leaves_the_last_good_ledger_exactly_as_it_was() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-good".into(),
        },
        &candidate(
            MemoryCommit {
                inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            Some(SummaryUpdate {
                summary_text: "Good summary.".into(),
                up_to_message_id: "mm2".into(),
                original_message_count: 2,
                original_tokens: 20,
                summary_tokens: 5,
            }),
        ),
    )
    .await
    .unwrap();

    // A later attempt fails for any reason at all.
    repo.record_memory_error(&conversation_id, "malformed_json")
        .await
        .unwrap();

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(
        after.state.last_error_code.as_deref(),
        Some("malformed_json")
    );
    // Everything that was committed is still usable: a maintenance failure is
    // reported, not applied.
    assert_eq!(after.state.validity, MemoryValidity::Ready);
    assert_eq!(after.state.memory_revision, 1);
    assert_eq!(after.state.processed_through_sequence, 4);
    assert_eq!(after.active_items.len(), 1);
    assert_eq!(after.summary.as_deref(), Some("Good summary."));
}

#[tokio::test]
async fn event_audit_log_retains_full_conversation_history_and_loads_above_five_hundred_items() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());

    let id = MemoryId::new();
    let span = whole_message_span(&pool, "mm1", EvidencePurpose::Assertion).await;
    for round in 0..105 {
        let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();
        let commit = if round == 0 {
            MemoryCommit {
                inserts: vec![item(
                    &id,
                    &conversation_id,
                    MemoryKind::Constraint,
                    span.clone(),
                )],
                processed_through_sequence: 4,
                ..Default::default()
            }
        } else {
            // Later rounds change nothing but still write an event.
            MemoryCommit {
                processed_through_sequence: 4,
                ..Default::default()
            }
        };
        repo.commit_memory(
            &MemoryCommitPreconditions {
                conversation_id: conversation_id.clone(),
                expected_transcript_revision: snapshot.transcript_revision,
                // The round *is* the expected revision: every commit bumps it once.
                expected_memory_revision: round,
                operation_id: format!("op-{round}"),
            },
            &candidate(commit, snapshot.transcript_revision, None),
        )
        .await
        .unwrap();
    }

    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_memory_events WHERE conversation_id = ?",
    )
    .bind(&conversation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        events, 105,
        "every committed event is retained for the conversation"
    );

    for extra in 0..520 {
        let extra_id = format!("mem_extra_{extra:04}");
        sqlx::query(
            "INSERT INTO conversation_memory_items \
                (id, conversation_id, kind, state, label, created_at_sequence, changed_at_sequence, \
                 revision, review, related_item_ids, created_at, updated_at) \
             VALUES (?, ?, 'user_fact', 'active', ?, 1, 1, 0, 'supported', '[]', \
                     '2026-09-19T12:00:00Z', '2026-09-19T12:00:00Z')",
        )
        .bind(&extra_id)
        .bind(&conversation_id)
        .bind(format!("Fact {extra}"))
        .execute(&pool)
        .await
        .unwrap();
    }

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.active_items.len(), 521);
    assert_eq!(after.active_items[0].evidence.len(), 1);
}

/// Commit one extracted item citing `extracted_from` and one citing
/// `user_edited_from` that the user then acted on (the attributes row a
/// verify, scope or correct action writes), with a summary through mm2.
async fn seed_extracted_and_user_items(
    pool: &SqlitePool,
    repo: &ConversationRepository,
    conversation_id: &str,
    extracted_from: &str,
    user_edited_from: &str,
) -> (MemoryId, MemoryId) {
    let snapshot = repo.load_memory_snapshot(conversation_id).await.unwrap();
    let extracted = MemoryId::new();
    let user_edited = MemoryId::new();
    let extracted_span = whole_message_span(pool, extracted_from, EvidencePurpose::Assertion).await;
    let user_span = whole_message_span(pool, user_edited_from, EvidencePurpose::Assertion).await;
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.to_string(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-regen".into(),
        },
        &candidate(
            MemoryCommit {
                inserts: vec![
                    item(
                        &extracted,
                        conversation_id,
                        MemoryKind::Constraint,
                        extracted_span,
                    ),
                    item(
                        &user_edited,
                        conversation_id,
                        MemoryKind::Decision,
                        user_span,
                    ),
                ],
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            Some(SummaryUpdate {
                summary_text: "The user forbade deploying.".into(),
                up_to_message_id: "mm2".into(),
                original_message_count: 2,
                original_tokens: 20,
                summary_tokens: 5,
            }),
        ),
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO conversation_memory_attributes (item_id, verified_at) VALUES (?, ?)")
        .bind(user_edited.as_str())
        .bind("2026-09-23T10:00:00Z")
        .execute(pool)
        .await
        .unwrap();
    (extracted, user_edited)
}

#[tokio::test]
async fn regenerating_a_turn_no_memory_cites_keeps_the_ledger_and_clamps_the_watermark() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    seed_extracted_and_user_items(&pool, &repo, &conversation_id, "mm1", "mm2").await;

    // Regenerate takes back mm3 and mm4; nothing in the ledger cites either.
    repo.take_last_user_turn(&conversation_id)
        .await
        .unwrap()
        .unwrap();

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.state.validity, MemoryValidity::Ready);
    assert_eq!(
        after.active_items.len(),
        2,
        "no rebuild for an uncited delete"
    );
    assert_eq!(
        after.state.processed_through_sequence, 2,
        "the watermark no longer claims the deleted turn"
    );
    assert!(
        after.summary.is_some(),
        "the summary ends before the deleted turn"
    );
}

#[tokio::test]
async fn regenerating_a_cited_turn_rebuilds_extraction_but_keeps_what_the_user_edited() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let (_, user_edited) =
        seed_extracted_and_user_items(&pool, &repo, &conversation_id, "mm3", "mm1").await;

    repo.take_last_user_turn(&conversation_id)
        .await
        .unwrap()
        .unwrap();

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert_eq!(after.state.validity, MemoryValidity::RebuildRequired);
    assert_eq!(after.state.processed_through_sequence, 0);
    assert!(after.summary.is_none());
    let kept: Vec<String> =
        sqlx::query_scalar("SELECT id FROM conversation_memory_items WHERE conversation_id = ?")
            .bind(&conversation_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(kept, vec![user_edited.as_str().to_string()]);
}

/// Commit a summary through `mm4` and a watermark of 4, with no item citing
/// anything: the state consolidation leaves after the second answer.
async fn commit_summary_through_mm4(repo: &ConversationRepository, conversation_id: &str) {
    let snapshot = repo.load_memory_snapshot(conversation_id).await.unwrap();
    assert_eq!(snapshot.summary_through_sequence, None);
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.to_string(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-through-mm4".into(),
        },
        &candidate(
            MemoryCommit {
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            Some(SummaryUpdate {
                summary_text: "Deploys wait for approval; the importer budget is $120.".into(),
                up_to_message_id: "mm4".into(),
                original_message_count: 4,
                original_tokens: 30,
                summary_tokens: 10,
            }),
        ),
    )
    .await
    .unwrap();
    let committed = repo.load_memory_snapshot(conversation_id).await.unwrap();
    assert_eq!(
        committed.summary_through_sequence,
        Some(4),
        "the snapshot says where the summary ends, in the same read as its text"
    );
}

/// Regenerate deletes the latest answer, which is where consolidation ended the
/// summary. With nothing citing it, the summary goes and the ledger stays: the
/// state the compaction job must fold the earlier turns back in from.
#[tokio::test]
async fn deleting_the_summary_boundary_leaves_a_usable_ledger_with_no_summary() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    commit_summary_through_mm4(&repo, &conversation_id).await;

    repo.delete_messages(&conversation_id, &["mm4".to_string()])
        .await
        .unwrap();

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert!(
        after.is_usable(),
        "an uncited delete does not ask for a rebuild"
    );
    assert_eq!(after.summary, None);
    assert_eq!(after.summary_through_sequence, None);
    assert_eq!(
        after.state.processed_through_sequence, 3,
        "the watermark still covers the earlier turn"
    );
}

/// Deleting an early message drops a summary that may repeat it, but leaves the
/// watermark where it was.
#[tokio::test]
async fn deleting_an_early_message_drops_the_summary_but_not_the_watermark() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    commit_summary_through_mm4(&repo, &conversation_id).await;

    repo.delete_messages(&conversation_id, &["mm1".to_string()])
        .await
        .unwrap();

    let after = repo.load_memory_snapshot(&conversation_id).await.unwrap();
    assert!(after.is_usable());
    assert_eq!(after.summary, None);
    assert_eq!(after.summary_through_sequence, None);
    assert_eq!(after.state.processed_through_sequence, 4);
}

/// A user's forget writes the suppression every summary fold redacts with. It
/// comes back for that message in one batched read scoped to the conversation,
/// and cuts exactly the forgotten text. The forgotten item's label is what the
/// summariser is told to leave out.
#[tokio::test]
async fn a_forget_writes_the_suppression_the_summary_fold_redacts_with() {
    use crate::features::conversation::knowledge_dto::KnowledgeRequestDto;
    use lattice_core::domain::conversation::memory::{redact_suppressed, SuppressedSpan};

    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let db = Database::new(pool.clone());
    let repo = ConversationRepository::new(db.clone());
    let snapshot = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let id = MemoryId::new();
    let mut span = whole_message_span(&pool, "mm3", EvidencePurpose::Assertion).await;
    span.start_byte = "Budget is ".len() as u32;
    span.end_byte = span.start_byte + "$120".len() as u32;
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: snapshot.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-forget".into(),
        },
        &candidate(
            MemoryCommit {
                inserts: vec![item(&id, &conversation_id, MemoryKind::UserFact, span)],
                processed_through_sequence: 4,
                ..Default::default()
            },
            snapshot.transcript_revision,
            None,
        ),
    )
    .await
    .unwrap();

    repo.knowledge(&KnowledgeRequestDto {
        conversation_id: conversation_id.clone(),
        action: "forget".into(),
        item_id: Some(id.as_str().to_string()),
        text: None,
        scope: None,
        kind: None,
        valid_from: None,
        valid_until: None,
        offset: None,
    })
    .await
    .unwrap();

    let ids = vec![
        "mm1".to_string(),
        "mm3".to_string(),
        "not-a-message".to_string(),
    ];
    let spans = repo
        .memory_suppressed_spans(&conversation_id, &ids)
        .await
        .unwrap();
    assert_eq!(spans.len(), 1, "one forgotten span, in mm3");
    assert_eq!(spans[0].message_id, "mm3");
    let content: String =
        sqlx::query_scalar("SELECT content FROM conversation_messages WHERE id = 'mm3'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let refs: Vec<&SuppressedSpan> = spans.iter().collect();
    assert_eq!(
        redact_suppressed(&content, &refs),
        "Budget is [forgotten] for the importer."
    );

    let other = repo.create_conversation("Other", None).await.unwrap();
    assert!(
        repo.memory_suppressed_spans(&other.id.to_string(), &ids)
            .await
            .unwrap()
            .is_empty(),
        "another conversation cannot read them by message id"
    );

    assert_eq!(
        repo.memory_forgotten_labels(&conversation_id)
            .await
            .unwrap(),
        vec!["Approval required before deploy".to_string()]
    );
    assert!(
        repo.memory_forgotten_labels(&other.id.to_string())
            .await
            .unwrap()
            .is_empty(),
        "another conversation's forgotten facts stay its own"
    );
}

#[tokio::test]
async fn a_busy_store_makes_a_memory_commit_a_busy_error() {
    use crate::features::conversation::memory::CompactionError;
    use lattice_core::shared::error::AppError;

    let options =
        <sqlx::sqlite::SqliteConnectOptions as std::str::FromStr>::from_str("sqlite::memory:")
            .unwrap();
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(100))
        .connect_lazy_with(options);
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let _held = pool.acquire().await.unwrap();

    let error = repo
        .commit_memory(
            &MemoryCommitPreconditions {
                conversation_id: "conv-busy".into(),
                operation_id: "busy".into(),
                expected_memory_revision: 0,
                expected_transcript_revision: 0,
            },
            &candidate(MemoryCommit::default(), 0, None),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(
            AppError::from(CompactionError::Commit(error)),
            AppError::DatabaseBusy(_)
        ),
        "a pool admission timeout must stay a busy error"
    );
}

/// An answer saved with two references: memory reads it, cuts spans on it and
/// commits evidence over it without the handles, while the stored text keeps them.
async fn seed_answer_with_references(pool: &SqlitePool) -> (String, String) {
    let content = "Deploys need approval [s1] from the lead [s2].";
    seed_message(
        pool,
        "conv-mem",
        "mm5",
        "assistant",
        content,
        10,
        "2026-09-01T10:00:00Z",
    )
    .await;
    let first = content.find("[s1]").unwrap();
    let second = content.find("[s2]").unwrap();
    let metadata = serde_json::json!({"references": [
        {"start": first, "end": first + 4, "prefix": "s", "number": 1},
        {"start": second, "end": second + 4, "prefix": "s", "number": 2},
    ]});
    sqlx::query("UPDATE conversation_messages SET metadata = ? WHERE id = 'mm5'")
        .bind(metadata.to_string())
        .execute(pool)
        .await
        .unwrap();
    (
        content.to_string(),
        "Deploys need approval from the lead.".to_string(),
    )
}

#[tokio::test]
async fn memory_reads_an_answer_without_its_references_and_a_legacy_message_as_saved() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let (stored, clean) = seed_answer_with_references(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));

    let page = repo
        .page_memory_source_messages(&conversation_id, 0, 100, SourceReadLimits::DEFAULT)
        .await
        .unwrap();
    let answer = page.messages.iter().find(|m| m.id == "mm5").unwrap();
    assert_eq!(answer.content, clean);
    assert_eq!(answer.content_digest, compute_digest(&clean));
    let legacy = page.messages.iter().find(|m| m.id == "mm2").unwrap();
    assert_eq!(legacy.content, "Understood, I will wait.");
    assert_eq!(
        legacy.content_digest,
        compute_digest("Understood, I will wait.")
    );

    let ids = vec!["mm5".to_string()];
    let raw = repo
        .read_memory_messages(&conversation_id, &ids, SourceReadLimits::DEFAULT)
        .await
        .unwrap();
    assert_eq!(
        raw[0].content, stored,
        "the turn's own readers keep the handles"
    );
    assert_eq!(raw[0].references.len(), 2);

    let spans = [SourceSpanRef {
        message_id: "mm5".into(),
        start_byte: 0,
        end_byte: "Deploys need approval from".len() as u32,
    }];
    let resolved = repo
        .read_memory_source_spans(&conversation_id, &spans, SourceReadLimits::DEFAULT)
        .await
        .unwrap();
    assert_eq!(
        resolved[0].text.as_deref(),
        Some("Deploys need approval from")
    );
}

#[tokio::test]
async fn a_commit_accepts_evidence_cut_on_an_answer_without_its_references() {
    let pool = create_test_pool().await;
    setup_schema(&pool).await;
    let conversation_id = seed_memory_thread(&pool).await;
    let (_, clean) = seed_answer_with_references(&pool).await;
    let repo = ConversationRepository::new(Database::new(pool.clone()));
    let before = repo.load_memory_snapshot(&conversation_id).await.unwrap();

    let span = EvidenceSpan {
        message_id: "mm5".into(),
        sequence: 5,
        role: SourceRole::Assistant,
        start_byte: 0,
        end_byte: clean.len() as u32,
        content_digest: compute_digest(&clean),
        purpose: EvidencePurpose::Assertion,
    };
    let id = MemoryId::new();
    let commit = MemoryCommit {
        inserts: vec![item(&id, &conversation_id, MemoryKind::Constraint, span)],
        updates: Vec::new(),
        summary: None,
        processed_through_sequence: 5,
    };
    repo.commit_memory(
        &MemoryCommitPreconditions {
            conversation_id: conversation_id.clone(),
            expected_transcript_revision: before.transcript_revision,
            expected_memory_revision: 0,
            operation_id: "op-clean".into(),
        },
        &candidate(commit, before.transcript_revision, None),
    )
    .await
    .expect("evidence on the text memory reads commits");
}
