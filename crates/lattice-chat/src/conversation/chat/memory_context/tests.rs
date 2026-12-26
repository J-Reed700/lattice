//! Turn assembly against a real database.
//!
//! Uses the production repository and migration rather than a fake port: the
//! things most worth checking here are that the switch actually gates the path
//! and that a real snapshot plus real recall reach the assembler intact.

use super::*;
use crate::conversation::repository::ConversationRepository;
use crate::testing::MockLLMPort;
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
use lattice_core::shared::persistence::Database;
use sqlx::SqlitePool;

async fn database() -> SqlitePool {
    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&pool)
        .await
        .unwrap();
    pool
}

/// A conversation with `count` turns, written through the production path so
/// sequences and digests are allocated the way they are in production.
async fn seed(db: &Database, count: usize) -> String {
    let repository = ConversationRepository::new(db.clone());
    let conversation = repository
        .create_conversation("Memory turn", None)
        .await
        .unwrap();
    let id = conversation.id.to_string();
    for index in 0..count {
        let (role, content) = if index == 0 {
            (
                lattice_core::domain::conversation::MessageRole::User,
                "Do not deploy until I approve.".to_string(),
            )
        } else if index % 2 == 1 {
            (
                lattice_core::domain::conversation::MessageRole::Assistant,
                format!("Answer {index}."),
            )
        } else {
            (
                lattice_core::domain::conversation::MessageRole::User,
                format!("Question {index}."),
            )
        };
        repository
            .add_message(&id, role, &content, 10, None)
            .await
            .unwrap();
    }
    id
}

/// Commit one mandatory constraint quoting the first message.
async fn record_constraint(pool: &SqlitePool, db: &Database, conversation_id: &str) {
    record_constraint_through(pool, db, conversation_id, None).await;
}

async fn record_constraint_through(
    pool: &SqlitePool,
    db: &Database,
    conversation_id: &str,
    through: Option<i64>,
) {
    use lattice_core::application::ports::conversation_memory::{
        MemoryCommitCandidate, MemoryCommitPreconditions, SummaryUpdate,
    };
    use lattice_core::domain::conversation::memory::{
        compute_digest, EvidencePurpose, EvidenceSpan, MemoryCommit, MemoryId, MemoryItem,
        MemoryKind, MemoryReview, MemoryState, SourceRole,
    };

    let repository = ConversationRepository::new(db.clone());
    let snapshot = repository
        .load_memory_snapshot(conversation_id)
        .await
        .unwrap();

    #[derive(sqlx::FromRow)]
    struct Row {
        id: String,
        content: String,
        sequence: i64,
    }
    let first = sqlx::query_as::<_, Row>(
        "SELECT id, content, sequence FROM conversation_messages \
         WHERE conversation_id = ? ORDER BY sequence ASC LIMIT 1",
    )
    .bind(conversation_id)
    .fetch_one(pool)
    .await
    .unwrap();

    let item = MemoryItem {
        id: MemoryId::new(),
        conversation_id: conversation_id.to_string(),
        kind: MemoryKind::Constraint,
        state: MemoryState::Active,
        label: "Approval required before deploy".into(),
        evidence: vec![EvidenceSpan {
            message_id: first.id.clone(),
            sequence: first.sequence,
            role: SourceRole::User,
            start_byte: 0,
            end_byte: first.content.len() as u32,
            content_digest: compute_digest(&first.content),
            purpose: EvidencePurpose::Assertion,
        }],
        created_at_sequence: first.sequence,
        changed_at_sequence: first.sequence,
        superseded_by: None,
        revision: 0,
        review: MemoryReview::Supported,
        related_item_ids: Vec::new(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };

    repository
        .commit_memory(
            &MemoryCommitPreconditions {
                conversation_id: conversation_id.to_string(),
                expected_transcript_revision: snapshot.transcript_revision,
                expected_memory_revision: 0,
                operation_id: "seed".into(),
            },
            &MemoryCommitCandidate {
                commit: MemoryCommit {
                    inserts: vec![item],
                    updates: Vec::new(),
                    summary: None,
                    processed_through_sequence: through.unwrap_or(snapshot.latest_sequence),
                },
                summary: Some(SummaryUpdate {
                    summary_text: "The user is setting up a deployment workflow.".into(),
                    up_to_message_id: first.id,
                    original_message_count: 2,
                    original_tokens: 20,
                    summary_tokens: 6,
                }),
                source_message_ids: Vec::new(),
                transcript_revision: snapshot.transcript_revision,
                extractor_model_identity: Some("test".into()),
                extractor_prompt_version: Some("v1".into()),
                validator_version: Some("v1".into()),
                operation: "seed".into(),
            },
        )
        .await
        .unwrap();
}

/// More turns than the mock model's recent-history pool holds verbatim, so
/// the oldest must be compacted before a turn may use the plan.
const LONG_CONVERSATION: usize = 400;

/// The default estimate, as the plan counts candidates.
fn estimate(text: &str) -> usize {
    lattice_core::application::ports::llm_port::estimate_tokens(text)
}

fn llm() -> Arc<dyn LLMPort> {
    Arc::new(MockLLMPort::new())
}

#[tokio::test]
async fn the_switch_being_off_leaves_the_existing_path_entirely_alone() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let id = seed(&db, 6).await;
    record_constraint(&pool, &db, &id).await;
    let repository = ConversationRepository::new(db.clone());

    let built = build_memory_plan(
        &repository,
        &repository,
        &llm(),
        &id,
        "You are helpful.",
        "What is the status?",
        0,
        Vec::new(),
        false,
    )
    .await
    .unwrap();
    assert!(
        built.is_none(),
        "nothing may be assembled while the rollout switch is off"
    );
}

