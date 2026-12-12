//! Watching a review's repository: what is announced and when, that windows
//! share a watch, what `get` answers while one is live, and which changes
//! under the watched places can matter (a path git ignores never does).

use super::support::{ids, Harness, RecordedThreads};
use crate::features::git_review::events::ReviewEvents;
use crate::features::git_review::session::ReviewSession;
use crate::features::git_review::watcher::{burst_matters, Reach, Relevance, Watches};
use crate::infrastructure::fs_watch::Change;
use lattice_core::application::contracts::git_review::ReviewChangedDto;
use lattice_core::domain::git_review::{
    CommitId, ComparisonSpec, HeadKind, RepoPath, RevSpec, ReviewId,
};
use lattice_core::shared::AppError;
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Records what a review announces.
#[derive(Default)]
pub(super) struct RecordedEvents {
    seen: Mutex<Vec<ReviewChangedDto>>,
}

impl RecordedEvents {
    pub(super) fn seen(&self) -> Vec<ReviewChangedDto> {
        self.seen.lock().clone()
    }
}

impl ReviewEvents for RecordedEvents {
    fn changed(&self, event: &ReviewChangedDto) {
        self.seen.lock().push(event.clone());
    }
}

const WAIT: Duration = Duration::from_secs(30);

/// Polls until `done`, or fails the test after [`WAIT`].
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < WAIT, "gave up waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

struct Watching {
    h: Harness,
    id: ReviewId,
    c1: CommitId,
    events: Arc<RecordedEvents>,
}

impl Watching {
    /// A review of uncommitted changes (a.rs edited on disk), with a way to
    /// hear what it announces, and no watch yet.
    async fn new() -> Self {
        let h = Harness::new().await;
        let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
        h.repo.set_branch("main", &c1);
        h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
        let review = h
            .service
            .create(
                &h.root,
                ComparisonSpec::Uncommitted { untracked: true },
                None,
            )
            .await
            .unwrap();
        let (id, _) = ids(&review);
        let events = Arc::new(RecordedEvents::default());
        h.service.set_events(events.clone());
        Self { h, id, c1, events }
    }

    async fn watch(&self) {
        self.h.service.watch(&self.id).await.unwrap();
    }

    fn looks(&self) -> u32 {
        self.h.service.watches.looks(&self.id).unwrap_or(0)
    }

    /// Reports a change as the watcher would, and waits for the look it asks
    /// for to finish.
    async fn look_again(&self) {
        let before = self.looks();
        assert!(self.h.service.watches.nudge(&self.id), "no live watch");
        until("a look", || self.looks() > before).await;
    }

    fn announced(&self) -> Vec<ReviewChangedDto> {
        self.events.seen()
    }

    fn event(&self, head_moved: bool, files_changed: bool, refs_changed: bool) -> ReviewChangedDto {
        ReviewChangedDto {
            review_id: self.id.as_str().to_owned(),
            head_moved,
            files_changed,
            refs_changed,
            discussions_changed: false,
            forge_changed: false,
        }
    }
}

#[tokio::test]
async fn a_review_that_has_not_moved_announces_nothing_when_it_is_watched() {
    let w = Watching::new().await;

    w.watch().await;

    assert!(w.looks() >= 1, "it looks as the watch starts");
    assert_eq!(w.announced(), Vec::<ReviewChangedDto>::new());
    assert!(!w.h.service.get(&w.id).await.unwrap().staleness.stale);
}

#[tokio::test]
async fn a_change_made_before_the_watch_started_is_announced_by_its_first_look() {
    let w = Watching::new().await;
    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);

    w.watch().await;

    assert_eq!(w.announced(), vec![w.event(false, true, false)]);
}

