//! The worktree as git sees it, read without writing anything.
//!
//! Two jobs. [`stream`] and [`walk`] ask gix which tracked files differ from
//! the index and which files are untracked (a status walk, in memory only: the
//! index is never written back). [`Files`] reads one file the way git would
//! store it: a symlink is its target's text and nothing is followed, a file's
//! id is the hash of its bytes computed and not stored (a synthetic id above
//! [`HASH_FILE_BYTES`], or for a file that can't be read), and every path goes
//! through the folder's scope, so a path that leads outside the repository is
//! never opened.
//!
//! Files that a `filter=` attribute converts (Git LFS, git-crypt) are compared
//! as they are on disk: no filter runs, so a stat-dirty file differs from the
//! index's converted blob whatever its content, and its id is the hash of the
//! bytes on disk.

use crate::error::{read_failed, unrepresentable};
use crate::limits::HASH_FILE_BYTES;
use gix::bstr::{BString, ByteSlice};
use gix::dir::entry::{Kind as DiskKind, Status as DiskStatus};
use gix::status::index_worktree::Item;
use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};
use gix::status::{Submodule, UntrackedFiles};
use gix::ObjectId;
use lattice_core::domain::git_review::{FileMode, RepoPath};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::fs::scope::Scope;
use std::collections::BinaryHeap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::UNIX_EPOCH;

/// What a tracked path's file turned out to be, as far as the walk can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tracked {
    /// The file is gone, or a folder is there now.
    Gone,
    /// A file is there and differs from the index: `content` says whether its
    /// bytes differ (otherwise only its mode does).
    Differs { content: bool },
}

/// The result of a status walk: tracked paths that differ from the index, and
/// untracked files.
#[derive(Debug, Default)]
pub(crate) struct Walked {
    pub tracked: Vec<(String, Tracked)>,
    /// Untracked files outside `.gitignore`, in path order, at most the
    /// number asked for.
    pub untracked: Vec<String>,
    /// There were more untracked files than that.
    pub untracked_more: bool,
}

/// One finding of the status walk.
#[derive(Debug)]
pub(crate) enum Seen {
    /// A tracked path that differs from the index.
    Tracked(String, Tracked),
    /// An untracked file outside `.gitignore`.
    Untracked(String),
}

/// Compares the index with the worktree and, when `untracked` is set, lists
/// untracked files, handing each finding to `visit` as the walk makes it, in no
/// particular order and without keeping any. Submodules are not entered and no
/// file is written.
pub(crate) fn stream(
    handle: &gix::Repository,
    untracked: bool,
    mut visit: impl FnMut(Seen),
) -> Result<()> {
    let mode = if untracked {
        UntrackedFiles::Files
    } else {
        UntrackedFiles::None
    };
    let platform = handle
        .status(gix::progress::Discard)
        .map_err(|err| read_failed("the working tree's changes", err))?
        .index_worktree_rewrites(None::<gix::diff::Rewrites>)
        .index_worktree_submodules(Submodule::Given {
            ignore: gix::submodule::config::Ignore::All,
            check_dirty: false,
        })
        .untracked_files(mode);
    let items = platform
        .into_index_worktree_iter(Vec::<BString>::new())
        .map_err(|err| read_failed("the working tree's changes", err))?;
    for item in items {
        let item = item.map_err(|err| read_failed("the working tree's changes", err))?;
        match item {
            Item::Modification {
                rela_path, status, ..
            } => {
                let Some(path) = utf8(&rela_path) else {
                    continue;
                };
                let tracked = match status {
                    EntryStatus::NeedsUpdate(_) => continue,
                    EntryStatus::Conflict { .. } | EntryStatus::IntentToAdd => {
                        Tracked::Differs { content: true }
                    }
                    EntryStatus::Change(Change::Removed) => Tracked::Gone,
                    EntryStatus::Change(Change::Type { worktree_mode }) => {
                        if worktree_mode.is_submodule() {
                            Tracked::Gone
                        } else {
                            Tracked::Differs { content: true }
                        }
                    }
                    EntryStatus::Change(Change::Modification { content_change, .. }) => {
                        Tracked::Differs {
                            content: content_change.is_some(),
                        }
                    }
                    EntryStatus::Change(Change::SubmoduleModification(_)) => continue,
                };
                visit(Seen::Tracked(path, tracked));
            }
            Item::DirectoryContents { entry, .. } => {
                let file_like = matches!(entry.disk_kind, Some(DiskKind::File | DiskKind::Symlink));
                if entry.status == DiskStatus::Untracked && file_like {
                    if let Some(path) = utf8(&entry.rela_path) {
                        visit(Seen::Untracked(path));
                    }
                }
            }
            Item::Rewrite { .. } => {}
        }
    }
    Ok(())
}

