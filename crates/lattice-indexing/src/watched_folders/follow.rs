//! One watched folder: what is new in it, and importing that.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use tokio_util::sync::CancellationToken;

use super::WatchPlan;
use crate::dto::ChunkingStrategyDto;
use crate::folder_files::FolderFiles;
use crate::ports::EmbeddingReadiness;
use crate::use_cases::IndexRuns;
use lattice_core::domain::value_objects::FileFormat;
use lattice_core::domain::watched_file::{FileStamp, ReadFile};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::fs::plainly_spelled;
use lattice_core::shared::fs_watch::{self, Change, ChangeReceiver, FsWatcher};
use lattice_store::watched_files::WatchedFileRepository;

const WATCHER_LABEL: &str = "Watched folder";

/// How long a folder must be quiet before its changes are looked at, so a file
/// still being copied or saved is read once, whole.
const DEBOUNCE: Duration = Duration::from_secs(2);

/// How long to wait before trying again when a folder is missing or no
/// embedding model is ready. Nothing announces that a drive was plugged in or
/// a model installed.
const RETRY: Duration = Duration::from_secs(60);

/// Files looked up in one query, so a pass over a large folder holds neither
/// one huge statement nor one long read. A pass covers every file whatever
/// their number.
const LOOKUP_BATCH: usize = 500;

pub(super) struct WatchedFolder {
    pub root: PathBuf,
    pub plan: WatchPlan,
    pub runs: Arc<IndexRuns>,
    pub files: WatchedFileRepository,
    pub embedding: Arc<dyn EmbeddingReadiness>,
    pub cancel: CancellationToken,
}

/// A file to import, stamped before it is read: a change made while it is
/// being read then shows as one.
struct DueFile {
    path: PathBuf,
    stamp: FileStamp,
}

/// How a look at the folder ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// Everything due was tried, or the user stopped it.
    Done,
    /// Files are due and no embedding model is ready for them.
    NoModel,
}

impl WatchedFolder {
    /// Follow the folder until cancelled. A file being indexed when that
    /// happens is finished first.
    pub(super) async fn run(self) {
        while !self.cancel.is_cancelled() {
            // Watching starts before the first look, so a file added during it
            // is not missed.
            let ended = match self.open().await {
                Ok((folder, _watcher, changes)) => self.follow(&Arc::new(folder), changes).await,
                Err(error) => Err(error),
            };
            if let Err(error) = ended {
                tracing::warn!(%error, folder = %self.root.display(), "Can't watch this folder now; trying again shortly");
            }
            tokio::select! {
                () = self.cancel.cancelled() => return,
                () = tokio::time::sleep(RETRY) => {}
            }
        }
    }

    async fn open(&self) -> Result<(FolderFiles, FsWatcher, ChangeReceiver)> {
        let root = self.root.clone();
        let plan = self.plan.clone();
        blocking(move || {
            let folder = open_folder(&root, &plan)?;
            let (watcher, changes) = fs_watch::watch(folder.root(), DEBOUNCE, WATCHER_LABEL)?;
            Ok((folder, watcher, changes))
        })
        .await
    }

    async fn follow(&self, folder: &Arc<FolderFiles>, mut changes: ChangeReceiver) -> Result<()> {
        let mut change = Change::Rescan;
        loop {
            change = match self.look(folder, change).await? {
                Look::Done => tokio::select! {
                    () = self.cancel.cancelled() => return Ok(()),
                    next = changes.recv() => match next {
                        Some(next) => next,
                        None => return Ok(()),
                    },
                },
                Look::NoModel => {
                    if !self.wait_for_model().await {
                        return Ok(());
                    }
                    // Finds the files left waiting, and any that came since.
                    Change::Rescan
                }
            };
        }
    }

    /// Wait until an embedding model is ready. False when cancelled first.
    async fn wait_for_model(&self) -> bool {
        loop {
            tokio::select! {
                () = self.cancel.cancelled() => return false,
                () = tokio::time::sleep(RETRY) => {}
            }
            if self.embedding.ensure_ready().await.is_ok() {
                return true;
            }
        }
    }

    /// Import what is due among the files `change` touches.
    pub(super) async fn look(&self, folder: &Arc<FolderFiles>, change: Change) -> Result<Look> {
        let found = {
            let folder = Arc::clone(folder);
            blocking(move || files_at(&folder, change)).await?
        };
        let mut due = self.due(found).await?;
        // Loading a model takes memory, so only for files that need one.
        if due.is_empty() {
            return Ok(Look::Done);
        }
        if let Err(error) = self.embedding.ensure_ready().await {
            tracing::info!(%error, files = due.len(), "New files wait for an embedding model");
            return Ok(Look::NoModel);
        }
        while !due.is_empty() && self.import(&mut due).await? {}
        Ok(Look::Done)
    }

    /// Those of `found` that are due.
    async fn due(&self, found: Vec<DueFile>) -> Result<VecDeque<DueFile>> {
        let mut due = VecDeque::new();
        let mut found = found.into_iter().peekable();
        while found.peek().is_some() {
            let batch: Vec<DueFile> = found.by_ref().take(LOOKUP_BATCH).collect();
            let paths: Vec<&str> = batch.iter().filter_map(|file| file.path.to_str()).collect();
            let on_record = self.files.find(&paths).await?;
            due.extend(batch.into_iter().filter(|file| {
                file.path
                    .to_str()
                    .is_some_and(|path| ReadFile::is_due(on_record.get(path), file.stamp))
            }));
        }
        Ok(due)
    }

