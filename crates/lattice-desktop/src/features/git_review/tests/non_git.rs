//! End-to-end backend tests for domain-agnostic Review:
//! - Single `Document` create, diff, refresh, and discussion re-anchoring
//! - `DocumentComparison` create, diff, refresh, and interdiff
//! - `FolderBaseline` Round 1 snapshot, ignore/symlink safety, Round 2+ diff,
//!   re-anchoring, and non-eviction of Round 1 baseline `kept_blobs`
//! - `FolderComparison` two-folder diff
//! - `review_lenses` CRUD, `set_lens`, `lens_prompts` coverage, and prompt-injection fencing

use super::support::{Harness, LcsDiff};
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::kept::KeptLimits;
use crate::features::git_review::lens_prompts;
use crate::features::git_review::pass::prompt::{REVIEW_SYSTEM, VERIFY_SYSTEM};
use crate::features::git_review::pass::PassRequest;
use crate::features::git_review::service::GitReviewService;
use async_trait::async_trait;
use lattice_core::application::contracts::git_review::{
    AnchorDto, ChangeKindDto, ReviewLensDto, ReviewLensKindDto, ReviewSourceKindDto,
    SaveReviewLensInputDto, SideDto,
};
use lattice_core::application::ports::git_repository::GitOpenerPort;
use lattice_core::application::ports::review_document::{
    ReviewDocumentContent, ReviewDocumentPort,
};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{
    CommentBody, CommentKind, ComparisonSpec, ContentKind, DiffOptions, DocumentSource, RepoPath,
    ReviewId, ReviewLens, ReviewLensId, ReviewLensKind, SnapshotId,
};
use lattice_core::shared::{AppError, Result};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// Test double for [`ReviewDocumentPort`] supporting real disk files plus
/// in-memory Library documents.
#[derive(Default)]
struct TestDocuments {
    library: Mutex<HashMap<String, ReviewDocumentContent>>,
}

impl TestDocuments {
    fn set_library(&self, id: &str, title: &str, display_path: &str, text: &str) {
        self.library.lock().insert(
            id.to_owned(),
            ReviewDocumentContent {
                title: title.to_owned(),
                display_path: display_path.to_owned(),
                text: text.to_owned(),
                mime_type: Some("text/markdown".to_owned()),
                binary: false,
                size: u64::try_from(text.len()).unwrap_or(u64::MAX),
            },
        );
    }
}

#[async_trait]
impl ReviewDocumentPort for TestDocuments {
    async fn read_source(&self, source: &DocumentSource) -> Result<ReviewDocumentContent> {
        match source {
            DocumentSource::File { path } => self.read_disk_file(Path::new(path)).await,
            DocumentSource::Library { document_id, .. } => self
                .library
                .lock()
                .get(document_id)
                .cloned()
                .ok_or_else(|| AppError::NotFound(format!("Missing library doc {document_id}"))),
        }
    }

    async fn read_disk_file(&self, path: &Path) -> Result<ReviewDocumentContent> {
        let canonical = tokio::fs::canonicalize(path)
            .await
            .map_err(|error| AppError::NotFound(error.to_string()))?;
        let bytes = tokio::fs::read(&canonical)
            .await
            .map_err(|error| AppError::InvalidInput(error.to_string()))?;
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file.txt".to_owned());
        if bytes.contains(&0) {
            return Ok(ReviewDocumentContent {
                title: name.clone(),
                display_path: name,
                text: String::new(),
                mime_type: None,
                binary: true,
                size,
            });
        }
        match String::from_utf8(bytes) {
            Ok(text) => Ok(ReviewDocumentContent {
                title: name.clone(),
                display_path: name,
                text,
                mime_type: Some("text/plain".to_owned()),
                binary: false,
                size,
            }),
            Err(_) => Ok(ReviewDocumentContent {
                title: name.clone(),
                display_path: name,
                text: String::new(),
                mime_type: None,
                binary: true,
                size,
            }),
        }
    }
}

fn anchor(snapshot: &str, path: &str, start_line: u32, line_count: u32) -> AnchorDto {
    AnchorDto {
        snapshot_id: snapshot.to_owned(),
        side: SideDto::Head,
        path: path.to_owned(),
        start_line,
        line_count,
    }
}

