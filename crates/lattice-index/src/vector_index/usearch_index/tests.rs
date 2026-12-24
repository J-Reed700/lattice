//! Tests for the USearch vector index.
use super::*;
use crate::vector_index::vector_ops::cosine_similarity_simd;
use lattice_core::application::ports::vector_search_port::VectorIndexEntry;
use lattice_core::application::ports::VectorSearchPort;
use std::cmp::Ordering as CmpOrdering;
use std::sync::atomic::Ordering;
// The scalar reference, so these assertions do not simply repeat whatever
// the SIMD kernel the rescore now uses happens to compute.
use crate::vector_index::vector_ops::cosine_similarity_naive;

fn make_test_index(dim: usize) -> USearchVectorIndex {
    USearchVectorIndex::new(dim, None).unwrap_or_else(|e| {
        panic!("Failed to create test index: {}", e);
    })
}

/// Inserting more vectors than the initially reserved capacity grows the
/// reservation (`ensure_capacity`) rather than overrunning USearch's nodes.
#[test]
fn growing_past_initial_capacity_does_not_crash() {
    let dim = 4;
    let index = make_test_index(dim);

    let count = INITIAL_INDEX_CAPACITY + 64;
    for i in 0..count {
        let angle = i as f32;
        index
            .add_embedding(
                format!("doc{}", i),
                vec![angle.cos(), angle.sin(), 0.0, 0.0],
            )
            .unwrap_or_else(|e| panic!("add {} failed: {}", i, e));
    }

    assert_eq!(index.index.size(), count);
    assert!(
        index.index.capacity() >= count,
        "capacity {} should have grown to hold {} vectors",
        index.index.capacity(),
        count
    );

    let results = VectorSearchPort::search(&index, &[1.0, 0.0, 0.0, 0.0], 5, 0.0)
        .unwrap_or_else(|e| panic!("search failed: {}", e));
    assert_eq!(results.len(), 5, "search must still work after growth");
}

#[test]
fn test_add_and_search() {
    let dim = 4;
    let index = make_test_index(dim);

    index
        .add_embedding("doc1".into(), vec![1.0, 0.0, 0.0, 0.0])
        .unwrap_or_else(|e| panic!("add failed: {}", e));
    index
        .add_embedding("doc2".into(), vec![0.0, 1.0, 0.0, 0.0])
        .unwrap_or_else(|e| panic!("add failed: {}", e));
    index
        .add_embedding("doc3".into(), vec![0.9, 0.1, 0.0, 0.0])
        .unwrap_or_else(|e| panic!("add failed: {}", e));

    let results = VectorSearchPort::search(&index, &[1.0, 0.0, 0.0, 0.0], 2, 0.0)
        .unwrap_or_else(|e| panic!("search failed: {}", e));

    assert_eq!(results.len(), 2);
    // doc1 should be the closest match
    assert_eq!(results[0].doc_id, "doc1");
}

#[test]
fn test_add_with_content() {
    let dim = 4;
    let index = make_test_index(dim);

    index
        .add_embedding_with_content(
            "emb_1".into(),
            vec![1.0, 0.0, 0.0, 0.0],
            "Hello world".into(),
            "chunk_1".into(),
            "doc_1".into(),
        )
        .unwrap_or_else(|e| panic!("add_with_content failed: {}", e));

    let results = VectorSearchPort::search(&index, &[1.0, 0.0, 0.0, 0.0], 1, 0.0)
        .unwrap_or_else(|e| panic!("search failed: {}", e));

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].doc_id, "doc_1");
    assert_eq!(results[0].chunk_id, "chunk_1");
    assert_eq!(results[0].content, "");
}

#[test]
fn test_remove() {
    let dim = 4;
    let index = make_test_index(dim);

    index
        .add_embedding("doc1".into(), vec![1.0, 0.0, 0.0, 0.0])
        .unwrap_or_else(|e| panic!("add failed: {}", e));

    assert_eq!(index.count(), 1);

    index
        .remove_embedding("doc1")
        .unwrap_or_else(|e| panic!("remove failed: {}", e));

    // count() reflects the live entries in the key map.
    assert_eq!(index.count(), 0);
}

#[test]
fn batch_removal_persists_and_preserves_other_documents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("removal.usearch");
    let index = USearchVectorIndex::new(4, Some(path.clone())).unwrap();
    index
        .publish_embeddings(
            (0..128)
                .map(|i| VectorIndexEntry {
                    id: format!("emb_{i}"),
                    embedding: vec![1.0, i as f32 / 128.0, 0.0, 0.0],
                    content: format!("Passage {i}"),
                    chunk_id: format!("chunk_{i}"),
                    document_id: if i < 127 { "deleted" } else { "kept" }.into(),
                })
                .collect(),
        )
        .unwrap();
    let mut ids: Vec<_> = (0..127).map(|i| format!("emb_{i}")).collect();
    ids.push("missing".into());
    ids.push("emb_0".into());
    index.remove_embeddings(&ids).unwrap();
    index.remove_embeddings(&ids).unwrap();
    let loaded = USearchVectorIndex::open_or_create(4, path).unwrap();
    assert_eq!(loaded.count(), 1);
    let hits = VectorSearchPort::search(&loaded, &[1.0, 0.0, 0.0, 0.0], 10, 0.0).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc_id, "kept");
}

