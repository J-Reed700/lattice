use super::*;
use lattice_core::application::ports::{ChunkRepositoryPort, TextSearchPort};

fn chunk(document_id: &str, chunk_index: usize, score: f32) -> RankedChunk {
    RankedChunk {
        chunk_id: format!("{document_id}::{chunk_index}"),
        document_id: document_id.to_owned(),
        chunk_index,
        score,
        neighbor: false,
    }
}

/// A parish chronicle filed as `Crónica parroquial > 1911` (chunks 1–6), its harvest
/// subsection `… > 1911 > Cosecha` (7–8) and `… > 1912` (9). Bodies are cut to the given
/// lengths in characters; together they average 100.
async fn cronica() -> SqlitePool {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await
        .expect("in-memory pool");
    sqlx::raw_sql(SCHEMA).execute(&pool).await.expect("schema");
    sqlx::query(
        "INSERT INTO documents \
         (id, file_path, file_name, file_type, mime_type, size_bytes, created_at, updated_at) \
         VALUES ('cronica','/eval/cronica.md','cronica.md','MD','text/markdown',900,'t','t')",
    )
    .execute(&pool)
    .await
    .expect("document row");
    let year = "Crónica parroquial > 1911";
    let chunks = [
        (1, 25, year.to_owned()),
        (2, 80, year.to_owned()),
        (3, 40, year.to_owned()),
        (4, 20, year.to_owned()),
        (5, 70, year.to_owned()),
        (6, 60, year.to_owned()),
        (7, 200, format!("{year} > Cosecha")),
        (8, 200, format!("{year} > Cosecha")),
        (9, 205, "Crónica parroquial > 1912".to_owned()),
    ];
    for (index, chars, section) in chunks {
        let body: String = "Se bendijo la campana nueva de la ermita. "
            .chars()
            .cycle()
            .take(chars)
            .collect();
        sqlx::query(
            "INSERT INTO text_chunks (id, document_id, content, chunk_index, section) \
             VALUES (?, 'cronica', ?, ?, ?)",
        )
        .bind(format!("cronica::{index}"))
        .bind(body)
        .bind(index)
        .bind(section)
        .execute(&pool)
        .await
        .expect("chunk row");
    }
    pool
}

fn hits(indices: &[usize]) -> Vec<RankedChunk> {
    indices.iter().map(|&i| chunk("cronica", i, 0.5)).collect()
}

fn passages(ranked: &[RankedChunk]) -> Vec<usize> {
    ranked.iter().map(|c| c.chunk_index).collect()
}

#[tokio::test]
async fn carry_context_appends_within_the_room_the_hits_leave() {
    let pool = cronica().await;
    let top_k = 2;
    let mean = mean_chunk_chars(&pool).await.expect("mean");
    assert_eq!(mean, 100);
    // Hits of 80 and 70 characters leave 50 of the 200: the anchors' neighbours, in
    // order, are 1 (25), 3 (40), 4 (20) and 6 (60); the 40 and the 60 do not fit what is
    // left when they are reached, and the walk goes on past them.
    let mut ranked = hits(&[2, 5]);
    let carried = carry_context(&pool, &mut ranked, top_k * mean)
        .await
        .expect("carry");
    assert_eq!(carried, 2);
    assert_eq!(passages(&ranked), [2, 5, 1, 4]);
    assert!(ranked[2..].iter().all(|c| c.neighbor));

    // Hits that overrun the budget leave no room, and are never cut for it.
    let mut ranked = hits(&[2, 7]);
    let carried = carry_context(&pool, &mut ranked, top_k * mean)
        .await
        .expect("carry");
    assert_eq!((carried, passages(&ranked)), (0, vec![2, 7]));
}

#[tokio::test]
async fn the_mirror_reads_subsections_like_the_app() {
    let pool = cronica().await;
    // The year's last entry continues into its harvest subsection…
    let mut ranked = hits(&[6]);
    carry_context(&pool, &mut ranked, usize::MAX)
        .await
        .expect("carry");
    assert_eq!(passages(&ranked), [6, 5, 7]);
    // …but the subsection's last entry does not continue into the next year.
    let mut ranked = hits(&[8]);
    carry_context(&pool, &mut ranked, usize::MAX)
        .await
        .expect("carry");
    assert_eq!(passages(&ranked), [8, 7]);
}

#[test]
fn locator_names_the_document_and_the_passage() {
    assert_eq!(
        chunk("ops-rate-limit", 3, 0.02).locator(),
        "ops-rate-limit#3"
    );
}

#[tokio::test]
async fn schema_matches_what_the_search_services_query() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await
        .expect("in-memory pool");
    let db = Database::new(pool.clone());
    sqlx::raw_sql(SCHEMA).execute(&pool).await.expect("schema");
    sqlx::raw_sql(COLUMN_TRIGGER)
        .execute(&pool)
        .await
        .expect("trigger");
    sqlx::raw_sql(
        "INSERT INTO documents \
         (id, file_path, file_name, file_type, mime_type, size_bytes, created_at, updated_at) \
         VALUES ('d','/eval/d.md','d.md','MD','text/markdown',4,'t','t');
         INSERT INTO text_chunks \
         (id, document_id, content, contextualized_content, context_prefix, chunk_index, \
          start_char, end_char, section) \
         VALUES ('d::0','d','quota','[Document: d] quota','[Document: d]',0,0,5,'Limits');",
    )
    .execute(&pool)
    .await
    .expect("seed rows");

    // The trigger must split prefix and body the way the migration does, since BM25
    // weighs the two columns apart.
    let indexed: (String, String) =
        sqlx::query_as("SELECT content, header FROM chunks_fts WHERE chunk_id = 'd::0'")
            .fetch_one(&pool)
            .await
            .expect("trigger populated chunks_fts");
    assert_eq!(indexed, ("quota".to_owned(), "[Document: d]".to_owned()));

    // What the orchestrator's vault-wide branches read: the keyword search, which leaves
    // chat attachments out, and the chunk repository's attachment and body lookups.
    let hits =
        TextSearchPort::search_scoped(&SqliteTextSearch::new(db.clone()), "quota", 5, None, None)
            .await
            .expect("keyword search");
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (hits[0].chunk_id.as_str(), hits[0].doc_id.as_str()),
        ("d::0", "d")
    );
    let chunks = ChunkRepository::new(db);
    assert!(
        ChunkRepositoryPort::find_conversation_attached_chunk_ids(&chunks)
            .await
            .expect("attachment lookup")
            .is_empty()
    );
    let bodies = ChunkRepositoryPort::find_content_by_ids(&chunks, &["d::0".to_owned()])
        .await
        .expect("body lookup");
    assert_eq!(bodies.get("d::0").map(String::as_str), Some("quota"));
}
