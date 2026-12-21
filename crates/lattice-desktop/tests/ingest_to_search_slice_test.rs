//! Vertical-slice integration tests for the real document ingest-to-search pipeline.
//!
//! Exercises the production pipeline end-to-end without mocked SQL or fake search:
//! - Migrated SQLite database (with FTS5 `chunks_fts` / `chunks_trigram` triggers)
//! - `ContentAddressedStorage` + `LibraryGc` + `FileIntents`
//! - `SecureFileStorage` + `ContentExtractionAdapter` + `ContentExtractor`
//! - Structure-aware chunking (`prepare_structured`) + deterministic L2-normalized embedder
//! - Persistent `USearchVectorIndex` + `SqliteTextSearch`
//! - `IndexFileUseCase`, `ReindexDocumentUseCase`, `DeleteDocumentUseCase`, `HybridSearchUseCase`

#[path = "common/slice_helpers.rs"]
mod slice_helpers;

use anyhow::{anyhow, Context, Result};
use lattice::features::embedding::repository::EmbeddingRepository;
use lattice::features::indexing::content_extraction_adapter::ContentExtractionAdapter;
use lattice::features::indexing::dto::{ChunkingStrategyDto, IndexFileRequestDto};
use lattice::features::indexing::engine::extraction::{ContentExtractor, ExtractionWorkers};
use lattice::features::indexing::use_cases::{
    DeleteDocumentUseCase, IndexFileUseCase, ReindexDocumentUseCase,
};
use lattice::features::indexing::LibraryGc;
use lattice::features::search::engine::text_search::SqliteTextSearch;
use lattice::features::search::use_cases::HybridSearchUseCase;
use lattice::infrastructure::file_system::SecureFileStorage;
use lattice::infrastructure::persistence::repositories::{ChunkRepository, DocumentRepositoryImpl};
use lattice::infrastructure::storage::{ContentAddressedStorage, FileIntents};
use lattice::infrastructure::vector_index::USearchVectorIndex;
use lattice_core::application::contracts::search::{SearchModeDto, SearchRequestDto};
use lattice_core::application::ports::{
    ChunkRepositoryPort, ContentAddressedStoragePort, ContentExtractionPort,
    DocumentRepositoryPort, EmbeddingPort, EmbeddingRepositoryPort, FileStoragePort,
    TextSearchPort, VectorSearchPort,
};
use lattice_core::shared::fs::SweepGate;
use lattice_core::shared::persistence::Database;
use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Document as PdfDocument, Object, Stream};
use slice_helpers::{HashedTextEmbedder, NonWebArchive, DEFAULT_EMBEDDING_DIM as EMBEDDING_DIM};
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

const MODEL_IDENTITY: &str = "test-hashed-ngram-384";

struct PipelineHarness {
    temp_dir: TempDir,
    pool: SqlitePool,
    database: Database,
    index_path: PathBuf,
    embedder: Arc<HashedTextEmbedder>,
    vector_index: Arc<USearchVectorIndex>,
    index_file: IndexFileUseCase,
    reindex_document: ReindexDocumentUseCase,
    delete_document: DeleteDocumentUseCase,
    hybrid_search: HybridSearchUseCase,
}

