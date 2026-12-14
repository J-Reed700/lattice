//! Git-less folder review sources:
//! - [`capture_baseline`]: Round 1 snapshots all files in a folder as `Added`;
//!   later rounds diff the live folder against Round 1's baseline blobs.
//! - [`capture_comparison`]: Compares two folders on disk side by side.

use super::{
    hash_bytes, measure_text, FolderBaselineInput, NonGitCapture, MAX_FOLDER_FILE_BYTES,
};
use crate::features::git_review::kept::{KeptBlob, KeptTexts};
use crate::features::git_review::service::blocking;
use ignore::WalkBuilder;
use lattice_core::application::ports::review_document::ReviewDocumentPort;
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::{
    BlobId, BlobRef, ChangeStatus, FileChange, FileMode, HeadKind, RepoPath,
};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::fs::CanonicalRoot;
use lattice_core::shared::{AppError, Result};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};

/// Directories and OS metadata files always excluded from git-less folder walks.
const EXCLUDED_NAMES: [&str; 4] = [".git", "node_modules", "target", ".DS_Store"];

struct WalkedEntry {
    rel_path: RepoPath,
    abs_path: PathBuf,
    size: u64,
}

struct WalkedFile {
    id: BlobId,
    text: Option<String>,
    binary: bool,
    size: u64,
}

impl WalkedFile {
    fn blob_ref(&self) -> BlobRef {
        BlobRef {
            id: self.id.clone(),
            mode: FileMode::Regular,
            size: Some(self.size),
        }
    }
}

/// Captures a `FolderBaseline` round.
///
/// - Round 1 (`previous_baseline: None`): every file in `root` is recorded as
///   `Added` and its text is persisted in `kept_blobs`.
/// - Refresh (`previous_baseline: Some((round_1_files, round_1_kept))`):
///   compares Round 1's baseline against current disk files, classifying
///   `Added`, `Modified`, and `Deleted` (omitting unchanged files).
pub(super) async fn capture_baseline(
    root: &str,
    documents: &dyn ReviewDocumentPort,
    diff: &dyn TextDiffPort,
    previous_baseline: Option<FolderBaselineInput<'_>>,
) -> Result<NonGitCapture> {
    let canonical = canonical_dir(root, "folder").await?;
    let current = walk_and_read(&canonical, documents).await?;
    let tree_hash = hash_tree(&current);
    let root_str = CanonicalRoot::from_canonical_path(&canonical).into_string();

    let (files, kept) = match previous_baseline {
        None => {
            let mut files = Vec::with_capacity(current.len());
            let mut kept = Vec::new();
            let mut seen_blobs = HashSet::new();
            for (path, entry) in current {
                push_kept(&mut kept, &mut seen_blobs, &entry.id, entry.text.as_deref());
                files.push(make_file_change(
                    path,
                    ChangeStatus::Added,
                    None,
                    Some(entry.blob_ref()),
                    None,
                    entry.text.as_deref(),
                    entry.binary,
                    diff,
                ));
            }
            (files, kept)
        }
        Some(baseline) => diff_against_baseline(
            baseline.files,
            baseline.kept,
            baseline.discussed_paths,
            current,
            diff,
        ),
    };

    Ok(NonGitCapture {
        root: Some(root_str),
        files,
        kept,
        fingerprint: format!("folder:{tree_hash}"),
        head_kind: HeadKind::Worktree,
        truncated: false,
    })
}