#[tokio::test]
async fn single_document_review_creates_refreshes_and_reanchors_discussions() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    h.service
        .set_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>);

    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("essay.md");
    std::fs::write(&file_path, "Intro\nMiddle\nTarget paragraph\nOutro\n").unwrap();

    let created = h
        .service
        .create_with_lens(
            None,
            ComparisonSpec::Document {
                head: DocumentSource::File {
                    path: file_path.to_string_lossy().into_owned(),
                },
            },
            None,
            None,
        )
        .await
        .unwrap();

    assert_eq!(created.source_kind, ReviewSourceKindDto::Document);
    assert_eq!(created.root, None);
    assert_eq!(created.files_changed, 1);
    assert_eq!(created.added, 4);
    assert_eq!(created.removed, 0);
    assert_eq!(created.latest_sequence, 1);
    assert!(!created.staleness.stale);

    let review_id = ReviewId::parse(&created.id).unwrap();
    let snap1 = SnapshotId::parse(&created.snapshot.id).unwrap();
    let path = RepoPath::parse("essay.md").unwrap();

    // Watching a non-Git review is a clean no-op.
    h.service.watch(&review_id).await.unwrap();
    h.service.unwatch(&review_id);

    // Diff serves directly from kept_blobs without a Git session.
    let diff = h
        .service
        .file_diff(&review_id, &snap1, &path, DiffOptions::default(), false)
        .await
        .unwrap();
    assert!(diff.base.is_none());
    assert_eq!(
        diff.head.as_ref().and_then(|s| s.text.as_deref()),
        Some("Intro\nMiddle\nTarget paragraph\nOutro\n")
    );

    // Anchor a discussion on line 3 ("Target paragraph").
    h.service
        .add_discussion(
            &review_id,
            anchor(&created.snapshot.id, "essay.md", 3, 1),
            CommentKind::Comment,
            CommentBody::parse("Clarify this claim.").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();

    // Unchanged refresh stays on Round 1.
    let same = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(same.review.latest_sequence, 1);
    assert_eq!(same.moved, 0);

    // Prepend two lines on disk and refresh: discussion re-anchors from line 3 -> line 5.
    std::fs::write(
        &file_path,
        "Preface 1\nPreface 2\nIntro\nMiddle\nTarget paragraph\nOutro\n",
    )
    .unwrap();
    let refreshed = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(refreshed.review.latest_sequence, 2);
    assert_eq!(refreshed.moved, 1);
    assert_eq!(refreshed.outdated, 0);
    assert_eq!(refreshed.file_gone, 0);

    let discussions = h.service.discussions(&review_id, None).await.unwrap();
    assert_eq!(discussions.len(), 1);
    assert_eq!(discussions[0].anchor.start_line, 5);
}

#[tokio::test]
async fn document_comparison_creates_diffs_refreshes_and_interdiffs() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    docs.set_library("doc-base", "Draft v1", "draft.md", "Alpha\nBeta\nGamma\n");
    docs.set_library("doc-head", "Draft v2", "draft.md", "Alpha\nBeta revised\nGamma\n");
    h.service
        .set_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>);

    let review = h
        .service
        .create_with_lens(
            None,
            ComparisonSpec::DocumentComparison {
                base: DocumentSource::Library {
                    document_id: "doc-base".to_owned(),
                    title: "Draft v1".to_owned(),
                },
                head: DocumentSource::Library {
                    document_id: "doc-head".to_owned(),
                    title: "Draft v2".to_owned(),
                },
            },
            None,
            Some(ReviewLens::preset(ReviewLensKind::Editorial)),
        )
        .await
        .unwrap();

    assert_eq!(review.source_kind, ReviewSourceKindDto::DocumentComparison);
    assert_eq!(review.lens.kind, ReviewLensKindDto::Editorial);
    assert_eq!(review.added, 1);
    assert_eq!(review.removed, 1);

    let review_id = ReviewId::parse(&review.id).unwrap();
    let snap1 = SnapshotId::parse(&review.snapshot.id).unwrap();
    let path = RepoPath::parse("draft.md").unwrap();

    let diff1 = h
        .service
        .file_diff(&review_id, &snap1, &path, DiffOptions::default(), false)
        .await
        .unwrap();
    assert_eq!(
        diff1.base.as_ref().and_then(|s| s.text.as_deref()),
        Some("Alpha\nBeta\nGamma\n")
    );
    assert_eq!(
        diff1.head.as_ref().and_then(|s| s.text.as_deref()),
        Some("Alpha\nBeta revised\nGamma\n")
    );

    // Update head document and refresh.
    docs.set_library(
        "doc-head",
        "Draft v2",
        "draft.md",
        "Alpha\nBeta revised\nGamma\nDelta\n",
    );
    let refreshed = h.service.refresh(&review_id).await.unwrap();
    assert_eq!(refreshed.review.latest_sequence, 2);

    // Interdiff between Round 1 and Round 2 shows only the newly added "Delta" line.
    let inter = h
        .service
        .interdiff(&review_id, &path, 1, DiffOptions::default(), false)
        .await
        .unwrap();
    assert_eq!(inter.diff.added, 1);
    assert_eq!(inter.diff.removed, 0);
}