impl PipelineHarness {
    async fn new() -> Result<Self> {
        let temp_dir = tempfile::tempdir()?;
        let db_path = temp_dir.path().join("slice.db");
        let library_root = temp_dir.path().join("library");
        let index_path = temp_dir.path().join("vectors").join("slice.usearch");
        std::fs::create_dir_all(&library_root)?;

        lattice_core::shared::testing::sqlite::write_migrated(&db_path).await?;
        let pool = SqlitePool::connect_with(lattice_core::shared::testing::sqlite::file_options(
            &db_path,
        ))
        .await?;
        let database = Database::new(pool.clone());

        let cas = Arc::new(ContentAddressedStorage::with_root(library_root));
        let file_storage = Arc::new(SecureFileStorage::new()) as Arc<dyn FileStoragePort>;
        let content_extractor = Arc::new(
            ContentExtractionAdapter::new()
                .with_extractor(ContentExtractor::new().with_workers(ExtractionWorkers::new())),
        ) as Arc<dyn ContentExtractionPort>;
        let embedder = Arc::new(HashedTextEmbedder::new(EMBEDDING_DIM, MODEL_IDENTITY));
        let doc_repo = Arc::new(DocumentRepositoryImpl::new(database.clone()));
        let chunk_repo =
            Arc::new(ChunkRepository::new(database.clone())) as Arc<dyn ChunkRepositoryPort>;
        let embedding_repo = Arc::new(EmbeddingRepository::new(database.clone()))
            as Arc<dyn EmbeddingRepositoryPort>;
        let vector_index = Arc::new(USearchVectorIndex::open_or_create(
            EMBEDDING_DIM,
            index_path.clone(),
        )?);
        let vector_port = Arc::clone(&vector_index) as Arc<dyn VectorSearchPort>;
        let text_search =
            Arc::new(SqliteTextSearch::new(database.clone())) as Arc<dyn TextSearchPort>;

        let sweep_gate = Arc::new(SweepGate::default());
        sweep_gate.open();
        let library_gc = Arc::new(
            LibraryGc::new(
                Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
                Arc::clone(&doc_repo) as Arc<dyn DocumentRepositoryPort>,
                sweep_gate,
            )
            .with_intents(FileIntents::new(database.clone())),
        );

        let index_file = IndexFileUseCase::new(
            Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
            Arc::clone(&file_storage),
            Arc::clone(&content_extractor),
            Arc::clone(&embedder) as Arc<dyn EmbeddingPort>,
            Arc::clone(&doc_repo) as Arc<dyn DocumentRepositoryPort>,
            embedding_repo,
            database.clone(),
        )
        .with_vector_search(Arc::clone(&vector_port))
        .with_library_gc(Arc::clone(&library_gc));

        let reindex_document = ReindexDocumentUseCase::new(
            file_storage,
            Arc::clone(&embedder) as Arc<dyn EmbeddingPort>,
            Arc::clone(&doc_repo) as Arc<dyn DocumentRepositoryPort>,
            database.clone(),
            Arc::clone(&vector_port),
        )
        .with_content_extractor(content_extractor);

        let delete_document = DeleteDocumentUseCase::new(
            Arc::clone(&vector_port),
            database.clone(),
            Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
            library_gc,
            Arc::new(NonWebArchive),
        );

        let hybrid_search = HybridSearchUseCase::new(
            Arc::clone(&embedder) as Arc<dyn EmbeddingPort>,
            vector_port,
            text_search,
        )
        .with_chunk_repository(chunk_repo);

        Ok(Self {
            temp_dir,
            pool,
            database,
            index_path,
            embedder,
            vector_index,
            index_file,
            reindex_document,
            delete_document,
            hybrid_search,
        })
    }

    async fn index_path(
        &self,
        path: &Path,
    ) -> Result<lattice::features::indexing::dto::IndexFileResponseDto> {
        let request = IndexFileRequestDto {
            path: path.to_string_lossy().into_owned(),
            chunking_strategy: ChunkingStrategyDto::Semantic { max_tokens: 512 },
            tags: None,
            metadata: None,
            space_id: None,
        };
        Ok(self.index_file.execute(request).await?)
    }

    async fn table_count(&self, table: &str) -> Result<i64> {
        let sql: &'static str = match table {
            "documents" => "SELECT COUNT(*) FROM documents",
            "text_chunks" => "SELECT COUNT(*) FROM text_chunks",
            "text_embeddings" => "SELECT COUNT(*) FROM text_embeddings",
            "chunks_fts" => "SELECT COUNT(*) FROM chunks_fts",
            "chunks_trigram" => "SELECT COUNT(*) FROM chunks_trigram",
            other => return Err(anyhow!("unsupported table_count target: {other}")),
        };
        Ok(sqlx::query_scalar(sql).fetch_one(&self.pool).await?)
    }
}

/// Build a valid single-page PDF with real Type1 font and `BT/Tf/Td/Tj/ET` text operators.
fn write_minimal_pdf(path: &Path, lines: &[&str]) -> Result<()> {
    let mut doc = PdfDocument::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });

    let mut operations = Vec::new();
    for (idx, line_text) in lines.iter().enumerate() {
        let y = 740.0_f32 - (idx as f32) * 18.0_f32;
        operations.push(Operation::new("BT", vec![]));
        operations.push(Operation::new("Tf", vec!["F1".into(), 12.0_f32.into()]));
        operations.push(Operation::new("Td", vec![72.0_f32.into(), y.into()]));
        operations.push(Operation::new(
            "Tj",
            vec![Object::string_literal(*line_text)],
        ));
        operations.push(Operation::new("ET", vec![]));
    }

    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let content = Content { operations };
    let encoded = content
        .encode()
        .context("PDF content stream should encode cleanly")?;
    let content_id = doc.add_object(Stream::new(dictionary! {}, encoded));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => content_id,
        "Resources" => resources_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page_id)],
            "Count" => 1_i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(path)?;
    Ok(())
}

