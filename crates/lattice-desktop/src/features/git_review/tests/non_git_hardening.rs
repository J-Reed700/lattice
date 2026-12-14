//! Hardening regression tests for non-Git folder reviews:
//! - Same-size binary edits detected via streaming SHA-256 hashing
//! - Switching `FolderBaseline` to a different folder starts a fresh baseline
//! - Filesystem root (`/`) rejected for both baseline and comparison reviews
//! - Folder capture respects `KeptLimits::review_bytes` without dropping files

use super::non_git::TestDocuments;
use super::support::{Harness, LcsDiff};
use crate::features::git_review::kept::KeptLimits;
use crate::features::git_review::service::GitReviewService;
use lattice_core::application::contracts::git_review::ChangeKindDto;
use lattice_core::application::ports::git_repository::GitOpenerPort;
use lattice_core::application::ports::review_document::ReviewDocumentPort;
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{
    ComparisonSpec, DiffOptions, RepoPath, ReviewId, SnapshotId,
};
use lattice_core::shared::AppError;
use std::collections::HashMap;
use std::sync::Arc;

#[tokio::test]
async fn folder_baseline_refresh_detects_in_place_binary_edit_of_identical_length() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    h.service
        .set_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>);

    let dir = tempfile::tempdir().unwrap();
    let bin_path = dir.path().join("asset.bin");
    let before = b"\x89PNG\r\n\x1a\n\0\0\x01\x02\x03\x04";
    let after = b"\x89PNG\r\n\x1a\n\0\0\x09\x08\x07\x06";
    assert_eq!(before.len(), after.len());
    std::fs::write(&bin_path, before).unwrap();

    let created = h
        .service
        .create_with_lens(
            None,
            ComparisonSpec::FolderBaseline {
                root: dir.path().to_string_lossy().into_owned(),
            },
            None,
            None,
        )
        .await
        .unwrap();
    let review_id = ReviewId::parse(&created.id).unwrap();

    // Unchanged refresh stays on Round 1.
    let same = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(same.review.latest_sequence, 1);

    // Overwrite binary file with different bytes of the exact same length.
    std::fs::write(&bin_path, after).unwrap();
    let refreshed = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(refreshed.review.latest_sequence, 2);

    let snap2 = SnapshotId::parse(&refreshed.review.snapshot.id).unwrap();
    let listed = h
        .service
        .files(&review_id, &snap2, &Filter::default())
        .await
        .unwrap();
    let by_path: HashMap<&str, (ChangeKindDto, bool)> = listed
        .files
        .iter()
        .map(|f| (f.path.as_str(), (f.status, f.binary)))
        .collect();
    assert_eq!(
        by_path.get("asset.bin"),
        Some(&(ChangeKindDto::Modified, true))
    );
}

#[tokio::test]
async fn switching_folder_baseline_to_different_folder_starts_clean_baseline() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    h.service
        .set_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>);

    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    std::fs::write(dir_a.path().join("only_a.md"), "From folder A\n").unwrap();
    std::fs::write(dir_a.path().join("shared.md"), "Version A\n").unwrap();
    std::fs::write(dir_b.path().join("only_b.md"), "From folder B\n").unwrap();
    std::fs::write(dir_b.path().join("shared.md"), "Version B\n").unwrap();

    let created = h
        .service
        .create_with_lens(
            None,
            ComparisonSpec::FolderBaseline {
                root: dir_a.path().to_string_lossy().into_owned(),
            },
            None,
            None,
        )
        .await
        .unwrap();
    let review_id = ReviewId::parse(&created.id).unwrap();

    // Switch to Folder B: must capture dir_b cleanly as a new baseline (all Added, no Deleted from dir_a).
    let switched = h
        .service
        .set_comparison(
            &review_id,
            ComparisonSpec::FolderBaseline {
                root: dir_b.path().to_string_lossy().into_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(switched.review.latest_sequence, 2);

    let snap2 = SnapshotId::parse(&switched.review.snapshot.id).unwrap();
    let round2_files = h
        .service
        .files(&review_id, &snap2, &Filter::default())
        .await
        .unwrap();
    let r2_map: HashMap<&str, ChangeKindDto> = round2_files
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.status))
        .collect();
    assert_eq!(r2_map.get("only_b.md"), Some(&ChangeKindDto::Added));
    assert_eq!(r2_map.get("shared.md"), Some(&ChangeKindDto::Added));
    assert!(
        !r2_map.contains_key("only_a.md"),
        "dir_a files must not leak into dir_b's fresh baseline: {r2_map:?}"
    );

    // An unchanged refresh of dir_b stays on Round 2.
    let noop = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(noop.review.latest_sequence, 2);

    // Editing a file in dir_b and refreshing diffs against dir_b's Round 2 baseline (not dir_a's Round 1).
    std::fs::write(dir_b.path().join("only_b.md"), "From folder B\nEdited\n").unwrap();
    let round3 = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(round3.review.latest_sequence, 3);
    let snap3 = SnapshotId::parse(&round3.review.snapshot.id).unwrap();
    let round3_files = h
        .service
        .files(&review_id, &snap3, &Filter::default())
        .await
        .unwrap();
    let r3_map: HashMap<&str, ChangeKindDto> = round3_files
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.status))
        .collect();
    assert_eq!(r3_map.get("only_b.md"), Some(&ChangeKindDto::Modified));
    assert!(!r3_map.contains_key("shared.md"));
    assert!(!r3_map.contains_key("only_a.md"));
}

