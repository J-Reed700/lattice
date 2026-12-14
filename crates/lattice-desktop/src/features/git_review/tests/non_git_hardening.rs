//! Hardening regression tests for non-Git folder reviews:
//! - Same-size binary edits detected via streaming SHA-256 hashing
//! - Switching `FolderBaseline` to a different folder starts a fresh baseline
//! - Filesystem root rejected on all platforms for both baseline and comparison
//! - Folder capture streams past batch and `review_bytes` thresholds without
//!   losing deterministic extraction, false-positive `Modified` churn, or
//!   Round 1 baseline diff text

use super::non_git::TestDocuments;
use super::support::{Harness, LcsDiff};
use crate::features::git_review::kept::KeptLimits;
use crate::features::git_review::repository;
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

#[tokio::test]
async fn folder_review_rejects_filesystem_root() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    h.service
        .set_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>);

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.md"), "hello\n").unwrap();
    // Cross-platform filesystem root: `/` on Unix, `<drive>:\` on Windows.
    let fs_root = dir
        .path()
        .ancestors()
        .last()
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let baseline_err = h
        .service
        .create_with_lens(
            None,
            ComparisonSpec::FolderBaseline {
                root: fs_root.clone(),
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
                base_root: fs_root,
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
async fn folder_streaming_past_batch_buffer_preserves_extraction_ids_and_baseline_diffs() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    let small_limits = KeptLimits {
        review_bytes: 120,
        folder_batch_bytes: 120,
        ..KeptLimits::default()
    };
    let streaming_service = Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_kept_limits(small_limits)
        .with_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>),
    );
    let large_service = Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>),
    );

    let dir = tempfile::tempdir().unwrap();
    let path_a = dir.path().join("01_alpha.md");
    let path_b = dir.path().join("02_beta.md");
    let path_pdf = dir.path().join("03_contract.pdf");
    let path_tail = dir.path().join("04_tail.md");

    let initial_a = "Alpha intro line\n";
    let initial_b = format!("{}\n", "Beta padding ".repeat(10));
    let pdf_v1 = "Clause 1: Payment is due within 30 days.\nClause 2: Governing law.\n";
    let tail_v1 = "Tail line one\nTail line two\nTail line three\n";

    std::fs::write(&path_a, initial_a).unwrap();
    std::fs::write(&path_b, &initial_b).unwrap();
    // Raw container bytes contain NUL bytes, just like real PDF/DOCX binaries.
    std::fs::write(&path_pdf, b"%PDF-1.4\0\x01\x02binary-container-v1").unwrap();
    docs.set_extracted_file(&path_pdf, pdf_v1);
    std::fs::write(&path_tail, tail_v1).unwrap();

    // 1. Capture the same folder with tiny streaming batch + review_bytes vs default limits.
    let small_created = streaming_service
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
    let large_created = large_service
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

    let review_id = ReviewId::parse(&small_created.id).unwrap();
    let snap1 = SnapshotId::parse(&small_created.snapshot.id).unwrap();
    let large_snap1 = SnapshotId::parse(&large_created.snapshot.id).unwrap();

    let small_files = repository::snapshot_files(&h.database, &snap1)
        .await
        .unwrap();
    let large_files = repository::snapshot_files(&h.database, &large_snap1)
        .await
        .unwrap();
    assert_eq!(small_files.len(), 4);
    assert_eq!(large_files.len(), 4);

    // Every file past the batch/review threshold has the EXACT same BlobId and binary=false.
    for (small_f, large_f) in small_files.iter().zip(large_files.iter()) {
        assert_eq!(small_f.path, large_f.path);
        assert!(
            !small_f.binary,
            "{} must stay non-binary past batch buffer",
            small_f.path
        );
        assert_eq!(
            small_f.new.as_ref().map(|b| &b.id),
            large_f.new.as_ref().map(|b| &b.id),
            "{} BlobId must be independent of batch/review budget",
            small_f.path
        );
    }

    // 2. Grow an earlier file well past the threshold; untouched later files (including the PDF)
    //    must NOT falsely appear as Modified.
    let grown_a = format!("{}\n", "Expanded alpha section ".repeat(15));
    std::fs::write(&path_a, &grown_a).unwrap();
    let round2 = streaming_service.refresh(&review_id).await.unwrap();
    assert_eq!(round2.review.latest_sequence, 2);
    let snap2 = SnapshotId::parse(&round2.review.snapshot.id).unwrap();
    let r2_files = streaming_service
        .files(&review_id, &snap2, &Filter::default())
        .await
        .unwrap();
    let r2_paths: Vec<&str> = r2_files.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        r2_paths,
        vec!["01_alpha.md"],
        "growing an earlier file must not falsely mark untouched later files Modified"
    );

    // 3. Edit the later extracted PDF and tail markdown file in Round 3; baseline text from
    //    Round 1 must still be retained so both produce real diff stats and diff hunks.
    let pdf_v2 = "Clause 1: Payment is due within 45 days.\nClause 2: Governing law.\n";
    let tail_v2 = "Tail line one\nTail line TWO edited\nTail line three\n";
    std::fs::write(&path_pdf, b"%PDF-1.4\0\x01\x02binary-container-v2").unwrap();
    docs.set_extracted_file(&path_pdf, pdf_v2);
    std::fs::write(&path_tail, tail_v2).unwrap();

    let round3 = streaming_service.refresh(&review_id).await.unwrap();
    assert_eq!(round3.review.latest_sequence, 3);
    let snap3 = SnapshotId::parse(&round3.review.snapshot.id).unwrap();

    let r3_files = streaming_service
        .files(&review_id, &snap3, &Filter::default())
        .await
        .unwrap();
    let r3_by_path: HashMap<&str, _> = r3_files
        .files
        .iter()
        .map(|f| (f.path.as_str(), f))
        .collect();
    for edited in ["03_contract.pdf", "04_tail.md"] {
        let entry = r3_by_path
            .get(edited)
            .unwrap_or_else(|| panic!("expected {edited} in Round 3"));
        assert_eq!(entry.status, ChangeKindDto::Modified);
        assert!(!entry.binary, "{edited} must remain text-diffable");
        assert!(
            entry.added.unwrap_or(0) > 0 && entry.removed.unwrap_or(0) > 0,
            "{edited} must have real diff stats against Round 1 baseline: {entry:?}"
        );
    }

    let pdf_diff = streaming_service
        .file_diff(
            &review_id,
            &snap3,
            &RepoPath::parse("03_contract.pdf").unwrap(),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        pdf_diff.base.as_ref().and_then(|s| s.text.as_deref()),
        Some(pdf_v1)
    );
    assert_eq!(
        pdf_diff.head.as_ref().and_then(|s| s.text.as_deref()),
        Some(pdf_v2)
    );
    assert!(
        !pdf_diff.diff.changes.is_empty(),
        "PDF past batch threshold must produce real diff changes"
    );

    let tail_diff = streaming_service
        .file_diff(
            &review_id,
            &snap3,
            &RepoPath::parse("04_tail.md").unwrap(),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        tail_diff.base.as_ref().and_then(|s| s.text.as_deref()),
        Some(tail_v1)
    );
    assert_eq!(
        tail_diff.head.as_ref().and_then(|s| s.text.as_deref()),
        Some(tail_v2)
    );
    assert!(
        !tail_diff.diff.changes.is_empty(),
        "tail file past batch threshold must produce real diff changes"
    );
}