/// Build a valid minimal DOCX archive containing `[Content_Types].xml`, `_rels/.rels`, and `word/document.xml`.
fn write_minimal_docx(path: &Path, paragraphs: &[&str]) -> Result<()> {
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;

    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

    let mut body = String::new();
    for para in paragraphs {
        body.push_str("<w:p><w:r><w:t>");
        body.push_str(para);
        body.push_str("</w:t></w:r></w:p>");
    }
    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
    );

    let file = File::create(path)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();

    zip.start_file("[Content_Types].xml", options)?;
    zip.write_all(content_types.as_bytes())?;

    zip.start_file("_rels/.rels", options)?;
    zip.write_all(root_rels.as_bytes())?;

    zip.start_file("word/document.xml", options)?;
    zip.write_all(document_xml.as_bytes())?;

    zip.finish()?;
    Ok(())
}

#[tokio::test]
async fn multi_format_ingest_populates_all_stores_and_achieves_top1_precision() -> Result<()> {
    let harness = PipelineHarness::new().await?;
    let source_dir = harness.temp_dir.path().join("sources");
    std::fs::create_dir_all(&source_dir)?;

    let md_path = source_dir.join("oceanography.md");
    std::fs::write(
        &md_path,
        "# Deep Sea Hydrothermal Vents\n\n\
         Bathypelagic hydrothermal vents sustain chemosynthetic ecosystems around black smokers.\n\n\
         ## Chemosynthesis\n\n\
         Giant tubeworms rely on sulfur oxidizing bacteria instead of sunlight.\n",
    )?;

    let txt_path = source_dir.join("botany.txt");
    std::fs::write(
        &txt_path,
        "Alpine flora such as edelweiss and stunted krummholz pine survive harsh tundra winds \
         through compact cushions and frost-resistant leaf tissues.\n",
    )?;

    let csv_path = source_dir.join("satellites.csv");
    std::fs::write(
        &csv_path,
        "Satellite,Orbit,Instrument,Mission\n\
         Kepler,Heliocentric,Photometer,Exoplanet transit survey\n\
         CryoSat,Polar,Altimeter,Ice sheet thickness radar\n",
    )?;

    let pdf_path = source_dir.join("glaciology.pdf");
    write_minimal_pdf(
        &pdf_path,
        &[
            "Glaciology Field Report on Alpine Ice Sheets",
            "Dense firn compacts gradually into blue glacial ice beneath winter snowpack.",
            "Deep crevasse networks form where ice accelerates over steep bedrock.",
            "Terminal moraine ridges mark historical ablation boundaries in the valley.",
        ],
    )?;

    let docx_path = source_dir.join("archaeology.docx");
    write_minimal_docx(
        &docx_path,
        &[
            "Mesopotamian Archaeology Field Notes",
            "Baked clay tablets inscribed in cuneiform record barley rations and river trade.",
            "Careful stratigraphy reveals obsidian blades traded across ancient highland routes.",
        ],
    )?;

    let md_res = harness.index_path(&md_path).await?;
    let txt_res = harness.index_path(&txt_path).await?;
    let csv_res = harness.index_path(&csv_path).await?;
    let pdf_res = harness.index_path(&pdf_path).await?;
    let docx_res = harness.index_path(&docx_path).await?;

    let all_responses = [&md_res, &txt_res, &csv_res, &pdf_res, &docx_res];
    let total_chunks: usize = all_responses.iter().map(|r| r.chunks_created).sum();
    for res in &all_responses {
        assert_eq!(res.status, "imported");
        assert!(
            res.chunks_created > 0,
            "document {} must produce chunks",
            res.document_id
        );
        assert!(
            Path::new(&res.file_path).exists(),
            "imported library blob must exist at {}",
            res.file_path
        );
    }

    // Verify exact parity across documents, text_chunks, text_embeddings, FTS5 tables, and USearch.
    assert_eq!(harness.table_count("documents").await?, 5);
    let expected_chunks = i64::try_from(total_chunks)?;
    assert_eq!(harness.table_count("text_chunks").await?, expected_chunks);
    assert_eq!(
        harness.table_count("text_embeddings").await?,
        expected_chunks
    );
    assert_eq!(harness.table_count("chunks_fts").await?, expected_chunks);
    assert_eq!(
        harness.table_count("chunks_trigram").await?,
        expected_chunks
    );
    assert_eq!(harness.vector_index.count(), total_chunks);

    // Hybrid search top-1 precision across all five formats.
    let hybrid_cases = [
        (
            "markdown",
            "chemosynthetic hydrothermal tubeworms",
            md_res.document_id.as_str(),
        ),
        (
            "plain text",
            "alpine edelweiss krummholz tundra",
            txt_res.document_id.as_str(),
        ),
        (
            "csv",
            "Kepler Heliocentric Photometer exoplanet",
            csv_res.document_id.as_str(),
        ),
        (
            "pdf",
            "glaciology firn crevasse moraine ablation",
            pdf_res.document_id.as_str(),
        ),
        (
            "docx",
            "Mesopotamian cuneiform stratigraphy obsidian",
            docx_res.document_id.as_str(),
        ),
    ];

    for (label, query, expected_doc_id) in hybrid_cases {
        let response = harness
            .hybrid_search
            .execute(SearchRequestDto::hybrid(query, 5))
            .await?;
        let top = response
            .results
            .first()
            .ok_or_else(|| anyhow!("expected hybrid result for {label} query '{query}'"))?;
        assert_eq!(
            top.document_id.as_deref(),
            Some(expected_doc_id),
            "hybrid top-1 mismatch for {label} query '{query}'"
        );
        assert!(
            top.vector_rank.is_some(),
            "{label} hit should have vector rank"
        );
        assert!(top.bm25_rank.is_some(), "{label} hit should have BM25 rank");
        assert!(
            !top.content.is_empty(),
            "{label} hit should carry hydrated chunk content"
        );
    }

    // Keyword-only (BM25) search across PDF, DOCX, and CSV.
    for (label, query, expected_doc_id) in [
        ("pdf", "moraine ablation", pdf_res.document_id.as_str()),
        (
            "docx",
            "cuneiform stratigraphy",
            docx_res.document_id.as_str(),
        ),
        ("csv", "CryoSat Altimeter", csv_res.document_id.as_str()),
    ] {
        let response = harness
            .hybrid_search
            .execute(SearchRequestDto {
                query: query.to_owned(),
                limit: Some(5),
                threshold: None,
                mode: SearchModeDto::BM25,
            })
            .await?;
        let top = response
            .results
            .first()
            .ok_or_else(|| anyhow!("expected BM25 result for {label} query '{query}'"))?;
        assert_eq!(
            top.document_id.as_deref(),
            Some(expected_doc_id),
            "BM25 top-1 mismatch for {label}"
        );
    }

    // Semantic (vector-only) search through USearch.
    for (label, query, expected_doc_id) in [
        (
            "markdown",
            "chemosynthetic hydrothermal tubeworms",
            md_res.document_id.as_str(),
        ),
        (
            "plain text",
            "edelweiss krummholz tundra",
            txt_res.document_id.as_str(),
        ),
    ] {
        let response = harness
            .hybrid_search
            .execute(SearchRequestDto {
                query: query.to_owned(),
                limit: Some(5),
                threshold: Some(0.15),
                mode: SearchModeDto::Vector,
            })
            .await?;
        let top = response
            .results
            .first()
            .ok_or_else(|| anyhow!("expected vector result for {label} query '{query}'"))?;
        assert_eq!(
            top.document_id.as_deref(),
            Some(expected_doc_id),
            "vector top-1 mismatch for {label}"
        );
        assert!(top.score > 0.15 && top.score <= 1.0);
    }

    // Space-scoped and document-scoped search.
    sqlx::query(
        "INSERT INTO conversation_spaces (id, name, description) \
         VALUES ('space_earth', 'Earth Science', 'Ocean and glacier corpus')",
    )
    .execute(&harness.pool)
    .await?;
    for doc_id in [&md_res.document_id, &pdf_res.document_id] {
        sqlx::query(
            "INSERT INTO document_space_memberships (document_id, space_id) VALUES (?, 'space_earth')",
        )
        .bind(doc_id)
        .execute(&harness.pool)
        .await?;
    }

    // Out-of-space DOCX term must not appear in space-scoped BM25 search.
    let out_of_space = harness
        .hybrid_search
        .execute_scoped(
            SearchRequestDto {
                query: "cuneiform stratigraphy".to_owned(),
                limit: Some(5),
                threshold: None,
                mode: SearchModeDto::BM25,
            },
            Some("space_earth"),
            None,
        )
        .await?;
    assert!(
        out_of_space.results.is_empty(),
        "out-of-space document must be filtered out of space-scoped BM25 search"
    );

    // In-space PDF term must match when space + allow-list are applied together.
    let space_docs = HashSet::from([md_res.document_id.clone(), pdf_res.document_id.clone()]);
    let in_space = harness
        .hybrid_search
        .execute_scoped(
            SearchRequestDto::hybrid("glaciology moraine ablation", 5),
            Some("space_earth"),
            Some(&space_docs),
        )
        .await?;
    let top_in_space = in_space
        .results
        .first()
        .ok_or_else(|| anyhow!("expected in-space hybrid hit"))?;
    assert_eq!(
        top_in_space.document_id.as_deref(),
        Some(pdf_res.document_id.as_str())
    );

    // Single-document hard scope must exclude all other documents from both branches.
    let only_docx = HashSet::from([docx_res.document_id.clone()]);
    let doc_scoped_miss = harness
        .hybrid_search
        .execute_hybrid_scoped("chemosynthetic hydrothermal tubeworms", 5, Some(&only_docx))
        .await?;
    assert!(
        doc_scoped_miss
            .results
            .iter()
            .all(|hit| hit.document_id.as_deref() == Some(docx_res.document_id.as_str())),
        "document-scoped search must never leak hits outside allowed_document_ids"
    );
    let doc_scoped_hit = harness
        .hybrid_search
        .execute_hybrid_scoped("cuneiform obsidian stratigraphy", 5, Some(&only_docx))
        .await?;
    let top_docx = doc_scoped_hit
        .results
        .first()
        .ok_or_else(|| anyhow!("expected document-scoped hit for DOCX"))?;
    assert_eq!(
        top_docx.document_id.as_deref(),
        Some(docx_res.document_id.as_str())
    );

    Ok(())
}