#[tokio::test]
async fn a_conversation_without_memory_is_checked_and_keeps_its_raw_history() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let id = seed(&db, 4).await;
    let repository = ConversationRepository::new(db.clone());

    let built = build_memory_plan(
        &repository,
        &repository,
        &llm(),
        &id,
        "You are helpful.",
        "What is the status?",
        0,
        Vec::new(),
        true,
    )
    .await
    .unwrap();
    let plan = built
        .expect("enabled memory always checks source coverage")
        .plan;
    assert!(!plan.compaction_required);
    assert!(plan.messages.iter().any(|message| matches!(message,
        lattice_core::application::ports::llm_port::CompletionInput::Message { content, .. }
            if content == "Do not deploy until I approve."
    )));
}

#[tokio::test]
async fn a_long_conversation_that_was_never_compacted_still_asks_for_compaction() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    // More messages than the candidate window and no ledger: the assembler is
    // still consulted, so the oldest messages falling out of reach is reported.
    let id = seed(&db, LONG_CONVERSATION).await;
    let repository = ConversationRepository::new(db.clone());

    let built = build_memory_plan(
        &repository,
        &repository,
        &llm(),
        &id,
        "You are helpful.",
        "What is the status?",
        0,
        Vec::new(),
        true,
    )
    .await
    .unwrap()
    .expect("source out of the assembler's reach must engage the memory path");

    assert!(
        built.plan.compaction_required,
        "messages neither in the ledger nor in the window have nothing standing in for them"
    );
}