#[test]
fn test_duplicate_rejected() {
    let dim = 4;
    let index = make_test_index(dim);

    index
        .add_embedding("doc1".into(), vec![1.0, 0.0, 0.0, 0.0])
        .unwrap_or_else(|e| panic!("add failed: {}", e));

    let result = index.add_embedding("doc1".into(), vec![0.0, 1.0, 0.0, 0.0]);
    assert!(result.is_err());
}

#[test]
fn test_dimension_mismatch() {
    let index = make_test_index(4);

    let result = index.add_embedding("doc1".into(), vec![1.0, 0.0]); // wrong dim
    assert!(result.is_err());
}

#[test]
fn test_clear() {
    let dim = 4;
    let index = make_test_index(dim);

    index
        .add_embedding("doc1".into(), vec![1.0, 0.0, 0.0, 0.0])
        .unwrap_or_else(|e| panic!("add failed: {}", e));
    index
        .add_embedding("doc2".into(), vec![0.0, 1.0, 0.0, 0.0])
        .unwrap_or_else(|e| panic!("add failed: {}", e));

    index
        .clear()
        .unwrap_or_else(|e| panic!("clear failed: {}", e));

    assert_eq!(index.count(), 0);
    assert!(index.state.read().id_to_key.is_empty());
}

#[test]
fn test_persistence() {
    let dim = 4;
    let temp_dir = tempfile::TempDir::new().unwrap_or_else(|e| panic!("tempdir: {}", e));
    let index_path = temp_dir.path().join("test_index.usearch");

    {
        let index = USearchVectorIndex::open_or_create(dim, index_path.clone())
            .unwrap_or_else(|e| panic!("open_or_create failed: {}", e));

        index
            .add_embedding_with_content(
                "emb_1".into(),
                vec![1.0, 0.0, 0.0, 0.0],
                "test content".into(),
                "chunk_1".into(),
                "doc_1".into(),
            )
            .unwrap_or_else(|e| panic!("add failed: {}", e));

        // save_to_disk is called by add_embedding_with_content, but also by Drop
    }

    // Reload
    let index2 = USearchVectorIndex::open_or_create(dim, index_path)
        .unwrap_or_else(|e| panic!("reload failed: {}", e));

    assert_eq!(index2.count(), 1);

    let results = VectorSearchPort::search(&index2, &[1.0, 0.0, 0.0, 0.0], 1, 0.0)
        .unwrap_or_else(|e| panic!("search failed: {}", e));

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].chunk_id, "chunk_1");
    assert_eq!(results[0].doc_id, "doc_1");
    // Chunk text is not persisted with the key map — SQLite already has
    // it, and a copy of the whole corpus is what made every save expensive.
    assert_eq!(results[0].content, "");

    assert_eq!(index2.hydrate_content(["emb_1".to_string()]), 1);
    let rehydrated = VectorSearchPort::search(&index2, &[1.0, 0.0, 0.0, 0.0], 1, 0.0).unwrap();
    assert_eq!(rehydrated[0].content, "");
}

#[test]
fn hydration_ignores_chunks_this_generation_has_no_vector_for() {
    let index = make_test_index(4);
    index
        .add_embedding_with_content(
            "emb_1".into(),
            vec![1.0, 0.0, 0.0, 0.0],
            String::new(),
            "chunk_1".into(),
            "doc_1".into(),
        )
        .unwrap();
    assert_eq!(
        index.hydrate_content(["emb_1".to_string(), "emb_absent".to_string()]),
        1
    );
    let hits = VectorSearchPort::search(&index, &[1.0, 0.0, 0.0, 0.0], 1, 0.0).unwrap();
    assert_eq!(hits[0].content, "");
}

#[test]
fn batch_publication_is_retryable_and_persists_all_source_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch.usearch");
    let index = USearchVectorIndex::new(4, Some(path.clone())).unwrap();
    let entries = || {
        (0..128)
            .map(|i| VectorIndexEntry {
                id: format!("emb_{i}"),
                embedding: vec![1.0, i as f32 / 128.0, 0.0, 0.0],
                content: format!("Source passage {i}"),
                chunk_id: format!("chunk_{i}"),
                document_id: "pdf".into(),
            })
            .collect()
    };
    index.publish_embeddings(entries()).unwrap();
    index.publish_embeddings(entries()).unwrap();
    assert_eq!(index.count(), 128);
    // Open before Drop to prove publication itself flushed the entire batch.
    let loaded = USearchVectorIndex::open_or_create(4, path).unwrap();
    assert_eq!(loaded.count(), 128);
    let hits = VectorSearchPort::search(&loaded, &[1.0, 0.0, 0.0, 0.0], 128, 0.0).unwrap();
    assert_eq!(hits.len(), 128);
    assert!(hits
        .iter()
        .all(|hit| hit.doc_id == "pdf" && hit.chunk_id.starts_with("chunk_")));
}

