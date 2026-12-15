use super::build::{self, Embedding, Progress};
use super::chunking::NewPassage;
use super::live::LiveIndexes;
use super::registry;
use super::store::{PassageStore, DB_FILE, META_IDENTITY};
use super::text_search::{
    match_expression, match_words, query_terms, PassageTextSearch, WordMatch, COMMON_STOPWORDS,
    MAX_TERMS,
};
use super::vectors::{vectors_path, Vectors};
use async_trait::async_trait;
use lattice_core::application::ports::{EmbeddingPort, TextSearchPort};
use lattice_core::shared::Result;
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const DIM: usize = 8;

/// Bag-of-words vectors, and every text it was asked to embed.
struct Words {
    identity: String,
    embedded: Mutex<Vec<String>>,
}

impl Words {
    fn new(identity: &str) -> Arc<Self> {
        Arc::new(Self {
            identity: identity.to_string(),
            embedded: Mutex::new(Vec::new()),
        })
    }

    fn vector(text: &str) -> Vec<f32> {
        let mut vector = [0.01f32; DIM];
        for word in text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
        {
            let bucket = word.bytes().fold(7usize, |hash, byte| {
                hash.wrapping_mul(31).wrapping_add(byte as usize)
            }) % DIM;
            vector[bucket] += 1.0;
        }
        let norm = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
        vector.iter().map(|x| x / norm).collect()
    }
}

