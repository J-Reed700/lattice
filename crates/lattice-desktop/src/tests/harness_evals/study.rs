//! Shipped Study Flashcard harness evaluation: drives the real
//! `lattice_learning::recall::study_service::generate_deck` (real `StudyDeck`
//! model contract, sentence-unit citation verification, 4-distractor
//! validation, and SQLite `StudyRepository` persistence) against
//! `evals/study/flashcard-sources-v1.json`.

use crate::infrastructure::persistence::database::{initialize_database, DatabaseConnection};
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::{AppError, Result};
use lattice_learning::lessons::reference_collection::test_support::FakeLibrary;
use lattice_learning::recall::study_dto::{GenerateStudyDeckRequestDto, StudyCardDto};
use lattice_learning::recall::study_repository::StudyRepository;
use lattice_learning::recall::study_service as service;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
struct StudyDataset {
    sources: Vec<StudyEvalSource>,
}

#[derive(Debug, Deserialize)]
struct StudyEvalSource {
    id: String,
    title: String,
    target_count: usize,
    passage: String,
}

#[derive(Debug, Serialize)]
struct ExportedCard {
    format: &'static str,
    question: String,
    answer: String,
    options: Vec<String>,
    correct_index: usize,
    source_excerpt: String,
    explanation: String,
    topic: String,
}

#[derive(Debug, Serialize)]
struct StudyEvalRow {
    source_id: String,
    cards: Vec<ExportedCard>,
    elapsed_ms: u128,
}

fn dataset_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals/study/flashcard-sources-v1.json")
}

fn export_card(card: StudyCardDto) -> ExportedCard {
    ExportedCard {
        format: "quiz",
        question: card.question,
        answer: card.answer,
        options: card.options,
        correct_index: card.correct_index,
        source_excerpt: card.source.excerpt,
        explanation: card.explanation,
        topic: card.topic,
    }
}

async fn run_study_source(
    repo: &StudyRepository,
    llm: &dyn LLMPort,
    source: &StudyEvalSource,
) -> Result<StudyEvalRow> {
    let started = std::time::Instant::now();
    let doc_id = uuid::Uuid::new_v4().to_string();
    let library = FakeLibrary::default().with_document(&doc_id, &[source.passage.as_str()]);
    let deck = service::generate_deck(
        repo,
        &library,
        llm,
        GenerateStudyDeckRequestDto {
            title: source.title.clone(),
            document_ids: vec![doc_id],
            focus: String::new(),
            study_goal: String::new(),
            count: source.target_count.clamp(2, 12),
        },
    )
    .await?;

    // Round-trip through SQLite to verify full persistence + retrieval fidelity.
    let persisted = repo.get(&deck.id).await?;
    assert_eq!(persisted.cards.len(), deck.cards.len());

    Ok(StudyEvalRow {
        source_id: source.id.clone(),
        cards: persisted.cards.into_iter().map(export_card).collect(),
        elapsed_ms: started.elapsed().as_millis(),
    })
}

