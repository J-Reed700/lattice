//! Hardening regression tests for non-Git folder reviews:
//! - Same-size binary edits detected via streaming SHA-256 hashing
//! - Switching `FolderBaseline` to a different folder starts a fresh baseline
//! - Filesystem root rejected on all platforms for both baseline and comparison
//! - Folder capture streams past batch and `review_bytes` thresholds without
//!   losing deterministic extraction, false-positive `Modified` churn, or
//!   Round 1 baseline diff text

use super::non_git::TestDocuments;
use super::support::{Harness, LcsDiff};
use crate::discussions::Writer;
use crate::kept::{Keep, KeptLimits};
use crate::repository::{self, SnapshotAppend, SnapshotRecord};
use crate::service::GitReviewService;
use crate::sources;
use lattice_core::application::contracts::git_review::{AnchorDto, ChangeKindDto, SideDto};
use lattice_core::application::ports::git_repository::GitOpenerPort;
use lattice_core::application::ports::review_document::ReviewDocumentPort;
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{
    CommentBody, CommentKind, ComparisonSpec, DiffOptions, RepoPath, ReviewId, SnapshotId,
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

#[tokio::test]
async fn create_non_git_spooled_blob_failure_rolls_back_review_atomically() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    let streaming_service = Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_kept_limits(KeptLimits {
            review_bytes: 80,
            folder_batch_bytes: 80,
            ..KeptLimits::default()
        })
        .with_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>),
    );

    let dir = tempfile::tempdir().unwrap();
    for idx in 1..=4 {
        std::fs::write(
            dir.path().join(format!("0{idx}_file.md")),
            format!("File {idx} content padding to exceed batch bytes cleanly.\n"),
        )
        .unwrap();
    }

    sqlx::query(
        "CREATE TRIGGER fail_second_spooled_blob
         BEFORE INSERT ON git_review_kept_blobs
         WHEN (SELECT COUNT(*) FROM git_review_kept_blobs) >= 2
         BEGIN
             SELECT RAISE(ABORT, 'simulated spooled blob write failure');
         END",
    )
    .execute(&h.pool)
    .await
    .unwrap();

    let err = streaming_service
        .create_with_lens(
            None,
            ComparisonSpec::FolderBaseline {
                root: dir.path().to_string_lossy().into_owned(),
            },
            None,
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Database(_)),
        "expected Database error from trigger, got: {err:?}"
    );

    for (table, sql) in [
        ("git_reviews", "SELECT COUNT(*) FROM git_reviews"),
        (
            "git_review_snapshots",
            "SELECT COUNT(*) FROM git_review_snapshots",
        ),
        ("git_review_files", "SELECT COUNT(*) FROM git_review_files"),
        (
            "git_review_kept_blobs",
            "SELECT COUNT(*) FROM git_review_kept_blobs",
        ),
    ] {
        let count: i64 = sqlx::query_scalar(sql).fetch_one(&h.pool).await.unwrap();
        assert_eq!(
            count, 0,
            "failed spooled create must roll back {table} atomically"
        );
    }

    sqlx::query("DROP TRIGGER fail_second_spooled_blob")
        .execute(&h.pool)
        .await
        .unwrap();
    let created = streaming_service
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
    assert_eq!(created.files_changed, 4);
}

#[tokio::test]
async fn unchanged_refresh_and_conflict_past_batch_buffer_write_zero_orphaned_blobs() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    let streaming_service = Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_kept_limits(KeptLimits {
            review_bytes: 80,
            folder_batch_bytes: 80,
            ..KeptLimits::default()
        })
        .with_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>),
    );

    let dir = tempfile::tempdir().unwrap();
    for idx in 1..=4 {
        std::fs::write(
            dir.path().join(format!("0{idx}_note.md")),
            format!("Initial note {idx} with enough text to spill across spool batches.\n"),
        )
        .unwrap();
    }
    let spec = ComparisonSpec::FolderBaseline {
        root: dir.path().to_string_lossy().into_owned(),
    };
    let created = streaming_service
        .create_with_lens(None, spec.clone(), None, None)
        .await
        .unwrap();
    let review_id = ReviewId::parse(&created.id).unwrap();

    // 1. Unchanged refresh past folder_batch_bytes must not write to git_review_kept_blobs at all.
    sqlx::query(
        "CREATE TRIGGER forbid_kept_blob_writes
         BEFORE INSERT ON git_review_kept_blobs
         BEGIN
             SELECT RAISE(ABORT, 'must not write kept blobs on unchanged refresh');
         END",
    )
    .execute(&h.pool)
    .await
    .unwrap();

    let unchanged = streaming_service.refresh(&review_id).await.unwrap();
    assert_eq!(unchanged.review.latest_sequence, 1);

    sqlx::query("DROP TRIGGER forbid_kept_blob_writes")
        .execute(&h.pool)
        .await
        .unwrap();

    // 2. A conflicting append_snapshot_with_spool with spilled batches must leave zero orphaned blobs.
    for idx in 1..=4 {
        std::fs::write(
            dir.path().join(format!("0{idx}_note.md")),
            format!("Updated note {idx} with fresh content that would spill to spool batches.\n"),
        )
        .unwrap();
    }
    let captured = sources::capture_non_git(
        &spec,
        docs.as_ref(),
        Arc::new(LcsDiff) as Arc<dyn TextDiffPort>,
        None,
        sources::BlobSink::new(80),
    )
    .await
    .unwrap();
    let (inline_blobs, spooled_blobs) = captured.blobs.into_parts();
    assert!(
        spooled_blobs.is_some(),
        "expected capture past 80-byte batch budget to produce a spool file"
    );
    let before_blob_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM git_review_kept_blobs WHERE review_id = ?")
            .bind(review_id.as_str())
            .fetch_one(&h.pool)
            .await
            .unwrap();

    let stale_snapshot = SnapshotRecord {
        id: SnapshotId::parse("conflict-snap-1").unwrap(),
        review_id: review_id.clone(),
        // Sequence 1 already exists -> ensure_next_round_in must refuse with Conflict.
        sequence: 1,
        base_commit: None,
        merge_base: None,
        head_kind: captured.head_kind,
        head_commit: None,
        fingerprint: captured.fingerprint,
        truncated: false,
        created_at: 2_000,
    };
    let keep = Keep {
        blobs: &inline_blobs,
        review_bytes: 80,
    };
    let err = repository::append_snapshot_with_spool(
        &h.database,
        &SnapshotAppend {
            review: &review_id,
            snapshot: &stale_snapshot,
            files: &captured.files,
            comparison: None,
            root: None,
            title: None,
            anchors: &[],
            discussions_read: &[],
            keep: &keep,
            now: 2_000,
        },
        spooled_blobs,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, AppError::Conflict(_)),
        "expected Conflict for stale sequence, got: {err:?}"
    );

    let after_blob_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM git_review_kept_blobs WHERE review_id = ?")
            .bind(review_id.as_str())
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(
        after_blob_count, before_blob_count,
        "conflicting spooled append must write zero orphaned kept blobs"
    );
}