/// The whole point of coalescing: publishing does not touch the disk, and
/// one save afterwards captures everything that was published.
#[test]
fn coalesced_publication_writes_once_instead_of_once_per_document() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coalesced.usearch");
    let index = USearchVectorIndex::new(4, Some(path.clone()))
        .unwrap()
        .with_coalesced_saves();

    for document in 0..16 {
        index
            .publish_embeddings(
                (0..4)
                    .map(|chunk| VectorIndexEntry {
                        id: format!("emb_{document}_{chunk}"),
                        embedding: vec![1.0, document as f32 / 16.0, chunk as f32, 0.0],
                        content: String::new(),
                        chunk_id: format!("chunk_{document}_{chunk}"),
                        document_id: format!("doc_{document}"),
                    })
                    .collect(),
            )
            .unwrap();
        assert!(
            !path.exists(),
            "document {document} wrote the whole index to disk"
        );
    }
    assert!(index.is_dirty());

    index.save_to_disk().unwrap();
    assert!(!index.is_dirty());
    let loaded = USearchVectorIndex::open_or_create(4, path).unwrap();
    assert_eq!(
        loaded.count(),
        64,
        "one save must capture every publication"
    );
}

/// An index without a flusher — the summaries index, the eval harness, the
/// tests above — keeps writing on every mutation.
#[test]
fn the_default_policy_still_saves_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("immediate.usearch");
    let index = USearchVectorIndex::new(4, Some(path.clone())).unwrap();
    index
        .add_embedding("a".into(), vec![1.0, 0.0, 0.0, 0.0])
        .unwrap();
    assert!(path.exists());
    assert!(!index.is_dirty());
}

#[test]
fn a_save_replaces_the_index_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("atomic.usearch");
    let index = USearchVectorIndex::new(4, Some(path.clone()))
        .unwrap()
        .with_coalesced_saves();
    index
        .add_embedding("a".into(), vec![1.0, 0.0, 0.0, 0.0])
        .unwrap();
    index.save_to_disk().unwrap();

    let temp = PathBuf::from({
        let mut p = path.clone().into_os_string();
        p.push(".tmp");
        p
    });
    assert!(
        !temp.exists(),
        "a finished save must not leave its staging file behind"
    );

    // What a crash between `save` and `rename` leaves. It must never be
    // mistaken for the index itself.
    std::fs::write(&temp, b"half a graph").unwrap();
    let reopened = USearchVectorIndex::open_or_create(4, path).unwrap();
    assert_eq!(reopened.count(), 1);
    assert!(!temp.exists(), "a stale staging file should be cleaned up");
}

#[test]
fn a_search_does_not_wait_for_a_save_that_a_writer_is_waiting_for() {
    let index = std::sync::Arc::new(make_test_index(4));
    index
        .add_embedding("a".into(), vec![1.0, 0.0, 0.0, 0.0])
        .unwrap();

    // What a save holds while it writes the graph.
    let save = index.state.read();
    let writer = std::thread::spawn({
        let index = std::sync::Arc::clone(&index);
        move || index.add_embedding("b".into(), vec![0.0, 1.0, 0.0, 0.0])
    });
    // An ordinary read is refused from the moment the writer is waiting.
    while index.state.try_read().is_some() {
        std::thread::yield_now();
    }

    let (found, results) = std::sync::mpsc::channel();
    let search = std::thread::spawn({
        let index = std::sync::Arc::clone(&index);
        move || {
            let hits = VectorSearchPort::search(&*index, &[1.0, 0.0, 0.0, 0.0], 1, 0.0);
            found.send(hits.unwrap().len())
        }
    });
    let during_the_save = results.recv_timeout(std::time::Duration::from_secs(10));
    drop(save);
    writer.join().unwrap().unwrap();
    search.join().unwrap().unwrap();
    assert_eq!(during_the_save, Ok(1));
    assert_eq!(index.state.read().id_to_key.len(), 2);
}

#[test]
fn test_concurrent_add_no_desync() {
    use std::sync::Arc;
    use std::thread;

    let dim = 4;
    let index = Arc::new(make_test_index(dim));

    let mut handles = Vec::new();
    for i in 0..10 {
        let idx = index.clone();
        handles.push(thread::spawn(move || {
            let id = format!("doc_{}", i);
            let mut embedding = vec![0.0f32; 4];
            embedding[i % 4] = 1.0;
            idx.add_internal(id, embedding, None, None, None)
        }));
    }

    let mut successes = 0;
    for h in handles {
        if h.join().unwrap().is_ok() {
            successes += 1;
        }
    }

    assert_eq!(successes, 10);
    assert_eq!(index.count(), 10);

    let state = index.state.read();
    assert_eq!(state.id_to_key.len(), 10);
    assert_eq!(state.key_to_id.len(), 10);
    for (id, &key) in &state.id_to_key {
        assert_eq!(state.key_to_id.get(&key), Some(id));
    }
}

#[test]
fn test_keymap_path_derivation() {
    let dim = 4;
    let path = PathBuf::from("/data/usearch_index.usearch");
    let index = USearchVectorIndex::new(dim, Some(path)).unwrap();
    assert_eq!(
        index.keymap_path.as_deref(),
        Some(Path::new("/data/usearch_index.keymap.json"))
    );

    // Multi-dotted filename
    let path2 = PathBuf::from("/data/index.v2.usearch");
    let index2 = USearchVectorIndex::new(dim, Some(path2)).unwrap();
    assert_eq!(
        index2.keymap_path.as_deref(),
        Some(Path::new("/data/index.v2.keymap.json"))
    );
}

