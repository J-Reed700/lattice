//! Git-less folder review sources:
//! - [`capture_baseline`]: Round 1 snapshots all files in a folder as `Added`;
//!   later rounds diff the live folder against Round 1's baseline blobs.
//! - [`capture_comparison`]: Compares two folders on disk side by side.
//!
//! Both flows stream files one at a time, always routing files up to
//! [`MAX_FOLDER_FILE_BYTES`] through [`ReviewDocumentPort::read_disk_file`] so
//! extracted document formats (PDF/DOCX/HTML/Markdown/code) get deterministic
//! `BlobId`s and `binary: false` regardless of folder size or file ordering,
//! and flushing extracted text in bounded batches through [`BlobSink`].

use super::{
    hash_bytes, measure_text, BlobSink, FolderBaselineInput, NonGitCapture, MAX_FOLDER_FILE_BYTES,
};
use crate::kept::KeptTexts;
use crate::repository;
use crate::service::blocking;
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
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Directories and OS metadata files always excluded from git-less folder walks.
const EXCLUDED_NAMES: [&str; 4] = [".git", "node_modules", "target", ".DS_Store"];

/// Streaming buffer size (64 KiB) for hashing binary or oversized files
/// without loading them whole into RAM.
const STREAM_HASH_CHUNK_BYTES: usize = 64 * 1024;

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
///   recorded as `Added` and its extracted text is measured in bounded
///   blocking batches and streamed through `sink`.
/// - Refresh (`previous_baseline: Some(...)`): streams the current folder in
///   byte-bounded chunks, batch-loading modified and deleted baseline texts via
///   `kept_texts`, measuring diffs on blocking threads, and spooling updated
///   blobs through `sink`.
pub(super) async fn capture_baseline(
    root: &str,
    documents: &dyn ReviewDocumentPort,
    diff: Arc<dyn TextDiffPort>,
    previous_baseline: Option<FolderBaselineInput<'_>>,
    mut sink: BlobSink,
) -> Result<NonGitCapture> {
    let canonical = canonical_dir(root, "folder").await?;
    let walk_root = canonical.clone();
    let entries = blocking(move || collect_entries(&walk_root)).await?;
    let root_str = CanonicalRoot::from_canonical_path(&canonical).into_string();
    let is_fresh_baseline = previous_baseline.is_none();

    let mut tree_hasher = Sha256::new();
    let files = match previous_baseline {
        None => {
            let mut batcher = ChangeBatcher::new(&diff, &mut sink, entries.len());
            for entry in entries {
                let read = read_folder_entry(&entry, documents).await?;
                update_tree_hash(&mut tree_hasher, &entry.rel_path, &read.id);
                batcher
                    .push(PendingChange {
                        path: entry.rel_path,
                        status: ChangeStatus::Added,
                        old: None,
                        new: Some(read.blob_ref()),
                        old_text: None,
                        new_text: read.text,
                        binary: read.binary,
                        keep_old: false,
                        keep_new: true,
                    })
                    .await?;
            }
            batcher.finish().await?
        }
        Some(baseline) => {
            diff_against_baseline_streaming(
                baseline,
                entries,
                documents,
                &diff,
                &mut tree_hasher,
                &mut sink,
            )
            .await?
        }
    };

    let tree_hash = hex::encode(tree_hasher.finalize());
    let fingerprint = if is_fresh_baseline {
        format!("folder-base:{tree_hash}")
    } else {
        format!("folder:{tree_hash}")
    };

    Ok(NonGitCapture {
        root: Some(root_str),
        files,
        blobs: sink.finish(),
        fingerprint,
        head_kind: HeadKind::Worktree,
        truncated: false,
    })
}