#[tokio::test]
async fn spooled_refresh_reanchors_discussions_and_batches_modified_and_deleted_baseline_diffs() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    let streaming_service = Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_kept_limits(KeptLimits {
            review_bytes: 80,
            folder_batch_bytes: 80,
            ..KeptLimits::default()
        })
        .with_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>),
    );

    let dir = tempfile::tempdir().unwrap();
    let pad_path = dir.path().join("01_pad.md");
    let discussed_path = dir.path().join("02_discussed.md");
    let del_a_path = dir.path().join("03_deleted_a.md");
    let del_b_path = dir.path().join("04_deleted_b.md");

    std::fs::write(
        &pad_path,
        format!("{}\n", "Padding text to spill earlier batch ".repeat(4)),
    )
    .unwrap();
    std::fs::write(
        &discussed_path,
        "Intro line\nSecond line\nAnchored target line\nFooter line with extra bytes to spill batch cleanly\n",
    )
    .unwrap();
    std::fs::write(&del_a_path, "Deleted A line 1\nDeleted A line 2\n").unwrap();
    std::fs::write(
        &del_b_path,
        "Deleted B line 1\nDeleted B line 2\nDeleted B line 3\n",
    )
    .unwrap();

    let created = streaming_service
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

    streaming_service
        .add_discussion(
            &review_id,
            AnchorDto {
                snapshot_id: created.snapshot.id.clone(),
                side: SideDto::Head,
                path: "02_discussed.md".to_owned(),
                start_line: 3,
                line_count: 1,
            },
            CommentKind::Comment,
            CommentBody::parse("Check this paragraph.").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();

    // Update pad + discussed file (so discussed file's new version spills into the spool)
    // and delete both tail files so baseline batch loading covers modified + deleted files.
    std::fs::write(
        &pad_path,
        format!(
            "{}\n",
            "Updated padding text to guarantee spool spill ".repeat(4)
        ),
    )
    .unwrap();
    std::fs::write(
        &discussed_path,
        "Inserted preface 1\nInserted preface 2\nIntro line\nSecond line\nAnchored target line\nFooter line with extra bytes to spill batch cleanly\n",
    )
    .unwrap();
    std::fs::remove_file(&del_a_path).unwrap();
    std::fs::remove_file(&del_b_path).unwrap();

    let refreshed = streaming_service.refresh(&review_id).await.unwrap();
    assert_eq!(refreshed.review.latest_sequence, 2);
    assert_eq!(refreshed.moved, 1);
    assert_eq!(refreshed.outdated, 0);
    assert_eq!(refreshed.file_gone, 0);

    let discussions = streaming_service
        .discussions(&review_id, None)
        .await
        .unwrap();
    assert_eq!(discussions.len(), 1);
    assert_eq!(discussions[0].anchor.start_line, 5);

    let snap2 = SnapshotId::parse(&refreshed.review.snapshot.id).unwrap();
    let listed = streaming_service
        .files(&review_id, &snap2, &Filter::default())
        .await
        .unwrap();
    let by_path: HashMap<&str, _> = listed
        .files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    assert_eq!(by_path["02_discussed.md"].status, ChangeKindDto::Modified);
    assert_eq!(by_path["02_discussed.md"].added, Some(2));
    assert_eq!(by_path["03_deleted_a.md"].status, ChangeKindDto::Deleted);
    assert_eq!(by_path["03_deleted_a.md"].removed, Some(2));
    assert_eq!(by_path["04_deleted_b.md"].status, ChangeKindDto::Deleted);
    assert_eq!(by_path["04_deleted_b.md"].removed, Some(3));

    let diff = streaming_service
        .file_diff(
            &review_id,
            &snap2,
            &RepoPath::parse("02_discussed.md").unwrap(),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();
    assert!(diff.base.as_ref().and_then(|s| s.text.as_deref()).is_some());
    assert!(diff.head.as_ref().and_then(|s| s.text.as_deref()).is_some());
    assert!(!diff.diff.changes.is_empty());
}
