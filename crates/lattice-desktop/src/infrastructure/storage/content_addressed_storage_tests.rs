use super::*;
use tempfile::TempDir;

/// Reference check with a fixed answer.
struct Refs(bool);

#[async_trait]
impl BlobReferenceCheck for Refs {
    async fn is_referenced(&self, _hash: &str) -> Result<bool> {
        Ok(self.0)
    }
}

/// Reference check that records what it was asked.
struct RecordingRefs {
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl BlobReferenceCheck for RecordingRefs {
    async fn is_referenced(&self, hash: &str) -> Result<bool> {
        self.asked.lock().push(hash.to_string());
        Ok(false)
    }
}

async fn write_source(dir: &Path, name: &str, content: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, content).await.unwrap();
    path
}

#[tokio::test]
async fn test_import_file_new() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file = write_source(temp_dir.path(), "source.txt", "Test content").await;

    let storage = ContentAddressedStorage::with_root(library_root.clone());

    let blob = storage.import_file(&source_file).await.unwrap();

    assert!(blob.path.starts_with(&library_root));
    assert_eq!(
        blob.path.parent().unwrap().file_name().unwrap().to_str(),
        Some(blob.hash.as_str())
    );
    assert_eq!(blob.path.file_name().unwrap(), "source.txt");

    assert!(blob.path.exists());
    let content = fs::read_to_string(&blob.path).await.unwrap();
    assert_eq!(content, "Test content");

    assert!(is_blob_hash(&blob.hash));
}

#[tokio::test]
async fn test_import_file_duplicate() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file1 = write_source(temp_dir.path(), "file1.txt", "Identical content").await;
    let source_file2 = write_source(temp_dir.path(), "file2.txt", "Identical content").await;

    let storage = ContentAddressedStorage::with_root(library_root);

    let first = storage.import_file(&source_file1).await.unwrap();
    let second = storage.import_file(&source_file2).await.unwrap();

    assert_eq!(first.hash, second.hash);
    assert_eq!(first.path.parent(), second.path.parent());
    assert!(first.created, "the first import writes the bytes");
    assert!(!second.created, "a duplicate writes nothing");
}

#[tokio::test]
async fn test_import_file_different_content() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file1 = write_source(temp_dir.path(), "file1.txt", "Content 1").await;
    let source_file2 = write_source(temp_dir.path(), "file2.txt", "Content 2").await;

    let storage = ContentAddressedStorage::with_root(library_root);

    let first = storage.import_file(&source_file1).await.unwrap();
    let second = storage.import_file(&source_file2).await.unwrap();

    assert_ne!(first.hash, second.hash);
    assert_ne!(first.path, second.path);
    assert!(first.path.exists());
    assert!(second.path.exists());
}

#[tokio::test]
async fn test_exists_by_hash() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file = write_source(temp_dir.path(), "file.txt", "Test content").await;

    let storage = ContentAddressedStorage::with_root(library_root);

    let blob = storage.import_file(&source_file).await.unwrap();

    assert!(storage.exists_by_hash(&blob.hash).await.unwrap());
    assert!(!storage.exists_by_hash(&"f".repeat(64)).await.unwrap());
    assert!(!storage.exists_by_hash("nonexistent_hash").await.unwrap());
}

#[tokio::test]
async fn test_get_path_by_hash() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file = write_source(temp_dir.path(), "file.txt", "Test content").await;

    let storage = ContentAddressedStorage::with_root(library_root);

    let blob = storage.import_file(&source_file).await.unwrap();

    let retrieved_path = storage.get_path_by_hash(&blob.hash).await.unwrap();
    assert_eq!(retrieved_path, Some(blob.path.clone()));
}

#[tokio::test]
async fn test_get_path_by_hash_nonexistent() {
    let temp_dir = TempDir::new().unwrap();
    let storage = ContentAddressedStorage::with_root(temp_dir.path().join("library"));

    assert_eq!(storage.get_path_by_hash("nonexistent").await.unwrap(), None);
    assert_eq!(
        storage.get_path_by_hash(&"a".repeat(64)).await.unwrap(),
        None
    );
}