/// Captures a `FolderComparison` round between `base_root` and `head_root`,
/// streaming both sorted directory walks side by side and measuring text diffs
/// in bounded blocking batches so Tokio workers stay responsive and peak RAM
/// stays bounded by `sink.batch_bytes()`.
pub(super) async fn capture_comparison(
    base_root: &str,
    head_root: &str,
    documents: &dyn ReviewDocumentPort,
    diff: Arc<dyn TextDiffPort>,
    mut sink: BlobSink,
) -> Result<NonGitCapture> {
    let canonical_base = canonical_dir(base_root, "base folder").await?;
    let canonical_head = canonical_dir(head_root, "head folder").await?;
    if canonical_base == canonical_head {
        return Err(AppError::InvalidInput(
            "These two sides are the same folder, so there is nothing to compare.".to_owned(),
        ));
    }

    let base_walk_root = canonical_base.clone();
    let head_walk_root = canonical_head.clone();
    let base_entries = blocking(move || collect_entries(&base_walk_root)).await?;
    let head_entries = blocking(move || collect_entries(&head_walk_root)).await?;

    let mut base_iter = base_entries.into_iter().peekable();
    let mut head_iter = head_entries.into_iter().peekable();
    let mut base_hasher = Sha256::new();
    let mut head_hasher = Sha256::new();
    let mut batcher = ChangeBatcher::new(&diff, &mut sink, 0);

    loop {
        let ordering = match (base_iter.peek(), head_iter.peek()) {
            (Some(base), Some(head)) => base.rel_path.cmp(&head.rel_path),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => break,
        };

        let item = match ordering {
            Ordering::Less => {
                let Some(base_entry) = base_iter.next() else {
                    break;
                };
                let base = read_folder_entry(&base_entry, documents).await?;
                update_tree_hash(&mut base_hasher, &base_entry.rel_path, &base.id);
                PendingChange {
                    path: base_entry.rel_path,
                    status: ChangeStatus::Deleted,
                    old: Some(base.blob_ref()),
                    new: None,
                    old_text: base.text,
                    new_text: None,
                    binary: base.binary,
                    keep_old: true,
                    keep_new: false,
                }
            }
            Ordering::Greater => {
                let Some(head_entry) = head_iter.next() else {
                    break;
                };
                let head = read_folder_entry(&head_entry, documents).await?;
                update_tree_hash(&mut head_hasher, &head_entry.rel_path, &head.id);
                PendingChange {
                    path: head_entry.rel_path,
                    status: ChangeStatus::Added,
                    old: None,
                    new: Some(head.blob_ref()),
                    old_text: None,
                    new_text: head.text,
                    binary: head.binary,
                    keep_old: false,
                    keep_new: true,
                }
            }
            Ordering::Equal => {
                let (Some(base_entry), Some(head_entry)) = (base_iter.next(), head_iter.next())
                else {
                    break;
                };
                let base = read_folder_entry(&base_entry, documents).await?;
                let head = read_folder_entry(&head_entry, documents).await?;
                update_tree_hash(&mut base_hasher, &base_entry.rel_path, &base.id);
                update_tree_hash(&mut head_hasher, &head_entry.rel_path, &head.id);
                if base.id == head.id {
                    continue;
                }
                PendingChange {
                    path: head_entry.rel_path,
                    status: ChangeStatus::Modified,
                    old: Some(base.blob_ref()),
                    new: Some(head.blob_ref()),
                    old_text: base.text,
                    new_text: head.text,
                    binary: base.binary || head.binary,
                    keep_old: true,
                    keep_new: true,
                }
            }
        };

        batcher.push(item).await?;
    }

    let files = batcher.finish().await?;

    let base_hash = hex::encode(base_hasher.finalize());
    let head_hash = hex::encode(head_hasher.finalize());

    Ok(NonGitCapture {
        root: Some(CanonicalRoot::from_canonical_path(&canonical_head).into_string()),
        files,
        blobs: sink.finish(),
        fingerprint: format!("foldercmp:{base_hash}:{head_hash}"),
        head_kind: HeadKind::Worktree,
        truncated: false,
    })
}

struct PendingChange {
    path: RepoPath,
    status: ChangeStatus,
    old: Option<BlobRef>,
    new: Option<BlobRef>,
    old_text: Option<String>,
    new_text: Option<String>,
    binary: bool,
    keep_old: bool,
    keep_new: bool,
}