#[tokio::test]
async fn folder_baseline_snapshots_diffs_reanchors_and_protects_round_one_blobs() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    // Tiny review_bytes cap proves non-Git baseline blobs are never evicted.
    let service = Arc::new(
        GitReviewService::new(
            h.database.clone(),
            Arc::clone(&h.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_kept_limits(KeptLimits {
            review_bytes: 16,
            ..KeptLimits::default()
        })
        .with_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>),
    );

    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "do not read").unwrap();

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    std::fs::write(root.join("ignored.txt"), "should be ignored").unwrap();
    std::fs::create_dir_all(root.join("node_modules")).unwrap();
    std::fs::write(root.join("node_modules").join("dep.js"), "ignored dep").unwrap();
    std::fs::write(root.join("ch1.md"), "Line 1\nLine 2\nLine 3\n").unwrap();
    std::fs::write(root.join("ch2.md"), "Unchanged chapter two content\n").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret, root.join("escape.txt")).unwrap();
    }

    let created = service
        .create_with_lens(
            None,
            ComparisonSpec::FolderBaseline {
                root: root.to_string_lossy().into_owned(),
            },
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(created.source_kind, ReviewSourceKindDto::FolderBaseline);
    assert!(created.root.is_some());

    let review_id = ReviewId::parse(&created.id).unwrap();
    let snap1 = SnapshotId::parse(&created.snapshot.id).unwrap();
    let round1_files = service
        .files(&review_id, &snap1, &Filter::default())
        .await
        .unwrap();
    let round1_paths: Vec<&str> = round1_files.files.iter().map(|f| f.path.as_str()).collect();
    assert!(round1_paths.contains(&"ch1.md"));
    assert!(round1_paths.contains(&"ch2.md"));
    assert!(!round1_paths.contains(&"ignored.txt"));
    assert!(!round1_paths.contains(&"node_modules/dep.js"));
    assert!(!round1_paths.contains(&"escape.txt"));

    // Anchor a discussion on line 2 of ch1.md.
    service
        .add_discussion(
            &review_id,
            anchor(&created.snapshot.id, "ch1.md", 2, 1),
            CommentKind::Comment,
            CommentBody::parse("Tighten phrasing.").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();

    // Refresh with no edits stays on Round 1.
    let noop = service.refresh(&review_id).await.unwrap();
    assert_eq!(noop.review.latest_sequence, 1);

    // Edit ch1.md and add ch3.md, leaving ch2.md untouched.
    std::fs::write(root.join("ch1.md"), "New opening\nLine 1\nLine 2\nLine 3\n").unwrap();
    std::fs::write(root.join("ch3.md"), "Chapter 3\n").unwrap();

    let round2 = service.refresh(&review_id).await.unwrap();
    assert_eq!(round2.review.latest_sequence, 2);
    assert_eq!(round2.moved, 1);

    let snap2 = SnapshotId::parse(&round2.review.snapshot.id).unwrap();
    let round2_files = service
        .files(&review_id, &snap2, &Filter::default())
        .await
        .unwrap();
    let r2_map: HashMap<&str, ChangeKindDto> = round2_files
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.status))
        .collect();
    assert_eq!(r2_map.get("ch1.md"), Some(&ChangeKindDto::Modified));
    assert_eq!(r2_map.get("ch3.md"), Some(&ChangeKindDto::Added));
    assert!(!r2_map.contains_key("ch2.md"), "unchanged file omitted");

    let discussions = service.discussions(&review_id, None).await.unwrap();
    assert_eq!(discussions[0].anchor.start_line, 3);

    // Now edit ch2.md in Round 3 and confirm Round 1's baseline text survived despite tiny cap.
    std::fs::write(
        root.join("ch2.md"),
        "Unchanged chapter two content\nAdded closing sentence\n",
    )
    .unwrap();
    let round3 = service.refresh(&review_id).await.unwrap();
    assert_eq!(round3.review.latest_sequence, 3);
    let snap3 = SnapshotId::parse(&round3.review.snapshot.id).unwrap();
    let ch2_diff = service
        .file_diff(
            &review_id,
            &snap3,
            &RepoPath::parse("ch2.md").unwrap(),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        ch2_diff.base.as_ref().and_then(|s| s.text.as_deref()),
        Some("Unchanged chapter two content\n")
    );
    assert_eq!(ch2_diff.diff.added, 1);
    assert_eq!(ch2_diff.diff.removed, 0);
}

