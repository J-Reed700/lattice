//! Watching a review's repository while a window has it open (design §6.7).
//!
//! A review is pinned: nothing here changes what it shows. The watch only
//! finds out whether the repository has moved on from the latest round, so the
//! page can say so ("Head moved · Refresh"). It watches the places a round
//! depends on (`.git`'s `HEAD`, `refs`, `packed-refs` and `index`, and, when
//! the round's head is the files on disk, the worktree) through the shared
//! debounced watcher. After each burst it looks once: it works out how the
//! repository stands against the round, and announces it only when that is not
//! what it said last, so a burst that changed nothing, or a second burst with
//! the same result, tells the page nothing.
//!
//! A burst asks for a look only if some path in it can matter. Files git
//! ignores never are part of a round, so a build writing `target/` or an
//! install writing `node_modules/` asks for none: the repository's own ignore
//! rules say so (`GitRepositoryPort::ignored`), on the blocking pool, before
//! anything is looked at. When they can't be read the burst counts, since a
//! wasted look costs less than a missed change.
//!
//! Windows share one watch per review. Each `watch` counts, each `unwatch`
//! takes its count back, and the watch ends with the last.
//!
//! While a watch is live, `get` answers with what the last look found instead
//! of walking the repository again on every call.

use super::errors::review_not_found;
use super::repository::{self, ReviewRecord, SnapshotRecord};
use super::service::{blocking, GitReviewService};
use super::session::ReviewSession;
use crate::infrastructure::fs_watch::{self, Change, ChangeReceiver, FsWatcher};
use lattice_core::application::contracts::git_review::{ReviewChangedDto, StalenessDto};
use lattice_core::application::ports::git_repository::FingerprintOptions;
use lattice_core::domain::git_review::{HeadKind, RepoPath, ReviewId, SnapshotId};
use lattice_core::shared::Result;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio::task::JoinHandle;

/// How long the repository must be quiet before a burst of changes is looked
/// at: long enough that an agent's run of writes is one look, short enough
/// that the banner appears while the person is still reading.
const DEBOUNCE: Duration = Duration::from_millis(400);

/// What the watcher is called in its log lines and errors.
const WATCHER_LABEL: &str = "Review watcher";

/// The entries of a git directory a review can depend on.
const WATCHED_ENTRIES: [&str; 4] = ["HEAD", "refs", "packed-refs", "index"];

/// The round a look compared against: its id and the fingerprint it stored,
/// which changes when a refresh finds the repository moved without making a
/// new round.
type RoundKey = (SnapshotId, String);

/// What the last look found.
struct Known {
    round: Option<RoundKey>,
    /// How the repository stood against that round.
    staleness: StalenessDto,
    /// The digest of the repository's refs, to tell when a ref moved.
    refs: Option<String>,
}

impl Known {
    fn new() -> Self {
        Self {
            round: None,
            staleness: StalenessDto::FRESH,
            refs: None,
        }
    }
}

/// A live watch: the debounced watchers, the tasks that turn their changes
/// into looks, and what the last look found. Dropping it stops all of them.
struct Armed {
    tasks: Vec<JoinHandle<()>>,
    _watchers: Vec<FsWatcher>,
    /// Asks for a look, as a change under a watched path does: what tests
    /// stand in for the watchers with.
    #[cfg(test)]
    nudge: mpsc::Sender<()>,
    known: Arc<AsyncMutex<Known>>,
    /// How many looks have finished.
    looks: Arc<AtomicU32>,
}

impl Drop for Armed {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

#[derive(Default)]
struct Entry {
    /// Windows that have asked to watch the review and not yet let go.
    holders: u32,
    /// Someone is setting the watch up, so nobody else needs to.
    arming: bool,
    /// `None` while arming, or when there is nothing to watch (the folder is
    /// gone): the page still opens, it just isn't told about changes.
    armed: Option<Armed>,
}

/// The reviews being watched.
#[derive(Default)]
pub(super) struct Watches {
    live: Mutex<HashMap<ReviewId, Entry>>,
}

impl Watches {
    /// Counts one more window on the review. True when the caller is the one
    /// to set the watch up.
    fn join(&self, review: &ReviewId) -> bool {
        let mut live = self.live.lock();
        let entry = live.entry(review.clone()).or_default();
        entry.holders = entry.holders.saturating_add(1);
        let arm = entry.armed.is_none() && !entry.arming;
        entry.arming |= arm;
        arm
    }