fn pending_change_bytes(old_text: Option<&str>, new_text: Option<&str>) -> u64 {
    let old_len = old_text.map_or(0, str::len);
    let new_len = new_text.map_or(0, str::len);
    let struct_bytes = std::mem::size_of::<PendingChange>();
    u64::try_from(old_len.saturating_add(new_len).saturating_add(struct_bytes)).unwrap_or(u64::MAX)
}

struct ChangeBatcher<'a> {
    diff: &'a Arc<dyn TextDiffPort>,
    sink: &'a mut BlobSink,
    batch_bytes: u64,
    pending: Vec<PendingChange>,
    pending_bytes: u64,
    files: Vec<FileChange>,
}

impl<'a> ChangeBatcher<'a> {
    fn new(diff: &'a Arc<dyn TextDiffPort>, sink: &'a mut BlobSink, capacity: usize) -> Self {
        let batch_bytes = sink.batch_bytes();
        Self {
            diff,
            sink,
            batch_bytes,
            pending: Vec::new(),
            pending_bytes: 0,
            files: Vec::with_capacity(capacity),
        }
    }

    async fn push(&mut self, item: PendingChange) -> Result<()> {
        let item_bytes = pending_change_bytes(item.old_text.as_deref(), item.new_text.as_deref());
        if !self.pending.is_empty()
            && self.pending_bytes.saturating_add(item_bytes) > self.batch_bytes
        {
            self.flush().await?;
        }
        self.pending_bytes = self.pending_bytes.saturating_add(item_bytes);
        self.pending.push(item);
        if self.pending_bytes >= self.batch_bytes {
            self.flush().await?;
        }
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.pending);
        self.pending_bytes = 0;
        let diff = Arc::clone(self.diff);
        let measured = blocking(move || {
            let mut out = Vec::with_capacity(batch.len());
            for item in batch {
                let change = make_file_change(
                    item.path,
                    item.status,
                    item.old,
                    item.new,
                    item.old_text.as_deref(),
                    item.new_text.as_deref(),
                    item.binary,
                    diff.as_ref(),
                );
                let keep_old = item
                    .keep_old
                    .then(|| change.old.as_ref().map(|b| b.id.clone()).zip(item.old_text))
                    .flatten();
                let keep_new = item
                    .keep_new
                    .then(|| change.new.as_ref().map(|b| b.id.clone()).zip(item.new_text))
                    .flatten();
                out.push((change, keep_old, keep_new));
            }
            Ok(out)
        })
        .await?;

        for (change, keep_old, keep_new) in measured {
            self.files.push(change);
            if let Some((id, text)) = keep_old {
                self.sink.push(id, text).await?;
            }
            if let Some((id, text)) = keep_new {
                self.sink.push(id, text).await?;
            }
        }
        Ok(())
    }

    async fn finish(mut self) -> Result<Vec<FileChange>> {
        self.flush().await?;
        Ok(self.files)
    }
}

struct PendingBaselineItem {
    path: RepoPath,
    status: ChangeStatus,
    old: Option<BlobRef>,
    new: Option<BlobRef>,
    new_text: Option<String>,
    binary: bool,
    reuse_new_as_old: bool,
    load_old_blob: Option<BlobId>,
    keep_new: bool,
}

fn pending_baseline_bytes(item: &PendingBaselineItem) -> u64 {
    let new_len = item
        .new_text
        .as_deref()
        .map_or(0, |text| u64::try_from(text.len()).unwrap_or(u64::MAX));
    let old_est = if item.load_old_blob.is_some() {
        item.old.as_ref().and_then(|blob| blob.size).unwrap_or(0)
    } else {
        0
    };
    let struct_bytes = u64::try_from(std::mem::size_of::<PendingBaselineItem>()).unwrap_or(0);
    new_len.saturating_add(old_est).saturating_add(struct_bytes)
}

struct BaselineBatcher<'a, 'b> {
    baseline: &'a FolderBaselineInput<'b>,
    diff: &'a Arc<dyn TextDiffPort>,
    sink: &'a mut BlobSink,
    batch_bytes: u64,
    pending: Vec<PendingBaselineItem>,
    pending_bytes: u64,
    files: Vec<FileChange>,
}

