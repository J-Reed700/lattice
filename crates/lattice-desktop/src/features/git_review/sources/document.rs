//! Single-document (`Document`) and two-document (`DocumentComparison`) review
//! sources.

use super::{hash_bytes, measure_text, sanitize_display_path, CapturedBlobs, NonGitCapture};
use crate::features::git_review::kept::KeptBlob;
use lattice_core::application::ports::review_document::{
    ReviewDocumentContent, ReviewDocumentPort,
};
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::{
    BlobId, BlobRef, ChangeStatus, DocumentSource, FileChange, FileMode, HeadKind,
};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::Result;

/// Captures a single document (`ComparisonSpec::Document`) as one `Added` file
/// with its text stored in `kept_blobs` and fingerprint `doc:<blob_id>`.
pub(super) async fn capture_single(
    head: &DocumentSource,
    documents: &dyn ReviewDocumentPort,
    diff: &dyn TextDiffPort,
) -> Result<NonGitCapture> {
    let doc = documents.read_source(head).await?;
    let head_hash = hash_document(&doc)?;
    let path = sanitize_display_path(&doc.display_path)?;
    let (stats, whitespace_only) = measure_text(
        diff,
        None,
        (!doc.binary).then_some(doc.text.as_str()),
        doc.binary,
    );
    let kept = if doc.binary {
        Vec::new()
    } else {
        vec![KeptBlob {
            id: head_hash.clone(),
            text: doc.text,
        }]
    };
    let file = FileChange {
        language: language_for(path.as_str()),
        path,
        old_path: None,
        status: ChangeStatus::Added,
        old: None,
        new: Some(BlobRef {
            id: head_hash.clone(),
            mode: FileMode::Regular,
            size: Some(doc.size),
        }),
        stats,
        whitespace_only,
        binary: doc.binary,
        generated: None,
    };
    Ok(NonGitCapture {
        root: None,
        files: vec![file],
        blobs: CapturedBlobs::inline(kept),
        fingerprint: format!("doc:{head_hash}"),
        head_kind: HeadKind::Worktree,
        truncated: false,
    })
}

/// Captures a two-document comparison (`ComparisonSpec::DocumentComparison`) as
/// one `Modified` file with both texts stored in `kept_blobs` and fingerprint
/// `doccmp:<base_hash>:<head_hash>`.
pub(super) async fn capture_comparison(
    base: &DocumentSource,
    head: &DocumentSource,
    documents: &dyn ReviewDocumentPort,
    diff: &dyn TextDiffPort,
) -> Result<NonGitCapture> {
    let base_doc = documents.read_source(base).await?;
    let head_doc = documents.read_source(head).await?;
    let base_hash = hash_document(&base_doc)?;
    let head_hash = hash_document(&head_doc)?;

    let path = sanitize_display_path(&head_doc.display_path)?;
    let base_path = sanitize_display_path(&base_doc.display_path)?;
    let old_path = (base_path != path).then_some(base_path);
    let binary = base_doc.binary || head_doc.binary;
    let (stats, whitespace_only) = measure_text(
        diff,
        (!binary).then_some(base_doc.text.as_str()),
        (!binary).then_some(head_doc.text.as_str()),
        binary,
    );

    let mut kept = Vec::new();
    if !base_doc.binary {
        kept.push(KeptBlob {
            id: base_hash.clone(),
            text: base_doc.text,
        });
    }
    if !head_doc.binary && head_hash != base_hash {
        kept.push(KeptBlob {
            id: head_hash.clone(),
            text: head_doc.text,
        });
    }

    let file = FileChange {
        language: language_for(path.as_str()),
        path,
        old_path,
        status: ChangeStatus::Modified,
        old: Some(BlobRef {
            id: base_hash.clone(),
            mode: FileMode::Regular,
            size: Some(base_doc.size),
        }),
        new: Some(BlobRef {
            id: head_hash.clone(),
            mode: FileMode::Regular,
            size: Some(head_doc.size),
        }),
        stats,
        whitespace_only,
        binary,
        generated: None,
    };

    Ok(NonGitCapture {
        root: None,
        files: vec![file],
        blobs: CapturedBlobs::inline(kept),
        fingerprint: format!("doccmp:{base_hash}:{head_hash}"),
        head_kind: HeadKind::Worktree,
        truncated: false,
    })
}

fn hash_document(doc: &ReviewDocumentContent) -> Result<BlobId> {
    if doc.binary {
        let marker = format!("binary:{}:{}", doc.display_path, doc.size);
        hash_bytes(marker.as_bytes())
    } else {
        hash_bytes(doc.text.as_bytes())
    }
}