#[async_trait]
impl EmbeddingPort for Words {
    async fn embed_single(&self, text: &str) -> Result<Vec<f32>> {
        Ok(Self::vector(text))
    }
    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.embedded.lock().extend(texts.iter().cloned());
        Ok(texts.iter().map(|text| Self::vector(text)).collect())
    }
    fn dimension(&self) -> usize {
        DIM
    }
    fn model_identity(&self) -> String {
        self.identity.clone()
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

fn passage(start: usize, end: usize, text: &str) -> NewPassage {
    NewPassage {
        start,
        end,
        text: text.to_string(),
    }
}

/// A store in a fresh directory, with `documents` each holding the passages
/// given as texts.
async fn store_with(dir: &Path, documents: &[(&str, &[&str])]) -> PassageStore {
    let store = PassageStore::open(dir).await.unwrap();
    for (key, texts) in documents {
        let passages: Vec<NewPassage> = texts
            .iter()
            .enumerate()
            .map(|(at, text)| passage(at, at + 1, text))
            .collect();
        store
            .replace(key, "stamp", "hash", &passages)
            .await
            .unwrap();
    }
    store
}

fn set(keys: &[&str]) -> HashSet<String> {
    keys.iter().map(|key| key.to_string()).collect()
}

mod store {
    use super::*;
    use lattice_core::shared::error::{AppError, ErrorClass};

    #[test]
    fn a_busy_store_makes_its_job_wait_rather_than_fail() {
        let busy = super::super::store::db_error("read documents")(sqlx::Error::PoolTimedOut);
        assert!(matches!(busy, AppError::DatabaseBusy(_)));
        assert_eq!(
            ErrorClass::of(&busy),
            ErrorClass::Outage,
            "a busy store is waited out"
        );
        let broken = super::super::store::db_error("read documents")(sqlx::Error::RowNotFound);
        assert!(!ErrorClass::of(&broken).is_temporary());
    }

    #[tokio::test]
    async fn a_rebuild_removes_only_the_index_files() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("chunks.db"), b"an earlier layout").unwrap();
        std::fs::write(vectors_path(temp.path(), "model-a"), b"old vectors").unwrap();
        std::fs::write(temp.path().join("notes.txt"), b"not the index's").unwrap();
        let _store = PassageStore::open(temp.path()).await.unwrap();
        assert!(!temp.path().join("chunks.db").exists());
        assert!(!vectors_path(temp.path(), "model-a").exists());
        assert!(
            temp.path().join("notes.txt").exists(),
            "a file the index did not write survives a rebuild"
        );
    }

    #[tokio::test]
    async fn replace_returns_what_it_replaced_and_marks_for_embedding() {
        let temp = tempfile::tempdir().unwrap();
        let store = PassageStore::open(temp.path()).await.unwrap();
        let first = store
            .replace(
                "a.md",
                "1:1",
                "h1",
                &[passage(1, 3, "alpha"), passage(4, 6, "beta")],
            )
            .await
            .unwrap();
        assert!(first.is_empty());
        let rows = store.passages_of("a.md").await.unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| (row.start, row.end, row.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(1, 3, "alpha"), (4, 6, "beta")]
        );
        assert_eq!(store.pending("").await.unwrap(), vec!["a.md"]);

        let mut replaced = store
            .replace("a.md", "2:2", "h2", &[passage(1, 2, "gamma")])
            .await
            .unwrap();
        replaced.sort();
        let mut old: Vec<i64> = rows.iter().map(|row| row.id).collect();
        old.sort();
        assert_eq!(replaced, old);
        let new = store.passages_of("a.md").await.unwrap();
        assert!(new[0].id > old[1], "ids are never handed out twice");
        let document = &store.documents("").await.unwrap()["a.md"];
        assert_eq!(
            (document.stamp.as_str(), document.content_hash.as_str()),
            ("2:2", "h2")
        );

        // A document with no passages has nothing to embed.
        store.replace("empty.md", "0:0", "h", &[]).await.unwrap();
        assert_eq!(store.pending("").await.unwrap(), vec!["a.md"]);
        store.mark_embedded(&["a.md".to_string()]).await.unwrap();
        assert!(store.pending("").await.unwrap().is_empty());
        store.reset_embedded().await.unwrap();
        assert_eq!(store.pending("").await.unwrap(), vec!["a.md"]);
        store.touch("a.md", "3:3").await.unwrap();
        assert_eq!(store.documents("a.md").await.unwrap()["a.md"].stamp, "3:3");
        store.close().await;
    }

    #[tokio::test]
    async fn a_prefix_takes_a_folder_and_not_its_namesake() {
        let temp = tempfile::tempdir().unwrap();
        let store = store_with(
            temp.path(),
            &[
                ("src/a.rs", &["one"]),
                ("src/b/c.rs", &["two"]),
                ("src2/d.rs", &["three"]),
            ],
        )
        .await;
        assert_eq!(
            store.keys_under("src").await.unwrap(),
            vec!["src/a.rs", "src/b/c.rs"]
        );
        assert_eq!(
            store.keys_under("src/a.rs").await.unwrap(),
            vec!["src/a.rs"]
        );
        assert_eq!(store.keys_under("").await.unwrap().len(), 3);
        let counts = store.counts("src").await.unwrap();
        assert_eq!((counts.documents_total, counts.passages_total), (2, 2));
        assert_eq!(counts.passages_embedded, 0);
        assert!(store.has_passages("src2").await.unwrap());
        assert!(!store.has_passages("docs").await.unwrap());

        let removed = store
            .remove(&store.keys_under("src").await.unwrap())
            .await
            .unwrap();
        assert_eq!(removed.len(), 2);
        assert_eq!(store.keys_under("").await.unwrap(), vec!["src2/d.rs"]);
        let found = store.full_text("\"one\"", None, 10).await.unwrap();
        assert!(found.is_empty(), "full text follows the passages out");
        store.close().await;
    }

    #[tokio::test]
    async fn full_text_keeps_to_its_scope_and_counts_terms_by_passage() {
        let temp = tempfile::tempdir().unwrap();
        let store = store_with(
            temp.path(),
            &[
                ("a.md", &["retry with backoff", "nothing here"]),
                ("b.md", &["retry retry retry"]),
            ],
        )
        .await;
        let everywhere = store.full_text("\"retry\"", None, 10).await.unwrap();
        assert_eq!(everywhere.len(), 2);
        assert!(
            everywhere.windows(2).all(|pair| pair[0].1 <= pair[1].1),
            "best bm25 first"
        );
        let rows = store
            .by_ids(&everywhere.iter().map(|(id, _)| *id).collect::<Vec<_>>())
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);

        let scoped = store
            .full_text("\"retry\"", Some(&set(&["a.md"])), 10)
            .await
            .unwrap();
        assert_eq!(scoped.len(), 1);
        let row = &store.by_ids(&[scoped[0].0]).await.unwrap()[0];
        assert_eq!(row.document, "a.md");
        let none = store
            .full_text("\"retry\"", Some(&HashSet::new()), 10)
            .await
            .unwrap();
        assert!(none.is_empty(), "an empty scope holds nothing");
        assert_eq!(
            store.full_text("\"retry\"", None, 1).await.unwrap().len(),
            1
        );

        let terms = store
            .term_counts(&[
                "retry".to_string(),
                "nothing".to_string(),
                "absent".to_string(),
            ])
            .await
            .unwrap();
        assert_eq!(terms.get("retry"), Some(&2), "passages, not occurrences");
        assert_eq!(terms.get("nothing"), Some(&1));
        assert_eq!(terms.get("absent"), None);
        store.close().await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_rebuild_that_cannot_clear_its_files_says_so() {
        use std::os::windows::fs::OpenOptionsExt;

        let temp = tempfile::tempdir().unwrap();
        let store = store_with(temp.path(), &[("a.md", &["alpha"])]).await;
        store.set_meta("version", "1").await.unwrap();
        store.set_meta(META_IDENTITY, "model-a").await.unwrap();
        store.close().await;
        let vectors = vectors_path(temp.path(), "model-a");
        std::fs::write(&vectors, b"old vectors").unwrap();
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&vectors)
            .unwrap();

        assert!(PassageStore::open(temp.path()).await.is_err());
    }

    #[test]
    fn a_journal_sqlite_deleted_first_counts_as_removed() {
        let temp = tempfile::tempdir().unwrap();
        let journal = temp.path().join(format!("{DB_FILE}-shm"));

        super::super::store::remove_index_file(&journal).unwrap();
    }

    #[tokio::test]
    async fn another_schema_version_rebuilds_from_an_empty_directory() {
        let temp = tempfile::tempdir().unwrap();
        let store = store_with(temp.path(), &[("a.md", &["alpha"])]).await;
        store.set_meta("version", "1").await.unwrap();
        store.set_meta(META_IDENTITY, "model-a").await.unwrap();
        store.close().await;
        std::fs::write(vectors_path(temp.path(), "model-a"), b"old vectors").unwrap();

        let store = PassageStore::open(temp.path()).await.unwrap();
        assert!(store.keys_under("").await.unwrap().is_empty());
        assert_eq!(store.meta(META_IDENTITY).await.unwrap(), None);
        assert!(!vectors_path(temp.path(), "model-a").exists());
        store.close().await;

        // Same version: nothing is touched.
        let store = store_with(temp.path(), &[("b.md", &["beta"])]).await;
        store.close().await;
        let store = PassageStore::open(temp.path()).await.unwrap();
        assert_eq!(store.keys_under("").await.unwrap(), vec!["b.md"]);
        store.close().await;
    }

    #[tokio::test]
    async fn a_directory_without_a_store_is_emptied_first() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("index");
        std::fs::create_dir_all(dir.join("kept")).unwrap();
        std::fs::write(dir.join("chunks.db"), b"an earlier layout").unwrap();
        std::fs::write(vectors_path(&dir, "model-a"), b"vectors of other ids").unwrap();
        let store = PassageStore::open(&dir).await.unwrap();
        assert!(dir.join(DB_FILE).exists());
        assert!(!dir.join("chunks.db").exists());
        assert!(!vectors_path(&dir, "model-a").exists());
        assert!(dir.join("kept").is_dir(), "only files directly in it go");
        store.close().await;
    }
}