#[tokio::test]
async fn reindex_slice_replaces_old_terms_and_evicts_stale_chunks_and_vectors() -> Result<()> {
    let harness = PipelineHarness::new().await?;
    let source_file = harness.temp_dir.path().join("mutable_report.md");
    std::fs::write(
        &source_file,
        "# Observatory Notes\n\n\
         The zephyrine astrolabe calibrated meridian transit observations at midnight.\n",
    )?;

    let indexed = harness.index_path(&source_file).await?;
    let doc_id = indexed.document_id.clone();

    let old_chunk_ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM text_chunks WHERE document_id = ?")
            .bind(&doc_id)
            .fetch_all(&harness.pool)
            .await?;
    assert!(!old_chunk_ids.is_empty());

    let before_hit = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid("zephyrine astrolabe meridian", 5))
        .await?;
    assert_eq!(
        before_hit
            .results
            .first()
            .and_then(|r| r.document_id.as_deref()),
        Some(doc_id.as_str())
    );

    // Overwrite the document's indexed file on disk, then reindex through ReindexDocumentUseCase.
    std::fs::write(
        Path::new(&indexed.file_path),
        "# Musicology Notes\n\n\
         Baroque harpsichord counterpoint weaves fugal voices across tempered intervals.\n",
    )?;

    let reindexed = harness.reindex_document.execute(doc_id.clone()).await?;
    assert_eq!(reindexed.status, "reindexed");
    assert!(reindexed.chunks_created > 0);

    // No stale chunk IDs remain in text_chunks, text_embeddings, or chunks_fts.
    for old_id in &old_chunk_ids {
        let chunk_left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM text_chunks WHERE id = ?")
            .bind(old_id)
            .fetch_one(&harness.pool)
            .await?;
        let emb_left: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM text_embeddings WHERE chunk_id = ?")
                .bind(old_id)
                .fetch_one(&harness.pool)
                .await?;
        let fts_left: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM chunks_fts WHERE chunk_id = ?")
                .bind(old_id)
                .fetch_one(&harness.pool)
                .await?;
        assert_eq!(chunk_left, 0, "stale chunk {old_id} should be removed");
        assert_eq!(
            emb_left, 0,
            "stale embedding for {old_id} should be removed"
        );
        assert_eq!(
            fts_left, 0,
            "stale FTS entry for {old_id} should be removed"
        );
    }

    let expected_chunks = i64::try_from(reindexed.chunks_created)?;
    assert_eq!(harness.table_count("text_chunks").await?, expected_chunks);
    assert_eq!(
        harness.table_count("text_embeddings").await?,
        expected_chunks
    );
    assert_eq!(harness.table_count("chunks_fts").await?, expected_chunks);
    assert_eq!(harness.vector_index.count(), reindexed.chunks_created);

    // Old unique term must no longer match in BM25 or hybrid search.
    let stale_bm25 = harness
        .hybrid_search
        .execute(SearchRequestDto {
            query: "zephyrine astrolabe".to_owned(),
            limit: Some(5),
            threshold: None,
            mode: SearchModeDto::BM25,
        })
        .await?;
    assert!(
        stale_bm25.results.is_empty(),
        "BM25 must not return stale terms after reindex"
    );

    let stale_hybrid = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid("zephyrine astrolabe", 5))
        .await?;
    assert!(
        stale_hybrid.results.is_empty(),
        "hybrid search must not return stale terms after reindex"
    );

    // New unique terms must match in hybrid, BM25, and vector search.
    let fresh_hybrid = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid(
            "baroque harpsichord counterpoint",
            5,
        ))
        .await?;
    let top_fresh = fresh_hybrid
        .results
        .first()
        .ok_or_else(|| anyhow!("expected fresh hybrid result after reindex"))?;
    assert_eq!(top_fresh.document_id.as_deref(), Some(doc_id.as_str()));
    assert!(top_fresh.content.contains("harpsichord"));

    let fresh_vector = harness
        .hybrid_search
        .execute(SearchRequestDto {
            query: "baroque harpsichord counterpoint".to_owned(),
            limit: Some(5),
            threshold: Some(0.15),
            mode: SearchModeDto::Vector,
        })
        .await?;
    assert_eq!(
        fresh_vector
            .results
            .first()
            .and_then(|r| r.document_id.as_deref()),
        Some(doc_id.as_str())
    );

    Ok(())
}

