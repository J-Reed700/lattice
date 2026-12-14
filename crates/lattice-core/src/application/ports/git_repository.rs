//! Reading a git repository (design §6.1, §6.2).
//!
//! Synchronous by design: every call is CPU- or disk-bound, and callers run
//! them on the blocking pool. Read-only by contract: no implementation writes
//! an object, ref, index, config or worktree file, takes a lock file, fetches,
//! or runs a program (hooks, textconv, diff drivers, filters, LFS).
//!
//! The domain values (`CommitId`, `RepoPath`, `LineSpan`, …) are the
//! domain's; this port adds only what is about reaching a repository.

use crate::domain::git_review::{
    line_count, BlobId, BlobRef, ChangeStatus, CommitId, HeadState, LineSpan, ObjectFormat,
    RefName, RepoPath, RevSpec, TreeId,
};
use crate::shared::error::Result;
use std::path::Path;
use std::sync::Arc;

pub trait GitOpenerPort: Send + Sync {
    /// Discovers the repository containing `path` (a worktree root or any
    /// folder in it). Errors, written for the user: not inside a repository,
    /// a bare repository, an unsupported object format.
    fn open(&self, path: &Path) -> Result<Arc<dyn GitRepositoryPort>>;
}

/// Static and head-level identity of an opened repository.
pub trait GitRepoIdentity: Send + Sync + std::fmt::Debug {
    /// The canonical worktree root.
    fn root(&self) -> &Path;
    /// The canonical git directory (it holds `HEAD`, the index and the refs),
    /// as git resolved it when the repository was opened: for a linked
    /// worktree or a submodule, the directory its `.git` file points to.
    fn git_dir(&self) -> &Path;
    /// The canonical directory the refs live in: the main repository's git
    /// directory for a linked worktree, and the git directory itself for any
    /// other repository.
    fn common_dir(&self) -> &Path;
    fn object_format(&self) -> ObjectFormat;
    fn head(&self) -> Result<HeadState>;
    /// `refs/remotes/origin/HEAD`'s target (the remote-tracking branch, else
    /// the local branch of that name); without one, a local `main`, then
    /// `origin/main`, then `master` and `origin/master`; `None` if none exist.
    fn default_branch(&self) -> Result<Option<RefName>>;
    /// The repository's remotes and their fetch URLs, for matching a forge
    /// project (design §11.8).
    fn remotes(&self) -> Result<Vec<Remote>>;
}

/// Commit graph, ref listing, revision resolution, and blame queries.
pub trait GitHistoryPort: Send + Sync + std::fmt::Debug {
    fn refs(&self, filter: &RefFilter, limit: usize) -> Result<Vec<RefSummary>>;
    fn resolve(&self, spec: &RevSpec) -> Result<CommitId>;
    fn merge_base(&self, a: &CommitId, b: &CommitId) -> Result<Option<CommitId>>;
    /// Commits reachable from `range.head` and not from any of
    /// `range.exclude`, newest first; only those touching `path` when given
    /// (those whose version of it differs from at least one parent's, as
    /// `git log --full-history -- <path>` shows them), up to `limit` matches.
    fn commits(
        &self,
        range: &CommitRange,
        path: Option<&RepoPath>,
        limit: usize,
    ) -> Result<Vec<CommitSummary>>;
    fn commit(&self, id: &CommitId) -> Result<CommitDetail>;
    /// Who last changed each of `lines` of `path` as of `at`, covering the
    /// full requested [`LineSpan`].
    fn blame(&self, at: &CommitId, path: &RepoPath, lines: LineSpan) -> Result<Vec<BlameSpan>>;
}

