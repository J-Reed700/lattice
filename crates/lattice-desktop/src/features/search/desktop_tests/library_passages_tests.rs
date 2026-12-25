//! The library a course reads, over the real document and chunk repositories.

use crate::features::search::use_cases::library_passages::LibraryPassages;
use crate::infrastructure::persistence::database::{initialize_database, DatabaseConnection};
use crate::infrastructure::persistence::repositories::{ChunkRepository, DocumentRepositoryImpl};
use lattice_core::application::ports::LibraryPassagesPort;
use std::collections::HashSet;
use std::sync::Arc;

const STAMP: &str = "2026-10-02T00:00:00Z";

#[tokio::test]
async fn document_text_returns_every_chunk_in_order_and_refuses_an_unfinished_import(
) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = DatabaseConnection::new(dir.path().join("library.db")).await?;
    initialize_database(db.database()).await?;
    let database = db.database().clone();
    let mut tx = database.begin_write().await?;
    let document_id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO documents(id,file_path,file_name,size_bytes,modified_at,indexed_at,created_at,updated_at,checksum,status) VALUES(?,?,?,?,?,?,?,?,?,?)")
        .bind(&document_id).bind(format!("/tmp/{document_id}.txt")).bind("Field notes.txt")
        .bind(22_i64)
        .bind(STAMP).bind(STAMP).bind(STAMP).bind(STAMP)
        .bind("a".repeat(64)).bind("indexed")
        .execute(&mut *tx).await?;
    for (index, content) in [
        (1_i64, "second".to_string()),
        (0, "first".to_string()),
        (2, "x".repeat(2_000_001)),
    ] {
        sqlx::query("INSERT INTO text_chunks(id,document_id,content,chunk_index) VALUES(?,?,?,?)")
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&document_id)
            .bind(content)
            .bind(index)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let library = LibraryPassages::new(
        crate::features::search::mocks::empty_hybrid_search(),
        Arc::new(DocumentRepositoryImpl::new(database.clone())),
        Arc::new(ChunkRepository::new(database.clone())),
    );
    let document = library
        .document_text(&document_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("indexed document missing"))?;
    assert_eq!(document.title, "Field notes.txt");
    let texts: Vec<_> = document.chunks.iter().map(|c| c.text.len()).collect();
    assert_eq!(texts, vec![5, 6, 2_000_001]);
    assert_eq!(document.chunks[0].text, "first");
    assert!(library
        .document_text(&uuid::Uuid::new_v4().to_string())
        .await?
        .is_none());
    let mut tx = database.begin_write().await?;
    sqlx::query("UPDATE documents SET status='processing' WHERE id=?")
        .bind(&document_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    assert!(library.document_text(&document_id).await.is_err());
    Ok(())
}

#[tokio::test]
async fn an_empty_scope_searches_nothing() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = DatabaseConnection::new(dir.path().join("library.db")).await?;
    initialize_database(db.database()).await?;
    let library = LibraryPassages::new(
        crate::features::search::mocks::empty_hybrid_search(),
        Arc::new(DocumentRepositoryImpl::new(db.database().clone())),
        Arc::new(ChunkRepository::new(db.database().clone())),
    );
    assert!(library
        .search("anything", &HashSet::new(), 10)
        .await?
        .is_empty());
    Ok(())
}