mod directories {
    use super::*;

    #[tokio::test]
    async fn the_registry_reads_meta_and_counts_without_opening() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let store = store_with(&base.join("one"), &[("src/a.rs", &["alpha", "beta"])]).await;
        store.set_meta("root", "/somewhere").await.unwrap();
        std::fs::create_dir_all(base.join("two")).unwrap();
        std::fs::write(base.join("stray.txt"), b"not an index").unwrap();

        let mut entries = registry::list(base).await;
        entries.sort_by(|a, b| a.dir.cmp(&b.dir));
        assert_eq!(entries.len(), 2, "directories only");
        assert_eq!(
            entries[0].meta.get("root").map(String::as_str),
            Some("/somewhere")
        );
        assert!(entries[1].meta.is_empty(), "no store, no meta");

        let inspected = registry::inspect(&base.join("one"), "src")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(inspected.counts.passages_total, 2);
        assert!(inspected.meta.contains_key("root"));
        assert!(registry::inspect(&base.join("two"), "")
            .await
            .unwrap()
            .is_none());
        assert!(registry::dir_bytes(&base.join("one")) > 0);
        assert_eq!(registry::dir_bytes(&base.join("missing")), 0);
        store.close().await;
    }
}

mod text_search {
    use super::*;

    #[test]
    fn common_stopwords_table_is_strictly_sorted() {
        assert!(
            COMMON_STOPWORDS.windows(2).all(|pair| pair[0] < pair[1]),
            "COMMON_STOPWORDS must stay strictly sorted for binary_search"
        );
    }

