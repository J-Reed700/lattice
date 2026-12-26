use super::*;
use crate::conversation::repository::ConversationRepository;
use crate::search::use_cases::HybridSearchUseCase;
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse,
};
use lattice_core::shared::persistence::Database;
use std::collections::HashMap;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[test]
fn exact_references_keep_subsections_and_deduplicate_before_the_budget() {
    assert_eq!(
        section_identifiers("Compare §706.07(a),706.07(b); 706.07(a) and 1.2. Ignore mpep-100.pdf"),
        ["706.07(a)", "706.07(b)", "1.2"]
    );
}

async fn section_fixture() -> sqlx::SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE documents(id TEXT, file_name TEXT, file_path TEXT, source_context TEXT);
        CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT, chunk_index INTEGER, section TEXT, page_number INTEGER, from_ocr BOOLEAN NOT NULL DEFAULT 0);
        INSERT INTO documents VALUES ('a','Manual','/manual',NULL),('b','Other edition','/other',NULL),('private','Private','/private',NULL);
        INSERT INTO text_chunks(id, document_id, content, chunk_index, section, page_number) VALUES
        ('a-sub','a','First subsection evidence',20,'Chapter 700 > 706.07 Actions > § 706.07(a) First action',2),
        ('a-nested','a','Nested exception',21,'Chapter 700 > 706.07 Actions > § 706.07(a) First action > 706.07(a)(1) Exception',3),
        ('a-other','a','Second subsection evidence',22,'Chapter 700 > Section 706.07(b) Second action',4),
        ('a-upper','a','Different uppercase subsection',23,'Chapter 700 > 706.07(A) Other action',4),
        ('b-sub','b','Other edition evidence',100,'706.07(a)',5),
        ('body-dot-de','a','7.4 Die Kündigungsfrist beträgt drei Monate.',150,'Anhang',6),
        ('prose-dot-de','a','Der pH-Wert im Blut liegt bei 7.4 und bleibt stabil.',151,'Anhang',6),
        ('heading-dot-de','a','Fristen beginnen mit dem Zugang.',160,'Kapitel 7 > 7.4. Fristen',6),
        ('body-dot-music','a','Cadences\n3.12 Dominant seventh chords resolve to the tonic.',170,'Harmony',7),
        ('prose-dot-version','a','Python 3.12 added a faster interpreter.',171,'Release notes',7),
        ('neighbor-parent','a','Parent introduction',200,'Guide > Parent',7),
        ('neighbor-child','a','First child evidence',201,'Guide > Parent > Child',8),
        ('private-sub','private','Private evidence',0,'706.07(a) Secret',1);")
        .execute(&pool).await.unwrap();
    for index in 0..20 {
        sqlx::query(
            "INSERT INTO text_chunks(id, document_id, content, chunk_index, section, page_number) \
             VALUES (?, 'a', 'Parent evidence', ?, '706.07 Actions', 1)",
        )
        .bind(format!("parent-{index}"))
        .bind(index)
        .execute(&pool)
        .await
        .unwrap();
    }
    pool
}

#[tokio::test]
async fn dotted_labels_match_only_at_line_starts_with_headings_first() {
    let repo = ConversationRepository::new(Database::new(section_fixture().await));
    let allowed = HashSet::from(["a".into()]);
    // The breadcrumb hit ranks first although its chunk comes later; the
    // mid-sentence pH value is prose, not the numbered paragraph.
    let notice = repo
        .retrieval_section_passages(&["7.4".into()], &allowed)
        .await
        .unwrap();
    assert_eq!(
        notice.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["heading-dot-de", "body-dot-de"]
    );

    // A label after a line break counts; a version number inside a sentence
    // does not.
    let chords = repo
        .retrieval_section_passages(&["3.12".into()], &allowed)
        .await
        .unwrap();
    assert_eq!(
        chords.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["body-dot-music"]
    );
}