#[tokio::test]
async fn an_edit_is_announced_once_and_the_same_result_is_not_announced_again() {
    let w = Watching::new().await;
    w.watch().await;

    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    w.look_again().await;
    assert_eq!(w.announced(), vec![w.event(false, true, false)]);

    // A burst that changes nothing.
    w.look_again().await;
    assert_eq!(w.announced().len(), 1);

    // Another edit: the review is still just as far from its round.
    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n4\n")]);
    w.look_again().await;
    assert_eq!(w.announced().len(), 1);
}

#[tokio::test]
async fn undoing_the_edit_says_the_repository_matches_the_round_again() {
    let w = Watching::new().await;
    w.watch().await;
    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    w.look_again().await;

    w.h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    w.look_again().await;

    assert_eq!(
        w.announced(),
        vec![w.event(false, true, false), w.event(false, false, false)]
    );
}

#[tokio::test]
async fn a_new_commit_is_a_head_move_and_its_refs_moved_too() {
    let w = Watching::new().await;
    w.watch().await;

    let c2 = w.h.repo.add_commit(Some(&w.c1), &[("a.rs", "1\n2\n")]);
    w.h.repo.set_branch("main", &c2);
    w.look_again().await;

    assert_eq!(w.announced(), vec![w.event(true, true, true)]);
    let read = w.h.service.get(&w.id).await.unwrap();
    assert!(read.staleness.head_moved);
    assert_eq!(read.staleness.new_commits, Some(1));
}

#[tokio::test]
async fn a_ref_that_moves_without_touching_the_review_is_announced_as_refs() {
    let w = Watching::new().await;
    w.watch().await;

    w.h.repo.set_branch("other", &w.c1);
    w.look_again().await;
    assert_eq!(w.announced(), vec![w.event(false, false, true)]);

    w.look_again().await;
    assert_eq!(w.announced().len(), 1, "the same refs again are not news");
}

#[tokio::test]
async fn a_round_made_after_a_change_starts_fresh_and_the_next_change_is_announced() {
    let w = Watching::new().await;
    w.watch().await;
    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    w.look_again().await;
    assert_eq!(w.announced().len(), 1);

    let refreshed = w.h.service.refresh(&w.id).await.unwrap();
    assert_eq!(refreshed.review.latest_sequence, 2);
    w.look_again().await;
    assert_eq!(
        w.announced().len(),
        1,
        "the new round matches the repository"
    );

    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n4\n")]);
    w.look_again().await;
    assert_eq!(
        w.announced(),
        vec![w.event(false, true, false), w.event(false, true, false)],
        "stale again, as the first change was"
    );
}

#[tokio::test]
async fn while_a_watch_is_live_get_answers_with_what_its_last_look_found() {
    let w = Watching::new().await;
    w.watch().await;

    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    assert!(
        !w.h.service.get(&w.id).await.unwrap().staleness.stale,
        "no look has happened since the edit, and get does not walk the repository"
    );

    w.look_again().await;
    assert!(w.h.service.get(&w.id).await.unwrap().staleness.stale);

    w.h.service.unwatch(&w.id);
    w.h.repo.set_worktree(&[("a.rs", "1\n2\n")]);
    assert!(
        !w.h.service.get(&w.id).await.unwrap().staleness.stale,
        "without a watch it walks the repository every time"
    );
}

#[tokio::test]
async fn windows_share_one_watch_and_it_ends_with_the_last_of_them() {
    let w = Watching::new().await;

    w.watch().await;
    let looked = w.looks();
    assert!(looked >= 1);
    w.watch().await;
    assert_eq!(w.h.service.watches.holders(&w.id), 2);
    assert_eq!(
        w.looks(),
        looked,
        "the second window joined the watch the first made, and did not look again"
    );

    w.h.service.unwatch(&w.id);
    assert_eq!(w.h.service.watches.holders(&w.id), 1);
    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    w.look_again().await;
    assert_eq!(w.announced().len(), 1, "the other window still hears");

    w.h.service.unwatch(&w.id);
    assert_eq!(w.h.service.watches.holders(&w.id), 0);
    assert!(!w.h.service.watches.nudge(&w.id), "nothing is watching now");
    w.h.service.unwatch(&w.id);
    assert_eq!(
        w.h.service.watches.holders(&w.id),
        0,
        "letting go twice is harmless"
    );
}