/// The status walk, collected: every changed tracked path, and the first
/// `max_untracked` untracked files in path order (all of them are counted, but
/// only that many are kept) when untracked files are asked for.
///
/// The whole walk is drained either way: its changed tracked files arrive
/// among the untracked ones, so stopping at a count would lose some of them.
/// What is bounded is what is kept, so a flood of untracked files costs the
/// cap in memory, not the flood.
pub(crate) fn walk(handle: &gix::Repository, max_untracked: Option<usize>) -> Result<Walked> {
    let mut walked = Walked::default();
    let cap = max_untracked.unwrap_or(0);
    let mut kept = Smallest::new(cap);
    let mut seen = 0usize;
    stream(handle, max_untracked.is_some(), |found| match found {
        Seen::Tracked(path, tracked) => walked.tracked.push((path, tracked)),
        Seen::Untracked(path) => {
            seen = seen.saturating_add(1);
            kept.push(path);
        }
    })?;
    walked.tracked.sort_by(|a, b| a.0.cmp(&b.0));
    walked.untracked = kept.into_sorted();
    walked.untracked_more = seen > cap;
    Ok(walked)
}

/// The `cap` smallest items of a stream, kept as they pass: one more than the
/// cap is held at most, whatever the stream's length.
pub(crate) struct Smallest<T: Ord> {
    cap: usize,
    items: BinaryHeap<T>,
}

impl<T: Ord> Smallest<T> {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap,
            items: BinaryHeap::new(),
        }
    }

    /// Offers `item`; returns whatever it pushed out of the smallest (possibly
    /// `item` itself).
    pub(crate) fn push(&mut self, item: T) -> Option<T> {
        self.items.push(item);
        if self.items.len() > self.cap {
            self.items.pop()
        } else {
            None
        }
    }

    pub(crate) fn into_sorted(self) -> Vec<T> {
        self.items.into_sorted_vec()
    }
}

/// A path git gave as bytes, as text; a name that isn't valid UTF-8 can't be
/// shown, so it is left out and logged.
fn utf8(path: &BString) -> Option<String> {
    match path.to_str() {
        Ok(text) => Some(text.to_string()),
        Err(_) => {
            tracing::warn!(
                "leaving out a path that isn't valid UTF-8: {}",
                path.to_str_lossy()
            );
            None
        }
    }
}

/// Where one path of the worktree stands.
#[derive(Debug)]
pub(crate) enum Probe {
    /// Nothing trackable is there: no file, a folder, a socket.
    Absent,
    /// The path leads outside the repository's folder; it is not opened.
    Outside,
    Present(Present),
}

/// How far a path of the worktree can be reached.
#[derive(Debug)]
pub(crate) enum Reach {
    /// Nothing is there, or a folder on the way is missing.
    Absent,
    /// A folder on the way leads outside the repository's folder.
    Outside,
    /// What is there (a symlink as itself), and where.
    At(PathBuf, std::fs::Metadata),
}

#[derive(Debug)]
pub(crate) struct Present {
    /// The repository path.
    pub path: String,
    pub mode: FileMode,
    /// Bytes of the file, or of the link's target text.
    pub size: u64,
    pub symlink: bool,
    /// Modification time, in nanoseconds since the epoch; 0 where the file
    /// system doesn't say.
    pub modified_nanos: u128,
    /// Where to read it: the file inside the folder, or the link itself.
    pub read_from: PathBuf,
}

/// The repository's files, reached only through the folder's scope.
pub(crate) struct Files {
    root: PathBuf,
    scope: Scope,
    /// Canonical git dir and common dir of the repository, so submodules in
    /// linked worktrees (whose `.git` gitfile points under `<main>/.git/worktrees/...`
    /// or `<main>/.git/modules/...`) stay confined to the repository's own git metadata.
    git_dir: Option<PathBuf>,
    common_dir: Option<PathBuf>,
    /// Whether the executable bit can be trusted (`core.fileMode`, and a
    /// platform that has one).
    exec_bit: bool,
}