#[tokio::test]
async fn child_neighbors_keep_their_own_heading() {
    let repo = ConversationRepository::new(Database::new(section_fixture().await));
    let allowed = HashSet::from(["a".into()]);
    let neighbors = repo
        .retrieval_neighbors("neighbor-parent", &allowed)
        .await
        .unwrap();
    assert_eq!(
        neighbors
            .iter()
            .map(|passage| (passage.id.as_str(), passage.section.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("neighbor-parent", Some("Guide > Parent")),
            ("neighbor-child", Some("Guide > Parent > Child")),
        ]
    );
}

#[tokio::test]
async fn exact_section_lookup_preserves_scope_subsections_and_comparison_coverage() {
    let repo = ConversationRepository::new(Database::new(section_fixture().await));
    let allowed = HashSet::from(["a".into(), "b".into()]);
    let found = repo
        .retrieval_section_passages(&["706.07(a)".into()], &allowed)
        .await
        .unwrap();
    assert_eq!(
        found.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["a-sub", "b-sub", "a-nested"]
    );
    assert_eq!(found[0].page_number, Some(2));
    let found = repo
        .retrieval_section_passages(&["706.07".into(), "706.07(b)".into()], &allowed)
        .await
        .unwrap();
    assert!(found.len() <= 12);
    assert!(
        found.iter().any(|p| p.id == "a-other"),
        "long parent must not starve the second requested section"
    );
    assert!(repo
        .retrieval_section_passages(&["706%".into()], &allowed)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn direct_evidence_survives_rewrite_omission_and_unavailable_search_models() {
    use crate::search::engine::text_search::SqliteTextSearch;
    use lattice_core::application::ports::UnavailableEmbedding;
    use lattice_index::vector_index::USearchVectorIndex;
    let pool = section_fixture().await;
    let db = Database::new(pool.clone());
    let repository = ConversationRepository::new(db.clone());
    let embedder = Arc::new(UnavailableEmbedding::not_installed());
    let index = Arc::new(USearchVectorIndex::new(384, None).unwrap());
    // The fixture deliberately lacks an FTS index too; both search branches fail.
    let hybrid =
        HybridSearchUseCase::new(embedder, index, Arc::new(SqliteTextSearch::new(db.clone())));
    let scope = super::super::SpaceDocumentScope {
        space_id: super::super::DEFAULT_SPACE_ID.into(),
        document_ids: ["a".to_owned()].into(),
    };
    let plan = CorpusSearchPlan {
        queries: vec!["first action".into()],
        opening_document_ids: vec![],
        start_at_beginning: false,
    };
    let found = retrieve(&repository, &hybrid, "Explain 706.07(a)", &plan, &scope, 8)
        .await
        .unwrap();
    assert_eq!(
        found
            .results
            .iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>(),
        ["a-sub", "a-nested"]
    );
    assert!(
        retrieve(&repository, &hybrid, "Explain 999.99", &plan, &scope, 8)
            .await
            .is_err()
    );
}

/// A chat's attachment belongs to no space, so it has no membership row; the
/// keyword branch still finds it in a named space.
#[tokio::test]
async fn keyword_search_in_a_named_space_finds_the_chats_attachment() {
    use crate::search::engine::text_search::SqliteTextSearch;
    use lattice_core::application::ports::UnavailableEmbedding;
    use lattice_index::vector_index::USearchVectorIndex;
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE documents(id TEXT, file_name TEXT, file_path TEXT, source_context TEXT);
        CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT, chunk_index INTEGER, section TEXT, page_number INTEGER, from_ocr BOOLEAN NOT NULL DEFAULT 0);
        CREATE TABLE document_space_memberships(document_id TEXT, space_id TEXT);
        CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED, content);
        CREATE VIRTUAL TABLE chunks_trigram USING fts5(chunk_id UNINDEXED, content, tokenize='trigram');
        INSERT INTO documents VALUES ('member','Member','/member',NULL),('attached','Attached','/attached',NULL);
        INSERT INTO text_chunks(id, document_id, content, chunk_index, section, page_number) VALUES ('m1','member','unrelated notes',0,NULL,NULL),
            ('a1','attached','the quarterly budget forecast',0,NULL,NULL);
        INSERT INTO chunks_fts SELECT id,content FROM text_chunks;
        INSERT INTO chunks_trigram SELECT id,content FROM text_chunks;
        INSERT INTO document_space_memberships VALUES ('member','space_movies');")
        .execute(&pool).await.unwrap();
    let db = Database::new(pool.clone());
    let repository = ConversationRepository::new(db.clone());
    // Degraded embedder: the vector branch fails, so only keyword can answer.
    let embedder = Arc::new(UnavailableEmbedding::not_installed());
    let index = Arc::new(USearchVectorIndex::new(384, None).unwrap());
    let hybrid =
        HybridSearchUseCase::new(embedder, index, Arc::new(SqliteTextSearch::new(db.clone())));
    let scope = super::super::SpaceDocumentScope {
        space_id: "space_movies".into(),
        document_ids: ["member".to_owned(), "attached".to_owned()].into(),
    };
    let plan = CorpusSearchPlan {
        queries: vec!["quarterly budget".into()],
        opening_document_ids: vec![],
        start_at_beginning: false,
    };
    let found = retrieve(&repository, &hybrid, "quarterly budget", &plan, &scope, 8)
        .await
        .unwrap();
    assert!(
        found.results.iter().any(|p| p.id == "a1"),
        "{:?}",
        found.results.iter().map(|p| &p.id).collect::<Vec<_>>()
    );
}

/// "Start at the beginning" reads the named documents round-robin in reading
/// order, to half of the search's budget-sized limit: deep enough that the
/// first chapter is never crowded out by long front matter, and never the
/// whole pool, so what the searches find still reaches the answer.
#[tokio::test]
async fn reading_from_the_beginning_reads_half_the_budget_round_robin() {
    use crate::search::engine::text_search::SqliteTextSearch;
    use lattice_core::application::ports::UnavailableEmbedding;
    use lattice_index::vector_index::USearchVectorIndex;
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE documents(id TEXT, file_name TEXT, file_path TEXT, source_context TEXT);
        CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT, chunk_index INTEGER, section TEXT, page_number INTEGER, from_ocr BOOLEAN NOT NULL DEFAULT 0);
        INSERT INTO documents VALUES ('intro','Introduction','/intro',NULL),('ch1','Chapter 1','/ch1',NULL);")
        .execute(&pool).await.unwrap();
    for document in ["intro", "ch1"] {
        for index in 0..10 {
            sqlx::query(
                "INSERT INTO text_chunks(id, document_id, content, chunk_index) VALUES (?, ?, 'opening text', ?)",
            )
            .bind(format!("{document}-{index}"))
            .bind(document)
            .bind(index)
            .execute(&pool)
            .await
            .unwrap();
        }
    }
    let db = Database::new(pool.clone());
    let repository = ConversationRepository::new(db.clone());
    let embedder = Arc::new(UnavailableEmbedding::not_installed());
    let index = Arc::new(USearchVectorIndex::new(384, None).unwrap());
    let hybrid =
        HybridSearchUseCase::new(embedder, index, Arc::new(SqliteTextSearch::new(db.clone())));
    let scope = super::super::SpaceDocumentScope {
        space_id: super::super::DEFAULT_SPACE_ID.into(),
        document_ids: ["intro".to_owned(), "ch1".to_owned()].into(),
    };
    let plan = CorpusSearchPlan {
        queries: vec!["start".into()],
        opening_document_ids: vec!["intro".into(), "ch1".into()],
        start_at_beginning: true,
    };
    let found = retrieve(
        &repository,
        &hybrid,
        "start at the beginning",
        &plan,
        &scope,
        12,
    )
    .await
    .unwrap();
    let ids: Vec<&str> = found.results.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids.get(..6).unwrap(),
        ["intro-0", "ch1-0", "intro-1", "ch1-1", "intro-2", "ch1-2"]
    );
    // Reading in order is half the pool, shared evenly between the documents;
    // the other half stays for what the searches find.
    assert!(
        !ids.contains(&"intro-3") && !ids.contains(&"ch1-3"),
        "{ids:?}"
    );
}