/// Tree diffs, blob/file reads, index inspection, and `.gitattributes`.
pub trait GitDiffPort: Send + Sync + std::fmt::Debug {
    /// The changed files between two tree sources (design §6.5).
    fn changes(
        &self,
        from: &TreeSource,
        to: &TreeSource,
        options: &ChangeOptions,
    ) -> Result<ChangeSet>;
    /// The blob at `path` in `commit`'s tree, without walking the rest of
    /// the tree; `None` when the commit has no file there (a directory, a
    /// submodule or nothing). Read it with [`BlobSource::Blob`].
    fn entry_at(&self, commit: &CommitId, path: &RepoPath) -> Result<Option<BlobRef>>;
    /// Whether the index has no entries at all (a fresh repository with
    /// nothing staged yet), which turns an unstaged review into an
    /// uncommitted one (design §6.4).
    fn index_is_empty(&self) -> Result<bool>;
    /// One version of one file as text (design §6.6). Worktree reads go
    /// through the folder scope: a path that leads through a symlink out of
    /// the worktree is refused. A symlink itself reads as the path it points
    /// to, and is never followed.
    fn read(&self, source: &BlobSource, limits: &ReadLimits) -> Result<FileText>;
    fn attributes(&self, path: &RepoPath) -> Result<PathAttributes>;
    /// [`attributes`](Self::attributes) for each of `paths`, in order: one
    /// answer per path, a failure in its own slot. An adapter that can share
    /// what one lookup loads (the staged files, the `.gitattributes` files)
    /// between paths should, since asking a path at a time loads it again for
    /// each; the default asks one at a time.
    fn attributes_for(&self, paths: &[RepoPath]) -> Vec<Result<PathAttributes>> {
        paths.iter().map(|path| self.attributes(path)).collect()
    }
}

/// Worktree ignore checks and staleness fingerprinting.
pub trait GitWorktreePort: Send + Sync + std::fmt::Debug {
    /// For each of `paths`, in order: whether the repository's ignore rules
    /// leave it out (`.gitignore` files at every level, `.git/info/exclude` and
    /// `core.excludesFile`, read as git reads them). A path inside an ignored
    /// folder is ignored. A path git tracks (it has an entry in the index) is
    /// never ignored, whatever pattern matches it, and neither is a folder
    /// that holds tracked files. A path that isn't there is judged by its name
    /// alone, as a file; one that leads out of the worktree through a symlink
    /// is not judged and counts as not ignored. Cheap next to a status walk,
    /// and reads no file's contents.
    fn ignored(&self, paths: &[RepoPath]) -> Result<Vec<bool>>;
    /// Cheap: changes whenever anything a review could show has changed
    /// (design §6.7). Reads a file's contents only where its size and time
    /// can't say whether it changed.
    fn fingerprint(&self, options: &FingerprintOptions) -> Result<RepoFingerprint>;
}

/// Full read-only git repository port combining identity, history, diff, and
/// worktree capabilities.
pub trait GitRepositoryPort:
    GitRepoIdentity + GitHistoryPort + GitDiffPort + GitWorktreePort
{
}

impl<T> GitRepositoryPort for T where
    T: GitRepoIdentity + GitHistoryPort + GitDiffPort + GitWorktreePort
{
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    Local,
    Remote,
    Tag,
}

impl RefKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::Tag => "tag",
        }
    }
}

/// Which refs to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefFilter {
    pub kinds: Vec<RefKind>,
    /// Case-insensitive substring of the short name.
    pub query: Option<String>,
    /// Fill each ref's ahead/behind counts against this commit.
    pub compare_with: Option<CommitId>,
}

/// One ref, its commit and that commit's subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefSummary {
    pub name: RefName,
    pub kind: RefKind,
    pub commit: CommitId,
    pub subject: String,
    /// Unix milliseconds.
    pub committed_at: i64,
    /// Commits on this ref and not on `compare_with`.
    pub ahead: Option<u32>,
    /// Commits on `compare_with` and not on this ref.
    pub behind: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRange {
    pub head: CommitId,
    pub exclude: Vec<CommitId>,
}

/// A commit's author or committer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub email: String,
    /// Unix milliseconds.
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    pub id: CommitId,
    /// First parent first.
    pub parents: Vec<CommitId>,
    pub subject: String,
    pub author: Signature,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    pub summary: CommitSummary,
    /// The whole message, subject included.
    pub message: String,
    pub committer: Signature,
    pub tree: TreeId,
}

/// One side of a comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeSource {
    Empty,
    Commit(CommitId),
    /// The staged files.
    Index,
    /// The files on disk; untracked files (within `.gitignore`) when asked.
    Worktree {
        untracked: bool,
    },
}

/// Where one version of a file is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobSource {
    Blob(BlobId),
    IndexEntry(RepoPath),
    WorktreeFile(RepoPath),
}

/// Rename and copy detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenameOptions {
    /// Percentage, 0–100; git's default is 50.
    pub similarity: u8,
    /// Candidates considered; renames past it appear as delete + add.
    pub limit: usize,
    pub copies: bool,
}