#[test]
fn test_extract_filename() {
    let filename =
        ContentAddressedStorage::extract_filename(Path::new("/path/to/file.txt")).unwrap();
    assert_eq!(filename, "file.txt");

    let filename = ContentAddressedStorage::extract_filename(Path::new("file.txt")).unwrap();
    assert_eq!(filename, "file.txt");
}

#[tokio::test]
async fn test_import_file_not_found() {
    let temp_dir = TempDir::new().unwrap();
    let storage = ContentAddressedStorage::with_root(temp_dir.path().join("library"));

    let result = storage
        .import_file(&temp_dir.path().join("nonexistent.txt"))
        .await;
    assert!(matches!(result, Err(AppError::FileNotFound { .. })));
}

#[tokio::test]
async fn owns_only_paths_inside_the_library_root() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    std::fs::create_dir_all(&library_root).unwrap();
    let storage = ContentAddressedStorage::with_root(library_root.clone());

    assert!(storage.owns(&library_root.join("a".repeat(64)).join("paper.pdf")));
    assert!(storage.owns(&library_root));
    assert!(!storage.owns(Path::new("/Users/someone/vault/note.md")));
    assert!(!storage.owns(&temp_dir.path().join("web-archive").join("article.md")));
    assert!(
        !storage.owns(&library_root.join("..").join("escape.txt")),
        "a path that climbs out of the root is not ours"
    );
}

#[tokio::test]
async fn owns_a_library_path_however_it_is_spelled() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let blob = library_root.join("a".repeat(64));
    std::fs::create_dir_all(&blob).unwrap();
    let path = blob.join("paper.pdf");
    std::fs::write(&path, "body").unwrap();
    let canonical = std::fs::canonicalize(&path).unwrap();
    #[cfg(windows)]
    assert_ne!(
        path, canonical,
        "the raw spelling differs from the canonical one"
    );

    let raw_root = ContentAddressedStorage::with_root(library_root.clone());
    assert!(raw_root.owns(&path));
    assert!(raw_root.owns(&canonical));

    let canonical_root =
        ContentAddressedStorage::with_root(std::fs::canonicalize(&library_root).unwrap());
    assert!(canonical_root.owns(&path));
}

#[tokio::test]
async fn owns_refuses_a_backslash_separated_parent_on_every_platform() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    std::fs::create_dir_all(&library_root).unwrap();
    let storage = ContentAddressedStorage::with_root(library_root.clone());
    assert!(!storage.owns(&library_root.join("a\\..\\..\\x")));
}

#[cfg(windows)]
#[tokio::test]
async fn owns_refuses_a_dots_only_segment_on_windows() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    std::fs::create_dir_all(&library_root).unwrap();
    let storage = ContentAddressedStorage::with_root(library_root.clone());
    assert!(!storage.owns(&library_root.join("...").join("x")));
}

#[tokio::test]
async fn removes_an_unreferenced_blob_and_its_directory() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file = write_source(temp_dir.path(), "paper.txt", "unreferenced").await;

    let storage = ContentAddressedStorage::with_root(library_root.clone());
    let blob = storage.import_file(&source_file).await.unwrap();
    let hash = blob.hash.clone();
    let blob_dir = library_root.join(&hash);
    // The import's lease ends here; nothing references the blob.
    drop(blob);

    let removal = storage
        .remove_if_unreferenced(&hash, &Refs(false))
        .await
        .unwrap();

    assert!(removal.was_removed());
    assert_eq!(removal.bytes_freed(), "unreferenced".len() as u64);
    assert!(!blob_dir.exists(), "the hash directory goes too");
    assert!(library_root.exists(), "the library root stays");
}

#[tokio::test]
async fn keeps_a_blob_a_document_still_references() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file = write_source(temp_dir.path(), "paper.txt", "referenced").await;

    let storage = ContentAddressedStorage::with_root(library_root.clone());
    let blob = storage.import_file(&source_file).await.unwrap();
    let hash = blob.hash.clone();
    drop(blob);

    let removal = storage
        .remove_if_unreferenced(&hash, &Refs(true))
        .await
        .unwrap();

    assert_eq!(removal, BlobRemoval::Retained(RetainReason::Referenced));
    assert!(library_root.join(&hash).exists());
}