#[test]
fn a_followup_searches_its_own_words_and_the_question_it_stands_for() {
    let mut plan = CorpusSearchPlan::fallback("And on the edge ring?");
    plan.also_search("What is the hold on the edge ring?");
    plan.also_search("And on the edge ring?");
    assert_eq!(
        plan.queries,
        [
            "And on the edge ring?",
            "What is the hold on the edge ring?"
        ]
    );
}

#[test]
fn a_plan_keeps_distinct_queries_and_needs_one() {
    let catalog = vec![CorpusDocument {
        sections: Vec::new(),
        source_context: None,
        id: "allowed".into(),
        name: "Guide".into(),
        opening: "Introduction".into(),
        chapter_number: None,
    }];
    let p = CorpusSearchPlan {
        queries: vec![" ".into(), "subject".into(), "SUBJECT".into()],
        opening_document_ids: vec!["allowed".into()],
        start_at_beginning: false,
    }
    .validate(&catalog)
    .unwrap();
    assert_eq!(p.queries, ["subject"]);
    assert_eq!(p.opening_document_ids, ["allowed"]);
    assert!(CorpusSearchPlan {
        queries: vec![],
        start_at_beginning: false,
        opening_document_ids: vec![]
    }
    .validate(&catalog)
    .is_err());
}

