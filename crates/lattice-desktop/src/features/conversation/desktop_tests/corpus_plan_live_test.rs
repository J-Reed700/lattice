use crate::features::conversation::chat::retrieval::corpus_plan::*;
use crate::features::conversation::repository::ConversationRepository;
use crate::features::search::use_cases::HybridSearchUseCase;
use lattice_core::application::services::model_contract::legacy;
use lattice_core::shared::persistence::Database;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[ignore = "requires LATTICE_RETRIEVAL_DB, LATTICE_LLAMACPP_SETTINGS and LATTICE_RETRIEVAL_REPORT"]
async fn live_corpus_retrieval_and_answer() {
    use crate::features::llm::llama_cpp::LlamaCppLlm;
    use crate::features::search::engine::text_search::SqliteTextSearch;
    use lattice_core::application::ports::EmbeddingPort;
    use lattice_index::vector_index::USearchVectorIndex;

    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(std::env::var("LATTICE_RETRIEVAL_DB").unwrap())
                .read_only(true),
        )
        .await
        .unwrap();
    let model_path: String =
        sqlx::query_scalar("SELECT base_path FROM models WHERE is_active_for_embedding=1")
            .fetch_one(&pool)
            .await
            .unwrap();
    let embedding = Arc::new(
        crate::interfaces::di::modules::standalone::open_gguf(std::path::Path::new(&model_path))
            .await
            .unwrap(),
    );
    let rows: Vec<(String, Vec<u8>, String, String, String)> = sqlx::query_as("SELECT c.id, e.embedding, c.content, c.document_id, COALESCE(NULLIF(c.contextualized_content,''),c.content) FROM text_chunks c JOIN text_embeddings e ON e.chunk_id=c.id WHERE e.model_name=? ORDER BY c.document_id,c.chunk_index")
        .bind(EmbeddingPort::model_identity(embedding.as_ref())).fetch_all(&pool).await.unwrap();
    assert!(
        !rows.is_empty(),
        "active model fingerprint has no matching vectors"
    );
    let mut minimum_cosine = 1.0_f32;
    for row in rows.iter().step_by((rows.len() / 12).max(1)).take(12) {
        let fresh = embedding.embed_single(&row.4).await.unwrap();
        let stored =
            lattice_core::shared::persistence::embedding_encoding::decode_embedding(&row.1)
                .unwrap();
        let cosine: f32 = fresh.iter().zip(&stored).map(|(a, b)| a * b).sum();
        minimum_cosine = minimum_cosine.min(cosine);
        assert!(
            cosine > 0.999,
            "stored vector does not reproduce: {} similarity={cosine}",
            row.0
        );
    }
    println!("Embedding audit: {} vectors match active model; 12 recomputed samples, minimum cosine {minimum_cosine}", rows.len());
    let index = Arc::new(USearchVectorIndex::new(embedding.dimension(), None).unwrap());
    let count = index
        .rebuild_from_embeddings(
            rows.into_iter()
                .map(|(id, bytes, content, doc, _)| {
                    (
                        lattice_core::shared::persistence::embedding_encoding::vector_key(&id),
                        lattice_core::shared::persistence::embedding_encoding::decode_embedding(
                            &bytes,
                        )
                        .unwrap(),
                        content,
                        id,
                        doc,
                    )
                })
                .collect(),
        )
        .unwrap();
    assert!(count > 0);
    let db = Database::new(pool.clone());
    let hybrid = HybridSearchUseCase::new(
        embedding.clone(),
        index.clone(),
        Arc::new(SqliteTextSearch::new(db.clone())),
    );
    let repository = ConversationRepository::new(db.clone());
    let conversation: String = match std::env::var("LATTICE_RETRIEVAL_CONVERSATION_ID") {
        Ok(id) => id,
        Err(_) => {
            sqlx::query_scalar("SELECT id FROM conversations ORDER BY updated_at DESC LIMIT 1")
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (space_id, document_ids) = repository
        .retrieval_document_scope(&conversation)
        .await
        .unwrap()
        .unwrap();
    let scope = crate::features::conversation::chat::retrieval::SpaceDocumentScope {
        space_id,
        document_ids,
    };
    let question: String = match std::env::var("LATTICE_RETRIEVAL_QUESTION_FILE") {
        Ok(path) => std::fs::read_to_string(path).unwrap(),
        Err(_) => sqlx::query_scalar("SELECT content FROM conversation_messages WHERE conversation_id=? AND role='user' ORDER BY created_at LIMIT 1").bind(&conversation).fetch_optional(&pool).await.unwrap()
            .expect("No user message in the selected conversation; provide LATTICE_RETRIEVAL_QUESTION_FILE"),
    };
    let catalog = repository
        .retrieval_catalog(&scope.document_ids)
        .await
        .unwrap();
    let config = crate::tests::live_llama_cpp::settings().unwrap();
    let header = crate::tests::live_llama_cpp::header(&config.llama_cpp.auth_header_name).unwrap();
    let llm = LlamaCppLlm::new(&config, header).unwrap().into_port().await;
    let started = Instant::now();
    let plan = plan(
        llm.as_ref(),
        &question,
        None,
        &catalog,
        &HashMap::new(),
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    println!(
        "Live plan ({:?}): {}",
        started.elapsed(),
        serde_json::to_string(&plan).unwrap()
    );
    let search_started = Instant::now();
    let response = retrieve(&repository, &hybrid, &question, &plan, &scope, 16)
        .await
        .unwrap();
    let mut names: Vec<_> = response
        .results
        .iter()
        .filter_map(|r| {
            catalog
                .iter()
                .find(|d| Some(&d.id) == r.document_id.as_ref())
                .map(|d| d.name.clone())
        })
        .collect();
    names.sort();
    names.dedup();
    println!(
        "Live retrieval: {} passages from {:?}, search {:?}",
        response.results.len(),
        names,
        search_started.elapsed()
    );
    assert!(
        names
            .iter()
            .any(|n| n.contains("introduction") || n.contains("foreword")),
        "failed to retrieve introductory evidence"
    );
    assert!(
        names.iter().any(|n| n == "mpep-0100.pdf"),
        "failed to retrieve organization/first chapter"
    );
    assert!(response
        .results
        .iter()
        .all(|r| scope.document_ids.contains(r.document_id.as_ref().unwrap())));
    // Exact-topic recall must also work; a corpus overview alone is insufficient.
    for query in [
        "rejection contrasted with objection 706",
        "access confidentiality patent applications 101",
    ] {
        let query_plan = CorpusSearchPlan {
            queries: vec![query.into()],
            start_at_beginning: false,
            opening_document_ids: vec![],
        };
        let found = retrieve(&repository, &hybrid, query, &query_plan, &scope, 16)
            .await
            .unwrap();
        let expected = if query.contains("706") {
            "mpep-0700.pdf"
        } else {
            "mpep-0100.pdf"
        };
        assert!(
            found.results.iter().take(5).any(|r| catalog
                .iter()
                .any(|d| Some(&d.id) == r.document_id.as_ref() && d.name == expected)),
            "specific query missed expected chapter: {query}"
        );
    }
    let mut citations = HashMap::new();
    for r in &response.results {
        let next = citations.len() as u32 + 1;
        citations.entry(r.id.clone()).or_insert(next);
    }
    let context = crate::features::conversation::chat::prompting::build_kb_context(
        &response.results.iter().collect::<Vec<_>>(),
        &citations,
    )
    .unwrap();
    let prompts =
        crate::features::conversation::chat::normalize_prompt_settings(config.prompts.clone());
    let prompt = crate::features::conversation::chat::prompting::PromptMessageBuilder::new(
        &prompts,
        &question,
        false,
        crate::features::conversation::chat::SearchFlags {
            force_kb_search: true,
            user_requested_kb: true,
            strict_sources: true,
            ..crate::features::conversation::chat::SearchFlags::default()
        },
    )
    .with_kb_context(Some(context))
    .build();
    // Preserve retrieval diagnostics even when generation exceeds the same
    // five-minute limit as the production tool loop. A functional answer that
    // arrives after that deadline is not an end-to-end success in the app.
    let report_path = std::env::var("LATTICE_RETRIEVAL_REPORT").unwrap();
    std::fs::write(
        &report_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "status":"retrieval_passed_generation_pending",
            "embedding_count":count,"recomputed_samples":12,
            "minimum_cosine":minimum_cosine,"plan":plan,"sources":names,
            "passages":response.results.len(),"question":question,
        }))
        .unwrap(),
    )
    .unwrap();
    let generation_started = Instant::now();
    let progress = std::sync::Mutex::new((None::<f64>, String::new()));
    let on_text = |text: String| {
        if !text.is_empty() {
            let mut progress = progress.lock().unwrap();
            progress
                .0
                .get_or_insert_with(|| generation_started.elapsed().as_secs_f64());
            progress.1.push_str(&text);
        }
        Ok(())
    };
    let request = legacy::completion(legacy::Completion {
        input: lattice_core::application::services::completion_input::from_context(
            &prompts.system_prompt,
            &[],
            &prompt,
        ),
        ..Default::default()
    });
    let result = tokio::time::timeout(
        Duration::from_secs(300),
        llm.complete_with_progress(&request, &on_text),
    )
    .await;
    let progress = progress.lock().unwrap();
    let (completion, failure) = match result {
        Ok(Ok(completion)) => (Some(completion), None),
        Ok(Err(error)) => (None, Some(error.to_string())),
        Err(_) => (
            None,
            Some("generation exceeded the production five-minute deadline".into()),
        ),
    };
    let answer = completion
        .as_ref()
        .map(|c| c.text.as_str())
        .unwrap_or_default();
    let smoke_passed = failure.is_none()
        && completion
            .as_ref()
            .is_some_and(|c| c.finish_reason == "stop")
        && answer.len() > 300
        && answer.contains('[')
        && progress.1 == answer;
    // Save measurements on failure too. A bracket and enough text are smoke
    // checks, not independently reviewed citation or answer-quality judgments.
    let report = serde_json::json!({
        "status":if smoke_passed {"completed_smoke_checks"} else {"generation_failed"},
        "failure":failure,"embedding_count":count,"recomputed_samples":12,
        "minimum_cosine":minimum_cosine,"plan":plan,"sources":names,
        "passages":response.results.len(),"elapsed_seconds":started.elapsed().as_secs_f64(),
        "generation_seconds":generation_started.elapsed().as_secs_f64(),
        "first_answer_seconds":progress.0,"streamed_characters":progress.1.chars().count(),
        "finish_reason":completion.as_ref().map(|c| &c.finish_reason),
        "input_tokens":completion.as_ref().map(|c| c.input_tokens),
        "output_tokens":completion.as_ref().map(|c| c.output_tokens),
        "question":question,"answer":answer,
    });
    std::fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    assert!(
        smoke_passed,
        "generation or streaming smoke checks failed; timing diagnostics saved"
    );
    println!(
        "Live sourced answer: {} characters, total {:?}",
        answer.len(),
        started.elapsed()
    );
}