impl Files {
    pub(crate) fn new(root: &Path, handle: &gix::Repository) -> Result<Self> {
        let text = root
            .to_str()
            .ok_or_else(|| unrepresentable("The repository's folder", "its path isn't text"))?;
        let configured = handle
            .config_snapshot()
            .boolean("core.fileMode")
            .unwrap_or(true);
        Ok(Self {
            root: root.to_path_buf(),
            scope: Scope::open(text)?,
            git_dir: std::fs::canonicalize(handle.git_dir()).ok(),
            common_dir: std::fs::canonicalize(handle.common_dir()).ok(),
            exec_bit: configured && cfg!(unix),
        })
    }

    /// The path's own metadata (a symlink is not followed), once everything
    /// above it is known to lie inside the folder. Nothing is stat-ed before
    /// that: a folder above the file that is a symlink out of the repository
    /// would be followed by the stat.
    ///
    /// The folders above are found with `Path::parent`, which reads separators
    /// the way the file system will: on Windows a backslash steps into a folder
    /// here as it does when the file is opened.
    pub(crate) fn reach(&self, path: &RepoPath) -> Reach {
        let relative = Path::new(path.as_str());
        let above = relative
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty());
        if let Some(above) = above {
            let Some(above) = above.to_str() else {
                return Reach::Absent;
            };
            match self.scope.resolve_exact(above) {
                Ok(_) => {}
                Err(AppError::PermissionDenied(_)) => return Reach::Outside,
                Err(_) => return Reach::Absent,
            }
        }
        let lexical = self.root.join(relative);
        match std::fs::symlink_metadata(&lexical) {
            Ok(metadata) => Reach::At(lexical, metadata),
            Err(_) => Reach::Absent,
        }
    }

    /// Whether every existing ancestor folder of `path` stays inside the
    /// repository's folder: one reached through a symlink out of it is not.
    ///
    /// Walks ancestors via `Path::parent` (matching [`Self::reach`], so Windows
    /// `\` separators are split as the filesystem splits them) and checks every
    /// existing ancestor up to root, so a missing trailing segment (e.g.
    /// `escape/nonexistent/file`) or a bounce-back symlink still fails on the
    /// escaping ancestor.
    pub(crate) fn within(&self, path: &str) -> bool {
        let mut ancestor = Path::new(path).parent();
        while let Some(parent) = ancestor.filter(|parent| !parent.as_os_str().is_empty()) {
            let Some(parent_str) = parent.to_str() else {
                return false;
            };
            match self.scope.resolve_exact(parent_str) {
                Ok(_) | Err(AppError::NotFound(_)) => {
                    ancestor = parent.parent();
                }
                Err(_) => return false,
            }
        }
        true
    }

    /// Whether `path` is a folder on disk inside the repository's scope. A
    /// symlink is a file, as git has it, whatever it points to; a path that
    /// isn't there or escapes the scope is not a folder.
    pub(crate) fn is_folder(&self, path: &RepoPath) -> bool {
        matches!(self.reach(path), Reach::At(_, metadata) if metadata.is_dir())
    }

    /// What is at `path`. `fallback` is the mode the index records for it, used
    /// where the file system can't say whether the file is executable.
    ///
    /// A symlink is its target's text, and nothing it points at is touched, so
    /// it counts wherever it points; what must be inside the folder is the
    /// folder that holds it. A file must resolve inside the folder, which a
    /// folder reached through a symlink out of it does not.
    pub(crate) fn probe(&self, path: &RepoPath, fallback: Option<FileMode>) -> Probe {
        let (lexical, metadata) = match self.reach(path) {
            Reach::Absent => return Probe::Absent,
            Reach::Outside => return Probe::Outside,
            Reach::At(lexical, metadata) => (lexical, metadata),
        };
        if metadata.file_type().is_symlink() {
            return link(path.as_str(), &lexical, &metadata);
        }
        if !metadata.is_file() {
            return Probe::Absent;
        }
        let scoped = match self.scope.resolve_exact(path.as_str()) {
            Ok(scoped) => scoped,
            Err(AppError::PermissionDenied(_)) => return Probe::Outside,
            Err(_) => return Probe::Absent,
        };
        let executable = if self.exec_bit {
            is_executable(&metadata)
        } else {
            fallback == Some(FileMode::Executable)
        };
        Probe::Present(Present {
            path: path.as_str().to_string(),
            mode: if executable {
                FileMode::Executable
            } else {
                FileMode::Regular
            },
            size: metadata.len(),
            symlink: false,
            modified_nanos: modified_nanos(&metadata),
            read_from: scoped.canonical,
        })
    }

    /// The id of the blob git would store for this file: the hash of its bytes
    /// (a link's target text), computed and not stored. A file above
    /// [`HASH_FILE_BYTES`], or one that can't be read in full (no permission,
    /// shrinking as it is read), gets the synthetic id of [`unhashed_id`]
    /// instead: listing a change set never reads a huge file, and one
    /// unreadable file never fails it.
    pub(crate) fn id_of(&self, handle: &gix::Repository, present: &Present) -> Result<ObjectId> {
        if present.symlink {
            return match link_text(&present.read_from) {
                Ok(text) => hash_bytes(handle, &text),
                Err(_) => unhashed_id(handle, present),
            };
        }
        if present.size > HASH_FILE_BYTES {
            return unhashed_id(handle, present);
        }
        match hash_file(handle, &present.read_from) {
            Ok(id) => Ok(id),
            Err(err) => {
                tracing::warn!(
                    "naming {} by its size and time, not its contents: {err}",
                    present.path
                );
                unhashed_id(handle, present)
            }
        }
    }

    /// The file's bytes, or `None` when it is longer than `max` bytes or
    /// can't be read.
    pub(crate) fn bytes(&self, present: &Present, max: u64) -> Option<Vec<u8>> {
        if present.size > max {
            return None;
        }
        if present.symlink {
            return link_text(&present.read_from).ok();
        }
        let mut bytes = Vec::new();
        File::open(&present.read_from)
            .ok()?
            .take(max.saturating_add(1))
            .read_to_end(&mut bytes)
            .ok()?;
        (u64::try_from(bytes.len()).ok()? <= max).then_some(bytes)
    }

    /// The commit a checked-out submodule is at: its `HEAD`, read without
    /// entering it any further. `None` where there is no checked-out
    /// repository, it can't be read, or its git folder is outside this one (a
    /// gitfile pointing elsewhere is not followed, nor opened to find out).
    pub(crate) fn submodule_head(&self, path: &str) -> Option<ObjectId> {
        let scoped = self.scope.resolve_exact(path).ok()?;
        if !self.git_folder_is_inside(&scoped.canonical) {
            return None;
        }
        let repo = gix::open_opts(&scoped.canonical, gix::open::Options::isolated()).ok()?;
        // `commondir` can point out of the git folder too.
        for folder in [repo.git_dir(), repo.common_dir()] {
            if !self.is_inside_git_boundary(folder) {
                return None;
            }
        }
        repo.head_id().ok().map(gix::Id::detach)
    }

    /// Whether the git folder of the repository in `folder` is inside this
    /// repository's worktree or git metadata directory, read from its `.git`
    /// before anything is opened: a gitfile names the git folder, wherever that
    /// is, and opening it reads its configuration. A `.git` that is a link is
    /// judged by what it leads to: one that leads to a file inside the worktree
    /// is a gitfile like any other, and opening it goes where that file says;
    /// one that leads outside the repository is not read.
    fn git_folder_is_inside(&self, folder: &Path) -> bool {
        let dot_git = folder.join(".git");
        match std::fs::symlink_metadata(&dot_git) {
            // Nothing there: the folder is not a checkout, and gix will say so.
            Err(_) => true,
            Ok(_) if std::fs::metadata(&dot_git).is_ok_and(|real| real.is_file()) => {
                self.is_inside_worktree(&dot_git)
                    && gitfile_target(&dot_git)
                        .is_some_and(|target| self.is_inside_git_boundary(&folder.join(target)))
            }
            Ok(_) => self.is_inside_git_boundary(&dot_git),
        }
    }

    fn is_inside_worktree(&self, path: &Path) -> bool {
        std::fs::canonicalize(path).is_ok_and(|real| real.starts_with(self.scope.root()))
    }

    fn is_inside_git_boundary(&self, path: &Path) -> bool {
        std::fs::canonicalize(path).is_ok_and(|real| {
            real.starts_with(self.scope.root())
                || self
                    .git_dir
                    .as_ref()
                    .is_some_and(|dir| real.starts_with(dir))
                || self
                    .common_dir
                    .as_ref()
                    .is_some_and(|dir| real.starts_with(dir))
        })
    }
}