#[test]
fn a_planner_query_of_any_length_is_searched_whole() {
    let catalog = vec![CorpusDocument {
        sections: Vec::new(),
        source_context: None,
        id: "allowed".into(),
        name: "Guide".into(),
        opening: "Introduction".into(),
        chapter_number: None,
    }];
    let long = (0..40)
        .map(|n| format!("term{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    let plan = CorpusSearchPlan {
        queries: vec![long.clone()],
        opening_document_ids: vec![],
        start_at_beginning: false,
    }
    .validate(&catalog)
    .unwrap();
    assert_eq!(plan.queries, [long]);
}

#[tokio::test]
async fn catalog_and_openings_are_scoped_ordered_and_bounded() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE documents(id TEXT, file_name TEXT, file_path TEXT, source_context TEXT);
        CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT, chunk_index INTEGER, section TEXT, page_number INTEGER, from_ocr BOOLEAN NOT NULL DEFAULT 0);
        INSERT INTO documents(id,file_name,file_path) VALUES ('a','Guide','/guide'), ('b','Private','/private');").execute(&pool).await.unwrap();
    sqlx::raw_sql(include_str!(
        "../../../../../../lattice-desktop/migrations/20261015120000_document_chunk_stats.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql("INSERT INTO text_chunks(id,document_id,content,chunk_index) VALUES ('a2','a','Second',2),('a0','a','Introduction',0),('a1','a','First',1),('b0','b','Private',0);").execute(&pool).await.unwrap();
    let db = Database::new(pool.clone());
    let repository = ConversationRepository::new(db.clone());
    let scope = HashSet::from(["a".to_string()]);
    let catalog = repository.retrieval_catalog(&scope).await.unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].opening, "Introduction");
    let openings = repository
        .retrieval_openings(&["b".into(), "a".into(), "a".into()], &scope, 2)
        .await
        .unwrap();
    assert_eq!(
        openings.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["a0", "a1"]
    );
    // What one passage of the scope measures, for sizing how deep to read:
    // "Second", "Introduction" and "First" average 8 characters.
    assert_eq!(
        repository.retrieval_mean_chunk_chars(&scope).await.unwrap(),
        Some(8)
    );
    assert_eq!(
        repository
            .retrieval_mean_chunk_chars(&HashSet::new())
            .await
            .unwrap(),
        None
    );
    // A scope past SQLite's 32,766 bound variables is one bound value.
    let mut wide: HashSet<String> = (0..40_000).map(|n| format!("doc-{n}")).collect();
    wide.insert("a".to_string());
    assert_eq!(
        repository.retrieval_mean_chunk_chars(&wide).await.unwrap(),
        Some(8)
    );
    // The totals follow the chunks as they change, without a pass over them.
    sqlx::raw_sql("DELETE FROM text_chunks WHERE id = 'a0'; UPDATE text_chunks SET content = 'Twenty characters!!!' WHERE id = 'a1';")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        repository.retrieval_mean_chunk_chars(&scope).await.unwrap(),
        Some(13)
    );
    assert!(repository
        .retrieval_catalog(&HashSet::new())
        .await
        .unwrap()
        .is_empty());
}

#[test]
fn beginning_uses_explicit_chapter_sequence_not_filename_or_upload_order() {
    let document = |id: &str, name: &str, opening: &str| CorpusDocument {
        sections: Vec::new(),
        source_context: None,
        id: id.into(),
        name: name.into(),
        opening: opening.into(),
        chapter_number: CorpusDocument::opening_chapter_number(opening),
    };
    let catalog = vec![
        document("changes", "guide-00-changes.pdf", "Summary of changes"),
        document("later", "guide-01.pdf", "Chapter 200 Later material"),
        document("intro", "guide-introduction.pdf", "Introduction"),
        document("unrelated", "another-01.pdf", "Chapter 1 Unrelated"),
        document("first", "guide-09.pdf", "Chapter 100 First material"),
    ];
    let plan = CorpusSearchPlan {
        queries: vec!["guide".into()],
        opening_document_ids: vec!["intro".into()],
        start_at_beginning: true,
    }
    .validate(&catalog)
    .unwrap();
    assert_eq!(plan.opening_document_ids, ["intro", "first"]);
    let plan = CorpusSearchPlan {
        queries: vec!["guide".into()],
        opening_document_ids: vec!["changes".into()],
        start_at_beginning: true,
    }
    .validate(&catalog)
    .unwrap();
    assert_eq!(
        plan.opening_document_ids,
        ["intro", "first"],
        "legacy imports must use the actual introduction instead of a change log"
    );
    assert_eq!(
        CorpusDocument::opening_chapter_number("See chapter 1 for details"),
        None
    );
    assert_eq!(
        CorpusDocument::opening_chapter_number("CHAPTER 12: Contents"),
        Some(12)
    );
    let single = vec![document(
        "first",
        "guide-01-introduction.pdf",
        "Chapter 1 Introduction",
    )];
    let plan = CorpusSearchPlan {
        queries: vec!["guide".into()],
        opening_document_ids: vec!["first".into()],
        start_at_beginning: true,
    }
    .validate(&single)
    .unwrap();
    assert_eq!(plan.opening_document_ids, ["first"]);
}