impl<'a, 'b> BaselineBatcher<'a, 'b> {
    fn new(
        baseline: &'a FolderBaselineInput<'b>,
        diff: &'a Arc<dyn TextDiffPort>,
        sink: &'a mut BlobSink,
    ) -> Self {
        let batch_bytes = sink.batch_bytes();
        Self {
            baseline,
            diff,
            sink,
            batch_bytes,
            pending: Vec::new(),
            pending_bytes: 0,
            files: Vec::new(),
        }
    }

    async fn push(&mut self, item: PendingBaselineItem) -> Result<()> {
        let item_bytes = pending_baseline_bytes(&item);
        if !self.pending.is_empty()
            && self.pending_bytes.saturating_add(item_bytes) > self.batch_bytes
        {
            self.flush().await?;
        }
        self.pending_bytes = self.pending_bytes.saturating_add(item_bytes);
        self.pending.push(item);
        if self.pending_bytes >= self.batch_bytes {
            self.flush().await?;
        }
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.pending);
        self.pending_bytes = 0;

        let mut seen_ids = HashSet::new();
        let old_ids: Vec<BlobId> = batch
            .iter()
            .filter_map(|item| item.load_old_blob.as_ref())
            .filter(|id| seen_ids.insert((*id).clone()))
            .cloned()
            .collect();
        let loaded_base = if old_ids.is_empty() {
            KeptTexts::default()
        } else {
            repository::kept_texts(self.baseline.db, self.baseline.review_id, &old_ids).await?
        };

        let diff = Arc::clone(self.diff);
        let measured = blocking(move || {
            let mut out = Vec::with_capacity(batch.len());
            for item in batch {
                let old_text = if item.reuse_new_as_old {
                    item.new_text.as_deref()
                } else {
                    item.load_old_blob
                        .as_ref()
                        .and_then(|id| loaded_base.text(id))
                };
                let change = make_file_change(
                    item.path,
                    item.status,
                    item.old,
                    item.new,
                    old_text,
                    item.new_text.as_deref(),
                    item.binary,
                    diff.as_ref(),
                );
                let keep_new = item
                    .keep_new
                    .then(|| change.new.as_ref().map(|b| b.id.clone()).zip(item.new_text))
                    .flatten();
                out.push((change, keep_new));
            }
            Ok(out)
        })
        .await?;

        for (change, keep_new) in measured {
            self.files.push(change);
            if let Some((id, text)) = keep_new {
                self.sink.push(id, text).await?;
            }
        }
        Ok(())
    }

    async fn finish(mut self) -> Result<Vec<FileChange>> {
        self.flush().await?;
        Ok(self.files)
    }
}