/// Pools end to end: what the user said in one chat is in the prompt of another
/// chat in its pool when it bears on the turn, and only then.
#[tokio::test]
async fn a_fact_from_another_chat_in_the_pool_reaches_a_prompt_it_bears_on() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let repository = ConversationRepository::new(db.clone());
    let source = seed(&db, 2).await;
    let elsewhere = seed(&db, 2).await;
    repository
        .knowledge(&crate::conversation::knowledge_dto::KnowledgeRequestDto {
            conversation_id: source,
            action: "remember".into(),
            item_id: None,
            text: Some("My interview is on Friday.".into()),
            scope: None,
            kind: None,
            valid_from: None,
            valid_until: None,
            offset: None,
        })
        .await
        .unwrap();
    let prompt = |message: &'static str| {
        let repository = &repository;
        let elsewhere = &elsewhere;
        async move {
            build_memory_plan(
                repository,
                repository,
                &llm(),
                elsewhere,
                "You are helpful.",
                message,
                0,
                Vec::new(),
                true,
            )
            .await
            .unwrap()
            .expect("the plan assembles")
            .plan
            .tokenizable_text()
        }
    };

    assert!(prompt("How long is my interview?")
        .await
        .contains("My interview is on Friday."));
    assert!(!prompt("Rename this variable.")
        .await
        .contains("My interview is on Friday."));
}

#[tokio::test]
async fn a_recorded_constraint_reaches_the_prompt_with_its_exact_words() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let id = seed(&db, 8).await;
    record_constraint(&pool, &db, &id).await;
    let repository = ConversationRepository::new(db.clone());

    let built = build_memory_plan(
        &repository,
        &repository,
        &llm(),
        &id,
        "You are helpful.",
        "Can you ship it now?",
        0,
        Vec::new(),
        true,
    )
    .await
    .unwrap()
    .expect("a conversation with memory assembles a plan");

    let rendered: Vec<(String, String)> = built
        .plan
        .messages
        .iter()
        .map(|message| match message {
            lattice_core::application::ports::llm_port::CompletionInput::Message {
                role,
                content,
            } => (role.clone(), content.clone()),
            other => panic!("unexpected native input {other:?}"),
        })
        .collect();

    // The constraint is present, quoted, and attributed to the user, in the
    // final message ahead of the request.
    let (role, last) = rendered.last().unwrap();
    assert_eq!(role, "user");
    let requirement = last
        .find("[recorded requirements")
        .expect("the constraint must reach the prompt");
    assert!(last[requirement..].contains("Do not deploy until I approve."));

    // The whole conversation fits, so every message the summary covers is
    // carried verbatim and the summary stays out.
    assert!(!rendered
        .iter()
        .any(|(_, content)| content.contains("[generated summary")));

    // The current input closes the final message and appears once.
    assert!(last.ends_with("[current message]\nCan you ship it now?"));
    assert_eq!(
        rendered
            .iter()
            .filter(|(_, content)| content.contains("Can you ship it now?"))
            .count(),
        1
    );

    assert_eq!(built.plan.accounting.active_mandatory_count, 1);
    assert!(built.plan.accounting.fits());
    assert!(built.plan.max_output_tokens > 0);
    assert_eq!(built.plan.memory_revision, 1);
}

#[tokio::test]
async fn the_summary_is_carried_as_assistant_context_once_older_turns_are_out_of_reach() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let id = seed(&db, LONG_CONVERSATION).await;
    record_constraint(&pool, &db, &id).await;
    let repository = ConversationRepository::new(db.clone());

    let built = build_memory_plan(
        &repository,
        &repository,
        &llm(),
        &id,
        "You are helpful.",
        "Can you ship it now?",
        0,
        Vec::new(),
        true,
    )
    .await
    .unwrap()
    .expect("a plan");

    let summary = built
        .plan
        .messages
        .iter()
        .find_map(|message| match message {
            lattice_core::application::ports::llm_port::CompletionInput::Message {
                role,
                content,
            } if content.starts_with("[generated summary") => Some(role.clone()),
            _ => None,
        })
        .expect("older turns have nothing else standing in for them");
    assert_eq!(summary, "assistant", "a summary is never policy");
}