/// Uses a read-only snapshot of the real indexed corpus. Recomputes sampled
/// vectors and exercises the SAME planner, search, scope and prompt functions
/// as chat. Does not modify conversation history or the user's database.

#[test]
fn explicit_book_order_keeps_editions_separate_and_reaches_the_first_chapter() {
    use lattice_core::domain::value_objects::source_context::{
        SourceContext, SourceGroup, StructureMode,
    };
    let group = SourceGroup {
        id: "book-a".into(),
        title: "Manual".into(),
        edition: Some("2026".into()),
        description: None,
        ordered: true,
        structure: StructureMode::Sections,
    };
    let mut catalog: Vec<_> = [
        "Table of contents",
        "Change summary",
        "Foreword",
        "Introduction",
        "Chapter 100",
        "Chapter 200",
    ]
    .iter()
    .enumerate()
    .map(|(position, name)| CorpusDocument {
        id: format!("a{position}"),
        name: name.to_string(),
        opening: name.to_string(),
        chapter_number: CorpusDocument::opening_chapter_number(name),
        sections: vec![],
        source_context: Some(SourceContext {
            group: group.clone(),
            position: position as u32,
        }),
    })
    .collect();
    let request = "Help me train for the Patent Bar exam, Manual of Patent Examining Procedure is entirely vectorized";
    let local = fallback_with_catalog(request, &catalog);
    assert!(local.start_at_beginning);
    assert!(local.opening_document_ids.contains(&"a3".to_owned()));
    assert!(local.opening_document_ids.contains(&"a4".to_owned()));
    assert!(!local.opening_document_ids.contains(&"a1".to_owned()));
    assert!(ordered_learning_plan("Help me study section 706.07(a)", &catalog).is_none());
    assert!(ordered_learning_plan("Help me learn about appeals", &catalog).is_none());
    let mut other = catalog[4].clone();
    other.id = "other-edition".into();
    other.source_context.as_mut().unwrap().group.id = "book-b".into();
    other.source_context.as_mut().unwrap().position = 0;
    catalog.push(other);
    assert!(
        ordered_learning_plan(request, &catalog).is_none(),
        "Do not guess between editions"
    );
    let plan = CorpusSearchPlan {
        queries: vec!["start reading".into()],
        opening_document_ids: vec!["a0".into()],
        start_at_beginning: true,
    }
    .validate(&catalog)
    .unwrap();
    assert!(plan.opening_document_ids.contains(&"a3".to_owned()));
    assert!(plan.opening_document_ids.contains(&"a4".to_owned()));
    assert!(!plan.opening_document_ids.contains(&"a1".to_owned()));
    assert!(!plan
        .opening_document_ids
        .contains(&"other-edition".to_owned()));
    assert!(plan
        .opening_document_ids
        .windows(2)
        .all(|ids| ids[0] < ids[1]));
}

/// The system instructions a request carries.
fn system_messages(request: &CompletionRequest) -> Vec<String> {
    request
        .input()
        .iter()
        .filter_map(|item| match item {
            CompletionInput::Message { role, content } if role == "system" => Some(content.clone()),
            _ => None,
        })
        .collect()
}

/// Records what the planner was asked and replays canned JSON plans.
struct PlannerStub {
    responses: std::sync::Mutex<std::collections::VecDeque<String>>,
    prompts: std::sync::Mutex<Vec<String>>,
    systems: std::sync::Mutex<Vec<Vec<String>>>,
    schemas: std::sync::Mutex<Vec<Option<serde_json::Value>>>,
    cancels: std::sync::Mutex<Vec<Option<CancellationToken>>>,
}