#[tokio::test]
async fn delete_slice_cleans_up_db_fts_vectors_and_library_blob() -> Result<()> {
    let harness = PipelineHarness::new().await?;
    let keep_path = harness.temp_dir.path().join("keep.md");
    let drop_path = harness.temp_dir.path().join("ephemeral.md");

    std::fs::write(
        &keep_path,
        "# Volcanology\n\nBasaltic shield volcanoes erupt fluid pahoehoe lava flows.\n",
    )?;
    std::fs::write(
        &drop_path,
        "# Paleontology\n\nSolnhofen limestone preserves articulated pterodactyl wing bones.\n",
    )?;

    let keep_res = harness.index_path(&keep_path).await?;
    let drop_res = harness.index_path(&drop_path).await?;
    let drop_blob = PathBuf::from(&drop_res.file_path);
    assert!(
        drop_blob.exists(),
        "library blob should exist before deletion"
    );

    let before_delete = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid(
            "Solnhofen pterodactyl limestone",
            5,
        ))
        .await?;
    assert_eq!(
        before_delete
            .results
            .first()
            .and_then(|r| r.document_id.as_deref()),
        Some(drop_res.document_id.as_str())
    );

    let delete_response = harness
        .delete_document
        .execute(drop_res.document_id.clone())
        .await?;
    assert_eq!(delete_response.status, "deleted");

    // Verify full cleanup in SQLite, FTS5, USearch, and content-addressed library storage.
    let deleted_doc_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents WHERE id = ?")
        .bind(&drop_res.document_id)
        .fetch_one(&harness.pool)
        .await?;
    let deleted_chunks: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM text_chunks WHERE document_id = ?")
            .bind(&drop_res.document_id)
            .fetch_one(&harness.pool)
            .await?;
    assert_eq!(deleted_doc_rows, 0);
    assert_eq!(deleted_chunks, 0);

    let keep_chunks = i64::try_from(keep_res.chunks_created)?;
    assert_eq!(harness.table_count("documents").await?, 1);
    assert_eq!(harness.table_count("text_chunks").await?, keep_chunks);
    assert_eq!(harness.table_count("text_embeddings").await?, keep_chunks);
    assert_eq!(harness.table_count("chunks_fts").await?, keep_chunks);
    assert_eq!(harness.table_count("chunks_trigram").await?, keep_chunks);
    assert_eq!(harness.vector_index.count(), keep_res.chunks_created);
    assert!(
        !drop_blob.exists(),
        "imported library blob must be removed when its last document is deleted"
    );

    // Search for the deleted document returns zero hits; the remaining document stays searchable.
    let deleted_search = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid(
            "Solnhofen pterodactyl limestone",
            5,
        ))
        .await?;
    assert!(
        deleted_search.results.is_empty(),
        "deleted document must not be returned by hybrid search"
    );

    let keep_search = harness
        .hybrid_search
        .execute(SearchRequestDto::hybrid("basaltic pahoehoe lava", 5))
        .await?;
    assert_eq!(
        keep_search
            .results
            .first()
            .and_then(|r| r.document_id.as_deref()),
        Some(keep_res.document_id.as_str())
    );

    Ok(())
}