#[tokio::test]
async fn a_failed_assistant_message_is_not_replayed_as_an_answer() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let id = seed(&db, 6).await;
    record_constraint(&pool, &db, &id).await;
    // Mark one assistant message failed: it is not an answer that was returned.
    sqlx::query(
        "UPDATE conversation_messages SET status = 'failed' \
         WHERE conversation_id = ? AND role = 'assistant' AND sequence = 2",
    )
    .bind(&id)
    .execute(&pool)
    .await
    .unwrap();
    let repository = ConversationRepository::new(db.clone());

    let built = build_memory_plan(
        &repository,
        &repository,
        &llm(),
        &id,
        "You are helpful.",
        "Continue.",
        0,
        Vec::new(),
        true,
    )
    .await
    .unwrap()
    .expect("a plan");

    // A status change alters what the prompt may carry, so it bumps the
    // transcript revision — but it does not touch message *content*, so every
    // evidence span still resolves and the ledger stays usable. Invalidating
    // here would throw away a correct ledger on every ordinary turn completion.
    let state = repository.load_memory_state(&id).await.unwrap();
    assert_eq!(
        state.validity,
        lattice_core::domain::conversation::memory::MemoryValidity::Ready,
        "a status change must not invalidate memory whose evidence is unmoved"
    );

    let rendered: Vec<String> = built
        .plan
        .messages
        .iter()
        .filter_map(|message| match message {
            lattice_core::application::ports::llm_port::CompletionInput::Message {
                content,
                ..
            } => Some(content.clone()),
            _ => None,
        })
        .collect();
    assert!(
        !rendered.iter().any(|content| content == "Answer 1."),
        "a failed assistant output is not an answer that was returned, so it must not be \
         replayed as one"
    );
    // The user's own turns are unaffected.
    assert!(rendered.iter().any(|content| content == "Question 2."));
}

#[tokio::test]
async fn recall_availability_is_reported_even_when_nothing_was_found() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let id = seed(&db, 8).await;
    record_constraint(&pool, &db, &id).await;
    let repository = ConversationRepository::new(db.clone());

    let built = build_memory_plan(
        &repository,
        &repository,
        &llm(),
        &id,
        "You are helpful.",
        "zzzzqqqq nonexistent terminology",
        0,
        Vec::new(),
        true,
    )
    .await
    .unwrap()
    .expect("a plan");

    assert!(
        !built.recall_note.is_empty(),
        "the availability flag is rendered whether or not anything was found"
    );
    // A miss must be stated as a miss, with the hedge attached: "found nothing"
    // and "the user never said it" are different claims, and the note has to be
    // the first one.
    let note = built.recall_note.to_lowercase();
    assert!(note.contains("found nothing"), "{}", built.recall_note);
    assert!(
        note.contains("not evidence"),
        "a no-hit note must say it is not proof of absence: {}",
        built.recall_note
    );
    assert!(
        built.plan.messages.iter().any(|message| matches!(
            message,
            lattice_core::application::ports::llm_port::CompletionInput::Message { role, content }
                if role == "user"
                    && content.contains("Automatic recall status")
                    && content.contains("found nothing")
                    && content.contains("not new requests")
        )),
        "the availability note must reach generation as historical user context"
    );
}