impl PlannerStub {
    fn new(responses: &[&str]) -> Self {
        Self {
            responses: std::sync::Mutex::new(responses.iter().map(|r| (*r).to_string()).collect()),
            prompts: std::sync::Mutex::new(Vec::new()),
            systems: std::sync::Mutex::new(Vec::new()),
            schemas: std::sync::Mutex::new(Vec::new()),
            cancels: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.prompts.lock().unwrap().len()
    }

    fn last_prompt(&self) -> String {
        self.prompts.lock().unwrap().last().cloned().unwrap()
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for PlannerStub {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        self.prompts
            .lock()
            .unwrap()
            .push(request.user_text().to_string());
        self.systems.lock().unwrap().push(system_messages(request));
        self.schemas
            .lock()
            .unwrap()
            .push(request.schema().map(|schema| schema.as_json().clone()));
        self.cancels.lock().unwrap().push(request.cancel.clone());
        Ok(CompletionResponse::from_text(
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| "{}".to_string()),
        ))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for PlannerStub {
    fn model_name(&self) -> &str {
        "planner-stub"
    }

    fn max_context_tokens(&self) -> usize {
        32_000
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for PlannerStub {
    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }
}

impl lattice_core::application::ports::BackendTelemetry for PlannerStub {}

impl lattice_core::application::ports::PromptCacheControl for PlannerStub {}

fn correction_catalog() -> Vec<CorpusDocument> {
    vec![CorpusDocument {
        sections: Vec::new(),
        source_context: None,
        id: "allowed".into(),
        name: "Employment handbook".into(),
        opening: "Introduction".into(),
        chapter_number: None,
    }]
}

#[tokio::test]
async fn a_correction_reuses_the_planner_prompt_and_appends_what_already_failed() {
    let stub = PlannerStub::new(&[
        r#"{"queries":[{"query":"garden leave notice period"}],"opening_document_ids":["allowed"],"start_at_beginning":"true"}"#,
    ]);
    let correction = CorrectionRequest {
        queries_already_tried: vec!["noncompete clauses".into()],
        top_result_titles: vec!["Quarterly revenue".into()],
        why_insufficient: vec!["low_term_coverage"],
        more_titles_not_shown: 0,
    };

    let plan = plan_correction(
        &stub,
        "What about garden leave?",
        None,
        &correction_catalog(),
        &correction,
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(plan.queries, ["garden leave notice period"]);
    // One system prompt for both passes: a correction is evidence in the user
    // turn, not a second prompt to keep in sync.
    let systems = stub.systems.lock().unwrap();
    assert_eq!(systems[0], [PLANNER_SYSTEM.to_string()]);
    let prompt = stub.last_prompt();
    assert!(prompt.contains("noncompete clauses"), "{prompt}");
    assert!(prompt.contains("Quarterly revenue"), "{prompt}");
    assert!(prompt.contains("low_term_coverage"), "{prompt}");
    // A correction is a focused search. It must not re-enter ordered reading,
    // which is how one retry could otherwise cascade into a different pipeline.
    assert!(plan.opening_document_ids.is_empty());
    assert!(!plan.start_at_beginning);
}

/// A stop press must take the plan out of the backend's queue.
#[tokio::test]
async fn the_planner_request_carries_the_turns_cancellation() {
    let stub = PlannerStub::new(&[
        r#"{"queries":[{"query":"garden leave notice period"}],"opening_document_ids":[],"start_at_beginning":"false"}"#,
    ]);
    let stop = CancellationToken::new();
    plan(
        &stub,
        "What about garden leave?",
        None,
        &correction_catalog(),
        &HashMap::new(),
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &stop,
    )
    .await
    .unwrap();
    let carried = stub.cancels.lock().unwrap()[0]
        .clone()
        .expect("the turn's token");
    assert!(!carried.is_cancelled());
    stop.cancel();
    assert!(carried.is_cancelled());
}

/// A request that names a document and asks what it says is a focused
/// question, not a reading from the beginning. The prompt carries that rule;
/// the schema the planner answers in keeps its three fields.
#[tokio::test]
async fn a_named_document_question_is_focused_and_the_plan_schema_keeps_its_fields() {
    const NAMED_DOCUMENT_RULE: &str = "A request that names a document but asks what it says about something is a focused question: leave start_at_beginning false and put that document in opening_document_ids.";
    let cases = [
        (
            "saibou-note",
            "細胞生物学ノート",
            "第1章 細胞周期",
            "『細胞生物学ノート』では、S期の長さについて何と書いてありますか？",
            "S期 長さ 細胞周期",
        ),
        (
            "requiem-notes",
            "Mozart Requiem programme notes",
            "Introitus",
            "In the Mozart Requiem programme notes, what key is the Lacrimosa in?",
            "Lacrimosa key signature D minor",
        ),
    ];
    assert!(PLANNER_SYSTEM.contains(NAMED_DOCUMENT_RULE));
    for (id, name, opening, question, query) in cases {
        let answer = serde_json::json!({
            "queries": [{"query": query}],
            "opening_document_ids": ["d1"],
            "start_at_beginning": "false",
        })
        .to_string();
        let stub = PlannerStub::new(&[answer.as_str()]);
        let catalog = vec![CorpusDocument {
            sections: Vec::new(),
            source_context: None,
            id: id.into(),
            name: name.into(),
            opening: opening.into(),
            chapter_number: None,
        }];

        let planned = plan(
            &stub,
            question,
            None,
            &catalog,
            &HashMap::new(),
            &PlannerTurn::with_health(&PlannerHealth::default()),
            &CancellationToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(planned.opening_document_ids, [id], "{question}");
        assert!(!planned.start_at_beginning, "{question}");
        assert_eq!(
            stub.systems.lock().unwrap().first(),
            Some(&vec![PLANNER_SYSTEM.to_string()])
        );
        let schemas = stub.schemas.lock().unwrap();
        let schema = schemas.first().cloned().flatten().expect("a schema");
        assert_eq!(
            schema["required"],
            serde_json::json!(["queries", "opening_document_ids", "start_at_beginning"])
        );
        assert_eq!(
            schema["properties"]["start_at_beginning"]["enum"],
            serde_json::json!(["true", "false"])
        );
    }
}

#[tokio::test]
async fn a_correction_that_repeats_a_failed_query_is_rejected_after_exactly_one_call() {
    let stub = PlannerStub::new(&[
        r#"{"queries":[{"query":"Noncompete Clauses"}],"opening_document_ids":[],"start_at_beginning":"false"}"#,
        r#"{"queries":[{"query":"something new"}],"opening_document_ids":[],"start_at_beginning":"false"}"#,
    ]);
    let correction = CorrectionRequest {
        queries_already_tried: vec!["noncompete clauses".into()],
        top_result_titles: Vec::new(),
        why_insufficient: vec!["low_top_score"],
        more_titles_not_shown: 0,
    };

    let result = plan_correction(
        &stub,
        "What about noncompete clauses?",
        None,
        &correction_catalog(),
        &correction,
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &CancellationToken::new(),
    )
    .await;

    assert!(result.is_err());
    // The cap is the point: a rejected correction does not try again.
    assert_eq!(stub.calls(), 1);
}

/// A planner stub that budgets as the sidecar adapter does (four characters a
/// token) and bills as llama-server does (closer to three and a half on
/// catalog JSON), so an overflow fails an assertion here instead of a 400 at
/// runtime.
fn server_tokens(text: &str) -> usize {
    (text.len() * 2).div_ceil(7)
}

struct NarrowWindowStub {
    prompts: std::sync::Mutex<Vec<String>>,
    systems: std::sync::Mutex<Vec<Vec<String>>>,
    window: usize,
}

impl NarrowWindowStub {
    fn new(window: usize) -> Self {
        Self {
            prompts: std::sync::Mutex::new(Vec::new()),
            systems: std::sync::Mutex::new(Vec::new()),
            window,
        }
    }

    /// What llama-server would count for the whole request: the system prompt
    /// and the user turn both occupy the same window, billed at the server's
    /// rate rather than the adapter's estimate.
    fn request_tokens(&self) -> usize {
        let prompt = self.prompts.lock().unwrap().last().cloned().unwrap();
        let system: usize = self.systems.lock().unwrap()[0]
            .iter()
            .map(|entry| server_tokens(entry))
            .sum();
        server_tokens(&prompt) + system
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for NarrowWindowStub {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        self.prompts
            .lock()
            .unwrap()
            .push(request.user_text().to_string());
        self.systems.lock().unwrap().push(system_messages(request));
        Ok(CompletionResponse::from_text(
            r#"{"queries":[{"query":"anything"}],"opening_document_ids":[],"start_at_beginning":"false"}"#,
        ))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for NarrowWindowStub {
    fn model_name(&self) -> &str {
        "narrow-window-stub"
    }

    fn max_context_tokens(&self) -> usize {
        self.window
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for NarrowWindowStub {
    fn count_tokens(&self, text: &str) -> usize {
        text.len().div_ceil(4)
    }
}

impl lattice_core::application::ports::BackendTelemetry for NarrowWindowStub {}

impl lattice_core::application::ports::PromptCacheControl for NarrowWindowStub {}

/// A catalog the size of a real vault, with the opaque UUID-shaped IDs that
/// make catalogs expensive to serialise.
fn wide_catalog(count: usize) -> Vec<CorpusDocument> {
    (0..count)
        .map(|index| CorpusDocument {
            sections: (0..8)
                .map(|section| {
                    format!(
                        "{index}.{section} Statutory basis, related provisions and \
                         examiner guidance for this portion of the chapter"
                    )
                })
                .collect(),
            source_context: None,
            id: format!("e9fc3ea0-f987-4629-b7a8-f2e26ebb37{index:02}"),
            name: format!("mpep-{index:04}-appendix-of-considerable-length.pdf"),
            opening: "Table of contents and front matter".into(),
            chapter_number: None,
        })
        .collect()
}

/// The catalog is sized with the system prompt and the conversation excerpt
/// counted, so the planning call stays inside an 8192-token window.
#[tokio::test]
async fn a_full_catalog_and_a_long_history_still_fit_the_window() {
    let window = 8192;
    let stub = NarrowWindowStub::new(window);
    let history =
        "user: tell me everything about this\nassistant: here is a long answer\n".repeat(200);

    plan(
        &stub,
        "What exactly does the protagonist learn? Every detail",
        Some(&history),
        &wide_catalog(43),
        &Default::default(),
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &CancellationToken::new(),
    )
    .await
    .unwrap();

    let used = stub.request_tokens();
    assert!(
        used <= window,
        "planner built a {used}-token request for a {window}-token window"
    );
}

/// The correction block is evidence in the same user turn, so it competes for
/// the same window and must be paid for out of the catalog's budget.
#[tokio::test]
async fn a_correction_block_is_charged_against_the_same_window() {
    let window = 8192;
    let stub = NarrowWindowStub::new(window);
    let correction = CorrectionRequest {
        queries_already_tried: (0..40)
            .map(|i| format!("a failed query number {i}"))
            .collect(),
        top_result_titles: (0..40)
            .map(|i| format!("An unhelpful document {i}"))
            .collect(),
        why_insufficient: vec!["low_term_coverage", "low_top_score"],
        more_titles_not_shown: 0,
    };

    plan_correction(
        &stub,
        "What exactly does the protagonist learn?",
        Some(&"user: earlier turn\n".repeat(200)),
        &wide_catalog(43),
        &correction,
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &CancellationToken::new(),
    )
    .await
    .unwrap();

    let used = stub.request_tokens();
    assert!(
        used <= window,
        "correction built a {used}-token request for a {window}-token window"
    );
}

/// The corrective planner is shown as many of the first pass's titles, best
/// first, as its share of the prompt holds, and the rest are counted.
#[test]
fn a_correction_shows_the_titles_its_room_holds_and_counts_the_rest() {
    let stub = NarrowWindowStub::new(8192);
    let correction = CorrectionRequest {
        top_result_titles: (0..40).map(|i| format!("Document title {i}")).collect(),
        ..Default::default()
    };
    let roomy = correction.fitted(&stub, 100_000);
    assert_eq!(roomy.top_result_titles.len(), 40);
    assert_eq!(roomy.more_titles_not_shown, 0);

    let tight = correction.fitted(&stub, 20);
    assert!(!tight.top_result_titles.is_empty());
    assert_eq!(tight.top_result_titles[0], "Document title 0");
    assert_eq!(
        tight.top_result_titles.len() + tight.more_titles_not_shown,
        40
    );
    assert!(tight.more_titles_not_shown > 0);
}

#[test]
fn unanchored_followup_detection_distinguishes_anaphora_from_standalone_topics() {
    for followup in [
        "Is there any way round that?",
        "Back to the relocation: when does that supplier's master agreement next renew?",
        "What about contractors?",
        "Does it cover equipment shipping?",
        "And how long are records retained?",
        "Does this agreement allow termination?",
    ] {
        assert!(
            looks_like_unanchored_followup(followup),
            "expected follow-up: {followup}"
        );
    }

    for standalone in [
        "What is the maximum annual 401(k) employer match?",
        "Explain the rules that govern contractor expenses in 2024.",
        "What is our IT disaster recovery SLA?",
        "Compare the Q3 revenue policy with the Q4 policy.",
        "What changed in Python 3.12?",
    ] {
        assert!(
            !looks_like_unanchored_followup(standalone),
            "expected standalone: {standalone}"
        );
    }
}