#[tokio::test]
async fn a_live_lease_blocks_removal() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file = write_source(temp_dir.path(), "paper.txt", "leased").await;

    let storage = ContentAddressedStorage::with_root(library_root);
    // Lease still held: an import that has not committed its row yet.
    let blob = storage.import_file(&source_file).await.unwrap();
    let hash = blob.hash.clone();

    let refs = RecordingRefs {
        asked: Mutex::new(Vec::new()),
    };
    let removal = storage.remove_if_unreferenced(&hash, &refs).await.unwrap();

    assert_eq!(removal, BlobRemoval::Retained(RetainReason::Leased));
    assert!(
        refs.asked.lock().is_empty(),
        "a leased blob is refused before the reference check is even consulted"
    );
    assert!(blob.path.exists());

    // Once the import is done with it, the blob can go.
    drop(blob);
    assert!(storage
        .remove_if_unreferenced(&hash, &Refs(false))
        .await
        .unwrap()
        .was_removed());
}

#[tokio::test]
async fn reports_a_blob_that_is_not_there() {
    let temp_dir = TempDir::new().unwrap();
    let storage = ContentAddressedStorage::with_root(temp_dir.path().join("library"));

    let removal = storage
        .remove_if_unreferenced(&"e".repeat(64), &Refs(false))
        .await
        .unwrap();

    assert_eq!(removal, BlobRemoval::Retained(RetainReason::Missing));
}

#[tokio::test]
async fn refuses_a_hash_that_is_not_a_blob_name() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let victim = temp_dir.path().join("precious.txt");
    fs::write(&victim, "do not delete me").await.unwrap();

    let storage = ContentAddressedStorage::with_root(library_root);

    let uppercase = "A".repeat(64);
    let too_short = "a".repeat(63);
    for candidate in [
        "../precious.txt",
        "..",
        "",
        uppercase.as_str(),
        too_short.as_str(),
        "not-a-hash",
    ] {
        let result = storage
            .remove_if_unreferenced(candidate, &Refs(false))
            .await;
        assert!(
            matches!(result, Err(AppError::InvalidInput(_))),
            "expected {candidate:?} to be refused"
        );
    }

    assert!(victim.exists());
}

#[tokio::test]
async fn list_hashes_emits_only_blob_directories() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file = write_source(temp_dir.path(), "paper.txt", "listed").await;

    let storage = ContentAddressedStorage::with_root(library_root.clone());
    let blob = storage.import_file(&source_file).await.unwrap();

    // Things that are not blobs: a stray file, an upper-case name, a short name.
    fs::write(library_root.join("README.md"), "hello")
        .await
        .unwrap();
    fs::create_dir_all(library_root.join("A".repeat(64)))
        .await
        .unwrap();
    fs::create_dir_all(library_root.join("tmp")).await.unwrap();

    let hashes = storage.list_hashes().await.unwrap();

    assert_eq!(hashes, vec![blob.hash.clone()]);
}

#[tokio::test]
async fn list_hashes_on_a_library_that_does_not_exist_yet() {
    let temp_dir = TempDir::new().unwrap();
    let storage = ContentAddressedStorage::with_root(temp_dir.path().join("never-created"));

    assert!(storage.list_hashes().await.unwrap().is_empty());
}