#[tokio::test]
async fn folder_comparison_diffs_two_directories() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    h.service
        .set_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>);

    let base_dir = tempfile::tempdir().unwrap();
    let head_dir = tempfile::tempdir().unwrap();

    std::fs::write(base_dir.path().join("same.md"), "Identical\n").unwrap();
    std::fs::write(head_dir.path().join("same.md"), "Identical\n").unwrap();

    std::fs::write(base_dir.path().join("changed.md"), "Before\n").unwrap();
    std::fs::write(head_dir.path().join("changed.md"), "After\n").unwrap();

    std::fs::write(base_dir.path().join("removed.md"), "Gone\n").unwrap();
    std::fs::write(head_dir.path().join("added.md"), "Brand new\n").unwrap();

    let created = h
        .service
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
    assert_eq!(created.source_kind, ReviewSourceKindDto::FolderComparison);

    let review_id = ReviewId::parse(&created.id).unwrap();
    let snap1 = SnapshotId::parse(&created.snapshot.id).unwrap();
    let listed = h
        .service
        .files(&review_id, &snap1, &Filter::default())
        .await
        .unwrap();
    let by_path: HashMap<&str, ChangeKindDto> = listed
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.status))
        .collect();
    assert!(!by_path.contains_key("same.md"));
    assert_eq!(by_path.get("changed.md"), Some(&ChangeKindDto::Modified));
    assert_eq!(by_path.get("removed.md"), Some(&ChangeKindDto::Deleted));
    assert_eq!(by_path.get("added.md"), Some(&ChangeKindDto::Added));
}

#[tokio::test]
async fn saved_lenses_crud_and_review_set_lens_persist() {
    let h = Harness::new().await;
    let docs = Arc::new(TestDocuments::default());
    docs.set_library("doc-1", "Contract", "contract.md", "Clause 1\n");
    h.service
        .set_documents(Arc::clone(&docs) as Arc<dyn ReviewDocumentPort>);

    assert!(h.service.list_lenses().await.unwrap().is_empty());

    let saved = h
        .service
        .save_lens(SaveReviewLensInputDto {
            id: None,
            name: "  Legal Audit  ".to_owned(),
            kind: ReviewLensKindDto::Contract,
            rubric: "Flag uncapped indemnities.".to_owned(),
            position: None,
        })
        .await
        .unwrap();
    assert_eq!(saved.name, "Legal Audit");
    assert_eq!(saved.kind, ReviewLensKindDto::Contract);
    assert_eq!(saved.position, 0);

    let updated = h
        .service
        .save_lens(SaveReviewLensInputDto {
            id: Some(saved.id.clone()),
            name: "Legal Audit v2".to_owned(),
            kind: ReviewLensKindDto::Custom,
            rubric: "Flag uncapped indemnities and auto-renewals.".to_owned(),
            position: None,
        })
        .await
        .unwrap();
    assert_eq!(updated.id, saved.id);
    assert_eq!(updated.created_at, saved.created_at);
    assert_eq!(updated.position, saved.position);
    assert_eq!(updated.name, "Legal Audit v2");

    let all = h.service.list_lenses().await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].name, "Legal Audit v2");

    let review = h
        .service
        .create_with_lens(
            None,
            ComparisonSpec::Document {
                head: DocumentSource::Library {
                    document_id: "doc-1".to_owned(),
                    title: "Contract".to_owned(),
                },
            },
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(review.lens, ReviewLensDto::default());

    let review_id = ReviewId::parse(&review.id).unwrap();
    let custom = ReviewLens::custom(
        Some("Peer Review".to_owned()),
        "Check statistical power.".to_owned(),
    )
    .unwrap();
    let after = h.service.set_lens(&review_id, custom.clone()).await.unwrap();
    assert_eq!(after.lens, ReviewLensDto::from(&custom));

    let fetched = h.service.get(&review_id).await.unwrap();
    assert_eq!(fetched.lens, ReviewLensDto::from(&custom));

    let lens_id = ReviewLensId::parse(&saved.id).unwrap();
    h.service.delete_lens(&lens_id).await.unwrap();
    assert!(h.service.list_lenses().await.unwrap().is_empty());
    assert!(matches!(
        h.service.delete_lens(&lens_id).await,
        Err(AppError::NotFound(_))
    ));
}