impl Default for RenameOptions {
    fn default() -> Self {
        Self {
            similarity: 50,
            limit: 1_000,
            copies: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeOptions {
    /// `None` turns rename and copy detection off.
    pub renames: Option<RenameOptions>,
    /// Files past this mark the set `truncated`.
    pub max_files: usize,
    /// Untracked files past this mark the set `untracked_truncated`.
    pub max_untracked: usize,
}

impl Default for ChangeOptions {
    fn default() -> Self {
        Self {
            renames: Some(RenameOptions::default()),
            // Interactive snapshot & IPC payload guards: every untracked file is
            // hashed from disk, persisted inside one SQLite write transaction,
            // and sent in a single IPC response. Bounding pathological working
            // trees (e.g., an unignored `node_modules/` or build directory)
            // prevents multi-minute stalls and OOM while `ChangeSet::truncated`
            // and `untracked_truncated` surface the cutoff explicitly in the UI.
            max_files: 5_000,
            max_untracked: 2_000,
        }
    }
}

/// One changed path, as git reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChangeRecord {
    pub path: RepoPath,
    /// The path before a rename or copy.
    pub old_path: Option<RepoPath>,
    pub status: ChangeStatus,
    pub old: Option<BlobRef>,
    pub new: Option<BlobRef>,
}

/// Every changed path, in tree order, and whether a bound cut the list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeSet {
    pub files: Vec<FileChangeRecord>,
    pub truncated: bool,
    pub untracked_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadLimits {
    /// Bytes read per side; past it the text is `too_large`.
    pub max_bytes: u64,
}

impl ReadLimits {
    /// 2 MiB initial preview cap before prompting the user to load larger text.
    pub const DEFAULT: Self = Self {
        max_bytes: 2 * 1024 * 1024,
    };
    /// "Load anyway": 32 MiB physical OOM protection against materializing a
    /// multi-hundred-megabyte blob into an in-memory UTF-8 string and
    /// WebView/CodeMirror DOM buffer.
    pub const EXTENDED: Self = Self {
        max_bytes: 32 * 1024 * 1024,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    /// `\n`, or no line break at all.
    #[default]
    Lf,
    CrLf,
    Mixed,
}

impl LineEnding {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "lf",
            Self::CrLf => "crlf",
            Self::Mixed => "mixed",
        }
    }

    /// `Lf` when no line ends in `\r\n` (including text with no line break at
    /// all), `CrLf` when every line break is `\r\n`, `Mixed` otherwise.
    pub fn detect(text: &str) -> Self {
        let (mut crlf, mut lf) = (0usize, 0usize);
        let mut previous = 0u8;
        for byte in text.bytes() {
            if byte == b'\n' {
                if previous == b'\r' {
                    crlf += 1;
                } else {
                    lf += 1;
                }
            }
            previous = byte;
        }
        match (crlf, lf) {
            (0, _) => Self::Lf,
            (_, 0) => Self::CrLf,
            _ => Self::Mixed,
        }
    }
}

/// One version of a file as text. `text` is the decoded bytes verbatim
/// (UTF-8 with a BOM stripped, otherwise decoded lossily and `lossy`), line
/// endings included; lines are counted by `domain::git_review::text_lines`.
///
/// There is no `Default`: every version has an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileText {
    /// The id of what was read: git's blob id of these bytes; for a worktree
    /// file above the hashing cap, the same synthetic id `changes` reported
    /// for it.
    pub id: BlobId,
    /// `None` when binary or too large.
    pub text: Option<String>,
    /// A NUL in the first 8 KiB, or a `-diff`/`binary` attribute.
    pub binary: bool,
    pub too_large: bool,
    /// Not valid UTF-8; decoded lossily.
    pub lossy: bool,
    pub line_ending: LineEnding,
    pub line_count: u32,
    /// Bytes.
    pub size: u64,
}

impl FileText {
    /// How much of a file is looked at for a NUL byte to call it binary, as git
    /// does (`buffer_is_binary` looks at the first 8,000 bytes; 8 KiB is the
    /// design's number).
    pub const BINARY_SNIFF_BYTES: usize = 8 * 1024;

    const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

    /// Whether the first [`Self::BINARY_SNIFF_BYTES`] bytes contain a NUL byte.
    pub fn is_binary_bytes(bytes: &[u8]) -> bool {
        let head = bytes.get(..Self::BINARY_SNIFF_BYTES).unwrap_or(bytes);
        head.contains(&0)
    }

    /// A file that carries no text because it is binary.
    pub fn binary(id: BlobId, size: u64) -> Self {
        Self::undecoded(id, size, true, false)
    }