#[tokio::test]
async fn vector_index_persists_and_remains_searchable_across_disk_reload() -> Result<()> {
    let harness = PipelineHarness::new().await?;
    let astronomy_path = harness.temp_dir.path().join("astronomy.md");
    let linguistics_path = harness.temp_dir.path().join("linguistics.md");

    std::fs::write(
        &astronomy_path,
        "# Pulsar Timing\n\nMillisecond pulsars act as galactic chronometers for gravitational wave arrays.\n",
    )?;
    std::fs::write(
        &linguistics_path,
        "# Historical Phonology\n\nVowel shifts reshape diphthongs across Germanic dialects over centuries.\n",
    )?;

    let astro_res = harness.index_path(&astronomy_path).await?;
    let ling_res = harness.index_path(&linguistics_path).await?;
    let expected_vectors = astro_res.chunks_created + ling_res.chunks_created;

    harness.vector_index.save_to_disk()?;
    assert!(
        harness.index_path.exists(),
        "USearch index file must exist on disk at {}",
        harness.index_path.display()
    );

    // Drop original vector index and search use case, then reopen USearchVectorIndex from disk.
    let index_path = harness.index_path.clone();
    let database = harness.database.clone();
    let embedder = Arc::clone(&harness.embedder);
    let _temp_guard = harness.temp_dir;
    drop(harness.hybrid_search);
    drop(harness.index_file);
    drop(harness.reindex_document);
    drop(harness.delete_document);
    drop(harness.vector_index);

    let reloaded_index = Arc::new(USearchVectorIndex::open_or_create(
        EMBEDDING_DIM,
        index_path,
    )?);
    assert_eq!(
        reloaded_index.count(),
        expected_vectors,
        "reloaded USearch index must preserve all persisted vectors"
    );

    let reloaded_search =
        HybridSearchUseCase::new(
            embedder as Arc<dyn EmbeddingPort>,
            reloaded_index as Arc<dyn VectorSearchPort>,
            Arc::new(SqliteTextSearch::new(database.clone())) as Arc<dyn TextSearchPort>,
        )
        .with_chunk_repository(
            Arc::new(ChunkRepository::new(database)) as Arc<dyn ChunkRepositoryPort>
        );

    let vector_hit = reloaded_search
        .execute(SearchRequestDto {
            query: "millisecond pulsars gravitational wave chronometers".to_owned(),
            limit: Some(5),
            threshold: Some(0.15),
            mode: SearchModeDto::Vector,
        })
        .await?;
    let top_vector = vector_hit
        .results
        .first()
        .ok_or_else(|| anyhow!("reloaded vector index should return matching document"))?;
    assert_eq!(
        top_vector.document_id.as_deref(),
        Some(astro_res.document_id.as_str())
    );
    assert!(top_vector.content.contains("Millisecond pulsars"));

    let hybrid_hit = reloaded_search
        .execute(SearchRequestDto::hybrid(
            "diphthongs Germanic vowel shifts",
            5,
        ))
        .await?;
    let top_hybrid = hybrid_hit
        .results
        .first()
        .ok_or_else(|| anyhow!("reloaded hybrid search should return matching document"))?;
    assert_eq!(
        top_hybrid.document_id.as_deref(),
        Some(ling_res.document_id.as_str())
    );

    Ok(())
}