#[tokio::test]
async fn watching_a_review_whose_folder_is_gone_does_nothing_and_does_not_fail() {
    let w = Watching::new().await;
    std::fs::remove_dir_all(&w.h.root).unwrap();

    w.watch().await;

    assert_eq!(w.h.service.watches.holders(&w.id), 1);
    assert!(
        !w.h.service.watches.nudge(&w.id),
        "there is nothing to watch"
    );
    assert_eq!(w.announced(), Vec::<ReviewChangedDto>::new());
    assert!(
        w.h.service.get(&w.id).await.is_ok(),
        "the review still opens"
    );
    w.h.service.unwatch(&w.id);
    assert_eq!(w.h.service.watches.holders(&w.id), 0);
}

#[tokio::test]
async fn watching_a_review_that_does_not_exist_is_refused() {
    let w = Watching::new().await;

    let refused =
        w.h.service
            .watch(&ReviewId::parse("no-such-review").unwrap())
            .await;

    assert!(matches!(refused, Err(AppError::NotFound(_))), "{refused:?}");
}

#[tokio::test]
async fn a_new_comparison_of_the_files_on_disk_sets_the_watch_up_again_for_them() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "1\n")]);
    let c2 = h.repo.add_commit(Some(&c1), &[("a.rs", "1\n2\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_branch("feat", &c2);
    h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    std::fs::create_dir_all(Path::new(&h.root).join(".git")).unwrap();
    let branch = ComparisonSpec::Branch {
        head: RevSpec::parse("feat").unwrap(),
        base: None,
    };
    let review = h.service.create(&h.root, branch, None).await.unwrap();
    let (id, _) = ids(&review);
    h.service.watch(&id).await.unwrap();
    assert_eq!(h.service.watches.head_of(&id), Some(HeadKind::Commit));

    h.service
        .set_comparison(&id, ComparisonSpec::Uncommitted { untracked: true })
        .await
        .unwrap();

    assert_eq!(
        h.service.watches.head_of(&id),
        Some(HeadKind::Worktree),
        "the files on disk are what the round reads now, so they are what is watched"
    );
    assert_eq!(
        h.service.watches.holders(&id),
        1,
        "the window still holds it"
    );
    assert!(!h.service.watches.arming(&id));
}

#[tokio::test]
async fn a_new_comparison_with_the_same_kind_of_head_keeps_the_watch_it_has() {
    let w = Watching::new().await;
    w.watch().await;
    let looked = w.looks();
    assert!(looked >= 1);

    w.h.service
        .set_comparison(&w.id, ComparisonSpec::Uncommitted { untracked: false })
        .await
        .unwrap();

    assert_eq!(w.h.service.watches.head_of(&w.id), Some(HeadKind::Worktree));
    assert!(
        w.looks() >= looked,
        "the watch was not made again, which would start its looks over"
    );
}

#[tokio::test]
async fn deleting_a_review_ends_its_watch_for_every_window() {
    let w = Watching::new().await;
    w.watch().await;
    w.watch().await;
    assert_eq!(w.h.service.watches.holders(&w.id), 2);

    w.h.service
        .delete(&RecordedThreads::default(), &w.id, false)
        .await
        .unwrap();

    assert!(
        !w.h.service.watches.nudge(&w.id),
        "nothing watches a review that is gone"
    );
    w.h.service.unwatch(&w.id);
    w.h.service.unwatch(&w.id);
    assert_eq!(w.h.service.watches.holders(&w.id), 0);
}

#[tokio::test]
async fn get_does_not_wait_for_a_look_that_is_still_walking_the_repository() {
    let w = Watching::new().await;
    w.watch().await;
    let looked = w.looks();
    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    w.h.repo.stall_fingerprints(true);

    assert!(w.h.service.watches.nudge(&w.id));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(w.looks(), looked, "the look is stuck in its walk");
    let read = tokio::time::timeout(Duration::from_secs(5), w.h.service.get(&w.id))
        .await
        .expect("get waited for the look")
        .unwrap();
    assert!(
        !read.staleness.stale,
        "it answers with what the last look found"
    );

    w.h.repo.stall_fingerprints(false);
    until("the look to finish", || w.looks() > looked).await;
    assert_eq!(w.announced(), vec![w.event(false, true, false)]);
}

#[test]
fn a_setup_that_is_given_up_gives_the_right_back_and_one_overtaken_takes_nothing() {
    let watches = Watches::default();
    let review = ReviewId::parse("r1").unwrap();

    let first = watches
        .join(&review)
        .expect("the first window sets the watch up");
    assert!(watches.join(&review).is_none(), "the next one waits for it");
    assert!(watches.arming(&review));
    drop(first);
    assert!(
        !watches.arming(&review),
        "a setup nobody finishes does not hold the review for ever"
    );
    let second = watches
        .join(&review)
        .expect("so the next window sets it up");

    // Every window lets go and one comes back: the setup that is still under
    // way is of a watch that has ended.
    for _ in 0..3 {
        watches.leave(&review);
    }
    assert_eq!(watches.holders(&review), 0);
    let newer = watches.join(&review).expect("a new watch is set up");
    assert!(second.finish(None).is_none());
    assert!(
        watches.arming(&review),
        "the old setup's arrival did not clear the newer one's claim"
    );
    assert!(newer.finish(None).is_none());
    assert!(!watches.arming(&review));
}

#[tokio::test]
async fn a_file_written_under_the_worktree_is_heard_and_a_burst_that_changes_nothing_is_not() {
    let w = Watching::new().await;
    w.watch().await;
    let root = PathBuf::from(&w.h.root);

    // The disk changes, and the repository says nothing is different.
    std::fs::write(root.join("quiet.txt"), "x").unwrap();
    until("the watcher to look", || w.looks() >= 2).await;
    assert_eq!(w.announced(), Vec::<ReviewChangedDto>::new());

    // The disk changes, and the repository says a.rs is.
    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    std::fs::write(root.join("loud.txt"), "x").unwrap();
    until("the change to be announced", || !w.announced().is_empty()).await;
    assert_eq!(w.announced(), vec![w.event(false, true, false)]);
}

/// A repository directory in a temporary folder, as a worktree's root.
fn repository_folder() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir(root.join(".git")).unwrap();
    (dir, root)
}

/// What matters to a review of the repository whose worktree is `root` and
/// whose git directory is its `.git`.
fn relevance_of(root: &Path, head: HeadKind) -> Relevance {
    let git_dir = root.join(".git");
    Relevance::of(&git_dir, &git_dir, root, head)
}

#[test]
fn only_the_entries_a_round_depends_on_matter_inside_a_git_directory() {
    let (_dir, root) = repository_folder();
    for head in [HeadKind::Commit, HeadKind::Index, HeadKind::Worktree] {
        let relevance = relevance_of(&root, head);
        for matters in [
            ".git/HEAD",
            ".git/refs/heads/main",
            ".git/refs/remotes/origin/feat/x",
            ".git/packed-refs",
            ".git/index",
        ] {
            assert_eq!(
                relevance.reach(&root.join(matters)),
                Reach::Matters,
                "{matters} ({head:?})"
            );
        }
        for quiet in [
            ".git/objects/ab/cdef",
            ".git/logs/HEAD",
            ".git/index.lock",
            ".git/config",
            ".git/ORIG_HEAD",
            ".git/worktrees/w/HEAD",
        ] {
            assert_eq!(
                relevance.reach(&root.join(quiet)),
                Reach::Nothing,
                "{quiet} ({head:?})"
            );
        }
    }
}

#[test]
fn a_worktree_path_is_named_as_the_repository_names_it_and_only_when_the_round_reads_the_disk() {
    let (_dir, root) = repository_folder();
    let source = root.join("src/a.rs");
    let elsewhere = Path::new("/somewhere/else/a.rs");

    let on_disk = relevance_of(&root, HeadKind::Worktree);
    assert_eq!(
        on_disk.reach(&source),
        Reach::Check(RepoPath::parse("src/a.rs").unwrap())
    );
    assert_eq!(
        on_disk.reach(&root.join("target")),
        Reach::Check(RepoPath::parse("target").unwrap()),
        "a folder is a path too"
    );
    assert_eq!(on_disk.reach(elsewhere), Reach::Nothing);
    assert_eq!(
        on_disk.reach(&root),
        Reach::Nothing,
        "the worktree's own folder changes with what is in it, which arrives as a path"
    );
    assert_eq!(
        on_disk.reach(&root.join(".git/objects/ab/cdef")),
        Reach::Nothing,
        "a git directory inside the worktree is read by its own rules"
    );

    for head in [HeadKind::Commit, HeadKind::Index] {
        assert_eq!(
            relevance_of(&root, head).reach(&source),
            Reach::Nothing,
            "{head:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_name_that_is_not_text_cannot_be_judged_so_it_matters() {
    use std::os::unix::ffi::OsStrExt;
    let (_dir, root) = repository_folder();
    let odd = root.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"));

    assert_eq!(
        relevance_of(&root, HeadKind::Worktree).reach(&odd),
        Reach::Matters
    );
}

#[test]
fn a_git_directory_inside_the_worktree_is_watched_with_it_and_one_outside_is_not() {
    let (_dir, root) = repository_folder();
    assert_eq!(
        relevance_of(&root, HeadKind::Worktree).watch_paths(),
        vec![root.clone()]
    );
    assert_eq!(
        relevance_of(&root, HeadKind::Commit).watch_paths(),
        vec![root.join(".git")]
    );
    assert_eq!(
        relevance_of(&root, HeadKind::Index).watch_paths(),
        vec![root.join(".git")]
    );

    let dir = tempfile::tempdir().unwrap();
    let outer = std::fs::canonicalize(dir.path()).unwrap();
    let linked = outer.join("main.git/worktrees/w");
    let main = outer.join("main.git");
    let work = outer.join("work");
    assert_eq!(
        Relevance::of(&linked, &main, &work, HeadKind::Worktree).watch_paths(),
        vec![work.clone(), linked.clone(), main.clone()]
    );
    assert_eq!(
        Relevance::of(&linked, &main, &work, HeadKind::Commit).watch_paths(),
        vec![linked.clone(), main.clone()]
    );
    let in_common = Relevance::of(&linked, &main, &work, HeadKind::Commit);
    for matters in ["main.git/refs/heads/main", "main.git/worktrees/w/HEAD"] {
        assert_eq!(in_common.reach(&outer.join(matters)), Reach::Matters);
    }
    assert_eq!(in_common.reach(&work.join("src/a.rs")), Reach::Nothing);
}

/// The repository the harness opened, and what tells which changes under its
/// worktree matter: with a `.git` folder inside it, as a real one has.
async fn bursting(w: &Watching) -> (Arc<ReviewSession>, Relevance) {
    let session = w.h.service.session(&w.h.root).await.unwrap();
    let root = session.root().unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let relevance = Relevance::for_review(session.git().unwrap(), HeadKind::Worktree);
    (session, relevance)
}

fn burst(session: &ReviewSession, names: &[&str]) -> Change {
    let root = session.root().unwrap();
    Change::Paths(names.iter().map(|name| root.join(name)).collect())
}

#[tokio::test]
async fn a_burst_of_only_ignored_paths_asks_for_no_look() {
    let w = Watching::new().await;
    w.h.repo.ignore("target");
    let (session, relevance) = bursting(&w).await;

    let change = burst(
        &session,
        &[
            "target",
            "target/debug/app",
            "target/debug/deps/x.o",
            "target/debug/app",
        ],
    );

    assert!(!burst_matters(change, &relevance, &session).await);
    assert_eq!(
        w.h.repo.ignore_checks(),
        1,
        "every path of the burst went in one question"
    );
}

#[tokio::test]
async fn a_burst_with_one_file_git_does_not_ignore_asks_for_a_look() {
    let w = Watching::new().await;
    w.h.repo.ignore("target");
    let (session, relevance) = bursting(&w).await;

    let untracked = burst(&session, &["target/debug/app", "src/new.rs"]);
    assert!(burst_matters(untracked, &relevance, &session).await);

    // Tracked wins over a rule that would ignore it.
    w.h.repo.set_index(&[("target/kept.txt", "forced in\n")]);
    let tracked = burst(&session, &["target/debug/app", "target/kept.txt"]);
    assert!(burst_matters(tracked, &relevance, &session).await);
}

#[tokio::test]
async fn paths_outside_the_worktree_and_quiet_git_entries_are_dropped_before_any_question() {
    let w = Watching::new().await;
    w.h.repo.ignore("target");
    let (session, relevance) = bursting(&w).await;
    let change = Change::Paths(vec![
        PathBuf::from("/somewhere/else/a.rs"),
        session.root().unwrap().join(".git/objects/ab/cdef"),
        session.root().unwrap().join(".git/logs/HEAD"),
    ]);

    assert!(!burst_matters(change, &relevance, &session).await);
    assert_eq!(w.h.repo.ignore_checks(), 0);
}

#[tokio::test]
async fn an_entry_a_round_depends_on_counts_whatever_else_the_burst_holds() {
    let w = Watching::new().await;
    w.h.repo.ignore("target");
    let (session, relevance) = bursting(&w).await;

    let change = burst(&session, &["target/debug/app", ".git/HEAD"]);

    assert!(burst_matters(change, &relevance, &session).await);
    assert_eq!(
        w.h.repo.ignore_checks(),
        0,
        "nothing to ask once one counts"
    );
}

#[tokio::test]
async fn a_rescan_always_counts() {
    let w = Watching::new().await;
    let (session, relevance) = bursting(&w).await;

    assert!(burst_matters(Change::Rescan, &relevance, &session).await);
    assert_eq!(w.h.repo.ignore_checks(), 0);
}

#[tokio::test]
async fn a_burst_counts_when_the_ignore_rules_cannot_be_read() {
    let w = Watching::new().await;
    w.h.repo.ignore("target");
    w.h.repo.fail_ignore_checks(true);
    let (session, relevance) = bursting(&w).await;

    let change = burst(&session, &["target/debug/app"]);

    assert!(
        burst_matters(change, &relevance, &session).await,
        "a wasted look costs less than a missed change"
    );
    assert_eq!(w.h.repo.ignore_checks(), 1);
}

#[tokio::test]
async fn writes_under_an_ignored_folder_ask_for_no_look_and_a_write_elsewhere_asks_for_one() {
    let w = Watching::new().await;
    w.h.repo.ignore("target");
    w.watch().await;
    let root = PathBuf::from(&w.h.root);
    let looked = w.looks();

    std::fs::create_dir_all(root.join("target/debug")).unwrap();
    std::fs::write(root.join("target/debug/app"), "x").unwrap();
    until("the burst to be checked", || w.h.repo.ignore_checks() >= 1).await;
    // Long enough for a look to have been asked for, were one going to be.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(w.looks(), looked, "the build's writes asked for nothing");
    assert_eq!(w.announced(), Vec::<ReviewChangedDto>::new());

    w.h.repo.set_worktree(&[("a.rs", "1\n2\n3\n")]);
    std::fs::write(root.join("loud.txt"), "x").unwrap();
    until("the change to be announced", || !w.announced().is_empty()).await;
    assert_eq!(w.announced(), vec![w.event(false, true, false)]);
}