    #[test]
    fn full_text_queries_are_quoted_literals() {
        assert_eq!(
            match_expression("where is \"retry\" NEAR(x)?").as_deref(),
            Some("\"retry\"* OR \"near\"* OR \"where\"* OR \"is\"")
        );
        assert_eq!(match_expression("a ! ?"), None);
        assert_eq!(
            match_expression("handle_retry").as_deref(),
            Some("\"handle_retry\"*")
        );
    }

    #[test]
    fn query_terms_filter_stopwords_keep_stopword_only_fallback_and_scale_to_max_terms() {
        assert_eq!(MAX_TERMS, 256);
        assert_eq!(
            query_terms("Retry the RETRY a x Backoff_policy, retry!"),
            ["retry", "backoff_policy", "the"]
        );
        assert_eq!(
            query_terms("where is the to be or not to be"),
            ["where", "is", "the", "to", "be", "or", "not"],
            "a query consisting solely of stopwords keeps them in order"
        );
        assert!(query_terms("a ! ?").is_empty());

        // Leading stopwords in a long pasted query never crowd out technical
        // identifiers even when more than MAX_TERMS content words follow.
        let stopword_prefix = COMMON_STOPWORDS[..40].join(" ");
        let many = (0..MAX_TERMS + 32)
            .map(|number| format!("word{number}"))
            .collect::<Vec<_>>()
            .join(" ");
        let kept: Vec<String> = (0..MAX_TERMS)
            .map(|number| format!("word{number}"))
            .collect();
        assert_eq!(query_terms(&format!("{stopword_prefix} {many}")), kept);
        assert_eq!(query_terms(&many), kept);
        let expression = match_words(&many, WordMatch::Whole).unwrap();
        assert_eq!(expression.matches(" OR ").count(), MAX_TERMS - 1);
        assert!(expression.ends_with(&format!("\"word{}\"", MAX_TERMS - 1)));
        assert_eq!(
            match_words("where is \"retry\" NEAR(x)?", WordMatch::Prefix).as_deref(),
            Some("\"retry\"* OR \"near\"* OR \"where\"* OR \"is\"")
        );
        assert_eq!(
            match_words("where is \"retry\" NEAR(x)?", WordMatch::Whole).as_deref(),
            Some("\"retry\" OR \"near\" OR \"where\" OR \"is\"")
        );
    }

    #[tokio::test]
    async fn records_carry_their_document_and_writes_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(
            store_with(
                temp.path(),
                &[
                    ("a.md", &["retry with backoff"]),
                    ("b.md", &["retry retry"]),
                ],
            )
            .await,
        );
        let search = PassageTextSearch::new(Arc::clone(&store));
        let all = search.search_scoped("retry", 10, None, None).await.unwrap();
        assert_eq!(all.len(), 2);
        assert!((all[0].score - 1.0).abs() < 1e-6, "the best scores one");
        assert!(all
            .iter()
            .all(|record| record.chunk_id.parse::<i64>().is_ok()));
        let scoped = search
            .search_scoped("retry", 10, Some("ignored"), Some(&set(&["a.md"])))
            .await
            .unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].doc_id, "a.md");
        assert_eq!(scoped[0].content, "retry with backoff");
        assert!(search
            .search_scoped("retry", 10, None, Some(&HashSet::new()))
            .await
            .unwrap()
            .is_empty());
        assert!(search.search("! ?", 10).await.unwrap().is_empty());
        assert_eq!(search.count().await.unwrap(), 2);
        assert!(search.index_document("x", "y").await.is_err());
        assert!(search.clear().await.is_err());
        store.close().await;
    }
}

mod embedding {
    use super::*;

    #[derive(Default)]
    struct Told {
        started: Option<usize>,
        embedded: Vec<usize>,
        saved: Vec<usize>,
    }

    impl Progress for Told {
        fn started(&mut self, documents: usize) {
            self.started = Some(documents);
        }
        fn embedded(&mut self, count: usize) {
            self.embedded.push(count);
        }
        fn saved(&mut self, documents: usize) {
            self.saved.push(documents);
        }
    }

    fn embedding(words: &Arc<Words>) -> Embedding {
        Embedding {
            embedder: Arc::clone(words) as Arc<dyn EmbeddingPort>,
            batch_size: 2,
            save_every: 2,
            embed_text: Arc::new(|passage| format!("{}\n{}", passage.document, passage.text)),
            turns: Arc::default(),
        }
    }

