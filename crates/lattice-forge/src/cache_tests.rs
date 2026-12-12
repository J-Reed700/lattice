use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use lattice_core::domain::git_review::{BlobId, CommitId, ObjectFormat};

use super::*;

fn key(path: &str) -> ContentKey {
    ContentKey {
        host: "github.com".into(),
        project: "owner/repo".into(),
        commit: CommitId::parse(&"a".repeat(40)).unwrap(),
        path: path.into(),
    }
}

fn blob(bytes: &[u8]) -> BlobId {
    git_blob_id(bytes, ObjectFormat::Sha1).unwrap()
}

fn files_under(root: &Path, kind: &str) -> usize {
    let Ok(shards) = fs::read_dir(root.join(kind)) else {
        return 0;
    };
    shards
        .flatten()
        .map(|shard| fs::read_dir(shard.path()).map_or(0, |files| files.flatten().count()))
        .sum()
}

fn bytes_under(root: &Path) -> u64 {
    ["blobs", "refs"]
        .iter()
        .filter_map(|kind| fs::read_dir(root.join(kind)).ok())
        .flat_map(|shards| shards.flatten())
        .filter_map(|shard| fs::read_dir(shard.path()).ok())
        .flat_map(|files| files.flatten())
        .filter_map(|file| file.metadata().ok())
        .map(|metadata| metadata.len())
        .sum()
}

#[test]
fn what_was_put_is_read_back_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = b"fn main() {}\n".to_vec();
    let first = ContentCache::new(dir.path().to_path_buf(), 1 << 20);
    assert_eq!(first.get_blocking(&key("src/main.rs")), None);
    first
        .put_blocking(&key("src/main.rs"), &blob(&bytes), &bytes)
        .unwrap();
    assert_eq!(first.get_blocking(&key("src/main.rs")), Some(bytes.clone()));

    // A new run finds the same files through the same refs.
    let second = ContentCache::new(dir.path().to_path_buf(), 1 << 20);
    assert_eq!(second.get_blocking(&key("src/main.rs")), Some(bytes));
    // Another path, another commit and another project are other keys.
    assert_eq!(second.get_blocking(&key("src/other.rs")), None);
    let mut elsewhere = key("src/main.rs");
    elsewhere.project = "owner/other".into();
    assert_eq!(second.get_blocking(&elsewhere), None);
}

#[test]
fn the_same_bytes_under_two_keys_are_kept_once() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ContentCache::new(dir.path().to_path_buf(), 1 << 20);
    let bytes = b"shared\n".to_vec();
    cache
        .put_blocking(&key("a.txt"), &blob(&bytes), &bytes)
        .unwrap();
    cache
        .put_blocking(&key("b.txt"), &blob(&bytes), &bytes)
        .unwrap();
    assert_eq!(files_under(dir.path(), "blobs"), 1);
    assert_eq!(files_under(dir.path(), "refs"), 2);
    assert_eq!(cache.get_blocking(&key("b.txt")), Some(bytes));
}

#[test]
fn writes_leave_no_temporary_files_behind() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ContentCache::new(dir.path().to_path_buf(), 1 << 20);
    let bytes = b"x".to_vec();
    cache
        .put_blocking(&key("a"), &blob(&bytes), &bytes)
        .unwrap();
    assert_eq!(fs::read_dir(dir.path().join("tmp")).unwrap().count(), 0);
}

#[test]
fn a_blob_that_no_longer_hashes_to_its_name_is_dropped_not_served() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ContentCache::new(dir.path().to_path_buf(), 1 << 20);
    let bytes = b"original\n".to_vec();
    let id = blob(&bytes);
    cache.put_blocking(&key("a"), &id, &bytes).unwrap();
    let on_disk = dir
        .path()
        .join("blobs")
        .join(id.as_str().get(..2).unwrap())
        .join(id.as_str());
    fs::write(&on_disk, b"tampered\n").unwrap();
    assert_eq!(cache.get_blocking(&key("a")), None);
    assert!(!on_disk.exists(), "the bad blob is removed");
    assert_eq!(cache.get_blocking(&key("a")), None, "and its ref with it");
}

