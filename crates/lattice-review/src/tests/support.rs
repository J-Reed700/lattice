//! A repository and a differ that live in memory, and a service over a real
//! (migrated, in-memory) database, so the feature's tests run its own code
//! end to end without git.

use crate::service::{GitReviewService, ReviewThreads};
use lattice_core::application::contracts::git_review::{
    ComparisonSpecDto, FileChangeDto, FileChangeListDto, GitReviewDto,
};
use lattice_core::application::ports::git_repository::{
    BlameSpan, BlobSource, ChangeOptions, ChangeSet, CommitDetail, CommitRange, CommitSummary,
    FileChangeRecord, FileText, FingerprintOptions, GitDiffPort, GitHistoryPort, GitOpenerPort,
    GitRepoIdentity, GitRepositoryPort, GitWorktreePort, LineEnding, PathAttributes, ReadLimits,
    RefFilter, RefKind, RefSummary, Remote, RepoFingerprint, Signature, TreeSource,
};
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{
    line_count, text_lines, BlobId, BlobRef, ChangeStatus, CommitId, ComparisonSpec, DiffOptions,
    FileMode, HeadState, LineChange, LineMap, LineSpan, ObjectFormat, RefName, RepoPath, RevSpec,
    ReviewId, SnapshotId, TextDiff, TreeId, Whitespace,
};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};
use parking_lot::Mutex;
use sqlx::SqlitePool;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

type Files = BTreeMap<String, String>;

#[derive(Debug, Default)]
struct State {
    /// The branch `HEAD` is on.
    checked_out: Option<String>,
    branches: BTreeMap<String, CommitId>,
    default_branch: Option<String>,
    trees: HashMap<CommitId, Files>,
    parents: HashMap<CommitId, Vec<CommitId>>,
    order: HashMap<CommitId, u32>,
    blobs: HashMap<BlobId, String>,
    index: Files,
    worktree: Files,
    attributes: HashMap<String, PathAttributes>,
    /// Cut the change set to this many files, as a bound would.
    truncate_at: Option<usize>,
    /// Folders (or files) the ignore rules leave out: a path is ignored when
    /// it is one of these or lies under one.
    ignored: Vec<String>,
    /// The ignore rules can't be read.
    ignore_fails: bool,
    /// The repository's remotes, as `(name, fetch URL)`.
    remotes: Vec<(String, String)>,
    next_commit: u32,
}

/// A repository whose commits, branches, index and files on disk are maps.
#[derive(Debug)]
pub struct FakeRepo {
    root: PathBuf,
    /// Where a real repository's git directory would be; nothing is there
    /// until a test makes it.
    git_dir: PathBuf,
    state: Mutex<State>,
    reads: AtomicUsize,
    attribute_batches: AtomicUsize,
    ignore_checks: AtomicUsize,
    /// Fingerprints wait while this is set, as a slow walk of a big
    /// repository would.
    stalled: AtomicBool,
}

fn digest(value: &impl Hash) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn blob_id(text: &str) -> BlobId {
    BlobId::parse(&format!("{}{}", "0".repeat(24), digest(&text))).unwrap()
}

fn refuse(message: &str) -> AppError {
    AppError::InvalidInput(message.to_owned())
}

