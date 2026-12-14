use super::*;

#[test]
#[ignore = "builds a 20,001-vector index to exercise the actual production threshold"]
fn recall_across_the_production_exact_to_graph_boundary() {
    const DIM: usize = 64;
    const TOP_K: usize = 10;
    let corpus: Vec<_> = (0..=EXACT_SEARCH_MAX_VECTORS)
        .map(|i| (format!("chunk{i}"), synthetic_vector(i as u64, DIM, 0.98)))
        .collect();
    let index = USearchVectorIndex::new(DIM, None).unwrap();
    let build_started = std::time::Instant::now();
    for (id, vector) in corpus.iter().take(EXACT_SEARCH_MAX_VECTORS) {
        index
            .add_embedding_with_content(
                id.clone(),
                vector.clone(),
                id.clone(),
                id.clone(),
                id.clone(),
            )
            .unwrap();
    }
    let queries: Vec<_> = (0..32)
        .map(|i| synthetic_vector(100_000 + i, DIM, 0.98))
        .collect();
    let started = std::time::Instant::now();
    for query in &queries {
        let expected = exact_cosine_ranking(query, &corpus[..EXACT_SEARCH_MAX_VECTORS]);
        let hits = VectorSearchPort::search(&index, query, TOP_K, 0.0).unwrap();
        assert_eq!(
            hits.iter().map(|h| &h.chunk_id).collect::<Vec<_>>(),
            expected.iter().take(TOP_K).collect::<Vec<_>>()
        );
    }
    let exact_elapsed = started.elapsed();
    let (id, vector) = corpus.last().unwrap();
    index
        .add_embedding_with_content(
            id.clone(),
            vector.clone(),
            id.clone(),
            id.clone(),
            id.clone(),
        )
        .unwrap();
    assert!(index.count() > index.exact_search_max);
    let mut found = 0;
    let mut search_elapsed = std::time::Duration::ZERO;
    for query in &queries {
        let expected: HashSet<_> = exact_cosine_ranking(query, &corpus)
            .into_iter()
            .take(TOP_K)
            .collect();
        let started = std::time::Instant::now();
        let hits = VectorSearchPort::search(&index, query, TOP_K, 0.0).unwrap();
        search_elapsed += started.elapsed();
        assert_eq!(hits.len(), TOP_K);
        found += hits
            .iter()
            .filter(|h| expected.contains(&h.chunk_id))
            .count();
    }
    let recall = found as f64 / (queries.len() * TOP_K) as f64;
    eprintln!(
        "20,001 vectors, 64 dims, {} held-out synthetic queries: recall@10={recall:.4}, mean graph query={:?}, exact checks including oracle={exact_elapsed:?}, total={:?}",
        queries.len(),
        search_elapsed / queries.len() as u32,
        build_started.elapsed()
    );
    assert!(
        recall >= 0.95,
        "graph recall below the fixture's regression floor: {recall}"
    );
}

#[test]
fn compression_shrinks_the_usearch_vector_but_not_the_reported_dimension() {
    let index = USearchVectorIndex::with_compression(1024, None, i8_compression(512)).unwrap();
    assert_eq!(
        VectorSearchPort::dimension(&index),
        1024,
        "callers still hand in full embeddings"
    );
    assert_eq!(index.index.dimensions(), 512);
    assert_eq!(index.compression().bytes_per_vector(1024), 512);
}

#[test]
fn a_configuration_wider_than_the_embedding_is_rejected() {
    assert!(USearchVectorIndex::with_compression(384, None, i8_compression(512)).is_err());
    assert!(USearchVectorIndex::with_compression(384, None, i8_compression(0)).is_err());
}

/// The whole point of rescoring: the quantized, truncated index ranks `a`
/// first because their prefixes are collinear, but `b` is the better match
/// on the full vector. The exact score must win.
#[test]
fn rescoring_overrides_the_approximate_order() {
    let index = USearchVectorIndex::with_compression(4, None, i8_compression(2)).unwrap();
    let a = unit(&[1.0, 0.0, 0.0, 0.0]);
    let b = unit(&[0.8, 0.6, 1.0, 0.0]);
    index.add_embedding("a".into(), a.clone()).unwrap();
    index.add_embedding("b".into(), b.clone()).unwrap();

    let query = unit(&[1.0, 0.0, 1.0, 0.0]);

    // Precondition: in the truncated space `a` is the nearer neighbour.
    let projected = index.compression().project(&query).unwrap();
    let approximate = index.index.search(projected.as_ref(), 2).unwrap();
    let approximate_first = approximate.keys.first().copied().unwrap();
    assert_eq!(
        index
            .state
            .read()
            .key_to_id
            .get(&approximate_first)
            .map(String::as_str),
        Some("a"),
        "precondition: the lossy index prefers `a`"
    );

    let results = VectorSearchPort::search(&index, &query, 2, 0.0).unwrap();
    assert_eq!(
        results
            .iter()
            .map(|r| r.doc_id.as_str())
            .collect::<Vec<_>>(),
        vec!["b", "a"],
        "rescoring must reorder the candidate window"
    );

    // …and the reported score is the exact cosine, not the quantized one.
    let exact_b = cosine_similarity_naive(&query, &b);
    let exact_a = cosine_similarity_naive(&query, &a);
    assert!((results[0].score - exact_b).abs() < 1e-5, "{:?}", results);
    assert!((results[1].score - exact_a).abs() < 1e-5, "{:?}", results);
    assert!(exact_b > exact_a);
}