#[test]
fn a_ref_whose_blob_is_gone_is_a_miss() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ContentCache::new(dir.path().to_path_buf(), 1 << 20);
    let bytes = b"gone soon\n".to_vec();
    let id = blob(&bytes);
    cache.put_blocking(&key("a"), &id, &bytes).unwrap();
    fs::remove_file(
        dir.path()
            .join("blobs")
            .join(id.as_str().get(..2).unwrap())
            .join(id.as_str()),
    )
    .unwrap();
    assert_eq!(cache.get_blocking(&key("a")), None);
    assert_eq!(
        files_under(dir.path(), "refs"),
        0,
        "the dangling ref is cleaned up"
    );
}

#[test]
fn a_file_bigger_than_the_whole_cache_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ContentCache::new(dir.path().to_path_buf(), 10);
    let bytes = vec![b'a'; 11];
    cache
        .put_blocking(&key("a"), &blob(&bytes), &bytes)
        .unwrap();
    assert_eq!(cache.get_blocking(&key("a")), None);
    assert!(!dir.path().join("blobs").exists());
}

#[test]
fn the_least_recently_used_entries_go_first() {
    let dir = tempfile::tempdir().unwrap();
    // Each file is 50 bytes plus a 40-byte ref, so two fit and three don't.
    let cache = ContentCache::new(dir.path().to_path_buf(), 200);
    let (a, b, c) = (vec![b'a'; 50], vec![b'b'; 50], vec![b'c'; 50]);
    cache.put_blocking(&key("a"), &blob(&a), &a).unwrap();
    cache.put_blocking(&key("b"), &blob(&b), &b).unwrap();
    // Reading `a` makes `b` the oldest.
    assert_eq!(cache.get_blocking(&key("a")), Some(a.clone()));
    cache.put_blocking(&key("c"), &blob(&c), &c).unwrap();

    assert_eq!(cache.get_blocking(&key("b")), None);
    assert_eq!(cache.get_blocking(&key("a")), Some(a));
    assert_eq!(cache.get_blocking(&key("c")), Some(c));
    assert!(bytes_under(dir.path()) <= 200);
}

#[test]
fn what_an_earlier_run_left_counts_against_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let roomy = ContentCache::new(dir.path().to_path_buf(), 1 << 20);
    for name in ["a", "b", "c", "d"] {
        let bytes = name.repeat(60).into_bytes();
        roomy
            .put_blocking(&key(name), &blob(&bytes), &bytes)
            .unwrap();
    }
    assert!(bytes_under(dir.path()) > 300);

    let tight = ContentCache::new(dir.path().to_path_buf(), 300);
    tight.load();
    assert!(bytes_under(dir.path()) <= 300);
}

#[tokio::test]
async fn the_async_calls_read_and_write_through_the_blocking_ones() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(ContentCache::new(dir.path().to_path_buf(), 1 << 20));
    let bytes = b"async\n".to_vec();
    assert_eq!(cache.get(key("a")).await, None);
    cache.put(key("a"), blob(&bytes), bytes.clone()).await;
    assert_eq!(cache.get(key("a")).await, Some(bytes));
}

#[test]
fn a_temporary_file_is_swept_only_when_it_is_too_old_to_be_a_write_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let temp = dir.path().join("tmp");
    fs::create_dir_all(&temp).unwrap();
    let (old, fresh) = (temp.join("old"), temp.join("fresh"));
    fs::write(&old, b"x").unwrap();
    fs::write(&fresh, b"x").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
        .unwrap();

    ContentCache::new(dir.path().to_path_buf(), 1 << 20).load();

    assert!(!old.exists(), "left by a write that never finished");
    assert!(fresh.exists(), "may be another handle's write in flight");
}