/// Where a gitfile (`gitdir: <path>`) points, relative to the folder holding
/// it unless absolute. Only the start of the file is read.
fn gitfile_target(gitfile: &Path) -> Option<PathBuf> {
    const MOST_BYTES: u64 = 4096;
    let mut text = String::new();
    File::open(gitfile)
        .ok()?
        .take(MOST_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    (!target.is_empty()).then(|| PathBuf::from(target))
}

/// The id of a version that is named, not read: a hash of its path, size and
/// modification time, in the form of the repository's object ids. It is
/// stable while the file is untouched, so an unchanged file keeps its id from
/// one change set to the next and to a read of it, and differs after the
/// file is written; it is not a blob's hash, and no object has it.
pub(crate) fn unhashed_id(handle: &gix::Repository, present: &Present) -> Result<ObjectId> {
    let preimage = format!(
        "lattice-unhashed\0{}\0{}\0{}",
        present.path, present.size, present.modified_nanos
    );
    hash_bytes(handle, preimage.as_bytes())
}

fn link(path: &str, lexical: &Path, metadata: &std::fs::Metadata) -> Probe {
    match link_text(lexical) {
        Ok(text) => Probe::Present(Present {
            path: path.to_string(),
            mode: FileMode::Symlink,
            size: u64::try_from(text.len()).unwrap_or(u64::MAX),
            symlink: true,
            modified_nanos: modified_nanos(metadata),
            read_from: lexical.to_path_buf(),
        }),
        Err(_) => Probe::Absent,
    }
}

/// Modification time as nanoseconds since the epoch; 0 where unavailable.
pub(crate) fn modified_nanos(metadata: &std::fs::Metadata) -> u128 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_nanos())
}