    /// Takes the watch a caller set up, unless every window has let go of the
    /// review meanwhile or another watch got there first.
    fn arrived(&self, review: &ReviewId, armed: Option<Armed>) {
        let unused = {
            let mut live = self.live.lock();
            match live.get_mut(review) {
                Some(entry) => {
                    entry.arming = false;
                    if entry.armed.is_none() && entry.holders > 0 {
                        entry.armed = armed;
                        None
                    } else {
                        armed
                    }
                }
                None => armed,
            }
        };
        // Stopping a watch can wait on its thread: not under the lock.
        drop(unused);
    }

    /// Takes one window off the review; the watch ends with the last.
    fn leave(&self, review: &ReviewId) {
        let ended = {
            let mut live = self.live.lock();
            let last = live.get_mut(review).map(|entry| {
                entry.holders = entry.holders.saturating_sub(1);
                entry.holders == 0
            });
            if last == Some(true) {
                live.remove(review)
            } else {
                None
            }
        };
        drop(ended);
    }

    fn known(&self, review: &ReviewId) -> Option<Arc<AsyncMutex<Known>>> {
        let live = self.live.lock();
        let armed = live.get(review)?.armed.as_ref()?;
        Some(Arc::clone(&armed.known))
    }

    #[cfg(test)]
    pub(super) fn holders(&self, review: &ReviewId) -> u32 {
        self.live
            .lock()
            .get(review)
            .map_or(0, |entry| entry.holders)
    }

    /// Asks for a look as a change in the repository would. False when the
    /// review has no live watch.
    #[cfg(test)]
    pub(super) fn nudge(&self, review: &ReviewId) -> bool {
        let live = self.live.lock();
        live.get(review)
            .and_then(|entry| entry.armed.as_ref())
            .is_some_and(|armed| {
                let _ = armed.nudge.try_send(());
                true
            })
    }

    /// How many looks the review's watch has finished.
    #[cfg(test)]
    pub(super) fn looks(&self, review: &ReviewId) -> Option<u32> {
        let live = self.live.lock();
        let armed = live.get(review)?.armed.as_ref()?;
        Some(armed.looks.load(Ordering::SeqCst))
    }
}

/// What a changed path is to a review.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reach {
    /// Nothing a review shows can change with it: outside what is watched, or
    /// an entry of a git directory no round depends on.
    Nothing,
    /// It can change what a review shows, whatever else is true of it: an
    /// entry of a git directory a round depends on, or a path that can't be
    /// told in the repository's terms (so can't be judged either).
    Matters,
    /// A file or folder of the worktree. It matters unless git ignores it,
    /// which only the repository can say.
    Check(RepoPath),
}

/// Which changes under the watched places can change what a review shows.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Relevance {
    /// The repository's git directory, and the common one of a linked
    /// worktree.
    git_dirs: Vec<PathBuf>,
    /// The worktree, when the round's head is the files on disk.
    worktree: Option<PathBuf>,
}

impl Relevance {
    pub(super) fn for_review(root: &Path, head: HeadKind) -> Self {
        Self {
            git_dirs: git_dirs(root),
            worktree: (head == HeadKind::Worktree).then(|| root.to_path_buf()),
        }
    }

    /// What to ask the watcher to watch: the worktree (which holds a `.git`
    /// directory inside it) and any git directory outside it.
    pub(super) fn watch_paths(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self.worktree.iter().cloned().collect();
        for dir in &self.git_dirs {
            let inside = self
                .worktree
                .as_ref()
                .is_some_and(|worktree| dir.starts_with(worktree));
            if !inside {
                paths.push(dir.clone());
            }
        }
        paths
    }