    #[tokio::test]
    async fn documents_are_marked_at_saves_and_a_second_round_has_nothing_to_do() {
        let temp = tempfile::tempdir().unwrap();
        let store = store_with(
            temp.path(),
            &[
                ("a.md", &["alpha one", "alpha two", "alpha three"]),
                ("b.md", &["beta"]),
                ("c.md", &[]),
            ],
        )
        .await;
        let words = Words::new("model-a");
        let vectors = Vectors::open(&store, "model-a", DIM).await.unwrap();
        let mut told = Told::default();
        let round = build::embed_pending(
            &store,
            &vectors,
            &embedding(&words),
            "",
            &CancellationToken::new(),
            &mut told,
        )
        .await
        .unwrap();
        assert_eq!(round.passages, 4);
        assert!(!round.cancelled);
        assert_eq!(
            told.started,
            Some(2),
            "the empty document was never pending"
        );
        assert_eq!(told.embedded, vec![2, 2]);
        assert_eq!(told.saved.iter().sum::<usize>(), 2);
        assert_eq!(vectors.count(), 4);
        assert!(vectors_path(temp.path(), "model-a").exists(), "saved");
        assert!(store.pending("").await.unwrap().is_empty());
        assert!(
            words
                .embedded
                .lock()
                .iter()
                .any(|text| text == "a.md\nalpha one"),
            "the owner's embed text is what the model reads"
        );

        let mut again = Told::default();
        let round = build::embed_pending(
            &store,
            &vectors,
            &embedding(&words),
            "",
            &CancellationToken::new(),
            &mut again,
        )
        .await
        .unwrap();
        assert_eq!(round.passages, 0);
        assert_eq!(again.started, None);
        store.close().await;
    }

    #[tokio::test]
    async fn a_cancelled_round_leaves_its_documents_pending() {
        let temp = tempfile::tempdir().unwrap();
        let store = store_with(temp.path(), &[("a.md", &["alpha"]), ("b.md", &["beta"])]).await;
        let words = Words::new("model-a");
        let vectors = Vectors::open(&store, "model-a", DIM).await.unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let round = build::embed_pending(
            &store,
            &vectors,
            &embedding(&words),
            "",
            &cancel,
            &mut Told::default(),
        )
        .await
        .unwrap();
        assert!(round.cancelled);
        assert_eq!(round.passages, 0);
        assert_eq!(store.pending("").await.unwrap(), vec!["a.md", "b.md"]);
        store.close().await;
    }

    #[tokio::test]
    async fn a_new_identity_drops_the_vectors_and_keeps_the_passages() {
        let temp = tempfile::tempdir().unwrap();
        let store = store_with(temp.path(), &[("a.md", &["alpha"]), ("b.md", &["beta"])]).await;
        let first = Words::new("model-a");
        let vectors = Vectors::open(&store, "model-a", DIM).await.unwrap();
        build::embed_pending(
            &store,
            &vectors,
            &embedding(&first),
            "",
            &CancellationToken::new(),
            &mut Told::default(),
        )
        .await
        .unwrap();
        assert!(store.pending("").await.unwrap().is_empty());

        let again = Vectors::open(&store, "model-a", DIM).await.unwrap();
        assert_eq!(again.count(), 2, "the same model keeps its vectors");
        assert!(store.pending("").await.unwrap().is_empty());

        let other = Vectors::open(&store, "model:b/2", DIM).await.unwrap();
        assert_eq!(other.count(), 0);
        assert!(!vectors_path(temp.path(), "model-a").exists());
        assert_eq!(store.pending("").await.unwrap(), vec!["a.md", "b.md"]);
        assert_eq!(store.counts("").await.unwrap().passages_total, 2);
        assert_eq!(
            store.meta(META_IDENTITY).await.unwrap().as_deref(),
            Some("model:b/2")
        );
        store.close().await;
    }
}

mod live {
    use super::*;

    #[tokio::test]
    async fn a_directory_is_opened_once_and_closed_by_its_last_user() {
        let temp = tempfile::tempdir().unwrap();
        let live = LiveIndexes::default();
        let first = live.acquire(temp.path()).await.unwrap();
        let second = live.acquire(temp.path()).await.unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert!(first.engine().is_none(), "nothing prepared yet");
        let engine = first.prepare(Words::new("model-a")).await.unwrap();
        assert_eq!(engine.vectors.count(), 0);
        assert!(second.engine().is_some(), "users share the engine");

        live.release(&first).await;
        assert!(second.store.meta("anything").await.is_ok(), "still held");
        live.release(&second).await;
        assert!(second.store.meta("anything").await.is_err(), "pool closed");
        let reopened = live.acquire(temp.path()).await.unwrap();
        assert!(!Arc::ptr_eq(&reopened, &first));
        live.release(&reopened).await;
    }
}