// ---------------------------------------------------------------------
// Compression
// ---------------------------------------------------------------------

fn unit(values: &[f32]) -> Vec<f32> {
    let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter().map(|v| v / norm).collect()
}

/// Deterministic stand-in for a Matryoshka embedding: pseudo-random
/// directions whose energy decays along the axis, which is the property
/// truncation relies on.
fn synthetic_vector(seed: u64, dim: usize, decay: f32) -> Vec<f32> {
    let mut x = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407)
        | 1;
    let mut values = Vec::with_capacity(dim);
    for i in 0..dim {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let unit_interval = (x >> 40) as f32 / (1u64 << 24) as f32;
        values.push((unit_interval * 2.0 - 1.0) * decay.powi(i as i32));
    }
    unit(&values)
}

fn i8_compression(dims: usize) -> VectorIndexCompression {
    VectorIndexCompression::truncated(dims, VectorQuantization::I8)
}

fn exact_cosine_ranking(query: &[f32], corpus: &[(String, Vec<f32>)]) -> Vec<String> {
    let mut scored: Vec<(String, f32)> = corpus
        .iter()
        .map(|(id, v)| (id.clone(), cosine_similarity_naive(query, v)))
        .collect();
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(CmpOrdering::Equal));
    scored.into_iter().map(|(id, _)| id).collect()
}

#[path = "compression_tests.rs"]
mod compression_tests;

/// The predicate runs inside the graph traversal, so nothing out of scope
/// survives, and a scope with enough members still yields a full `top_k`.
#[test]
fn a_scoped_search_returns_only_allowed_documents_and_still_fills_top_k() {
    scoped_search_fills_top_k_with_the_best_in_scope_chunks(EXACT_SEARCH_MAX_VECTORS);
}

#[test]
fn small_scope_in_large_index_exact_scores_only_eligible_vectors_and_caps_k() {
    let mut index =
        USearchVectorIndex::with_compression(4, None, VectorIndexCompression::None).unwrap();
    index.exact_search_max = 8;
    let query = unit(&[1.0, 0.0, 0.0, 0.0]);
    for i in 0..80 {
        let document_id = if i < 3 { "allowed" } else { "other" };
        let mut vector = vec![1.0f32, i as f32 / 1000.0, 0.0, 0.0];
        let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
        vector.iter_mut().for_each(|value| *value /= norm);
        index
            .add_embedding_with_content(
                format!("emb_{i}"),
                vector,
                format!("text {i}"),
                format!("chunk_{i}"),
                document_id.to_string(),
            )
            .unwrap();
    }
    let scope = HashSet::from(["allowed".to_string()]);
    let results = VectorSearchPort::search_scoped(&index, &query, 10, 0.0, Some(&scope)).unwrap();
    assert_eq!(results.len(), 3, "top_k is capped by scoped cardinality");
    assert!(results.iter().all(|result| result.doc_id == "allowed"));
    assert!(results
        .windows(2)
        .all(|pair| pair[0].score >= pair[1].score));
}

#[test]
fn narrow_scope_cost_and_exact_ids_depend_on_scope_not_corpus_size() {
    const DIM: usize = 8;
    const CORPUS: usize = 10_000;
    const SCOPE: usize = 100;
    const TOP_K: usize = 7;
    let index =
        USearchVectorIndex::with_compression(DIM, None, VectorIndexCompression::None).unwrap();
    let query = synthetic_vector(100, DIM, 0.8);
    let mut eligible = Vec::with_capacity(SCOPE);
    for i in 0..CORPUS {
        let vector = synthetic_vector(i as u64 + 100, DIM, 0.8);
        let in_scope = i < SCOPE;
        let document_id = if in_scope {
            format!("allowed-{i}")
        } else {
            format!("other-{i}")
        };
        let id = format!("chunk-{i}");
        index
            .add_embedding_with_content(
                id.clone(),
                vector.clone(),
                String::new(),
                id.clone(),
                document_id,
            )
            .unwrap();
        if in_scope {
            eligible.push((id, cosine_similarity_simd(&query, &vector)));
        }
    }

    let scope: HashSet<String> = (0..SCOPE).map(|i| format!("allowed-{i}")).collect();
    let hits = VectorSearchPort::search_scoped(&index, &query, TOP_K, 0.0, Some(&scope)).unwrap();
    eligible.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let expected: Vec<_> = eligible.iter().take(TOP_K).map(|(id, _)| id).collect();
    let actual: Vec<_> = hits.iter().map(|hit| &hit.chunk_id).collect();

    assert_eq!(actual, expected, "scoped results match exact ground truth");
    assert_eq!(
        index.exact_scope_scored.load(Ordering::Relaxed),
        SCOPE,
        "the exact scorer visits only eligible vectors, independent of the 10k corpus"
    );
}