impl FakeRepo {
    pub fn new(root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            git_dir: root.join(".git"),
            root,
            state: Mutex::new(State {
                checked_out: Some("main".to_owned()),
                default_branch: Some("main".to_owned()),
                ..State::default()
            }),
            reads: AtomicUsize::new(0),
            attribute_batches: AtomicUsize::new(0),
            ignore_checks: AtomicUsize::new(0),
            stalled: AtomicBool::new(false),
        })
    }

    /// Makes a commit whose tree is exactly `files`, on top of `parent`.
    pub fn add_commit(&self, parent: Option<&CommitId>, files: &[(&str, &str)]) -> CommitId {
        let mut state = self.state.lock();
        state.next_commit += 1;
        let id = CommitId::parse(&format!("{:040x}", state.next_commit)).unwrap();
        let tree: Files = files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
            .collect();
        for text in tree.values() {
            state.blobs.insert(blob_id(text), text.clone());
        }
        let sequence = state.next_commit;
        state.order.insert(id.clone(), sequence);
        state
            .parents
            .insert(id.clone(), parent.cloned().into_iter().collect());
        state.trees.insert(id.clone(), tree);
        id
    }

    /// Points `name` at `commit`.
    pub fn set_branch(&self, name: &str, commit: &CommitId) {
        self.state
            .lock()
            .branches
            .insert(name.to_owned(), commit.clone());
    }

    pub fn delete_branch(&self, name: &str) {
        self.state.lock().branches.remove(name);
    }

    pub fn check_out(&self, name: &str) {
        self.state.lock().checked_out = Some(name.to_owned());
    }

    pub fn set_default_branch(&self, name: Option<&str>) {
        self.state.lock().default_branch = name.map(str::to_owned);
    }

    pub fn set_worktree(&self, files: &[(&str, &str)]) {
        self.state.lock().worktree = to_files(files);
    }

    pub fn set_index(&self, files: &[(&str, &str)]) {
        self.state.lock().index = to_files(files);
    }

    pub fn set_attributes(&self, path: &str, attributes: PathAttributes) {
        self.state
            .lock()
            .attributes
            .insert(path.to_owned(), attributes);
    }

    pub fn truncate_changes_at(&self, files: Option<usize>) {
        self.state.lock().truncate_at = files;
    }

    /// Makes the ignore rules leave out `path` and everything under it.
    pub fn ignore(&self, path: &str) {
        self.state.lock().ignored.push(path.to_owned());
    }

    /// Makes the ignore rules unreadable, so every check of them fails.
    /// Gives the repository a remote.
    pub fn add_remote(&self, name: &str, fetch_url: &str) {
        self.state
            .lock()
            .remotes
            .push((name.to_owned(), fetch_url.to_owned()));
    }

    pub fn fail_ignore_checks(&self, fails: bool) {
        self.state.lock().ignore_fails = fails;
    }

    /// Makes every fingerprint wait until this is called with `false`.
    pub fn stall_fingerprints(&self, stalled: bool) {
        self.stalled.store(stalled, Ordering::SeqCst);
    }

    /// How many times the ignore rules have been asked about paths.
    pub fn ignore_checks(&self) -> usize {
        self.ignore_checks.load(Ordering::SeqCst)
    }

    /// How many versions of files have been read.
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    /// How many times several paths' attributes have been asked for at once.
    pub fn attribute_batches(&self) -> usize {
        self.attribute_batches.load(Ordering::SeqCst)
    }

    fn files_of(state: &State, source: &TreeSource) -> Result<Files> {
        Ok(match source {
            TreeSource::Empty => Files::new(),
            TreeSource::Commit(id) => state
                .trees
                .get(id)
                .cloned()
                .ok_or_else(|| refuse("Unknown commit"))?,
            TreeSource::Index => state.index.clone(),
            // The fake does not tell tracked files from untracked ones.
            TreeSource::Worktree { .. } => state.worktree.clone(),
        })
    }

    /// Commits reachable from `from`, itself included.
    fn reachable(state: &State, from: &CommitId) -> HashSet<CommitId> {
        let mut seen = HashSet::new();
        let mut pending = vec![from.clone()];
        while let Some(id) = pending.pop() {
            if seen.insert(id.clone()) {
                pending.extend(state.parents.get(&id).cloned().unwrap_or_default());
            }
        }
        seen
    }

    fn summary(state: &State, id: &CommitId) -> CommitSummary {
        CommitSummary {
            id: id.clone(),
            parents: state.parents.get(id).cloned().unwrap_or_default(),
            subject: format!(
                "Commit {}",
                state.order.get(id).copied().unwrap_or_default()
            ),
            author: signature(),
        }
    }
}

fn to_files(files: &[(&str, &str)]) -> Files {
    files
        .iter()
        .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
        .collect()
}

fn signature() -> Signature {
    Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        at: 1_700_000_000_000,
    }
}

fn blob_ref(text: &str) -> BlobRef {
    BlobRef {
        id: blob_id(text),
        mode: FileMode::Regular,
        size: Some(text.len() as u64),
    }
}

impl GitRepoIdentity for FakeRepo {
    fn root(&self) -> &Path {
        &self.root
    }

    fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    fn common_dir(&self) -> &Path {
        &self.git_dir
    }

    fn object_format(&self) -> ObjectFormat {
        ObjectFormat::Sha1
    }

    fn head(&self) -> Result<HeadState> {
        let state = self.state.lock();
        let name = state
            .checked_out
            .clone()
            .unwrap_or_else(|| "main".to_owned());
        let branch = RefName::branch(&name).unwrap();
        Ok(match state.branches.get(&name) {
            Some(commit) => HeadState::Branch {
                name: branch,
                commit: commit.clone(),
            },
            None => HeadState::Unborn { name: branch },
        })
    }