#[tokio::test]
async fn an_oversized_current_message_is_an_error_rather_than_a_clipped_instruction() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let id = seed(&db, 8).await;
    record_constraint(&pool, &db, &id).await;
    let repository = ConversationRepository::new(db.clone());

    // MockLLMPort advertises a small window; a message far larger than it cannot
    // be carried, and must not be silently shortened into a different request.
    let huge = "word ".repeat(200_000);
    let error = build_memory_plan(
        &repository,
        &repository,
        &llm(),
        &id,
        "You are helpful.",
        &huge,
        0,
        Vec::new(),
        true,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            error,
            lattice_core::shared::error::AppError::InvalidInput(_)
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn recent_candidates_over_the_byte_cap_keep_the_newest_and_only_flag_unprocessed_source() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let repository = ConversationRepository::new(db.clone());
    let id = repository
        .create_conversation("Big pastes", None)
        .await
        .unwrap()
        .id
        .to_string();
    // 64 messages of 20 KB: 1.28 MB, past one source page and far past a
    // thousand-token recent-history pool.
    for index in 0..64 {
        let role = if index % 2 == 0 {
            lattice_core::domain::conversation::MessageRole::User
        } else {
            lattice_core::domain::conversation::MessageRole::Assistant
        };
        let content = format!("{index:04} {}", "x".repeat(20 * 1024));
        repository
            .add_message(&id, role, &content, 10, None)
            .await
            .unwrap();
    }
    let snapshot = repository.load_memory_snapshot(&id).await.unwrap();
    let latest = snapshot.latest_sequence;

    // The ledger covers all but the last three messages.
    let RecentCandidates {
        messages: recent,
        unread_source: unread,
        reaches_start,
    } = load_recent(&repository, &id, &snapshot, latest - 3, 1_000, &estimate)
        .await
        .unwrap();
    assert!(!unread, "source the ledger covers is not missing");
    assert!(
        !reaches_start,
        "a capped read does not hold the first message, so the summary must stay available"
    );
    assert_eq!(
        recent.last().unwrap().sequence,
        latest,
        "the newest is kept"
    );
    assert!(
        recent.len() < 64,
        "reading stops once the pool is outweighed"
    );
    assert!(recent.first().unwrap().sequence <= latest - 3);

    // Without a ledger, the same cut really does leave source unaccounted for.
    let unread = load_recent(&repository, &id, &snapshot, 0, 1_000, &estimate)
        .await
        .unwrap()
        .unread_source;
    assert!(unread);
}

mod preparation;