async fn diff_against_baseline_streaming(
    baseline: FolderBaselineInput<'_>,
    entries: Vec<WalkedEntry>,
    documents: &dyn ReviewDocumentPort,
    diff: &Arc<dyn TextDiffPort>,
    tree_hasher: &mut Sha256,
    sink: &mut BlobSink,
) -> Result<Vec<FileChange>> {
    let mut baseline_by_path: BTreeMap<&RepoPath, &FileChange> = baseline
        .files
        .iter()
        .map(|file| (&file.path, file))
        .collect();
    let mut batcher = BaselineBatcher::new(&baseline, diff, sink);

    for entry in entries {
        let curr = read_folder_entry(&entry, documents).await?;
        update_tree_hash(tree_hasher, &entry.rel_path, &curr.id);

        let item = match baseline_by_path.remove(&entry.rel_path) {
            Some(base_file) => {
                let unchanged = base_file.new.as_ref().map(|blob| &blob.id) == Some(&curr.id);
                if unchanged && !baseline.discussed_paths.contains(&entry.rel_path) {
                    continue;
                }
                let binary = base_file.binary || curr.binary;
                let load_old_blob = if unchanged || binary {
                    None
                } else {
                    base_file.new.as_ref().map(|blob| blob.id.clone())
                };
                PendingBaselineItem {
                    path: entry.rel_path,
                    status: ChangeStatus::Modified,
                    old: base_file.new.clone(),
                    new: Some(curr.blob_ref()),
                    new_text: curr.text,
                    binary,
                    reuse_new_as_old: unchanged,
                    load_old_blob,
                    keep_new: true,
                }
            }
            None => PendingBaselineItem {
                path: entry.rel_path,
                status: ChangeStatus::Added,
                old: None,
                new: Some(curr.blob_ref()),
                new_text: curr.text,
                binary: curr.binary,
                reuse_new_as_old: false,
                load_old_blob: None,
                keep_new: true,
            },
        };
        batcher.push(item).await?;
    }

    for (path, base_file) in baseline_by_path {
        let load_old_blob = if base_file.binary {
            None
        } else {
            base_file.new.as_ref().map(|blob| blob.id.clone())
        };
        batcher
            .push(PendingBaselineItem {
                path: path.clone(),
                status: ChangeStatus::Deleted,
                old: base_file.new.clone(),
                new: None,
                new_text: None,
                binary: base_file.binary,
                reuse_new_as_old: false,
                load_old_blob,
                keep_new: false,
            })
            .await?;
    }

    let mut files = batcher.finish().await?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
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

/// Reads and hashes a single folder entry deterministically.
///
/// Every file up to [`MAX_FOLDER_FILE_BYTES`] goes through
/// [`ReviewDocumentPort::read_disk_file`] so extracted document formats
/// (PDF/DOCX/HTML/Markdown/source) always receive the SHA-256 of their
/// extracted text and `binary: false`, independent of folder size or file
/// ordering. True binaries are streamed in 64 KiB chunks for SHA-256 hashing.
async fn read_folder_entry(
    entry: &WalkedEntry,
    documents: &dyn ReviewDocumentPort,
) -> Result<WalkedFile> {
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
        return Ok(WalkedFile {
            id,
            text: None,
            binary: true,
            size: entry.size,
        });
    }

    match documents.read_disk_file(&entry.abs_path).await {
        Ok(doc) => {
            if doc.binary {
                let abs = entry.abs_path.clone();
                let id = match blocking(move || hash_file_streaming(&abs)).await {
                    Ok(id) => id,
                    Err(_) => {
                        let marker = format!("binary:{}:{}", entry.rel_path, doc.size);
                        hash_bytes(marker.as_bytes())?
                    }
                };
                Ok(WalkedFile {
                    id,
                    text: None,
                    binary: true,
                    size: doc.size,
                })
            } else {
                let id = hash_bytes(doc.text.as_bytes())?;
                Ok(WalkedFile {
                    id,
                    text: Some(doc.text),
                    binary: false,
                    size: doc.size,
                })
            }
        }
        Err(error) => {
            tracing::debug!(
                path = %entry.rel_path,
                %error,
                "Treating unreadable folder file as binary"
            );
            let marker = format!("unreadable:{}:{}", entry.rel_path, entry.size);
            Ok(WalkedFile {
                id: hash_bytes(marker.as_bytes())?,
                text: None,
                binary: true,
                size: entry.size,
            })
        }
    }
}

/// Streams a binary file through SHA-256 in 64 KiB chunks without loading it
/// whole into RAM.
fn hash_file_streaming(path: &Path) -> Result<BlobId> {
    let mut file = std::fs::File::open(path).map_err(|error| AppError::FileRead {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_HASH_CHUNK_BYTES];
    loop {
        let n = file.read(&mut buf).map_err(|error| AppError::FileRead {
            path: path.display().to_string(),
            reason: error.to_string(),
        })?;
        if n == 0 {
            break;
        }
        hasher.update(buf.get(..n).unwrap_or_default());
    }
    let digest = hex::encode(hasher.finalize());
    BlobId::parse(&digest).map_err(|error| {
        AppError::InternalError(format!("SHA-256 digest was not a valid BlobId: {error}"))
    })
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
    entries.dedup_by(|a, b| a.rel_path == b.rel_path);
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

fn update_tree_hash(hasher: &mut Sha256, path: &RepoPath, id: &BlobId) {
    hasher.update(path.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(id.as_str().as_bytes());
    hasher.update(b"\n");
}