/// What git stores for a symlink: the path it points to, with `/` separators.
pub(crate) fn link_text(link: &Path) -> Result<Vec<u8>> {
    let target = std::fs::read_link(link).map_err(|err| read_failed("a symbolic link", err))?;
    let text = target.to_string_lossy();
    Ok(if cfg!(windows) {
        text.replace('\\', "/").into_bytes()
    } else {
        text.into_owned().into_bytes()
    })
}

/// The id of a blob holding `bytes`, computed and not stored.
pub(crate) fn hash_bytes(handle: &gix::Repository, bytes: &[u8]) -> Result<ObjectId> {
    gix::objs::compute_hash(handle.object_hash(), gix::objs::Kind::Blob, bytes)
        .map_err(|err| read_failed("a file's contents", err))
}

/// The id of a blob holding the file's bytes, computed by streaming it and not
/// stored. A file that changes length while it is read fails rather than
/// hashing something that never existed.
fn hash_file(handle: &gix::Repository, path: &Path) -> Result<ObjectId> {
    let mut file = File::open(path).map_err(|err| read_failed("a file", err))?;
    let len = file
        .metadata()
        .map_err(|err| read_failed("a file", err))?
        .len();
    // The cap was checked against the size the probe saw; the file may have
    // grown past it since, and streaming it would be the read the cap is for.
    if len > HASH_FILE_BYTES {
        return Err(read_failed(
            "a file",
            "it grew past the size that is hashed",
        ));
    }
    let mut progress = gix::progress::Discard;
    gix::objs::compute_stream_hash(
        handle.object_hash(),
        gix::objs::Kind::Blob,
        &mut file,
        len,
        &mut progress,
        &AtomicBool::new(false),
    )
    .map_err(|err| read_failed("a file's contents", err))
}

/// Whether the owner may execute the file.
#[cfg(unix)]
pub(crate) fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o100 != 0
}

#[cfg(not(unix))]
pub(crate) fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    false
}