/// Captures a `FolderComparison` round between `base_root` and `head_root`.
pub(super) async fn capture_comparison(
    base_root: &str,
    head_root: &str,
    documents: &dyn ReviewDocumentPort,
    diff: &dyn TextDiffPort,
) -> Result<NonGitCapture> {
    let canonical_base = canonical_dir(base_root, "base folder").await?;
    let canonical_head = canonical_dir(head_root, "head folder").await?;
    if canonical_base == canonical_head {
        return Err(AppError::InvalidInput(
            "These two sides are the same folder, so there is nothing to compare.".to_owned(),
        ));
    }

    let base_tree = walk_and_read(&canonical_base, documents).await?;
    let head_tree = walk_and_read(&canonical_head, documents).await?;
    let base_hash = hash_tree(&base_tree);
    let head_hash = hash_tree(&head_tree);

    let all_paths: BTreeSet<RepoPath> = base_tree.keys().chain(head_tree.keys()).cloned().collect();
    let mut files = Vec::new();
    let mut kept = Vec::new();
    let mut seen_blobs = HashSet::new();

    for path in all_paths {
        match (base_tree.get(&path), head_tree.get(&path)) {
            (Some(base), Some(head)) if base.id == head.id => continue,
            (None, Some(head)) => {
                push_kept(&mut kept, &mut seen_blobs, &head.id, head.text.as_deref());
                files.push(make_file_change(
                    path,
                    ChangeStatus::Added,
                    None,
                    Some(head.blob_ref()),
                    None,
                    head.text.as_deref(),
                    head.binary,
                    diff,
                ));
            }
            (Some(base), None) => {
                push_kept(&mut kept, &mut seen_blobs, &base.id, base.text.as_deref());
                files.push(make_file_change(
                    path,
                    ChangeStatus::Deleted,
                    Some(base.blob_ref()),
                    None,
                    base.text.as_deref(),
                    None,
                    base.binary,
                    diff,
                ));
            }
            (Some(base), Some(head)) => {
                push_kept(&mut kept, &mut seen_blobs, &base.id, base.text.as_deref());
                push_kept(&mut kept, &mut seen_blobs, &head.id, head.text.as_deref());
                files.push(make_file_change(
                    path,
                    ChangeStatus::Modified,
                    Some(base.blob_ref()),
                    Some(head.blob_ref()),
                    base.text.as_deref(),
                    head.text.as_deref(),
                    base.binary || head.binary,
                    diff,
                ));
            }
            (None, None) => {}
        }
    }

    Ok(NonGitCapture {
        root: Some(CanonicalRoot::from_canonical_path(&canonical_head).into_string()),
        files,
        kept,
        fingerprint: format!("foldercmp:{base_hash}:{head_hash}"),
        head_kind: HeadKind::Worktree,
        truncated: false,
    })
}

fn diff_against_baseline(
    baseline_files: &[FileChange],
    baseline_kept: &KeptTexts,
    discussed_paths: &HashSet<RepoPath>,
    current: BTreeMap<RepoPath, WalkedFile>,
    diff: &dyn TextDiffPort,
) -> (Vec<FileChange>, Vec<KeptBlob>) {
    let baseline: BTreeMap<&RepoPath, &FileChange> = baseline_files
        .iter()
        .map(|file| (&file.path, file))
        .collect();
    let all_paths: BTreeSet<RepoPath> = baseline
        .keys()
        .map(|path| (*path).clone())
        .chain(current.keys().cloned())
        .collect();

    let mut files = Vec::new();
    let mut kept = Vec::new();
    let mut seen_blobs = HashSet::new();

    for path in all_paths {
        match (baseline.get(&path).copied(), current.get(&path)) {
            (Some(base_file), Some(curr)) => {
                let unchanged = base_file.new.as_ref().map(|blob| &blob.id) == Some(&curr.id);
                if unchanged && !discussed_paths.contains(&path) {
                    continue;
                }
                let base_text = base_file
                    .new
                    .as_ref()
                    .and_then(|blob| baseline_kept.text(&blob.id))
                    .or(if unchanged {
                        curr.text.as_deref()
                    } else {
                        None
                    });
                push_kept(&mut kept, &mut seen_blobs, &curr.id, curr.text.as_deref());
                files.push(make_file_change(
                    path,
                    ChangeStatus::Modified,
                    base_file.new.clone(),
                    Some(curr.blob_ref()),
                    base_text,
                    curr.text.as_deref(),
                    base_file.binary || curr.binary,
                    diff,
                ));
            }
            (None, Some(curr)) => {
                push_kept(&mut kept, &mut seen_blobs, &curr.id, curr.text.as_deref());
                files.push(make_file_change(
                    path,
                    ChangeStatus::Added,
                    None,
                    Some(curr.blob_ref()),
                    None,
                    curr.text.as_deref(),
                    curr.binary,
                    diff,
                ));
            }
            (Some(base_file), None) => {
                let base_text = base_file
                    .new
                    .as_ref()
                    .and_then(|blob| baseline_kept.text(&blob.id));
                files.push(make_file_change(
                    path,
                    ChangeStatus::Deleted,
                    base_file.new.clone(),
                    None,
                    base_text,
                    None,
                    base_file.binary,
                    diff,
                ));
            }
            (None, None) => {}
        }
    }

    (files, kept)
}

#[allow(clippy::too_many_arguments)]
fn make_file_change(
    path: RepoPath,
    status: ChangeStatus,
    old: Option<BlobRef>,
    new: Option<BlobRef>,
    old_text: Option<&str>,
    new_text: Option<&str>,
    binary: bool,
    diff: &dyn TextDiffPort,
) -> FileChange {
    let (stats, whitespace_only) = measure_text(
        diff,
        (!binary).then_some(old_text).flatten(),
        (!binary).then_some(new_text).flatten(),
        binary,
    );
    FileChange {
        language: language_for(path.as_str()),
        path,
        old_path: None,
        status,
        old,
        new,
        stats,
        whitespace_only,
        binary,
        generated: None,
    }
}