    /// What a change at `path` is to the review. Inside a git directory only
    /// the entries a round depends on count: objects, logs and lock files are
    /// written by every commit and say nothing new. A path in the worktree is
    /// named as the repository names it, to be asked about; one outside the
    /// worktree is dropped here.
    pub(super) fn reach(&self, path: &Path) -> Reach {
        for dir in &self.git_dirs {
            if let Ok(inside) = path.strip_prefix(dir) {
                let matters = inside
                    .components()
                    .next()
                    .and_then(|first| first.as_os_str().to_str())
                    .is_some_and(|first| WATCHED_ENTRIES.contains(&first));
                return if matters {
                    Reach::Matters
                } else {
                    Reach::Nothing
                };
            }
        }
        let Some(worktree) = &self.worktree else {
            return Reach::Nothing;
        };
        let Ok(inside) = path.strip_prefix(worktree) else {
            return Reach::Nothing;
        };
        let mut names = Vec::new();
        for component in inside.components() {
            match component.as_os_str().to_str() {
                Some(name) => names.push(name),
                None => return Reach::Matters,
            }
        }
        // The worktree's own folder changes with whatever changes in it,
        // which arrives as a path of its own.
        if names.is_empty() {
            return Reach::Nothing;
        }
        RepoPath::parse(&names.join("/")).map_or(Reach::Matters, Reach::Check)
    }
}

/// The git directories of the repository whose worktree is `root`: its `.git`
/// directory, or, for a linked worktree or a submodule where `.git` is a file
/// pointing elsewhere, the directory it names and the common directory that
/// holds the refs. Empty when `root` has neither.
pub(super) fn git_dirs(root: &Path) -> Vec<PathBuf> {
    let dot_git = root.join(".git");
    // repository-barrier-allow: the repository's own directory is the resource being watched, not state the feature decides on
    if dot_git.is_dir() {
        return std::fs::canonicalize(&dot_git).into_iter().collect();
    }
    let Ok(pointer) = std::fs::read_to_string(&dot_git) else {
        return Vec::new();
    };
    let Some(target) = pointer
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
    else {
        return Vec::new();
    };
    // `join` takes an absolute target as it is.
    let Ok(gitdir) = std::fs::canonicalize(root.join(target)) else {
        return Vec::new();
    };
    let mut dirs = vec![gitdir.clone()];
    if let Ok(common) = std::fs::read_to_string(gitdir.join("commondir")) {
        if let Ok(common) = std::fs::canonicalize(gitdir.join(common.trim())) {
            if common != gitdir {
                dirs.push(common);
            }
        }
    }
    dirs
}

/// What one look concluded about the watch.
enum Looked {
    Seen,
    /// The review is gone, so there is nothing left to watch.
    Gone,
}