    fn default_branch(&self) -> Result<Option<RefName>> {
        Ok(self
            .state
            .lock()
            .default_branch
            .as_deref()
            .map(|name| RefName::branch(name).unwrap()))
    }

    fn remotes(&self) -> Result<Vec<Remote>> {
        Ok(self
            .state
            .lock()
            .remotes
            .iter()
            .map(|(name, fetch_url)| Remote {
                name: name.clone(),
                fetch_url: fetch_url.clone(),
            })
            .collect())
    }
}

impl GitHistoryPort for FakeRepo {
    fn refs(&self, filter: &RefFilter, limit: usize) -> Result<Vec<RefSummary>> {
        let state = self.state.lock();
        let against = filter
            .compare_with
            .as_ref()
            .map(|commit| Self::reachable(&state, commit));
        Ok(state
            .branches
            .iter()
            .filter(|(name, _)| {
                filter
                    .query
                    .as_ref()
                    .is_none_or(|query| name.to_lowercase().contains(&query.to_lowercase()))
            })
            .take(limit)
            .map(|(name, commit)| {
                let reachable = Self::reachable(&state, commit);
                RefSummary {
                    name: RefName::branch(name).unwrap(),
                    kind: RefKind::Local,
                    commit: commit.clone(),
                    subject: Self::summary(&state, commit).subject,
                    committed_at: 1_700_000_000_000,
                    ahead: against
                        .as_ref()
                        .map(|against| reachable.difference(against).count() as u32),
                    behind: against
                        .as_ref()
                        .map(|against| against.difference(&reachable).count() as u32),
                }
            })
            .collect())
    }

    fn resolve(&self, spec: &RevSpec) -> Result<CommitId> {
        let state = self.state.lock();
        let text = spec.as_str();
        let text = text.strip_prefix("refs/heads/").unwrap_or(text);
        if text == "HEAD" {
            let head = state
                .checked_out
                .as_ref()
                .and_then(|name| state.branches.get(name));
            return head
                .cloned()
                .ok_or_else(|| refuse("HEAD has no commit yet."));
        }
        if let Some(commit) = state.branches.get(text) {
            return Ok(commit.clone());
        }
        CommitId::parse(text)
            .ok()
            .filter(|id| state.trees.contains_key(id))
            .ok_or_else(|| refuse(&format!("{text} isn't a branch or revision here.")))
    }

    fn merge_base(&self, a: &CommitId, b: &CommitId) -> Result<Option<CommitId>> {
        let state = self.state.lock();
        let of_b = Self::reachable(&state, b);
        let mut pending = vec![a.clone()];
        let mut seen = HashSet::new();
        let mut best: Option<CommitId> = None;
        while let Some(id) = pending.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            if of_b.contains(&id) {
                let newer = best
                    .as_ref()
                    .is_none_or(|best| state.order[&id] > state.order[best]);
                if newer {
                    best = Some(id);
                }
                continue;
            }
            pending.extend(state.parents.get(&id).cloned().unwrap_or_default());
        }
        Ok(best)
    }

    fn commits(
        &self,
        range: &CommitRange,
        _path: Option<&RepoPath>,
        limit: usize,
    ) -> Result<Vec<CommitSummary>> {
        let state = self.state.lock();
        let excluded: HashSet<CommitId> = range
            .exclude
            .iter()
            .flat_map(|id| Self::reachable(&state, id))
            .collect();
        let mut ids: Vec<CommitId> = Self::reachable(&state, &range.head)
            .into_iter()
            .filter(|id| !excluded.contains(id))
            .collect();
        ids.sort_by_key(|id| std::cmp::Reverse(state.order[id]));
        Ok(ids
            .iter()
            .take(limit)
            .map(|id| Self::summary(&state, id))
            .collect())
    }

    fn commit(&self, id: &CommitId) -> Result<CommitDetail> {
        let state = self.state.lock();
        if !state.trees.contains_key(id) {
            return Err(refuse("Unknown commit"));
        }
        let summary = Self::summary(&state, id);
        Ok(CommitDetail {
            message: summary.subject.clone(),
            summary,
            committer: signature(),
            tree: TreeId::parse(&"0".repeat(40)).unwrap(),
        })
    }

    fn blame(&self, _at: &CommitId, _path: &RepoPath, _lines: LineSpan) -> Result<Vec<BlameSpan>> {
        Ok(Vec::new())
    }
}