#[cfg(unix)]
#[tokio::test]
async fn folder_review_rejects_filesystem_root() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    h.service
        .set_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>);

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.md"), "hello\n").unwrap();

    let baseline_err = h
        .service
        .create_with_lens(
            None,
            ComparisonSpec::FolderBaseline {
                root: "/".to_owned(),
            },
            None,
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&baseline_err, AppError::InvalidInput(msg) if msg.contains("filesystem root")),
        "expected InvalidInput rejecting filesystem root, got: {baseline_err}"
    );

    let cmp_err = h
        .service
        .create_with_lens(
            None,
            ComparisonSpec::FolderComparison {
                base_root: "/".to_owned(),
                head_root: dir.path().to_string_lossy().into_owned(),
            },
            None,
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&cmp_err, AppError::InvalidInput(msg) if msg.contains("filesystem root")),
        "expected InvalidInput rejecting filesystem root in comparison, got: {cmp_err}"
    );
}

#[tokio::test]
async fn folder_capture_bounds_kept_blobs_to_review_bytes_without_dropping_files() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    let budget: u64 = 120;
    let service = Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_kept_limits(KeptLimits {
            review_bytes: budget,
            ..KeptLimits::default()
        })
        .with_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>),
    );

    let dir = tempfile::tempdir().unwrap();
    let content_a = "A".repeat(80);
    let content_b = "B".repeat(80);
    let content_c = "C".repeat(80);
    std::fs::write(dir.path().join("01_a.md"), &content_a).unwrap();
    std::fs::write(dir.path().join("02_b.md"), &content_b).unwrap();
    std::fs::write(dir.path().join("03_c.md"), &content_c).unwrap();

    let created = service
        .create_with_lens(
            None,
            ComparisonSpec::FolderBaseline {
                root: dir.path().to_string_lossy().into_owned(),
            },
            None,
            None,
        )
        .await
        .unwrap();
    let review_id = ReviewId::parse(&created.id).unwrap();
    let snap1 = SnapshotId::parse(&created.snapshot.id).unwrap();

    // Every file is still listed in the snapshot (no arbitrary file cap).
    let listed = service
        .files(&review_id, &snap1, &Filter::default())
        .await
        .unwrap();
    assert_eq!(listed.files.len(), 3);

    // Total persisted kept_blobs bytes stay within the physical OOM budget.
    let stored_bytes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size), 0) FROM git_review_kept_blobs WHERE review_id = ?",
    )
    .bind(review_id.as_str())
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert!(
        u64::try_from(stored_bytes).unwrap_or(u64::MAX) <= budget,
        "kept_blobs ({stored_bytes} bytes) exceeded review_bytes budget ({budget})"
    );

    // Files whose text was omitted from kept_blobs still open on demand via fallback_kept_texts.
    let diff_c = service
        .file_diff(
            &review_id,
            &snap1,
            &RepoPath::parse("03_c.md").unwrap(),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        diff_c.head.as_ref().and_then(|s| s.text.as_deref()),
        Some(content_c.as_str())
    );
}