fn push_kept(
    kept: &mut Vec<KeptBlob>,
    seen: &mut HashSet<BlobId>,
    id: &BlobId,
    text: Option<&str>,
) {
    if let Some(text) = text {
        if seen.insert(id.clone()) {
            kept.push(KeptBlob {
                id: id.clone(),
                text: text.to_owned(),
            });
        }
    }
}

async fn canonical_dir(raw: &str, role: &str) -> Result<PathBuf> {
    let path = PathBuf::from(raw.trim());
    let canonical = tokio::fs::canonicalize(&path).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound(format!("The {role} {} does not exist.", path.display()))
        } else {
            AppError::InvalidInput(format!(
                "Could not open the {role} {}: {error}",
                path.display()
            ))
        }
    })?;
    let metadata = tokio::fs::metadata(&canonical).await.map_err(|error| {
        AppError::InvalidInput(format!(
            "Could not inspect the {role} {}: {error}",
            canonical.display()
        ))
    })?;
    if !metadata.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "{} is not a folder.",
            canonical.display()
        )));
    }
    Ok(canonical)
}

async fn walk_and_read(
    canonical_root: &Path,
    documents: &dyn ReviewDocumentPort,
) -> Result<BTreeMap<RepoPath, WalkedFile>> {
    let root = canonical_root.to_path_buf();
    let entries = blocking(move || collect_entries(&root)).await?;
    let mut files = BTreeMap::new();
    for entry in entries {
        if entry.size > MAX_FOLDER_FILE_BYTES {
            let marker = format!("oversized:{}:{}", entry.rel_path, entry.size);
            files.insert(
                entry.rel_path,
                WalkedFile {
                    id: hash_bytes(marker.as_bytes())?,
                    text: None,
                    binary: true,
                    size: entry.size,
                },
            );
            continue;
        }
        match documents.read_disk_file(&entry.abs_path).await {
            Ok(doc) => {
                let id = if doc.binary {
                    let marker = format!("binary:{}:{}", entry.rel_path, doc.size);
                    hash_bytes(marker.as_bytes())?
                } else {
                    hash_bytes(doc.text.as_bytes())?
                };
                files.insert(
                    entry.rel_path,
                    WalkedFile {
                        id,
                        text: (!doc.binary).then_some(doc.text),
                        binary: doc.binary,
                        size: doc.size,
                    },
                );
            }
            Err(error) => {
                tracing::debug!(
                    path = %entry.rel_path,
                    %error,
                    "Treating unreadable folder file as binary"
                );
                let marker = format!("unreadable:{}:{}", entry.rel_path, entry.size);
                files.insert(
                    entry.rel_path,
                    WalkedFile {
                        id: hash_bytes(marker.as_bytes())?,
                        text: None,
                        binary: true,
                        size: entry.size,
                    },
                );
            }
        }
    }
    Ok(files)
}

fn collect_entries(canonical_root: &Path) -> Result<Vec<WalkedEntry>> {
    let mut builder = WalkBuilder::new(canonical_root);
    builder
        .hidden(false)
        .follow_links(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            !EXCLUDED_NAMES.iter().any(|excluded| *excluded == name)
        });

    let mut entries = Vec::new();
    for item in builder.build() {
        let Ok(entry) = item else {
            continue;
        };
        if entry.depth() == 0 {
            continue;
        }
        let path = entry.path();
        let Ok(sym_meta) = std::fs::symlink_metadata(path) else {
            continue;
        };
        if sym_meta.file_type().is_dir() {
            continue;
        }
        let (abs_path, size) = if sym_meta.file_type().is_symlink() {
            let Ok(target) = std::fs::canonicalize(path) else {
                continue;
            };
            if !target.starts_with(canonical_root) {
                continue;
            }
            let Ok(target_meta) = std::fs::metadata(&target) else {
                continue;
            };
            if !target_meta.is_file() {
                continue;
            }
            (target, target_meta.len())
        } else if sym_meta.file_type().is_file() {
            (path.to_path_buf(), sym_meta.len())
        } else {
            continue;
        };

        let Some(rel_path) = relative_repo_path(canonical_root, path) else {
            continue;
        };
        entries.push(WalkedEntry {
            rel_path,
            abs_path,
            size,
        });
    }

    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(entries)
}

fn relative_repo_path(root: &Path, path: &Path) -> Option<RepoPath> {
    let relative = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?),
            _ => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    RepoPath::parse(&parts.join("/")).ok()
}

fn hash_tree(files: &BTreeMap<RepoPath, WalkedFile>) -> String {
    let mut hasher = Sha256::new();
    for (path, file) in files {
        hasher.update(path.as_str().as_bytes());
        hasher.update([0u8]);
        hasher.update(file.id.as_str().as_bytes());
        hasher.update([b'\n']);
    }
    hex::encode(hasher.finalize())
}