    /// A file that carries no text because it exceeds the read size limit.
    pub fn too_large(id: BlobId, size: u64) -> Self {
        Self::undecoded(id, size, false, true)
    }

    /// Decodes `bytes` under `limits`, with the `id` of what was read.
    ///
    /// `bytes` may be the start of a longer file, cut one byte past the limit;
    /// `total_size` is the file's true size when the source reported it. Past
    /// the limit (or when binary) there is no text, and `size` is the true
    /// size if known, else at least how much was read.
    pub fn decode(bytes: &[u8], total_size: Option<u64>, limits: &ReadLimits, id: BlobId) -> Self {
        let read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let size = total_size.unwrap_or(read).max(read);
        let binary = Self::is_binary_bytes(bytes);
        let too_large = size > limits.max_bytes;
        if too_large || binary {
            return Self::undecoded(id, size, binary, too_large);
        }
        let body = bytes.strip_prefix(&Self::UTF8_BOM).unwrap_or(bytes);
        let (text, lossy) = match std::str::from_utf8(body) {
            Ok(text) => (text.to_owned(), false),
            Err(_) => (String::from_utf8_lossy(body).into_owned(), true),
        };
        Self::from_decoded(id, text, lossy, size)
    }

    /// Decodes owned `bytes` whose size has already been checked against any
    /// caller-side limit: avoids copying when the bytes are valid UTF-8 with
    /// no BOM.
    pub fn decode_owned(mut bytes: Vec<u8>, id: BlobId) -> Self {
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if Self::is_binary_bytes(&bytes) {
            return Self::binary(id, size);
        }
        if bytes.starts_with(&Self::UTF8_BOM) {
            bytes.drain(..Self::UTF8_BOM.len());
        }
        let (text, lossy) = match String::from_utf8(bytes) {
            Ok(text) => (text, false),
            Err(err) => (String::from_utf8_lossy(err.as_bytes()).into_owned(), true),
        };
        Self::from_decoded(id, text, lossy, size)
    }

    fn undecoded(id: BlobId, size: u64, binary: bool, too_large: bool) -> Self {
        Self {
            id,
            text: None,
            binary,
            too_large,
            lossy: false,
            line_ending: LineEnding::default(),
            line_count: 0,
            size,
        }
    }

    fn from_decoded(id: BlobId, text: String, lossy: bool, size: u64) -> Self {
        Self {
            id,
            line_ending: LineEnding::detect(&text),
            line_count: line_count(&text),
            text: Some(text),
            binary: false,
            too_large: false,
            lossy,
            size,
        }
    }
}

/// What `.gitattributes` says about a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PathAttributes {
    /// `linguist-generated`: `Some(false)` when set false explicitly, which
    /// wins over the built-in generated list.
    pub generated: Option<bool>,
    /// False for `-diff` or `binary`.
    pub diff: bool,
    /// `filter=lfs`.
    pub lfs: bool,
}

/// Who last changed a run of lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameSpan {
    /// The lines in the version blamed.
    pub lines: LineSpan,
    pub commit: CommitId,
    pub author: Signature,
    pub subject: String,
    /// The path in that commit, when it differs (the file was renamed since).
    pub original_path: Option<RepoPath>,
}

/// What a fingerprint covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FingerprintOptions {
    /// The index's entries (index and worktree heads).
    pub index: bool,
    /// The worktree's changed paths with sizes and mtimes (worktree heads).
    pub worktree: Option<WorktreeFingerprint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorktreeFingerprint {
    pub untracked: bool,
}

/// Changes whenever anything a review could show has changed. Each part is a
/// hex digest; compare parts to say what moved.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoFingerprint {
    /// `HEAD`'s commit; `None` when unborn.
    pub head: Option<CommitId>,
    /// Every ref and its target, loose and packed, and what `HEAD` points at.
    /// It covers branches and tags the review doesn't name too, so it says
    /// "something in the refs moved", not "this comparison's refs moved".
    pub refs: String,
    /// The index's entry list (path, mode, id, stage, intent-to-add and
    /// skip-worktree flags), not the file: rewriting it with fresh stat data
    /// (as `git status` does) changes nothing here.
    pub index: Option<String>,
    pub worktree: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    /// As configured, with credentials removed: no user name or password in
    /// an `https://` URL, no password in any other scheme's.
    pub fetch_url: String,
}

#[cfg(test)]
#[path = "git_repository_tests.rs"]
mod tests;