#[tokio::test]
async fn folder_comparison_streams_past_batch_buffer_with_full_diffs() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    let service = Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_kept_limits(KeptLimits {
            review_bytes: 100,
            folder_batch_bytes: 100,
            ..KeptLimits::default()
        })
        .with_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>),
    );

    let base_dir = tempfile::tempdir().unwrap();
    let head_dir = tempfile::tempdir().unwrap();

    let pad = "Shared prefix content ".repeat(8);
    std::fs::write(base_dir.path().join("01_pad.md"), format!("{pad}old\n")).unwrap();
    std::fs::write(head_dir.path().join("01_pad.md"), format!("{pad}new\n")).unwrap();

    let base_pdf = base_dir.path().join("02_spec.pdf");
    let head_pdf = head_dir.path().join("02_spec.pdf");
    std::fs::write(&base_pdf, b"%PDF-1.4\0base-bytes").unwrap();
    std::fs::write(&head_pdf, b"%PDF-1.4\0head-bytes").unwrap();
    docs.set_extracted_file(&base_pdf, "Spec version 1\nBody line\n");
    docs.set_extracted_file(&head_pdf, "Spec version 2\nBody line\n");

    let created = service
        .create_with_lens(
            None,
            ComparisonSpec::FolderComparison {
                base_root: base_dir.path().to_string_lossy().into_owned(),
                head_root: head_dir.path().to_string_lossy().into_owned(),
            },
            None,
            None,
        )
        .await
        .unwrap();
    let review_id = ReviewId::parse(&created.id).unwrap();
    let snap1 = SnapshotId::parse(&created.snapshot.id).unwrap();

    let spec_diff = service
        .file_diff(
            &review_id,
            &snap1,
            &RepoPath::parse("02_spec.pdf").unwrap(),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        spec_diff.base.as_ref().and_then(|s| s.text.as_deref()),
        Some("Spec version 1\nBody line\n")
    );
    assert_eq!(
        spec_diff.head.as_ref().and_then(|s| s.text.as_deref()),
        Some("Spec version 2\nBody line\n")
    );
    assert!(!spec_diff.diff.changes.is_empty());
}