    /// Import from the front of `due` in one run, giving way to an import the
    /// user asked for. False when the rest should be left: the user stopped
    /// the run, or the folder is no longer watched like this.
    async fn import(&self, due: &mut VecDeque<DueFile>) -> Result<bool> {
        let strategy = ChunkingStrategyDto::Semantic {
            max_tokens: self.plan.chunk_tokens,
        };
        let run = tokio::select! {
            () = self.cancel.cancelled() => return Ok(false),
            run = self.runs.begin_watched() => run,
        };
        run.set_total(due.len());
        loop {
            let may_continue = tokio::select! {
                () = self.cancel.cancelled() => false,
                may_continue = run.may_continue() => may_continue,
            };
            if !may_continue || self.cancel.is_cancelled() {
                run.stop();
                return Ok(false);
            }
            if run.import_waiting() {
                run.yield_to_import();
                return Ok(true);
            }
            let Some(DueFile { path, stamp }) = due.pop_front() else {
                return Ok(true);
            };
            // Re-check under the run lock so a file finished by a cancelling
            // watcher or overlapping pass is never imported a second time.
            if let Some(path_str) = path.to_str() {
                let on_record = self.files.find(&[path_str]).await?;
                if !ReadFile::is_due(on_record.get(path_str), stamp) {
                    continue;
                }
            }
            let document_id = match run.index(&path, &strategy).await {
                Ok(indexed) => {
                    // If the file grew or changed while being read (e.g., a
                    // slow copy that paused past the debounce window), leave
                    // it unrecorded so the next watcher event re-imports the
                    // finished contents.
                    if stamp_async(&path).await.is_some_and(|after| after != stamp) {
                        continue;
                    }
                    Some(indexed.document_id)
                }
                Err(error) if is_about_the_file(&error) => None,
                // Not on record, so the next full look tries it again.
                Err(_) => continue,
            };
            if let Some(path) = path.to_str() {
                self.files
                    .save(path, &ReadFile { stamp, document_id })
                    .await?;
            }
        }
    }
}

/// Resolve the folder as the file system reports paths inside it: symlinks
/// followed and names as they are on disk.
pub(super) fn open_folder(root: &Path, plan: &WatchPlan) -> Result<FolderFiles> {
    let root = resolved(root).map_err(|error| AppError::FileRead {
        path: root.display().to_string(),
        reason: error.to_string(),
    })?;
    let left_out: Vec<PathBuf> = plan
        .left_out
        .iter()
        .map(|folder| resolved_or_ancestor(folder))
        .collect();
    if left_out.iter().any(|folder| root.starts_with(folder)) {
        return Err(AppError::InvalidInput(format!(
            "{} is one of Lattice's own folders",
            root.display()
        )));
    }
    Ok(FolderFiles::new(root, true, None, &plan.exclude_patterns).leaving_out(left_out))
}

fn resolved(folder: &Path) -> std::io::Result<PathBuf> {
    folder.canonicalize().map(plainly_spelled)
}

/// Canonicalize `path`, or when it does not exist yet canonicalize its longest
/// existing ancestor and re-append the missing tail so symlinked prefixes
/// (such as `/var` → `/private/var`) still match canonicalized watched roots.
pub(super) fn resolved_or_ancestor(path: &Path) -> PathBuf {
    if let Ok(canon) = resolved(path) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cursor = path;
    while let Some(name) = cursor.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            return path.to_path_buf();
        };
        if let Ok(mut canon) = resolved(parent) {
            for part in tail.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cursor = parent;
    }
    path.to_path_buf()
}

fn files_at(folder: &FolderFiles, change: Change) -> Result<Vec<DueFile>> {
    // Deleted, or on a drive that was unplugged: the watch on it is dead, and
    // the folder that may come back in its place needs a new one.
    folder.check_present()?;
    let paths = match change {
        Change::Rescan => folder.all()?,
        // One save reports a path several times, and a new folder reports
        // itself and what is in it.
        Change::Paths(changed) => changed
            .into_iter()
            .collect::<BTreeSet<_>>()
            .iter()
            .flat_map(|path| folder.at(path))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    };
    Ok(paths
        .into_iter()
        // Nobody picked these files one by one, so a photo among them is not
        // a failure to report.
        .filter(|path| is_document(path))
        .filter_map(|path| {
            let stamp = stamp(&path)?;
            Some(DueFile { path, stamp })
        })
        .collect())
}

/// Whether the file is of a type that can become a document.
fn is_document(path: &Path) -> bool {
    FileFormat::is_audio_path(path)
        || FileFormat::from_path(path).is_some_and(FileFormat::is_indexable)
}

fn stamp_from_metadata(metadata: &std::fs::Metadata) -> FileStamp {
    let modified_ms =
        metadata
            .modified()
            .map_or(0, |modified| match modified.duration_since(UNIX_EPOCH) {
                Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
                Err(before) => {
                    i64::try_from(before.duration().as_millis()).map_or(i64::MIN, |ms| -ms)
                }
            });
    FileStamp {
        size_bytes: metadata.len(),
        modified_ms,
    }
}

/// `None` for a file that is gone again.
fn stamp(path: &Path) -> Option<FileStamp> {
    let metadata = path.metadata().ok()?;
    Some(stamp_from_metadata(&metadata))
}

/// Non-blocking version of [`stamp`] for async loops.
async fn stamp_async(path: &Path) -> Option<FileStamp> {
    let metadata = tokio::fs::metadata(path).await.ok()?;
    Some(stamp_from_metadata(&metadata))
}

/// Whether a file failed for what is in it, and would fail again until it
/// changes. Any other failure, such as too little free memory, may pass.
fn is_about_the_file(error: &AppError) -> bool {
    matches!(
        error,
        AppError::InvalidInput(_)
            | AppError::UnsupportedFileType { .. }
            | AppError::ContentExtraction { .. }
            | AppError::FileTooLarge { .. }
    )
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::Other(format!("Folder watching task failed: {error}")))?
}