impl GitDiffPort for FakeRepo {
    fn changes(
        &self,
        from: &TreeSource,
        to: &TreeSource,
        options: &ChangeOptions,
    ) -> Result<ChangeSet> {
        let state = self.state.lock();
        let old = Self::files_of(&state, from)?;
        let new = Self::files_of(&state, to)?;
        let mut records: Vec<FileChangeRecord> = Vec::new();
        let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            let (before, after) = (old.get(path), new.get(path));
            let (status, old_ref, new_ref) = match (before, after) {
                (None, Some(after)) => (ChangeStatus::Added, None, Some(blob_ref(after))),
                (Some(before), None) => (ChangeStatus::Deleted, Some(blob_ref(before)), None),
                (Some(before), Some(after)) if before != after => (
                    ChangeStatus::Modified,
                    Some(blob_ref(before)),
                    Some(blob_ref(after)),
                ),
                _ => continue,
            };
            records.push(FileChangeRecord {
                path: RepoPath::parse(path).unwrap(),
                old_path: None,
                status,
                old: old_ref,
                new: new_ref,
            });
        }
        if options.renames.is_some() {
            pair_renames(&mut records);
        }
        let mut truncated = false;
        let limit = state
            .truncate_at
            .unwrap_or(options.max_files)
            .min(options.max_files);
        if records.len() > limit {
            records.truncate(limit);
            truncated = true;
        }
        Ok(ChangeSet {
            files: records,
            truncated,
            untracked_truncated: false,
        })
    }

    fn entry_at(&self, commit: &CommitId, path: &RepoPath) -> Result<Option<BlobRef>> {
        let state = self.state.lock();
        let tree = state
            .trees
            .get(commit)
            .ok_or_else(|| refuse("Unknown commit"))?;
        // A directory is not a key of the tree, so it is nothing here, as in git.
        Ok(tree.get(path.as_str()).map(|text| blob_ref(text)))
    }

    fn index_is_empty(&self) -> Result<bool> {
        Ok(self.state.lock().index.is_empty())
    }

    fn read(&self, source: &BlobSource, limits: &ReadLimits) -> Result<FileText> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let state = self.state.lock();
        let text = match source {
            BlobSource::Blob(id) => state.blobs.get(id),
            BlobSource::IndexEntry(path) => state.index.get(path.as_str()),
            BlobSource::WorktreeFile(path) => state.worktree.get(path.as_str()),
        }
        .ok_or_else(|| AppError::NotFound("That version isn't there.".to_owned()))?;
        // The id of what was read: the blob asked for, or, for a file in the
        // index or on disk, what git would call its bytes (as `changes` does).
        let id = match source {
            BlobSource::Blob(id) => id.clone(),
            BlobSource::IndexEntry(_) | BlobSource::WorktreeFile(_) => blob_id(text),
        };
        let size = text.len() as u64;
        let binary = text.contains('\0');
        let too_large = size > limits.max_bytes;
        let line_ending = if text.contains("\r\n") {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        };
        Ok(FileText {
            id,
            text: (!binary && !too_large).then(|| text.clone()),
            binary,
            too_large,
            lossy: false,
            line_ending,
            line_count: line_count(text),
            size,
        })
    }

    fn attributes(&self, path: &RepoPath) -> Result<PathAttributes> {
        Ok(self
            .state
            .lock()
            .attributes
            .get(path.as_str())
            .copied()
            .unwrap_or(PathAttributes {
                generated: None,
                diff: true,
                lfs: false,
            }))
    }

    fn attributes_for(&self, paths: &[RepoPath]) -> Vec<Result<PathAttributes>> {
        self.attribute_batches.fetch_add(1, Ordering::SeqCst);
        paths.iter().map(|path| self.attributes(path)).collect()
    }
}

impl GitWorktreePort for FakeRepo {
    fn ignored(&self, paths: &[RepoPath]) -> Result<Vec<bool>> {
        self.ignore_checks.fetch_add(1, Ordering::SeqCst);
        let state = self.state.lock();
        if state.ignore_fails {
            return Err(refuse("The ignore rules can't be read."));
        }
        Ok(paths
            .iter()
            .map(|path| {
                let path = path.as_str();
                // What is staged is tracked, and tracked wins.
                !state.index.contains_key(path)
                    && state.ignored.iter().any(|ignored| {
                        path == ignored
                            || path
                                .strip_prefix(ignored.as_str())
                                .is_some_and(|rest| rest.starts_with('/'))
                    })
            })
            .collect())
    }