#[path = "crash_tests.rs"]
mod crash;

mod browse {
    use super::*;
    use lattice_core::shared::AppError;

    #[tokio::test]
    async fn missing_store_returns_none_for_all_browse_and_fts_queries() {
        let temp = tempfile::tempdir().unwrap();
        assert!(
            registry::list_documents_page(temp.path(), "", None, None, None, 10)
                .await
                .unwrap()
                .is_none()
        );
        assert!(registry::list_directory_page(temp.path(), "", None, 10)
            .await
            .unwrap()
            .is_none());
        assert!(
            registry::search_passages_fts(temp.path(), "", "retry", 0, 10)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn documents_page_traverses_all_pages_and_respects_prefix_query_and_extension() {
        let temp = tempfile::tempdir().unwrap();
        let store = PassageStore::open(temp.path()).await.unwrap();
        let files = [
            "README.md",
            "src/.rs",
            "src/a_100%.rs",
            "src/lib.rs",
            "src/nested/deep.RS",
            "src/nested/notes.md",
            "src-old/legacy.rs",
            "src2/other.rs",
            "v1.rs/README",
        ];
        for (i, key) in files.iter().enumerate() {
            store
                .replace(key, &format!("{}:1700000000000000000", i + 10), "h", &[])
                .await
                .unwrap();
        }
        store.close().await;

        // Full multi-page keyset traversal (page_size = 3 -> 3 pages, 0 duplicates).
        let mut seen = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page =
                registry::list_documents_page(temp.path(), "", None, None, cursor.as_deref(), 3)
                    .await
                    .unwrap()
                    .unwrap();
            seen.extend(page.items.into_iter().map(|row| row.key));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        let mut expected: Vec<String> = files.iter().map(|s| (*s).to_string()).collect();
        expected.sort();
        assert_eq!(seen, expected);

        // Prefix isolation: "src" must exclude "src-old/*" and "src2/*".
        let under_src = registry::list_documents_page(temp.path(), "src", None, None, None, 20)
            .await
            .unwrap()
            .unwrap();
        let src_keys: Vec<String> = under_src.items.into_iter().map(|r| r.key).collect();
        assert_eq!(
            src_keys,
            vec![
                "src/.rs",
                "src/a_100%.rs",
                "src/lib.rs",
                "src/nested/deep.RS",
                "src/nested/notes.md",
            ]
        );
        assert!(under_src.next_cursor.is_none());

        // Extension filter is case-insensitive, excludes dotfile ".rs" and dir "v1.rs/README".
        let rs_only = registry::list_documents_page(temp.path(), "", None, Some(".rs"), None, 20)
            .await
            .unwrap()
            .unwrap();
        let rs_keys: Vec<String> = rs_only.items.into_iter().map(|r| r.key).collect();
        assert_eq!(
            rs_keys,
            vec![
                "src-old/legacy.rs",
                "src/a_100%.rs",
                "src/lib.rs",
                "src/nested/deep.RS",
                "src2/other.rs",
            ]
        );

        // Substring filter treats `%` and `_` literally (case-insensitive).
        let literal =
            registry::list_documents_page(temp.path(), "src", Some("A_100%"), None, None, 20)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(literal.items.len(), 1);
        assert_eq!(literal.items[0].key, "src/a_100%.rs");
    }

    #[tokio::test]
    async fn documents_page_matches_non_ascii_filenames_case_insensitively_across_pages() {
        let temp = tempfile::tempdir().unwrap();
        let store = PassageStore::open(temp.path()).await.unwrap();
        for key in [
            "docs/Übersicht.md",
            "docs/notes.md",
            "docs/école.md",
            "docs/École_avancee.md",
            "docs/ÉCOLE_notes.md",
            "docs/école_intro.md",
            "docs/école_outro.md",
            "Résumé.txt",
        ] {
            store
                .replace(key, "10:1700000000000000000", "h", &[])
                .await
                .unwrap();
        }
        store.close().await;

        // Exact case and lowercased Unicode queries both find Übersicht.md.
        for query in ["Übersicht", "übersicht", "ÜBERSICHT"] {
            let page = registry::list_documents_page(temp.path(), "", Some(query), None, None, 20)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                page.items.into_iter().map(|r| r.key).collect::<Vec<_>>(),
                vec!["docs/Übersicht.md"],
                "query `{query}` should find Übersicht.md"
            );
        }

        // Uppercase query finds lowercase filename and lowercase query finds uppercase filename.
        let ecole_upper =
            registry::list_documents_page(temp.path(), "", Some("École"), None, None, 20)
                .await
                .unwrap()
                .unwrap();
        let expected_ecole = vec![
            "docs/ÉCOLE_notes.md".to_string(),
            "docs/École_avancee.md".to_string(),
            "docs/école.md".to_string(),
            "docs/école_intro.md".to_string(),
            "docs/école_outro.md".to_string(),
        ];
        assert_eq!(
            ecole_upper
                .items
                .into_iter()
                .map(|r| r.key)
                .collect::<Vec<_>>(),
            expected_ecole
        );

        let resume = registry::list_documents_page(temp.path(), "", Some("résumé"), None, None, 20)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            resume.items.into_iter().map(|r| r.key).collect::<Vec<_>>(),
            vec!["Résumé.txt"]
        );

        // Multi-page keyset pagination across Unicode filename matches (page_size = 2)
        // yields every match in key order with zero overlap and zero missed files.
        let mut collected = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let page = registry::list_documents_page(
                temp.path(),
                "docs",
                Some("école"),
                None,
                cursor.as_deref(),
                2,
            )
            .await
            .unwrap()
            .unwrap();
            pages += 1;
            assert!(page.items.len() <= 2);
            collected.extend(page.items.into_iter().map(|r| r.key));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(pages, 3);
        assert_eq!(collected, expected_ecole);

        // Prefix itself is excluded from substring matching.
        let prefix_only =
            registry::list_documents_page(temp.path(), "docs", Some("docs"), None, None, 20)
                .await
                .unwrap()
                .unwrap();
        assert!(prefix_only.items.is_empty());
    }