impl GitReviewService {
    /// Starts watching the review's repository for changes, or joins the
    /// watch another window made: a change to what the review is compared with
    /// is then announced as `git-review://changed` (once per change; see the
    /// module). Watching a review whose folder is gone does nothing and does
    /// not fail.
    pub async fn watch(self: &Arc<Self>, review: &ReviewId) -> Result<()> {
        let (record, snapshot) = repository::review_with_latest(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        if !self.watches.join(review) {
            return Ok(());
        }
        let armed = self.arm(review, &record, snapshot.head_kind).await;
        let first = armed
            .as_ref()
            .map(|armed| (Arc::clone(&armed.known), Arc::clone(&armed.looks)));
        self.watches.arrived(review, armed);
        // The first look, once the watch is in place: a change made since the
        // page last asked is not lost, and the page learns of it now.
        if let Some((known, looks)) = first {
            if let Err(error) = self.counted_look(review, &known, &looks).await {
                tracing::debug!(%error, "A review's first look failed");
            }
        }
        Ok(())
    }

    /// Lets go of a watch. The repository stops being watched when no window
    /// holds it.
    pub fn unwatch(&self, review: &ReviewId) {
        self.watches.leave(review);
    }

    /// The staleness `get` reports: the last look's, while the review is being
    /// watched and the look was of this round, else a walk of the repository.
    pub(super) async fn latest_staleness(
        &self,
        review: &ReviewRecord,
        snapshot: &SnapshotRecord,
    ) -> Result<StalenessDto> {
        let Some(known) = self.watches.known(&review.id) else {
            return self.staleness(review, snapshot).await;
        };
        // Held across the walk, as a look holds it, so the two never disagree.
        let mut known = known.lock().await;
        let round = round_key(snapshot);
        if known.round.as_ref() == Some(&round) {
            return Ok(known.staleness);
        }
        let staleness = self.staleness(review, snapshot).await?;
        known.round = Some(round);
        known.staleness = staleness;
        Ok(staleness)
    }

    /// Opens the watchers for the review's repository and the tasks that look
    /// when they report a change. `None` when there is nothing to watch.
    async fn arm(
        self: &Arc<Self>,
        review: &ReviewId,
        record: &ReviewRecord,
        head: HeadKind,
    ) -> Option<Armed> {
        let session = match self.session_for(record).await {
            Ok(session) => session,
            Err(error) => {
                tracing::debug!(%error, "A review's repository can't be watched");
                return None;
            }
        };
        let root = session.root().to_path_buf();
        let (relevance, watchers, receivers) = blocking(move || {
            let relevance = Relevance::for_review(&root, head);
            let mut watchers = Vec::new();
            let mut receivers = Vec::new();
            for path in relevance.watch_paths() {
                match fs_watch::watch(&path, DEBOUNCE, WATCHER_LABEL) {
                    Ok((watcher, changes)) => {
                        watchers.push(watcher);
                        receivers.push(changes);
                    }
                    Err(error) => {
                        tracing::debug!(%error, path = %path.display(), "A review's repository can't be watched here");
                    }
                }
            }
            Ok((relevance, watchers, receivers))
        })
        .await
        .ok()?;
        if receivers.is_empty() {
            return None;
        }
        let relevance = Arc::new(relevance);
        let (nudge, bursts) = mpsc::channel(1);
        let known = Arc::new(AsyncMutex::new(Known::new()));
        let looks = Arc::new(AtomicU32::new(0));
        let mut tasks = Vec::new();
        for changes in receivers {
            // raw-spawn: ends with its watch, which aborts it when the last window lets go
            tasks.push(tokio::spawn(forward(
                changes,
                Arc::clone(&relevance),
                Arc::clone(&session),
                nudge.clone(),
            )));
        }
        // raw-spawn: ends with its watch, which aborts it when the last window lets go
        tasks.push(tokio::spawn(run(
            Arc::downgrade(self),
            review.clone(),
            bursts,
            Arc::clone(&known),
            Arc::clone(&looks),
        )));
        Some(Armed {
            tasks,
            _watchers: watchers,
            #[cfg(test)]
            nudge,
            known,
            looks,
        })
    }

    /// A look, counted whether it succeeded or not.
    async fn counted_look(
        &self,
        review: &ReviewId,
        known: &AsyncMutex<Known>,
        looks: &AtomicU32,
    ) -> Result<Looked> {
        let looked = self.look(review, known).await;
        looks.fetch_add(1, Ordering::SeqCst);
        looked
    }

    /// Works out how the repository stands against the review's latest round,
    /// and announces it when that is not what the last look found.
    ///
    /// The first look of a round compares with "nothing has moved": a round
    /// that was just made (or just refreshed) starts fresh, so the first thing
    /// found after it is news.
    async fn look(&self, review: &ReviewId, known: &AsyncMutex<Known>) -> Result<Looked> {
        let mut known = known.lock().await;
        let Some((record, snapshot)) =
            repository::review_with_latest(&self.database, review).await?
        else {
            return Ok(Looked::Gone);
        };
        let staleness = self.staleness(&record, &snapshot).await?;
        let refs = self.refs_digest(&record).await;
        let round = round_key(&snapshot);
        let before = if known.round.as_ref() == Some(&round) {
            known.staleness
        } else {
            StalenessDto::FRESH
        };
        let refs_changed = matches!((&known.refs, &refs), (Some(was), Some(now)) if was != now);
        known.round = Some(round);
        known.staleness = staleness;
        if refs.is_some() {
            known.refs = refs;
        }
        if staleness != before || refs_changed {
            self.events().changed(&ReviewChangedDto {
                review_id: review.as_str().to_owned(),
                head_moved: staleness.head_moved,
                files_changed: staleness.files_changed,
                refs_changed,
                discussions_changed: false,
                forge_changed: false,
            });
        }
        Ok(Looked::Seen)
    }

    /// A digest of the repository's refs; `None` when they can't be read now.
    async fn refs_digest(&self, record: &ReviewRecord) -> Option<String> {
        let session = self.session_for(record).await.ok()?;
        blocking(move || {
            session
                .repository()
                .fingerprint(&FingerprintOptions {
                    index: false,
                    worktree: None,
                })
                .map(|fingerprint| fingerprint.refs)
        })
        .await
        .ok()
    }
}

fn round_key(snapshot: &SnapshotRecord) -> RoundKey {
    (snapshot.id.clone(), snapshot.fingerprint.clone())
}

/// Turns what one watcher reports into requests for a look: the bursts in
/// which some change can matter.
async fn forward(
    mut changes: ChangeReceiver,
    relevance: Arc<Relevance>,
    session: Arc<ReviewSession>,
    nudge: mpsc::Sender<()>,
) {
    while let Some(change) = changes.recv().await {
        if burst_matters(change, &relevance, &session).await {
            // A request already waiting covers this one.
            let _ = nudge.try_send(());
        }
    }
}

/// Whether a burst of changes can change what the review shows. A rescan
/// cannot be ruled out. Otherwise the burst matters if a path in it is an
/// entry a round depends on, or a worktree path git does not ignore; the
/// worktree paths are put to the repository in one question, on the blocking
/// pool and without any lock a look holds. If the repository can't answer, the
/// burst counts.
pub(super) async fn burst_matters(
    change: Change,
    relevance: &Relevance,
    session: &Arc<ReviewSession>,
) -> bool {
    let paths = match change {
        Change::Rescan => return true,
        Change::Paths(paths) => paths,
    };
    let mut candidates = Vec::new();
    for path in &paths {
        match relevance.reach(path) {
            Reach::Nothing => {}
            Reach::Matters => return true,
            Reach::Check(path) => candidates.push(path),
        }
    }
    if candidates.is_empty() {
        return false;
    }
    // Paths in order share the folders of their ignore files.
    candidates.sort();
    candidates.dedup();
    let asked = candidates.len();
    let session = Arc::clone(session);
    match blocking(move || session.repository().ignored(&candidates)).await {
        Ok(ignored) => ignored.len() != asked || ignored.contains(&false),
        Err(error) => {
            tracing::debug!(%error, "A review's ignore rules can't be read, so a burst counts");
            true
        }
    }
}

/// Looks each time a change is reported, until the review is gone, the
/// service is, or the watch is dropped.
async fn run(
    service: Weak<GitReviewService>,
    review: ReviewId,
    mut requests: mpsc::Receiver<()>,
    known: Arc<AsyncMutex<Known>>,
    looks: Arc<AtomicU32>,
) {
    while requests.recv().await.is_some() {
        // One look covers every request that arrived while the last one ran.
        while requests.try_recv().is_ok() {}
        let Some(service) = service.upgrade() else {
            break;
        };
        match service.counted_look(&review, &known, &looks).await {
            Ok(Looked::Seen) => {}
            Ok(Looked::Gone) => break,
            Err(error) => tracing::debug!(%error, "A review's look failed"),
        }
    }
}