    fn fingerprint(&self, options: &FingerprintOptions) -> Result<RepoFingerprint> {
        while self.stalled.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let state = self.state.lock();
        Ok(RepoFingerprint {
            head: state
                .checked_out
                .as_ref()
                .and_then(|name| state.branches.get(name))
                .cloned(),
            refs: digest(&state.branches),
            index: options.index.then(|| digest(&state.index)),
            worktree: options.worktree.map(|_| digest(&state.worktree)),
        })
    }
}

/// A deleted file and an added one with the same text are one rename.
fn pair_renames(records: &mut Vec<FileChangeRecord>) {
    let deleted: Vec<usize> = (0..records.len())
        .filter(|&at| records[at].status == ChangeStatus::Deleted)
        .collect();
    let mut gone = Vec::new();
    for at in 0..records.len() {
        if records[at].status != ChangeStatus::Added {
            continue;
        }
        let matching = deleted.iter().copied().find(|&other| {
            !gone.contains(&other)
                && records[other].old.as_ref().map(|blob| &blob.id)
                    == records[at].new.as_ref().map(|blob| &blob.id)
        });
        if let Some(other) = matching {
            gone.push(other);
            records[at].old_path = Some(records[other].path.clone());
            records[at].old = records[other].old.clone();
            records[at].status = ChangeStatus::Renamed { similarity: 100 };
        }
    }
    let mut at = 0;
    records.retain(|_| {
        let keep = !gone.contains(&at);
        at += 1;
        keep
    });
}

/// Opens the one repository the tests have, for any folder under its root,
/// and counts how often it is asked to.
pub struct FakeOpener {
    repo: Arc<FakeRepo>,
    opens: AtomicUsize,
}

impl FakeOpener {
    pub fn opens(&self) -> usize {
        self.opens.load(Ordering::SeqCst)
    }
}

impl GitOpenerPort for FakeOpener {
    fn open(&self, path: &Path) -> Result<Arc<dyn GitRepositoryPort>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        if path.starts_with(self.repo.root()) {
            Ok(Arc::clone(&self.repo) as Arc<dyn GitRepositoryPort>)
        } else {
            Err(AppError::InvalidInput(
                "This folder isn't inside a git repository.".to_owned(),
            ))
        }
    }
}

/// A line diff by longest common subsequence: exact, and small enough to read.
pub struct LcsDiff;

impl LcsDiff {
    fn changes(old: &str, new: &str, whitespace: Whitespace) -> Vec<LineChange> {
        let key = |line: &str| match whitespace {
            Whitespace::Exact => line.to_owned(),
            Whitespace::IgnoreTrailing => line.trim_end().to_owned(),
            Whitespace::IgnoreAll => line.split_whitespace().collect(),
        };
        let old: Vec<String> = text_lines(old).map(key).collect();
        let new: Vec<String> = text_lines(new).map(key).collect();
        let (n, m) = (old.len(), new.len());
        let mut best = vec![vec![0u32; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                best[i][j] = if old[i] == new[j] {
                    best[i + 1][j + 1] + 1
                } else {
                    best[i + 1][j].max(best[i][j + 1])
                };
            }
        }
        let mut changes = Vec::new();
        let mut block: Option<(usize, usize, usize, usize)> = None;
        let mut flush = |block: &mut Option<(usize, usize, usize, usize)>| {
            if let Some((old_at, new_at, removed, added)) = block.take() {
                changes.push(LineChange {
                    old: LineSpan::new(old_at as u32 + 1, removed as u32).unwrap(),
                    new: LineSpan::new(new_at as u32 + 1, added as u32).unwrap(),
                    inline: Vec::new(),
                });
            }
        };
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && old[i] == new[j] {
                flush(&mut block);
                i += 1;
                j += 1;
            } else if j < m && (i == n || best[i][j + 1] >= best[i + 1][j]) {
                block.get_or_insert((i, j, 0, 0)).3 += 1;
                j += 1;
            } else {
                block.get_or_insert((i, j, 0, 0)).2 += 1;
                i += 1;
            }
        }
        flush(&mut block);
        changes
    }
}