    #[tokio::test]
    async fn documents_page_matches_basename_by_default_and_relative_path_when_query_contains_slash(
    ) {
        let temp = tempfile::tempdir().unwrap();
        let store = PassageStore::open(temp.path()).await.unwrap();
        for key in [
            "src/auth/login.rs",
            "src/auth.rs",
            "src/docs/Übersicht.md",
            "src/other.rs",
        ] {
            store
                .replace(key, "10:1700000000000000000", "h", &[])
                .await
                .unwrap();
        }
        store.close().await;

        // Without `/`, only the basename is matched (`src/auth/login.rs` is NOT matched by `"auth"`).
        let auth_base =
            registry::list_documents_page(temp.path(), "", Some("auth"), None, None, 20)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            auth_base
                .items
                .into_iter()
                .map(|r| r.key)
                .collect::<Vec<_>>(),
            vec!["src/auth.rs"]
        );

        // With `/`, the post-prefix relative path is matched (`"auth/login"` finds `src/auth/login.rs`).
        let auth_path =
            registry::list_documents_page(temp.path(), "", Some("auth/login"), None, None, 20)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            auth_path
                .items
                .into_iter()
                .map(|r| r.key)
                .collect::<Vec<_>>(),
            vec!["src/auth/login.rs"]
        );

        // Unicode basename and `/`-path matching, while directory name alone without `/` does not match.
        let unicode_base =
            registry::list_documents_page(temp.path(), "", Some("übersicht"), None, None, 20)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            unicode_base
                .items
                .into_iter()
                .map(|r| r.key)
                .collect::<Vec<_>>(),
            vec!["src/docs/Übersicht.md"]
        );

        let unicode_path =
            registry::list_documents_page(temp.path(), "", Some("docs/übersicht"), None, None, 20)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(
            unicode_path
                .items
                .into_iter()
                .map(|r| r.key)
                .collect::<Vec<_>>(),
            vec!["src/docs/Übersicht.md"]
        );

        let dir_only = registry::list_documents_page(temp.path(), "", Some("docs"), None, None, 20)
            .await
            .unwrap()
            .unwrap();
        assert!(
            dir_only.items.is_empty(),
            "bare directory name without `/` must not match files inside it"
        );
    }

    #[tokio::test]
    async fn documents_page_multi_batch_continuation_skips_and_duplicates_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let store = PassageStore::open(temp.path()).await.unwrap();
        let files = [
            "a/01_match.rs",
            "a/02_skip.rs",
            "a/03_skip.rs",
            "a/04_match.rs",
            "a/05_skip.rs",
            "a/06_match.rs",
            "a/07_match.rs",
            "a/08_skip.rs",
            "a/09_match.rs",
        ];
        for key in files {
            store
                .replace(key, "10:1700000000000000000", "h", &[])
                .await
                .unwrap();
        }
        store.close().await;

        let mut collected = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let page = super::super::store::read_documents_page_of_with_batch_size(
                temp.path(),
                "",
                Some("match"),
                None,
                cursor.as_deref(),
                2,
                2,
            )
            .await
            .unwrap();
            pages += 1;
            assert!(page.items.len() <= 2);
            collected.extend(page.items.into_iter().map(|r| r.key));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(pages, 3);
        assert_eq!(
            collected,
            vec![
                "a/01_match.rs",
                "a/04_match.rs",
                "a/06_match.rs",
                "a/07_match.rs",
                "a/09_match.rs",
            ]
        );
    }

    #[tokio::test]
    async fn directory_page_paginates_dirs_with_recursive_counts_then_immediate_files() {
        let temp = tempfile::tempdir().unwrap();
        let store = store_with(
            temp.path(),
            &[
                ("Cargo.toml", &["pkg"]),
                ("README.md", &["readme"]),
                ("alpha/one.rs", &["1"]),
                ("alpha/sub/two.rs", &["2"]),
                ("beta/three.rs", &["3"]),
                ("zeta.txt", &["z"]),
            ],
        )
        .await;
        store.close().await;

        // Page size 2 hits exact dir/file boundary (2 dirs: alpha, beta -> cursor "f:").
        let p1 = registry::list_directory_page(temp.path(), "", None, 2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            p1.dirs,
            vec![
                registry::DirectoryChildRow {
                    name: "alpha".into(),
                    entry_count: 2,
                },
                registry::DirectoryChildRow {
                    name: "beta".into(),
                    entry_count: 1,
                },
            ]
        );
        assert!(p1.files.is_empty());
        assert_eq!(p1.next_cursor.as_deref(), Some("f:"));

        let p2 = registry::list_directory_page(temp.path(), "", p1.next_cursor.as_deref(), 2)
            .await
            .unwrap()
            .unwrap();
        assert!(p2.dirs.is_empty());
        assert_eq!(
            p2.files.iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
            vec!["Cargo.toml", "README.md"]
        );
        assert_eq!(p2.next_cursor.as_deref(), Some("f:README.md"));

        let p3 = registry::list_directory_page(temp.path(), "", p2.next_cursor.as_deref(), 2)
            .await
            .unwrap()
            .unwrap();
        assert!(p3.dirs.is_empty());
        assert_eq!(
            p3.files.iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
            vec!["zeta.txt"]
        );
        assert!(p3.next_cursor.is_none());

        // Subdirectory prefix lists its own nested dirs + immediate files.
        let sub = registry::list_directory_page(temp.path(), "alpha", None, 10)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            sub.dirs,
            vec![registry::DirectoryChildRow {
                name: "sub".into(),
                entry_count: 1,
            }]
        );
        assert_eq!(
            sub.files.iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
            vec!["alpha/one.rs"]
        );
        assert!(sub.next_cursor.is_none());

        // Invalid cursor is rejected cleanly.
        let err = registry::list_directory_page(temp.path(), "", Some("bad-cursor"), 10)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn closed_store_fts_search_respects_prefix_and_pagination() {
        let temp = tempfile::tempdir().unwrap();
        let store = store_with(
            temp.path(),
            &[
                (
                    "app/retry.rs",
                    &[
                        "fn retry_policy() { backoff(); }",
                        "retry_policy retry_policy",
                    ],
                ),
                ("app/other.rs", &["fn unrelated() {}"]),
                ("docs/retry.md", &["How retry_policy works in production"]),
            ],
        )
        .await;
        store.close().await;

        let scoped = registry::search_passages_fts(temp.path(), "app", "retry", 0, 1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(scoped.hits.len(), 1);
        assert_eq!(scoped.hits[0].passage.document, "app/retry.rs");
        assert!(scoped.has_more);

        let page2 = registry::search_passages_fts(temp.path(), "app", "retry", 1, 5)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page2.hits.len(), 1);
        assert_eq!(page2.hits[0].passage.document, "app/retry.rs");
        assert!(!page2.has_more);

        // Punctuation-only query yields empty page without error.
        let empty = registry::search_passages_fts(temp.path(), "", "!!!", 0, 10)
            .await
            .unwrap()
            .unwrap();
        assert!(empty.hits.is_empty());
        assert!(!empty.has_more);
    }
}