/// The contract users actually care about: turning compression on must not
/// change what comes back.
#[test]
fn compressed_search_returns_the_same_top_k_as_an_f32_index() {
    const DIM: usize = 16;
    const CORPUS: u64 = 96;
    const TOP_K: usize = 5;

    let corpus: Vec<(String, Vec<f32>)> = (0..CORPUS)
        .map(|i| (format!("doc{i}"), synthetic_vector(i, DIM, 0.8)))
        .collect();

    let plain = USearchVectorIndex::new(DIM, None).unwrap();
    let compressed = USearchVectorIndex::with_compression(DIM, None, i8_compression(8)).unwrap();
    for (id, vector) in &corpus {
        plain.add_embedding(id.clone(), vector.clone()).unwrap();
        compressed
            .add_embedding(id.clone(), vector.clone())
            .unwrap();
    }

    for seed in 1_000..1_010u64 {
        let query = synthetic_vector(seed, DIM, 0.8);

        let expected = exact_cosine_ranking(&query, &corpus);
        let expected: Vec<&str> = expected.iter().take(TOP_K).map(String::as_str).collect();

        let plain_hits = VectorSearchPort::search(&plain, &query, TOP_K, 0.0).unwrap();
        let plain_ids: Vec<&str> = plain_hits.iter().map(|r| r.doc_id.as_str()).collect();
        assert_eq!(plain_ids, expected, "f32 baseline drifted for seed {seed}");

        let compressed_hits = VectorSearchPort::search(&compressed, &query, TOP_K, 0.0).unwrap();
        let compressed_ids: Vec<&str> = compressed_hits.iter().map(|r| r.doc_id.as_str()).collect();
        assert_eq!(
            compressed_ids, plain_ids,
            "compressed top-{TOP_K} diverged for seed {seed}"
        );

        for (compressed_hit, plain_hit) in compressed_hits.iter().zip(plain_hits.iter()) {
            assert!(
                (compressed_hit.score - plain_hit.score).abs() < 1e-3,
                "score {} vs {} for {}",
                compressed_hit.score,
                plain_hit.score,
                compressed_hit.doc_id
            );
        }
    }
}

/// Scope post-filtering widens the candidate window in a loop; the rescore
/// has to run on every pass, not just the first.
///
/// The scope is deliberately the three *worst* matches in the corpus, so
/// the first candidate window cannot satisfy it and the loop must widen to
/// exhaustion. Because the scope holds exactly `top_k` documents the
/// expected answer is fully determined: those three, in exact-cosine order.
#[test]
fn scoped_search_rescores_inside_the_widening_loop() {
    const DIM: usize = 16;
    const TOP_K: usize = 3;

    let corpus: Vec<(String, Vec<f32>)> = (0..128u64)
        .map(|i| (format!("chunk{i}"), synthetic_vector(i, DIM, 0.8)))
        .collect();
    let query = synthetic_vector(7_777, DIM, 0.8);

    let index = USearchVectorIndex::with_compression(DIM, None, i8_compression(8)).unwrap();
    for (i, (id, vector)) in corpus.iter().enumerate() {
        index
            .add_embedding_with_content(
                id.clone(),
                vector.clone(),
                format!("passage {i}"),
                id.clone(),
                format!("doc{i}"),
            )
            .unwrap();
    }

    // Rank every chunk exactly, then scope to the weakest three that still
    // clear a 0.0 threshold (a negative cosine is filtered out by design).
    let ranked = exact_cosine_ranking(&query, &corpus);
    let positive: Vec<String> = ranked
        .into_iter()
        .filter(|id| {
            corpus
                .iter()
                .find(|(candidate, _)| candidate == id)
                .is_some_and(|(_, v)| cosine_similarity_naive(&query, v) > 0.05)
        })
        .collect();
    let worst: Vec<String> = positive.iter().rev().take(TOP_K).cloned().collect();
    let expected: Vec<String> = worst.iter().rev().cloned().collect();

    let scope: HashSet<String> = worst
        .iter()
        .map(|chunk| {
            let i = chunk.trim_start_matches("chunk");
            format!("doc{i}")
        })
        .collect();

    let hits = VectorSearchPort::search_scoped(&index, &query, TOP_K, 0.0, Some(&scope)).unwrap();
    assert_eq!(
        hits.iter().map(|h| h.chunk_id.as_str()).collect::<Vec<_>>(),
        expected.iter().map(String::as_str).collect::<Vec<_>>(),
        "scoped results must come back in exact-cosine order"
    );
    assert!(hits.iter().all(|h| scope.contains(&h.doc_id)));

    // Every score is the exact cosine, which is only possible if the
    // rescore ran on the widened pass that finally found these chunks.
    for hit in &hits {
        let (_, vector) = corpus
            .iter()
            .find(|(id, _)| *id == hit.chunk_id)
            .expect("hit must come from the corpus");
        assert!(
            (hit.score - cosine_similarity_naive(&query, vector)).abs() < 1e-5,
            "{} scored {} approximately",
            hit.chunk_id,
            hit.score
        );
    }
}