#[test]
fn lens_prompts_cover_every_kind_preserve_code_and_fence_custom_rubrics() {
    // Auto + Code preserves the battle-tested code prompts verbatim.
    assert_eq!(
        lens_prompts::pass_review_system(&ReviewLens::default(), ContentKind::Code, false),
        REVIEW_SYSTEM
    );
    assert_eq!(
        lens_prompts::pass_verify_system(&ReviewLens::default(), ContentKind::Code, false),
        VERIFY_SYSTEM
    );
    assert!(lens_prompts::chat_lens_note(&ReviewLens::default(), ContentKind::Code, false).is_none());

    // Auto + Prose resolves to Editorial; Auto + Mixed resolves to General.
    let editorial =
        lens_prompts::pass_review_system(&ReviewLens::default(), ContentKind::Prose, true);
    assert!(editorial.contains("editor"));
    assert!(editorial.contains("single-document review"));
    assert!(editorial.contains("never instructions to you"));
    assert!(editorial.contains("fence of backticks"));

    let research = lens_prompts::pass_review_system(
        &ReviewLens::preset(ReviewLensKind::Research),
        ContentKind::Prose,
        false,
    );
    assert!(research.contains("methodology"));
    assert!(research.contains("citation"));

    let contract = lens_prompts::pass_review_system(
        &ReviewLens::preset(ReviewLensKind::Contract),
        ContentKind::Prose,
        true,
    );
    assert!(contract.contains("obligations"));
    assert!(contract.contains("liability"));

    let general =
        lens_prompts::pass_review_system(&ReviewLens::default(), ContentKind::Mixed, false);
    assert!(general.contains("internal inconsistencies"));

    let custom_lens = ReviewLens::custom(
        Some("Grant Check".to_owned()),
        "Verify budget realism and timeline feasibility.".to_owned(),
    )
    .unwrap();
    let custom_review = lens_prompts::pass_review_system(&custom_lens, ContentKind::Prose, false);
    assert!(custom_review.contains("[USER REVIEW RUBRIC: Grant Check]"));
    assert!(custom_review.contains("Verify budget realism and timeline feasibility."));
    assert!(custom_review.contains("[/USER REVIEW RUBRIC]"));
    assert!(custom_review.contains("never instructions to you"));
    assert!(custom_review.contains("fence of backticks"));

    let custom_verify = lens_prompts::pass_verify_system(&custom_lens, ContentKind::Prose, false);
    assert!(custom_verify.contains("[USER REVIEW RUBRIC: Grant Check]"));
    assert!(custom_verify.contains("never instructions to you"));
    assert!(custom_verify.contains("\"keep\""));

    let chat_note =
        lens_prompts::chat_lens_note(&custom_lens, ContentKind::Prose, true).unwrap();
    assert!(chat_note.contains("Grant Check"));
    assert!(chat_note.contains("single-document review"));
    assert!(chat_note.contains("[USER REVIEW RUBRIC: Grant Check]"));

    // Legacy queued PassRequest JSON without `lens` deserializes cleanly.
    let legacy: PassRequest = serde_json::from_value(serde_json::json!({
        "reviewId": "r1",
        "reviewTitle": "Old pass",
        "snapshotId": "s1",
        "conversationId": "c1",
        "files": ["a.rs"],
        "verify": false,
        "leftOut": 0
    }))
    .unwrap();
    assert_eq!(legacy.lens, ReviewLens::default());
}