#[tokio::test]
async fn study_production_harness_generates_and_persists_cards_for_eval_sources() -> Result<()> {
    use crate::features::llm::llama_cpp::LlamaCppLlm;
    use lattice_core::application::contracts::settings::{LLMSettingsDto, LlamaCppSettingsDto};
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};

    let dataset: StudyDataset = serde_json::from_str(&std::fs::read_to_string(dataset_path())?)?;
    assert_eq!(dataset.sources.len(), 13);
    let source = &dataset.sources[0];

    let dir = tempfile::tempdir()?;
    let db = DatabaseConnection::new(dir.path().join("study-eval.db")).await?;
    initialize_database(db.database()).await?;
    let repo = StudyRepository::new(db.database().clone());

    let wrong = |texts: [&str; 4]| texts.map(|text| json!({ "text": text }));
    let response = json!({"items": [
        {
            "question": "Under Linux epoll level-triggered mode, when does epoll_wait continue reporting a file descriptor as ready?",
            "answer": "Whenever unread bytes remain in the kernel receive buffer",
            "distractors": wrong([
                "Only once per socket connection",
                "Only after EAGAIN is returned",
                "Only when the receive buffer is completely empty",
                "Only when POSIX AIO threads wake up"
            ]),
            "explanation": "Level-triggered mode re-notifies whenever unread bytes remain queued in the kernel receive buffer.",
            "sourceIds": ["u2"],
            "topic": "Level-triggered epoll"
        },
        {
            "question": "When using EPOLLET edge-triggered mode, how must callers read a ready file descriptor to avoid missing queued bytes?",
            "answer": "Configure it as non-blocking and drain in a loop until EAGAIN or EWOULDBLOCK",
            "distractors": wrong([
                "Perform a single blocking read call per wakeup",
                "Close and reopen the descriptor after each packet",
                "Sleep 10 milliseconds before reading",
                "Switch to level-triggered mode before every read"
            ]),
            "explanation": "Partial reads under EPOLLET do not re-arm notification, so callers must drain non-blocking descriptors until EAGAIN or EWOULDBLOCK.",
            "sourceIds": ["u4"],
            "topic": "Edge-triggered drain loop"
        },
        {
            "question": "What triggers a notification in Linux epoll edge-triggered (EPOLLET) mode?",
            "answer": "Arrival of new data or a state transition",
            "distractors": wrong([
                "Any unread bytes still sitting in the buffer",
                "A periodic 10 ms kernel timer",
                "Calling close on a sibling descriptor",
                "Resizing the buffer to 64 KiB"
            ]),
            "explanation": "Edge-triggered mode notifies only on new data arrival or a state transition, not merely because unread bytes remain.",
            "sourceIds": ["u3"],
            "topic": "Edge-triggered readiness"
        }
    ]})
    .to_string();

    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content":response},"finish_reason":"stop"}]})
        )))
        .expect(1)
        .mount(&server)
        .await;

    let llm = LlamaCppLlm::new(
        &LLMSettingsDto {
            llama_cpp: LlamaCppSettingsDto {
                url: server.uri(),
                model: "scripted-study".into(),
                auth_header_name: String::new(),
            },
            ..Default::default()
        },
        None,
    )?
    .into_port()
    .await;

    let row = run_study_source(&repo, llm.as_ref(), source).await?;
    assert_eq!(row.source_id, source.id);
    assert_eq!(row.cards.len(), 3);
    for card in &row.cards {
        assert_eq!(card.options.len(), 5);
        assert_eq!(card.options[card.correct_index], card.answer);
        assert!(source.passage.contains(&card.source_excerpt));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and LATTICE_STUDY_EVAL_OUT; makes real model requests"]
async fn live_study_eval() -> Result<()> {
    let out_path = std::env::var("LATTICE_STUDY_EVAL_OUT").map_err(|_| {
        AppError::InvalidConfig("Set LATTICE_STUDY_EVAL_OUT to the JSONL output file path.".into())
    })?;
    let dataset: StudyDataset = serde_json::from_str(&std::fs::read_to_string(dataset_path())?)?;
    let llm: Arc<dyn LLMPort> = crate::tests::live_llama_cpp::live_model().await?;

    let dir = tempfile::tempdir()?;
    let db = DatabaseConnection::new(dir.path().join("study-live-eval.db")).await?;
    initialize_database(db.database()).await?;
    let repo = StudyRepository::new(db.database().clone());

    let mut lines = Vec::with_capacity(dataset.sources.len());
    for (idx, source) in dataset.sources.iter().enumerate() {
        let row = run_study_source(&repo, llm.as_ref(), source).await?;
        println!(
            "[{}/{}] {} cards={} {}ms",
            idx + 1,
            dataset.sources.len(),
            row.source_id,
            row.cards.len(),
            row.elapsed_ms
        );
        lines.push(serde_json::to_string(&row)?);
    }
    std::fs::write(&out_path, format!("{}\n", lines.join("\n")))?;
    Ok(())
}