/// The same contract past the exact-scan size, where the scope runs as a
/// predicate inside the graph traversal instead.
#[test]
fn a_scoped_graph_search_returns_only_allowed_documents_and_still_fills_top_k() {
    scoped_search_fills_top_k_with_the_best_in_scope_chunks(0);
}

fn scoped_search_fills_top_k_with_the_best_in_scope_chunks(exact_search_max: usize) {
    const DIM: usize = 16;
    const TOP_K: usize = 10;
    let corpus = widening_corpus(DIM, 512);
    let mut index = widening_index(DIM, &corpus);
    index.exact_search_max = exact_search_max;
    let query = synthetic_vector(2_024, DIM, 0.8);

    // Every fifth document, so the scope is both large enough to fill
    // `top_k` and selective enough that post-filtering would have had to
    // widen.
    let scope: HashSet<String> = (0..512)
        .filter(|i| i % 5 == 0)
        .map(|i| format!("doc{i}"))
        .collect();

    let hits = VectorSearchPort::search_scoped(&index, &query, TOP_K, 0.0, Some(&scope)).unwrap();

    assert_eq!(hits.len(), TOP_K, "a satisfiable scope must fill top_k");
    assert!(
        hits.iter().all(|h| scope.contains(&h.doc_id)),
        "an out-of-scope document survived the predicate: {hits:?}"
    );

    // …and they are the best in-scope chunks, not merely in-scope ones.
    let mut in_scope: Vec<(String, f32)> = corpus
        .iter()
        .filter(|(id, _)| scope.contains(&format!("doc{}", id.trim_start_matches("chunk"))))
        .map(|(id, v)| (id.clone(), cosine_similarity_naive(&query, v)))
        .collect();
    in_scope.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(CmpOrdering::Equal));
    let expected: Vec<&str> = in_scope
        .iter()
        .take(TOP_K)
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(
        hits.iter().map(|h| h.chunk_id.as_str()).collect::<Vec<_>>(),
        expected
    );
}

/// A scope of one document out of five hundred: the first traversal will
/// not find it, and the single exhaustive retry must.
#[test]
fn a_scope_of_one_distant_document_is_still_reached() {
    const DIM: usize = 16;
    let corpus = widening_corpus(DIM, 512);
    let index = widening_index(DIM, &corpus);
    let query = synthetic_vector(2_024, DIM, 0.8);

    // The worst-ranked chunk that still clears the bar. A negative cosine
    // is filtered out by the threshold, so scoping to one of those would
    // be testing the threshold rather than the traversal.
    let worst = exact_cosine_ranking(&query, &corpus)
        .into_iter()
        .rfind(|id| {
            corpus
                .iter()
                .find(|(candidate, _)| candidate == id)
                .is_some_and(|(_, v)| cosine_similarity_naive(&query, v) > 0.05)
        })
        .expect("some chunk clears the bar");
    let doc = format!("doc{}", worst.trim_start_matches("chunk"));
    let scope: HashSet<String> = [doc.clone()].into();

    let hits = VectorSearchPort::search_scoped(&index, &query, 5, 0.0, Some(&scope)).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc_id, doc);
    assert_eq!(hits[0].chunk_id, worst);
}

#[test]
fn an_empty_scope_returns_nothing_without_searching() {
    let index = widening_index(16, &widening_corpus(16, 32));
    let scope: HashSet<String> = HashSet::new();
    assert!(VectorSearchPort::search_scoped(
        &index,
        &synthetic_vector(1, 16, 0.8),
        5,
        0.0,
        Some(&scope)
    )
    .unwrap()
    .is_empty());
}

fn widening_corpus(dim: usize, count: u64) -> Vec<(String, Vec<f32>)> {
    (0..count)
        .map(|i| (format!("chunk{i}"), synthetic_vector(i, dim, 0.8)))
        .collect()
}

/// Forced onto the graph path: these tests pin the predicate and the
/// exhaustive retry, which an exact scan never needs.
fn widening_index(dim: usize, corpus: &[(String, Vec<f32>)]) -> USearchVectorIndex {
    let mut index = USearchVectorIndex::new(dim, None).unwrap();
    index.exact_search_max = 0;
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
    index
}

/// The logged waste: a scoped search whose scope was satisfiable but whose
/// threshold nothing could clear widened nine times across the whole index
/// before returning the empty list its first pass had already established.
/// The answer must stay empty — this pins the result, while the widening
/// loop now gives up once the nearest in-scope vector misses the bar.
#[test]
fn an_unreachable_threshold_still_returns_nothing() {
    const DIM: usize = 16;
    let corpus = widening_corpus(DIM, 128);
    let index = widening_index(DIM, &corpus);
    let query = synthetic_vector(7_777, DIM, 0.8);
    let scope: HashSet<String> = (0..128).map(|i| format!("doc{i}")).collect();

    let hits = VectorSearchPort::search_scoped(&index, &query, 10, 0.999_9, Some(&scope)).unwrap();

    assert!(hits.is_empty());
}