/// An import and a sweep race for the same content. Whatever the
/// interleaving, the import must never come back holding a path the sweep
/// deleted: that is exactly the document-less dangling row the lease
/// exists to prevent.
#[tokio::test]
async fn concurrent_import_and_remove_never_strand_the_importer() {
    for _ in 0..25 {
        let temp_dir = TempDir::new().unwrap();
        let library_root = temp_dir.path().join("library");
        let source_file = write_source(temp_dir.path(), "racy.txt", "contended content").await;

        let storage = Arc::new(ContentAddressedStorage::with_root(library_root));
        // Seed the blob, then let go of it so a removal is possible at all.
        let hash = storage.import_file(&source_file).await.unwrap().hash;

        let importer = {
            let storage = Arc::clone(&storage);
            let source_file = source_file.clone();
            tokio::spawn(async move { storage.import_file(&source_file).await })
        };
        let remover = {
            let storage = Arc::clone(&storage);
            let hash = hash.clone();
            tokio::spawn(async move { storage.remove_if_unreferenced(&hash, &Refs(false)).await })
        };

        let blob = importer.await.unwrap().unwrap();
        let removal = remover.await.unwrap().unwrap();

        match removal {
            BlobRemoval::Removed { .. } => {
                // The removal won the lock and finished before the import
                // took its lease, so the import re-copied the blob.
                assert!(
                    blob.path.exists(),
                    "an import that ran after a removal must have re-copied the blob"
                );
            }
            BlobRemoval::Retained(reason) => {
                assert_eq!(reason, RetainReason::Leased);
                assert!(blob.path.exists(), "a leased blob is never deleted");
            }
        }

        // The import still holds its lease, so a second sweep also refuses.
        assert_eq!(
            storage
                .remove_if_unreferenced(&hash, &Refs(false))
                .await
                .unwrap(),
            BlobRemoval::Retained(RetainReason::Leased)
        );
        assert!(blob.path.exists());
    }
}

#[tokio::test]
async fn sweep_stale_tmp_files_removes_only_aged_temp_files() {
    let temp_dir = TempDir::new().unwrap();
    let root = temp_dir.path().join("library");
    fs::create_dir_all(&root).await.unwrap();
    let storage = ContentAddressedStorage::with_root(root.clone());
    let (stale, fresh, keep) = (
        root.join(".tmp-deadbeef-1"),
        root.join(".tmp-deadbeef-2"),
        root.join("keep.txt"),
    );
    for (p, data) in [(&stale, "partial"), (&fresh, "in-flight"), (&keep, "keep")] {
        fs::write(p, data).await.unwrap();
    }
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(past)
        .unwrap();
    assert_eq!(
        storage
            .sweep_stale_tmp_files(std::time::Duration::from_secs(10))
            .await
            .unwrap(),
        1
    );
    assert!(!stale.exists() && fresh.exists() && keep.exists());
}

#[tokio::test]
async fn import_file_named_rejects_windows_prefix_ads_and_reserved_names() {
    let temp_dir = TempDir::new().unwrap();
    let library_root = temp_dir.path().join("library");
    let source_file = write_source(temp_dir.path(), "payload.bin", "payload bytes").await;
    let storage = ContentAddressedStorage::with_root(library_root.clone());
    let expected_hash = compute_file_sha256_async(&source_file).await.unwrap();

    for unsafe_name in [
        "C:evil.dll",
        "D:drive.txt",
        "file:ads",
        "CON.txt",
        "con",
        "NUL.pdf",
        "PRN",
        "AUX.log",
        "COM1",
        "LPT9.bin",
        "CON .txt",
        "trailing.",
        "...",
        "bad<char.txt",
        "bad>char.txt",
        "bad\"char.txt",
        "bad|char.txt",
        "bad?char.txt",
        "bad*char.txt",
        "../escape.txt",
    ] {
        assert!(
            !ContentAddressedStorage::is_safe_single_segment_filename(unsafe_name),
            "expected is_safe_single_segment_filename to reject {unsafe_name:?}"
        );
        let result = storage
            .import_file_named(&source_file, &expected_hash, unsafe_name)
            .await;
        assert!(
            matches!(result, Err(AppError::InvalidInput(_))),
            "expected import_file_named to reject {unsafe_name:?}, got {result:?}"
        );
    }

    // Valid cross-platform filename succeeds and lands strictly under hash_dir.
    let imported = storage
        .import_file_named(&source_file, &expected_hash, "report-2026.pdf")
        .await
        .unwrap();
    assert_eq!(
        imported.path.parent(),
        Some(library_root.join(&expected_hash).as_path())
    );
    assert_eq!(imported.path.file_name().unwrap(), "report-2026.pdf");
}
