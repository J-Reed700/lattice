//! Git-less folder review sources:
//! - [`capture_baseline`]: Round 1 snapshots all files in a folder as `Added`;
//!   later rounds diff the live folder against Round 1's baseline blobs.
//! - [`capture_comparison`]: Compares two folders on disk side by side.

use super::{hash_bytes, measure_text, FolderBaselineInput, NonGitCapture, MAX_FOLDER_FILE_BYTES};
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
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// Directories and OS metadata files always excluded from git-less folder walks.
const EXCLUDED_NAMES: [&str; 4] = [".git", "node_modules", "target", ".DS_Store"];

/// Streaming buffer size (64 KiB) for hashing binary or budget-deferred files
/// without loading them whole into RAM.
const STREAM_HASH_CHUNK_BYTES: usize = 64 * 1024;

/// Prefix length inspected for NUL bytes when classifying a streamed file as
/// binary (matches git and Explorer's binary sniff window).
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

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
/// - Baseline round (`previous_baseline: None`): every file in `root` is
///   recorded as `Added` and its text is persisted in `kept_blobs` up to
///   `kept_budget_bytes`.
/// - Refresh (`previous_baseline: Some(...)`): compares the active baseline
///   against current disk files, classifying `Added`, `Modified`, and `Deleted`
///   (omitting unchanged files unless they carry discussions).
pub(super) async fn capture_baseline(
    root: &str,
    documents: &dyn ReviewDocumentPort,
    diff: &dyn TextDiffPort,
    previous_baseline: Option<FolderBaselineInput<'_>>,
    kept_budget_bytes: u64,
) -> Result<NonGitCapture> {
    let canonical = canonical_dir(root, "folder").await?;
    let current = walk_and_read(&canonical, documents, kept_budget_bytes).await?;
    let tree_hash = hash_tree(&current);
    let root_str = CanonicalRoot::from_canonical_path(&canonical).into_string();
    let is_fresh_baseline = previous_baseline.is_none();

    let (files, kept) = match previous_baseline {
        None => {
            let mut files = Vec::with_capacity(current.len());
            let mut kept = Vec::new();
            let mut seen_blobs = HashSet::new();
            let mut kept_bytes = 0u64;
            for (path, entry) in current {
                push_kept(
                    &mut kept,
                    &mut seen_blobs,
                    &mut kept_bytes,
                    kept_budget_bytes,
                    &entry.id,
                    entry.text.as_deref(),
                );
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
            kept_budget_bytes,
        ),
    };

    let fingerprint = if is_fresh_baseline {
        format!("folder-base:{tree_hash}")
    } else {
        format!("folder:{tree_hash}")
    };

    Ok(NonGitCapture {
        root: Some(root_str),
        files,
        kept,
        fingerprint,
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
    kept_budget_bytes: u64,
) -> Result<NonGitCapture> {
    let canonical_base = canonical_dir(base_root, "base folder").await?;
    let canonical_head = canonical_dir(head_root, "head folder").await?;
    if canonical_base == canonical_head {
        return Err(AppError::InvalidInput(
            "These two sides are the same folder, so there is nothing to compare.".to_owned(),
        ));
    }

    let base_tree = walk_and_read(&canonical_base, documents, kept_budget_bytes).await?;
    let head_tree = walk_and_read(&canonical_head, documents, kept_budget_bytes).await?;
    let base_hash = hash_tree(&base_tree);
    let head_hash = hash_tree(&head_tree);

    let all_paths: BTreeSet<RepoPath> = base_tree.keys().chain(head_tree.keys()).cloned().collect();
    let mut files = Vec::new();
    let mut kept = Vec::new();
    let mut seen_blobs = HashSet::new();
    let mut kept_bytes = 0u64;

    for path in all_paths {
        match (base_tree.get(&path), head_tree.get(&path)) {
            (Some(base), Some(head)) if base.id == head.id => continue,
            (None, Some(head)) => {
                push_kept(
                    &mut kept,
                    &mut seen_blobs,
                    &mut kept_bytes,
                    kept_budget_bytes,
                    &head.id,
                    head.text.as_deref(),
                );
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
                push_kept(
                    &mut kept,
                    &mut seen_blobs,
                    &mut kept_bytes,
                    kept_budget_bytes,
                    &base.id,
                    base.text.as_deref(),
                );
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
                push_kept(
                    &mut kept,
                    &mut seen_blobs,
                    &mut kept_bytes,
                    kept_budget_bytes,
                    &base.id,
                    base.text.as_deref(),
                );
                push_kept(
                    &mut kept,
                    &mut seen_blobs,
                    &mut kept_bytes,
                    kept_budget_bytes,
                    &head.id,
                    head.text.as_deref(),
                );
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
    kept_budget_bytes: u64,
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
    let mut kept_bytes = 0u64;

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
                push_kept(
                    &mut kept,
                    &mut seen_blobs,
                    &mut kept_bytes,
                    kept_budget_bytes,
                    &curr.id,
                    curr.text.as_deref(),
                );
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
                push_kept(
                    &mut kept,
                    &mut seen_blobs,
                    &mut kept_bytes,
                    kept_budget_bytes,
                    &curr.id,
                    curr.text.as_deref(),
                );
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
    let missing_text =
        (old.is_some() && old_text.is_none()) || (new.is_some() && new_text.is_none());
    let (stats, whitespace_only) = if binary || missing_text {
        (None, None)
    } else {
        measure_text(diff, old_text, new_text, false)
    };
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

/// Appends a text blob to `kept` while total kept bytes remain within
/// `kept_budget_bytes` (the physical OOM & SQLite transaction memory bound
/// from `KeptLimits::review_bytes`).
fn push_kept(
    kept: &mut Vec<KeptBlob>,
    seen: &mut HashSet<BlobId>,
    kept_bytes: &mut u64,
    kept_budget_bytes: u64,
    id: &BlobId,
    text: Option<&str>,
) {
    let Some(text) = text else {
        return;
    };
    let size = u64::try_from(text.len()).unwrap_or(u64::MAX);
    if kept_bytes.saturating_add(size) > kept_budget_bytes {
        return;
    }
    if seen.insert(id.clone()) {
        *kept_bytes = kept_bytes.saturating_add(size);
        kept.push(KeptBlob {
            id: id.clone(),
            text: text.to_owned(),
        });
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
    if canonical.parent().is_none() {
        return Err(AppError::InvalidInput(format!(
            "Cannot review the filesystem root ({}). Choose a project or document folder instead.",
            canonical.display()
        )));
    }
    Ok(canonical)
}

async fn walk_and_read(
    canonical_root: &Path,
    documents: &dyn ReviewDocumentPort,
    kept_budget_bytes: u64,
) -> Result<BTreeMap<RepoPath, WalkedFile>> {
    let root = canonical_root.to_path_buf();
    let entries = blocking(move || collect_entries(&root)).await?;
    let mut files = BTreeMap::new();
    // Physical OOM & SQLite transaction memory bound (`KeptLimits::review_bytes`):
    // once in-memory text reaches this budget, remaining files are still walked,
    // streamed for SHA-256 hashing in 64 KiB chunks, and recorded in the snapshot
    // (served on demand via `fallback_kept_texts`) without loading gigabytes into RAM.
    let mut in_memory_text_bytes = 0u64;

    for entry in entries {
        if entry.size > MAX_FOLDER_FILE_BYTES {
            let abs = entry.abs_path.clone();
            let size = entry.size;
            let id = match blocking(move || hash_oversized_file(&abs, size)).await {
                Ok(id) => id,
                Err(_) => {
                    let marker = format!("oversized:{}:{}", entry.rel_path, entry.size);
                    hash_bytes(marker.as_bytes())?
                }
            };
            files.insert(
                entry.rel_path,
                WalkedFile {
                    id,
                    text: None,
                    binary: true,
                    size: entry.size,
                },
            );
            continue;
        }

        if in_memory_text_bytes.saturating_add(entry.size) > kept_budget_bytes {
            let abs = entry.abs_path.clone();
            let (id, binary) = match blocking(move || hash_file_streaming(&abs)).await {
                Ok(hashed) => hashed,
                Err(_) => {
                    let marker = format!("unreadable:{}:{}", entry.rel_path, entry.size);
                    (hash_bytes(marker.as_bytes())?, true)
                }
            };
            files.insert(
                entry.rel_path,
                WalkedFile {
                    id,
                    text: None,
                    binary,
                    size: entry.size,
                },
            );
            continue;
        }

        match documents.read_disk_file(&entry.abs_path).await {
            Ok(doc) => {
                if doc.binary {
                    let abs = entry.abs_path.clone();
                    let id = match blocking(move || hash_file_streaming(&abs)).await {
                        Ok((id, _)) => id,
                        Err(_) => {
                            let marker = format!("binary:{}:{}", entry.rel_path, doc.size);
                            hash_bytes(marker.as_bytes())?
                        }
                    };
                    files.insert(
                        entry.rel_path,
                        WalkedFile {
                            id,
                            text: None,
                            binary: true,
                            size: doc.size,
                        },
                    );
                } else {
                    let id = hash_bytes(doc.text.as_bytes())?;
                    let text_bytes = u64::try_from(doc.text.len()).unwrap_or(u64::MAX);
                    let text =
                        if in_memory_text_bytes.saturating_add(text_bytes) <= kept_budget_bytes {
                            in_memory_text_bytes = in_memory_text_bytes.saturating_add(text_bytes);
                            Some(doc.text)
                        } else {
                            None
                        };
                    files.insert(
                        entry.rel_path,
                        WalkedFile {
                            id,
                            text,
                            binary: false,
                            size: doc.size,
                        },
                    );
                }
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

/// Streams a file through SHA-256 in 64 KiB chunks without loading it whole
/// into RAM, returning `(sha256_blob_id, looks_binary)`.
fn hash_file_streaming(path: &Path) -> Result<(BlobId, bool)> {
    let mut file = std::fs::File::open(path).map_err(|error| AppError::FileRead {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_HASH_CHUNK_BYTES];
    let mut sniffed = 0usize;
    let mut binary = false;
    loop {
        let n = file.read(&mut buf).map_err(|error| AppError::FileRead {
            path: path.display().to_string(),
            reason: error.to_string(),
        })?;
        if n == 0 {
            break;
        }
        let chunk = buf.get(..n).unwrap_or_default();
        if sniffed < BINARY_SNIFF_BYTES {
            let check = chunk
                .get(..(BINARY_SNIFF_BYTES - sniffed).min(chunk.len()))
                .unwrap_or_default();
            if check.contains(&0) {
                binary = true;
            }
            sniffed = sniffed.saturating_add(check.len());
        }
        hasher.update(chunk);
    }
    let digest = hex::encode(hasher.finalize());
    let id = BlobId::parse(&digest).map_err(|error| {
        AppError::InternalError(format!("SHA-256 digest was not a valid BlobId: {error}"))
    })?;
    Ok((id, binary))
}

/// Hashes an oversized file (`> MAX_FOLDER_FILE_BYTES`) using its first 64 KiB,
/// last 64 KiB, and byte length so multi-gigabyte binaries do not stall folder
/// capture while still detecting head/tail/size edits.
fn hash_oversized_file(path: &Path, size: u64) -> Result<BlobId> {
    let mut file = std::fs::File::open(path).map_err(|error| AppError::FileRead {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;
    let mut hasher = Sha256::new();
    hasher.update(b"oversized-v1\0");
    hasher.update(size.to_le_bytes());
    let mut buf = vec![0u8; STREAM_HASH_CHUNK_BYTES];
    let head_read = file.read(&mut buf).map_err(|error| AppError::FileRead {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;
    hasher.update(buf.get(..head_read).unwrap_or_default());
    let chunk_u64 = u64::try_from(STREAM_HASH_CHUNK_BYTES).unwrap_or(u64::MAX);
    if size > chunk_u64 {
        file.seek(SeekFrom::End(-(STREAM_HASH_CHUNK_BYTES as i64)))
            .map_err(|error| AppError::FileRead {
                path: path.display().to_string(),
                reason: error.to_string(),
            })?;
        let tail_read = file.read(&mut buf).map_err(|error| AppError::FileRead {
            path: path.display().to_string(),
            reason: error.to_string(),
        })?;
        hasher.update(buf.get(..tail_read).unwrap_or_default());
    }
    let digest = hex::encode(hasher.finalize());
    BlobId::parse(&digest).map_err(|error| {
        AppError::InternalError(format!("SHA-256 digest was not a valid BlobId: {error}"))
    })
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
        hasher.update(b"\0");
        hasher.update(file.id.as_str().as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}