#[test]
fn compressed_index_survives_a_round_trip_through_disk() {
    const DIM: usize = 16;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("compressed.usearch");
    let compression = i8_compression(8);

    let corpus: Vec<(String, Vec<f32>)> = (0..32u64)
        .map(|i| (format!("emb_{i}"), synthetic_vector(i, DIM, 0.8)))
        .collect();

    {
        let index = USearchVectorIndex::open_or_create_with_compression(
            DIM,
            path.clone(),
            compression.clone(),
        )
        .unwrap();
        index
            .publish_embeddings(
                corpus
                    .iter()
                    .enumerate()
                    .map(|(i, (id, vector))| VectorIndexEntry {
                        id: id.clone(),
                        embedding: vector.clone(),
                        content: format!("Passage {i}"),
                        chunk_id: format!("chunk_{i}"),
                        document_id: "book".into(),
                    })
                    .collect(),
            )
            .unwrap();
    }

    assert!(
        crate::vector_index::rescore_store::vectors_path_for(&path).exists(),
        "full vectors must be persisted for rescoring after a restart"
    );

    let reloaded =
        USearchVectorIndex::open_or_create_with_compression(DIM, path, compression).unwrap();
    assert_eq!(reloaded.count(), 32);

    let query = synthetic_vector(4_242, DIM, 0.8);
    let expected: Vec<String> = exact_cosine_ranking(&query, &corpus)
        .into_iter()
        .take(3)
        .map(|id| id.replace("emb_", "chunk_"))
        .collect();
    let hits = VectorSearchPort::search(&reloaded, &query, 3, 0.0).unwrap();
    assert_eq!(
        hits.iter().map(|h| h.chunk_id.as_str()).collect::<Vec<_>>(),
        expected.iter().map(String::as_str).collect::<Vec<_>>(),
        "rescoring must still work against the reloaded side store"
    );
    assert!(hits.iter().all(|h| h.chunk_id.starts_with("chunk_")));
}

/// A deleted chunk must not be resurrected by a stale full-precision copy.
#[test]
fn removal_and_clear_drop_the_full_precision_copies() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("removal.usearch");
    let index = USearchVectorIndex::with_compression(4, Some(path), i8_compression(2)).unwrap();

    index
        .add_embedding("a".into(), unit(&[1.0, 0.0, 0.0, 0.0]))
        .unwrap();
    index
        .add_embedding("b".into(), unit(&[0.8, 0.6, 1.0, 0.0]))
        .unwrap();

    let key_a = *index.state.read().id_to_key.get("a").unwrap();
    let store = index.rescore.as_ref().unwrap();
    assert!(store.get(key_a).is_some());

    index.remove_embedding("a").unwrap();
    assert!(store.get(key_a).is_none(), "stale vector left behind");

    let key_b = *index.state.read().id_to_key.get("b").unwrap();
    index.clear().unwrap();
    assert!(
        store.get(key_b).is_none(),
        "clear must empty the side store"
    );
}

/// Losing the side store degrades to approximate scoring rather than
/// failing or dropping results — an index rebuild restores exactness.
#[test]
fn a_missing_full_vector_falls_back_to_the_approximate_score() {
    let index = USearchVectorIndex::with_compression(4, None, i8_compression(4)).unwrap();
    let vector = unit(&[1.0, 0.0, 0.0, 0.0]);
    index.add_embedding("a".into(), vector.clone()).unwrap();

    let key = *index.state.read().id_to_key.get("a").unwrap();
    index.rescore.as_ref().unwrap().remove(key).unwrap();

    let hits = VectorSearchPort::search(&index, &vector, 1, 0.0).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].score > 0.99, "score was {}", hits[0].score);
}