impl TextDiffPort for LcsDiff {
    fn diff(&self, old: &str, new: &str, options: &DiffOptions) -> TextDiff {
        let changes = Self::changes(old, new, options.whitespace);
        let ignoring_whitespace = Self::changes(old, new, Whitespace::IgnoreAll);
        TextDiff {
            added: changes.iter().map(|change| change.new.count()).sum(),
            removed: changes.iter().map(|change| change.old.count()).sum(),
            whitespace_only: !changes.is_empty() && ignoring_whitespace.is_empty(),
            changes,
        }
    }

    fn line_map(&self, old: &str, new: &str) -> LineMap {
        let changes = Self::changes(old, new, Whitespace::Exact);
        LineMap::from_changes(&changes, line_count(old), line_count(new)).unwrap()
    }
}

/// Conversations deleted through the port, in order.
#[derive(Default)]
pub struct RecordedThreads {
    pub deleted: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl ReviewThreads for RecordedThreads {
    async fn delete_thread(&self, conversation_id: &str) -> Result<()> {
        self.deleted.lock().push(conversation_id.to_owned());
        Ok(())
    }
}

/// Records what a review announces.
#[derive(Default)]
pub struct RecordedEvents {
    seen: Mutex<Vec<lattice_core::application::contracts::git_review::ReviewChangedDto>>,
}

impl RecordedEvents {
    pub fn seen(&self) -> Vec<lattice_core::application::contracts::git_review::ReviewChangedDto> {
        self.seen.lock().clone()
    }
}

impl crate::events::ReviewEvents for RecordedEvents {
    fn changed(&self, event: &lattice_core::application::contracts::git_review::ReviewChangedDto) {
        self.seen.lock().push(event.clone());
    }
}

/// Everything a test needs: the service, the repository it reads, and the
/// database behind it.
pub struct Harness {
    pub service: Arc<GitReviewService>,
    pub repo: Arc<FakeRepo>,
    pub opener: Arc<FakeOpener>,
    pub database: Database,
    pub pool: SqlitePool,
    /// The repository's canonical root, as the commands pass it.
    pub root: String,
    _folder: tempfile::TempDir,
}

impl Harness {
    pub async fn new() -> Self {
        Self::with(None).await
    }

    /// With line stats computed within `budget` (the real one is 3 s).
    pub async fn with_stats_budget(budget: Duration) -> Self {
        Self::with(Some(budget)).await
    }

    /// A second service over the same database and repository with nothing
    /// opened yet, as the app is when it starts: the one that has seen what is
    /// stored and nothing else.
    pub fn cold_service(&self) -> GitReviewService {
        GitReviewService::new(
            self.database.clone(),
            Arc::clone(&self.opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
    }

    async fn with(budget: Option<Duration>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(folder.path()).unwrap();
        let repo = FakeRepo::new(root.clone());
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .unwrap();
        let database = Database::new(pool.clone());
        let ticks = Arc::new(AtomicI64::new(1_000));
        let opener = Arc::new(FakeOpener {
            repo: Arc::clone(&repo),
            opens: AtomicUsize::new(0),
        });
        let mut service = GitReviewService::new(
            database.clone(),
            Arc::clone(&opener) as Arc<dyn GitOpenerPort>,
            Arc::new(LcsDiff),
        )
        .with_clock(Arc::new(move || ticks.fetch_add(1, Ordering::SeqCst)));
        if let Some(budget) = budget {
            service = service.with_stats_budget(budget);
        }
        Self {
            service: Arc::new(service),
            repo,
            opener,
            database,
            pool,
            root: root.to_string_lossy().into_owned(),
            _folder: folder,
        }
    }
}

/// A review's id and its latest round's, as the domain takes them.
pub fn ids(review: &GitReviewDto) -> (ReviewId, SnapshotId) {
    (
        ReviewId::parse(&review.id).unwrap(),
        SnapshotId::parse(&review.snapshot.id).unwrap(),
    )
}

/// The review's files through no filter at all.
pub async fn all_files(harness: &Harness, review: &GitReviewDto) -> FileChangeListDto {
    let (review, snapshot) = ids(review);
    harness
        .service
        .files(&review, &snapshot, &Filter::default())
        .await
        .unwrap()
}

/// One file of a list, by path.
pub fn file<'a>(list: &'a FileChangeListDto, path: &str) -> &'a FileChangeDto {
    list.files
        .iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("{path} is not in the list"))
}

/// A comparison as the commands take it, for the tests that start from a DTO.
pub fn spec(dto: ComparisonSpecDto) -> ComparisonSpec {
    ComparisonSpec::try_from(dto).unwrap()
}