/// The property the early stop must not break. Here the scope — not the
/// threshold — is what empties the first candidate windows, so widening is
/// the only way to reach the answer and it has to keep going.
#[test]
fn a_scope_that_only_distant_documents_satisfy_is_still_reached() {
    const DIM: usize = 16;
    let corpus = widening_corpus(DIM, 128);
    let index = widening_index(DIM, &corpus);
    let query = synthetic_vector(7_777, DIM, 0.8);

    // Scope to the single worst-ranked document that still clears the bar,
    // so every early candidate window is filtered away entirely.
    let ranked = exact_cosine_ranking(&query, &corpus);
    let worst = ranked
        .iter()
        .rev()
        .find(|id| {
            corpus
                .iter()
                .find(|(candidate, _)| candidate == *id)
                .is_some_and(|(_, v)| cosine_similarity_naive(&query, v) > 0.05)
        })
        .expect("some chunk clears the bar")
        .clone();
    let doc = format!("doc{}", worst.trim_start_matches("chunk"));
    let scope: HashSet<String> = [doc.clone()].into();

    let hits = VectorSearchPort::search_scoped(&index, &query, 3, 0.05, Some(&scope)).unwrap();

    assert_eq!(hits.len(), 1, "widening must still reach a distant scope");
    assert_eq!(hits[0].doc_id, doc);
}

#[test]
fn chunks_for_one_document_share_interned_document_id_arc_across_insert_and_reload() {
    let dir = tempfile::tempdir().unwrap();
    let index_path = dir.path().join("interned.usearch");
    let index = USearchVectorIndex::new(4, Some(index_path.clone())).unwrap();
    index
        .add_embedding_with_content(
            "emb_1".into(),
            vec![1.0, 0.0, 0.0, 0.0],
            "first".into(),
            "c1".into(),
            "doc-shared".into(),
        )
        .unwrap();
    index
        .add_embedding_with_content(
            "emb_2".into(),
            vec![0.0, 1.0, 0.0, 0.0],
            "second".into(),
            "c2".into(),
            "doc-shared".into(),
        )
        .unwrap();

    {
        let state = index.state.read();
        let (key_arc, _) = state.document_to_keys.get_key_value("doc-shared").unwrap();
        let m1 = state.metadata.get("emb_1").unwrap();
        let m2 = state.metadata.get("emb_2").unwrap();
        assert!(Arc::ptr_eq(key_arc, &m1.document_id));
        assert!(Arc::ptr_eq(key_arc, &m2.document_id));
    }
    drop(index);

    let reloaded = USearchVectorIndex::open_or_create(4, index_path).unwrap();
    let state = reloaded.state.read();
    let (key_arc, _) = state.document_to_keys.get_key_value("doc-shared").unwrap();
    let m1 = state.metadata.get("emb_1").unwrap();
    let m2 = state.metadata.get("emb_2").unwrap();
    assert!(Arc::ptr_eq(key_arc, &m1.document_id));
    assert!(Arc::ptr_eq(key_arc, &m2.document_id));
}

