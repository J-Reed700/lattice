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
//! takes its count back, and the watch ends with the last, or with the review
//! (`end_watch`). One caller at a time sets a watch up, and each setup is
//! numbered ([`Arming`]): a setup whose watch was let go meanwhile, or that a
//! newer one replaced, finds so when it arrives and takes nothing. A new
//! comparison can put the head elsewhere (commits to the files on disk), and
//! what is watched depends on it, so the watch is set up again for it.
//!
//! While a watch is live, `get` answers with what the last look found instead
//! of walking the repository again on every call, and never waits for a look
//! that is walking it.

mod state;

pub(super) use state::{Armed, Looks, Watches};

use super::errors::review_not_found;
use super::repository::{self, ReviewRecord, SnapshotRecord};
use super::service::{blocking, GitReviewService};
use super::session::ReviewSession;
use crate::infrastructure::fs_watch::{self, Change, ChangeReceiver};
use lattice_core::application::contracts::git_review::{ReviewChangedDto, StalenessDto};
use lattice_core::application::ports::git_repository::{FingerprintOptions, GitRepoIdentity};
use lattice_core::domain::git_review::{HeadKind, RepoPath, ReviewId, SnapshotId};
use lattice_core::shared::Result;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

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
    /// What matters to a review whose round has a head of kind `head`, in the
    /// repository `git` opened: the directories git itself resolved for it,
    /// not any a file in the worktree names.
    pub(super) fn for_review(git: &dyn GitRepoIdentity, head: HeadKind) -> Self {
        Self::of(git.git_dir(), git.common_dir(), git.root(), head)
    }

    /// The same from the places themselves: the git directory, the common one
    /// (the same directory unless this is a linked worktree) and the worktree.
    pub(super) fn of(git_dir: &Path, common_dir: &Path, worktree: &Path, head: HeadKind) -> Self {
        let mut git_dirs = vec![git_dir.to_path_buf()];
        if common_dir != git_dir {
            git_dirs.push(common_dir.to_path_buf());
        }
        Self {
            git_dirs,
            worktree: (head == HeadKind::Worktree).then(|| worktree.to_path_buf()),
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
        if !record.comparison.is_git() {
            return Ok(());
        }
        let Some(arming) = self.watches.join(review) else {
            return Ok(());
        };
        let armed = self.arm(review, &record, snapshot.head_kind).await;
        // The first look, once the watch is in place: a change made since the
        // page last asked is not lost, and the page learns of it now. A watch
        // that was let go, or replaced, while it was being set up is not
        // looked at.
        if let Some(looks) = arming.finish(armed) {
            if let Err(error) = self.counted_look(review, &looks).await {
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

    /// Ends the review's watch for every window: the review was deleted.
    pub(super) fn end_watch(&self, review: &ReviewId) {
        self.watches.end(review);
    }

    /// Sets the review's watch up again for the round it has now, when that
    /// round's head is another kind than the watch was made for: a new
    /// comparison can compare the files on disk where it compared commits, and
    /// only a watch of the worktree hears them change. Nothing is done for a
    /// review nobody watches. The new round is fresh, so there is no first
    /// look.
    pub(super) async fn rewatch(self: &Arc<Self>, review: &ReviewId) {
        let Ok(Some((record, snapshot))) =
            repository::review_with_latest(&self.database, review).await
        else {
            return;
        };
        let Some(arming) = self.watches.renew(review, snapshot.head_kind) else {
            return;
        };
        let armed = self.arm(review, &record, snapshot.head_kind).await;
        arming.finish(armed);
    }

    /// The staleness `get` reports: the last look's, while the review is being
    /// watched and the look was of this round, else a walk of the repository.
    pub(super) async fn latest_staleness(
        &self,
        review: &ReviewRecord,
        snapshot: &SnapshotRecord,
    ) -> Result<StalenessDto> {
        let Some(looks) = self.watches.looks_of(&review.id) else {
            return self.staleness(review, snapshot).await;
        };
        let round = round_key(snapshot);
        {
            let known = looks.known.lock().await;
            if known.round.as_ref() == Some(&round) {
                return Ok(known.staleness);
            }
        }
        // Walked without `known` held: a look must not wait for this walk to
        // record what it found, nor another `get` to read it.
        let staleness = self.staleness(review, snapshot).await?;
        let mut known = looks.known.lock().await;
        // A look that finished meanwhile has the later word on this round.
        if known.round.as_ref() == Some(&round) {
            return Ok(known.staleness);
        }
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
        if !record.comparison.is_git() {
            return None;
        }
        record.root.as_deref()?;
        let session = match self.session_for(record).await {
            Ok(session) => session,
            Err(error) => {
                tracing::debug!(%error, "A review's repository can't be watched");
                return None;
            }
        };
        let (relevance, watchers, receivers) = {
            let session = Arc::clone(&session);
            blocking(move || {
                // A change request reviewed without a clone has no folder, so
                // nothing on disk to watch; its host's changes come by sync.
                let relevance = Relevance::for_review(session.git()?, head);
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
            .ok()?
        };
        if receivers.is_empty() {
            return None;
        }
        let relevance = Arc::new(relevance);
        let (nudge, bursts) = mpsc::channel(1);
        let looks = Arc::new(Looks::new());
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
            Arc::clone(&looks),
        )));
        Some(Armed {
            head,
            tasks,
            _watchers: watchers,
            #[cfg(test)]
            nudge,
            looks,
        })
    }

    /// A look, counted whether it succeeded or not.
    async fn counted_look(&self, review: &ReviewId, looks: &Looks) -> Result<Looked> {
        let looked = self.look(review, looks).await;
        looks.done.fetch_add(1, Ordering::SeqCst);
        looked
    }

    /// Works out how the repository stands against the review's latest round,
    /// and announces it when that is not what the last look found.
    ///
    /// The first look of a round compares with "nothing has moved": a round
    /// that was just made (or just refreshed) starts fresh, so the first thing
    /// found after it is news.
    ///
    /// The repository is walked with no lock on what is known held: `get`
    /// reads it, and must not wait behind the walk. Looks themselves go one at
    /// a time, so what each finds is compared with what the one before found.
    async fn look(&self, review: &ReviewId, looks: &Looks) -> Result<Looked> {
        let _turn = looks.one_at_a_time.lock().await;
        let Some((record, snapshot)) =
            repository::review_with_latest(&self.database, review).await?
        else {
            return Ok(Looked::Gone);
        };
        let staleness = self.staleness(&record, &snapshot).await?;
        let refs = self.refs_digest(&record).await;
        let round = round_key(&snapshot);
        let mut known = looks.known.lock().await;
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
        if !record.comparison.is_git() {
            return None;
        }
        let session = self.session_for(record).await.ok()?;
        session.root()?;
        blocking(move || {
            session
                .git()?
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
/// which some change can matter. Ends when nothing is listening for the
/// requests any more (the review is gone), since nothing it forwards would be
/// heard.
async fn forward(
    mut changes: ChangeReceiver,
    relevance: Arc<Relevance>,
    session: Arc<ReviewSession>,
    nudge: mpsc::Sender<()>,
) {
    while let Some(change) = changes.recv().await {
        if burst_matters(change, &relevance, &session).await {
            match nudge.try_send(()) {
                // A request already waiting covers this one.
                Ok(()) | Err(TrySendError::Full(())) => {}
                Err(TrySendError::Closed(())) => break,
            }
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
    match blocking(move || session.git()?.ignored(&candidates)).await {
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
    looks: Arc<Looks>,
) {
    while requests.recv().await.is_some() {
        // One look covers every request that arrived while the last one ran.
        while requests.try_recv().is_ok() {}
        let Some(service) = service.upgrade() else {
            break;
        };
        match service.counted_look(&review, &looks).await {
            Ok(Looked::Seen) => {}
            Ok(Looked::Gone) => {
                service.end_watch(&review);
                break;
            }
            Err(error) => tracing::debug!(%error, "A review's look failed"),
        }
    }
}