/// A backend whose tokenizer reads twice as many tokens as the default
/// estimate: two characters a token, as dense code or non-English text does.
struct DenseTokenizer;

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for DenseTokenizer {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        Ok(CompletionResponse::from_text(
            self.respond(request.user_text()).await?,
        ))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for DenseTokenizer {
    fn model_name(&self) -> &str {
        "dense"
    }

    fn max_context_tokens(&self) -> usize {
        8_192
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::TokenCounting for DenseTokenizer {
    async fn count_tokens_exact(&self, text: &str) -> Result<usize> {
        Ok(text.chars().count().div_ceil(2))
    }

    fn counts_tokens_exactly(&self) -> bool {
        true
    }
}

impl lattice_core::application::ports::BackendTelemetry for DenseTokenizer {}

impl lattice_core::application::ports::PromptCacheControl for DenseTokenizer {}
impl DenseTokenizer {
    async fn respond(&self, _prompt: &str) -> Result<String> {
        Ok(String::new())
    }
}

fn plan_with(content: &str, input_budget: usize) -> ContextPlan {
    use lattice_core::application::services::context_assembler::{
        ContextAccounting, RecallDiagnostics,
    };
    ContextPlan {
        messages: vec![
            lattice_core::application::ports::llm_port::CompletionInput::Message {
                role: "user".into(),
                content: content.into(),
            },
        ],
        memory_revision: 0,
        transcript_revision: 0,
        accounting: ContextAccounting {
            input_budget,
            accounting_method: Some(TokenAccounting::Estimated),
            ..Default::default()
        },
        retrieval: RecallDiagnostics::default(),
        compaction_required: false,
        summary_refold: None,
        max_output_tokens: 512,
        used_memory_ids: Vec::new(),
    }
}

#[tokio::test]
async fn the_final_fit_is_decided_on_the_backends_own_token_count() {
    let llm: Arc<dyn LLMPort> = Arc::new(DenseTokenizer);
    let replanned = std::sync::atomic::AtomicBool::new(false);

    // 400 characters: 100 tokens estimated, 200 counted. Fits a 1 000 budget.
    let settled = settle_exact_count(&llm, plan_with(&"x".repeat(396), 1_000), 50, |_| {
        replanned.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(plan_with("", 1_000))
    })
    .await
    .unwrap();
    assert!(!replanned.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        settled.accounting.accounting_method,
        Some(TokenAccounting::Exact)
    );
    let text_tokens = settled.tokenizable_text().chars().count().div_ceil(2);
    assert_eq!(
        settled.accounting.total_input,
        text_tokens
            + lattice_core::application::services::context_assembler::MESSAGE_FRAMING_TOKENS
            + 50
    );
}

#[tokio::test]
async fn a_plan_the_estimate_undercounted_is_planned_again_at_the_measured_ratio() {
    let llm: Arc<dyn LLMPort> = Arc::new(DenseTokenizer);
    let seen_scale = std::sync::Mutex::new(None);

    // 4 000 characters: ~1 000 estimated, ~2 000 counted, against a 1 500 budget.
    let settled = settle_exact_count(&llm, plan_with(&"x".repeat(3_996), 1_500), 0, |counter| {
        *seen_scale.lock().unwrap() = Some(counter("abcdefgh"));
        Ok(plan_with(&"x".repeat(1_996), 1_500))
    })
    .await
    .unwrap();
    assert_eq!(
        *seen_scale.lock().unwrap(),
        Some(4),
        "the re-plan counts eight characters as four tokens, not two"
    );
    assert!(settled.accounting.fits(), "{:?}", settled.accounting);
    assert_eq!(
        settled.accounting.accounting_method,
        Some(TokenAccounting::Exact)
    );
}

/// The chat turn renders its passages into the message. Charged as part of
/// the message they could only refuse a turn whose window was too small for
/// all of them; handed over as evidence, they are cut to fit.
#[tokio::test]
async fn evidence_rendered_into_the_message_is_cut_to_fit_instead_of_refusing_the_turn() {
    let pool = database().await;
    let db = Database::new(pool.clone());
    let id = seed(&db, 4).await;
    let repository = ConversationRepository::new(db.clone());
    let today = chrono::NaiveDate::from_ymd_opt(2026, 10, 13).unwrap();
    let bare = "Question: what does the runbook say about rollbacks?";
    let render = |keep: usize| {
        let passages: Vec<String> = (1..=keep)
            .map(|rank| format!("[{rank}] {}", "fact ".repeat(150)))
            .collect();
        format!("{}\n\n{bare}", passages.join("\n\n"))
    };

    let whole = render(20);
    let refused = build_memory_plan_for_query(
        &repository,
        &repository,
        &llm(),
        &id,
        TurnPrompt {
            system_policy: "You are helpful.",
            current_input: &whole,
            inline_evidence: None,
            tool_schema_tokens: 600,
            document_evidence: Vec::new(),
            replay: None,
        },
        true,
        bare,
        today,
    )
    .await;
    assert!(
        matches!(refused, Err(AppError::InvalidInput(_))),
        "{refused:?}"
    );

    let built = build_memory_plan_for_query(
        &repository,
        &repository,
        &llm(),
        &id,
        TurnPrompt {
            system_policy: "You are helpful.",
            current_input: bare,
            inline_evidence: Some(InlineEvidence {
                items: 20,
                render: &render,
            }),
            tool_schema_tokens: 600,
            document_evidence: Vec::new(),
            replay: None,
        },
        true,
        bare,
        today,
    )
    .await
    .unwrap()
    .expect("the switch is on");
    let accounting = &built.plan.accounting;
    assert!(accounting.fits(), "{accounting:?}");
    assert!(
        (1..20).contains(&accounting.inline_evidence_kept),
        "{accounting:?}"
    );
    let Some(lattice_core::application::ports::llm_port::CompletionInput::Message {
        content, ..
    }) = built.plan.messages.last()
    else {
        panic!("a final message");
    };
    assert!(content.contains("[1] fact"));
    assert!(content.ends_with(bare));
}