#[test]
fn large_scope_with_dense_out_of_scope_cluster_past_hnsw_expansion_fills_top_k() {
    const DIM: usize = 16;
    const TOP_K: usize = 10;
    const EXACT_MAX: usize = 64;
    const ELIGIBLE: usize = 300;
    const OUT_OF_SCOPE: usize = HNSW_EXPANSION_SEARCH + 192;

    let mut index = USearchVectorIndex::new(DIM, None).unwrap();
    index.exact_search_max = EXACT_MAX;

    let mut query_raw = vec![0.0f32; DIM];
    query_raw[0] = 1.0;
    let query = unit(&query_raw);

    let mut min_out_of_scope_sim = 1.0f32;
    for i in 0..OUT_OF_SCOPE {
        let mut raw = synthetic_vector(10_000 + i as u64, DIM, 0.9);
        raw[0] = 25.0;
        let vector = unit(&raw);
        min_out_of_scope_sim = min_out_of_scope_sim.min(cosine_similarity_naive(&query, &vector));
        index
            .add_embedding_with_content(
                format!("out_emb_{i}"),
                vector,
                String::new(),
                format!("out_chunk_{i}"),
                "out_of_scope".to_string(),
            )
            .unwrap();
    }

    let mut eligible_corpus = Vec::with_capacity(ELIGIBLE);
    let mut max_in_scope_sim = -1.0f32;
    let mut scope = HashSet::with_capacity(ELIGIBLE);
    for i in 0..ELIGIBLE {
        let mut raw = synthetic_vector(20_000 + i as u64, DIM, 0.9);
        raw[0] = 0.6 + (i as f32 / 1_000.0);
        let vector = unit(&raw);
        max_in_scope_sim = max_in_scope_sim.max(cosine_similarity_naive(&query, &vector));
        let chunk_id = format!("in_chunk_{i}");
        let doc_id = format!("allowed_{i}");
        scope.insert(doc_id.clone());
        eligible_corpus.push((chunk_id.clone(), vector.clone()));
        index
            .add_embedding_with_content(
                format!("in_emb_{i}"),
                vector,
                String::new(),
                chunk_id,
                doc_id,
            )
            .unwrap();
    }

    assert!(index.count() > index.exact_search_max);
    assert!(ELIGIBLE > index.exact_search_max);
    const {
        assert!(OUT_OF_SCOPE > HNSW_EXPANSION_SEARCH);
    }
    assert!(
        min_out_of_scope_sim > max_in_scope_sim,
        "out-of-scope cluster ({min_out_of_scope_sim}) must sit closer to query than every in-scope vector ({max_in_scope_sim})"
    );

    let hits = VectorSearchPort::search_scoped(&index, &query, TOP_K, 0.0, Some(&scope)).unwrap();
    assert_eq!(
        hits.len(),
        TOP_K,
        "scoped search must widen past HNSW_EXPANSION_SEARCH and fill top_k"
    );
    assert!(hits.iter().all(|hit| scope.contains(&hit.doc_id)));
    assert!(hits.windows(2).all(|pair| pair[0].score >= pair[1].score));

    let expected = exact_cosine_ranking(&query, &eligible_corpus);
    assert_eq!(
        hits.iter().map(|h| h.chunk_id.as_str()).collect::<Vec<_>>(),
        expected
            .iter()
            .take(TOP_K)
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
}

#[test]
fn scoped_hnsw_underfill_falls_back_to_exact_scoped_without_dropping_hits() {
    const DIM: usize = 16;
    const TOP_K: usize = 10;
    const EXACT_MAX: usize = 16;
    const DECOYS: usize = 36;
    const TARGETS: usize = 12;
    const ELIGIBLE: usize = DECOYS + TARGETS;
    const OUT_OF_SCOPE: usize = 24;
    const THRESHOLD: f32 = 0.48;

    let mut index = USearchVectorIndex::with_compression(DIM, None, i8_compression(4)).unwrap();
    index.exact_search_max = EXACT_MAX;
    // Cap HNSW candidate window at 16 so the 36 prefix-collinear decoys
    // completely saturate filtered_search's approximate window and force the
    // exact_scoped full-vector fallback over `state.document_to_keys`.
    index.index.change_expansion_search(16);
    index.max_hnsw_scoped_candidates = 16;

    let mut query_raw = vec![0.0f32; DIM];
    query_raw[0] = 0.85;
    query_raw[4] = 0.5268;
    let query = unit(&query_raw);

    for i in 0..OUT_OF_SCOPE {
        let mut raw = vec![0.0f32; DIM];
        raw[0] = 1.0;
        raw[5] = (i as f32) * 0.01;
        index
            .add_embedding_with_content(
                format!("out_emb_{i}"),
                unit(&raw),
                String::new(),
                format!("out_chunk_{i}"),
                "out_of_scope".to_string(),
            )
            .unwrap();
    }

    let mut target_corpus = Vec::with_capacity(TARGETS);
    let mut scope = HashSet::with_capacity(ELIGIBLE);
    for i in 0..DECOYS {
        let mut raw = vec![0.0f32; DIM];
        // Collinear with `query` in the 4-D truncated prefix (projected cosine 1.0),
        // but opposing on dim 4 so full cosine (~0.445) misses `THRESHOLD` (0.48)
        // while staying within `RESCORE_ORDER_MARGIN` (0.05) of `THRESHOLD`.
        raw[0] = 0.85;
        raw[4] = -0.5268;
        let vector = unit(&raw);
        let chunk_id = format!("decoy_chunk_{i}");
        let doc_id = format!("allowed_decoy_{i}");
        scope.insert(doc_id.clone());
        index
            .add_embedding_with_content(
                format!("decoy_emb_{i}"),
                vector,
                String::new(),
                chunk_id,
                doc_id,
            )
            .unwrap();
    }

    for i in 0..TARGETS {
        let mut raw = vec![0.0f32; DIM];
        raw[0] = 0.78;
        raw[1] = 0.28;
        raw[4] = 0.55 + (i as f32 * 0.01);
        let vector = unit(&raw);
        let chunk_id = format!("in_chunk_{i}");
        let doc_id = format!("allowed_target_{i}");
        scope.insert(doc_id.clone());
        target_corpus.push((chunk_id.clone(), vector.clone()));
        index
            .add_embedding_with_content(
                format!("in_emb_{i}"),
                vector,
                String::new(),
                chunk_id,
                doc_id,
            )
            .unwrap();
    }

    let hits =
        VectorSearchPort::search_scoped(&index, &query, TOP_K, THRESHOLD, Some(&scope)).unwrap();
    assert_eq!(hits.len(), TOP_K);
    assert_eq!(
        index.exact_scope_scored.load(Ordering::Relaxed),
        ELIGIBLE,
        "exact_scoped fallback must score only the eligible in-scope vectors"
    );

    let expected = exact_cosine_ranking(&query, &target_corpus);
    assert_eq!(
        hits.iter().map(|h| h.chunk_id.as_str()).collect::<Vec<_>>(),
        expected
            .iter()
            .take(TOP_K)
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
}

#[test]
fn scoped_search_stops_without_exact_scan_when_partial_hits_exhaust_threshold() {
    const DIM: usize = 8;
    const TOP_K: usize = 10;
    const GENUINE_HITS: usize = 3;
    const LOW_SCORE_IN_SCOPE: usize = 600;
    const THRESHOLD: f32 = 0.7;

    let mut index = USearchVectorIndex::new(DIM, None).unwrap();
    index.exact_search_max = 128;

    let mut query = vec![0.0f32; DIM];
    query[0] = 1.0;

    let mut scope = HashSet::new();

    for i in 0..GENUINE_HITS {
        let mut raw = vec![0.0f32; DIM];
        raw[0] = 0.95 - (i as f32 * 0.02);
        raw[1] = 0.1 + (i as f32 * 0.02);
        let doc_id = format!("hit_doc_{i}");
        scope.insert(doc_id.clone());
        index
            .add_embedding_with_content(
                format!("hit_emb_{i}"),
                unit(&raw),
                String::new(),
                format!("hit_chunk_{i}"),
                doc_id,
            )
            .unwrap();
    }

    for i in 0..LOW_SCORE_IN_SCOPE {
        let mut raw = vec![0.0f32; DIM];
        raw[0] = 0.05;
        raw[2] = 1.0;
        raw[3] = (i as f32 * 0.001).sin();
        let doc_id = format!("cold_doc_{i}");
        scope.insert(doc_id.clone());
        index
            .add_embedding_with_content(
                format!("cold_emb_{i}"),
                unit(&raw),
                String::new(),
                format!("cold_chunk_{i}"),
                doc_id,
            )
            .unwrap();
    }

    let hits =
        VectorSearchPort::search_scoped(&index, &query, TOP_K, THRESHOLD, Some(&scope)).unwrap();
    assert_eq!(hits.len(), GENUINE_HITS);
    assert_eq!(
        index.exact_scope_scored.load(Ordering::Relaxed),
        0,
        "when a full HNSW beam already drops below threshold, search must stop without an exact_scoped scan"
    );
}

#[test]
fn sort_by_score_desc_ranks_non_finite_scores_below_all_finite_hits() {
    let mut rows = vec![
        ("nan", f32::NAN),
        ("neg", -0.25_f32),
        ("pos", 0.75_f32),
        ("inf", f32::INFINITY),
        ("mid", 0.1_f32),
    ];
    USearchVectorIndex::sort_by_score_desc(&mut rows, |(_, score)| *score);
    let labels: Vec<&str> = rows.iter().map(|(label, _)| *label).collect();
    assert_eq!(&labels[..3], &["pos", "mid", "neg"]);
    assert!(rows[3].1.is_nan() || rows[3].1.is_infinite());
    assert!(rows[4].1.is_nan() || rows[4].1.is_infinite());
}

#[test]
fn search_excluded_skips_denied_documents_and_preserves_recall_for_allowed_docs() {
    let index = USearchVectorIndex::new(3, None).unwrap();
    index
        .add_embedding_with_content(
            "e_denied".into(),
            vec![1.0, 0.0, 0.0],
            "restricted".into(),
            "c_denied".into(),
            "doc_denied".into(),
        )
        .unwrap();
    index
        .add_embedding_with_content(
            "e_ok_1".into(),
            vec![0.99, 0.1, 0.0],
            "allowed one".into(),
            "c_ok_1".into(),
            "doc_ok_1".into(),
        )
        .unwrap();
    index
        .add_embedding_with_content(
            "e_ok_2".into(),
            vec![0.9, 0.4, 0.0],
            "allowed two".into(),
            "c_ok_2".into(),
            "doc_ok_2".into(),
        )
        .unwrap();

    let denied = HashSet::from(["doc_denied".to_owned()]);
    let hits =
        VectorSearchPort::search_excluded(&index, &[1.0, 0.0, 0.0], 2, 0.0, &denied).unwrap();
    let doc_ids: Vec<&str> = hits.iter().map(|h| h.doc_id.as_str()).collect();
    assert_eq!(doc_ids, vec!["doc_ok_1", "doc_ok_2"]);
    assert!(!doc_ids.contains(&"doc_denied"));

    let deny_all = HashSet::from([
        "doc_denied".to_owned(),
        "doc_ok_1".to_owned(),
        "doc_ok_2".to_owned(),
    ]);
    assert!(
        VectorSearchPort::search_excluded(&index, &[1.0, 0.0, 0.0], 2, 0.0, &deny_all)
            .unwrap()
            .is_empty()
    );

    // An unattributed vector (absent from key_to_document) must fail closed
    // for both empty and non-empty deny-sets.
    index
        .add_embedding("e_unattributed".into(), vec![1.0, 0.0, 0.0])
        .unwrap();
    {
        let mut state = index.state.write();
        let key = state.id_to_key["e_unattributed"];
        state.key_to_document.remove(&key);
    }
    let empty_denied = HashSet::new();
    let with_empty =
        VectorSearchPort::search_excluded(&index, &[1.0, 0.0, 0.0], 10, 0.0, &empty_denied)
            .unwrap();
    assert!(
        !with_empty.iter().any(|h| h.chunk_id == "e_unattributed"),
        "empty deny-set leaked unattributed vector: {with_empty:?}"
    );
    let with_non_empty =
        VectorSearchPort::search_excluded(&index, &[1.0, 0.0, 0.0], 10, 0.0, &denied).unwrap();
    assert!(
        !with_non_empty
            .iter()
            .any(|h| h.chunk_id == "e_unattributed"),
        "non-empty deny-set leaked unattributed vector: {with_non_empty:?}"
    );
}
