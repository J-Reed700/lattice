//! Debounced watching of a directory tree, for every feature that follows
//! files on disk: the folder index, and Review's repository and worktree.
//!
//! `notify-debouncer-full` collapses an editor's save (write, rename, chmod)
//! into one event once the tree has been quiet for the debounce the caller
//! asks for. The callback only forwards paths; the owner decides what they
//! mean, and what to do about them is its own policy. No file-id cache:
//! building one walks the whole tree, ignored directories included, and an
//! owner reads each path's state from the disk anyway.

use lattice_core::shared::{AppError, Result};
use notify_debouncer_full::notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use notify_debouncer_full::{
    new_debouncer_opt, DebounceEventResult, DebouncedEvent, Debouncer, NoCache,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// Bounds buffered watcher batches so filesystem churn while the owner is busy
/// (a long folder build) never grows without bound in memory.
const WATCHER_CHANNEL_CAPACITY: usize = 256;

/// What the watcher saw.
#[derive(Debug)]
pub enum Change {
    Paths(Vec<PathBuf>),
    /// The watcher lost events or overflowed; only a full pass is trustworthy now.
    Rescan,
}

/// Bounded receiver for watcher events. Anything lost, to a full queue or to
/// the platform, reaches the owner as one [`Change::Rescan`] that replaces
/// every batch queued before it.
pub struct ChangeReceiver {
    rx: mpsc::Receiver<Change>,
    /// How many rescans the watcher has asked for. A rescan's queue item only
    /// wakes an owner waiting on an empty queue; this count is what it owes.
    asked: Arc<AtomicU64>,
    /// How many of those have been handed out.
    given: u64,
}

impl ChangeReceiver {
    fn new(rx: mpsc::Receiver<Change>, asked: Arc<AtomicU64>) -> Self {
        Self {
            rx,
            asked,
            given: 0,
        }
    }

    pub async fn recv(&mut self) -> Option<Change> {
        loop {
            if let Some(rescan) = self.owed() {
                return Some(rescan);
            }
            let change = self.rx.recv().await?;
            if let Some(change) = self.settle(change) {
                return Some(change);
            }
        }
    }

    pub fn try_recv(&mut self) -> Option<Change> {
        loop {
            if let Some(rescan) = self.owed() {
                return Some(rescan);
            }
            let change = self.rx.try_recv().ok()?;
            if let Some(change) = self.settle(change) {
                return Some(change);
            }
        }
    }

    /// The rescan the watcher has asked for since the last one handed out. The
    /// owner re-reads everything after it, so every batch still queued is moot,
    /// and a second rescan among them would only repeat it: all are dropped.
    fn owed(&mut self) -> Option<Change> {
        let asked = self.asked.load(Ordering::Acquire);
        if asked == self.given {
            return None;
        }
        self.given = asked;
        while self.rx.try_recv().is_ok() {}
        Some(Change::Rescan)
    }

    /// A batch just read, unless a rescan was asked for meanwhile: that one
    /// replaces it. A rescan's queue item with nothing owed is one that was
    /// handed out already, and is dropped.
    fn settle(&mut self, change: Change) -> Option<Change> {
        if let Some(rescan) = self.owed() {
            return Some(rescan);
        }
        match change {
            Change::Rescan => None,
            paths => Some(paths),
        }
    }
}

fn push_change(tx: &mpsc::Sender<Change>, asked: &AtomicU64, change: Change) {
    let wants_rescan = match change {
        Change::Rescan => true,
        // A full queue drops the batch; the rescan it asks for covers it.
        paths => matches!(tx.try_send(paths), Err(mpsc::error::TrySendError::Full(_))),
    };
    if wants_rescan {
        asked.fetch_add(1, Ordering::AcqRel);
        // Wakes an owner parked on an empty queue, which the count alone cannot:
        // one that drained a full queue after the batch was refused would sleep
        // through it. Once the count is up, a queue still full has batches to
        // read, and the owner checks the count after each.
        let _ = tx.try_send(Change::Rescan);
    }
}

/// What a debounced batch means to the owner, or `None` when it holds nothing
/// to act on (only reads of files).
fn change_from(events: Vec<DebouncedEvent>) -> Option<Change> {
    // notify reports events it lost (an inotify queue overflow, FSEvents
    // dropping history) as an event with no path. Collecting paths alone would
    // find none and drop the batch, and with it the only sign anything was lost.
    if events.iter().any(|event| event.need_rescan()) {
        return Some(Change::Rescan);
    }
    let paths: Vec<PathBuf> = events
        .into_iter()
        .filter(|event| !matches!(event.kind, EventKind::Access(_)))
        .flat_map(|event| event.event.paths)
        .collect();
    (!paths.is_empty()).then_some(Change::Paths(paths))
}

/// Watches until dropped.
pub struct FsWatcher {
    _debouncer: Debouncer<RecommendedWatcher, NoCache>,
}

/// Watches `root` and everything under it. `label` names the watcher in what
/// it logs and in the errors it returns ("Folder index watcher").
pub fn watch(
    root: &Path,
    debounce: Duration,
    label: &'static str,
) -> Result<(FsWatcher, ChangeReceiver)> {
    let (tx, rx) = mpsc::channel(WATCHER_CHANNEL_CAPACITY);
    let asked = Arc::new(AtomicU64::new(0));
    let callback_asked = Arc::clone(&asked);
    let mut debouncer = new_debouncer_opt::<_, RecommendedWatcher, NoCache>(
        debounce,
        None,
        move |result: DebounceEventResult| {
            let change = match result {
                Ok(events) => match change_from(events) {
                    Some(Change::Rescan) => {
                        tracing::warn!("{label} lost events; rescanning");
                        Change::Rescan
                    }
                    Some(change) => change,
                    None => return,
                },
                Err(errors) => {
                    tracing::warn!(?errors, "{label} lost events; rescanning");
                    Change::Rescan
                }
            };
            // The receiver is gone only once its owner has stopped watching.
            push_change(&tx, &callback_asked, change);
        },
        NoCache,
        notify_debouncer_full::notify::Config::default(),
    )
    .map_err(|error| AppError::InternalError(format!("{label} failed to start: {error}")))?;
    debouncer
        .watcher()
        .watch(root, RecursiveMode::Recursive)
        .map_err(|error| {
            AppError::InternalError(format!(
                "{label} could not watch {}: {error}",
                root.display()
            ))
        })?;
    Ok((
        FsWatcher {
            _debouncer: debouncer,
        },
        ChangeReceiver::new(rx, asked),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(name: &str) -> Change {
        Change::Paths(vec![PathBuf::from(name)])
    }

    /// Everything the receiver hands out until it has nothing more.
    fn drain(receiver: &mut ChangeReceiver) -> Vec<Change> {
        std::iter::from_fn(|| receiver.try_recv()).collect()
    }

    fn receiver(capacity: usize) -> (mpsc::Sender<Change>, Arc<AtomicU64>, ChangeReceiver) {
        let (tx, rx) = mpsc::channel(capacity);
        let asked = Arc::new(AtomicU64::new(0));
        let receiver = ChangeReceiver::new(rx, Arc::clone(&asked));
        (tx, asked, receiver)
    }

    #[tokio::test]
    async fn a_full_queue_hands_out_one_rescan_and_none_of_the_stale_batches() {
        let (tx, asked, mut receiver) = receiver(2);

        push_change(&tx, &asked, paths("a"));
        push_change(&tx, &asked, paths("b"));
        // Channel is now full: subsequent bursts coalesce into a rescan without blocking or growing.
        for i in 0..100 {
            push_change(&tx, &asked, paths(&format!("overflow-{i}")));
        }

        let seen = drain(&mut receiver);
        assert!(
            matches!(seen.as_slice(), [Change::Rescan]),
            "overflow must surface one Change::Rescan and nothing before or after it: {seen:?}"
        );

        // What arrives after the rescan is news again.
        push_change(&tx, &asked, paths("later"));
        let seen = drain(&mut receiver);
        assert!(
            matches!(seen.as_slice(), [Change::Paths(found)] if found == &[PathBuf::from("later")]),
            "{seen:?}"
        );
    }

    #[tokio::test]
    async fn a_queued_rescan_replaces_the_batches_around_it_and_a_second_rescan() {
        let (tx, asked, mut receiver) = receiver(8);

        push_change(&tx, &asked, paths("a"));
        push_change(&tx, &asked, Change::Rescan);
        push_change(&tx, &asked, paths("b"));
        push_change(&tx, &asked, Change::Rescan);

        let seen = drain(&mut receiver);
        assert!(matches!(seen.as_slice(), [Change::Rescan]), "{seen:?}");
    }

    #[tokio::test]
    async fn a_rescans_queue_item_that_lands_after_it_was_handed_out_is_not_a_second_one() {
        let (tx, asked, mut receiver) = receiver(8);

        // The watcher has counted the rescan but not queued its item yet.
        asked.fetch_add(1, Ordering::AcqRel);
        assert!(matches!(receiver.try_recv(), Some(Change::Rescan)));
        tx.try_send(Change::Rescan).unwrap();

        assert!(receiver.try_recv().is_none());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), receiver.recv())
                .await
                .is_err(),
            "nothing more is owed, so recv waits"
        );
    }

    #[test]
    fn an_event_that_says_events_were_lost_is_a_rescan_though_it_names_no_path() {
        use notify_debouncer_full::notify::event::Flag;
        use notify_debouncer_full::notify::Event;

        let lost = DebouncedEvent::new(
            Event::new(EventKind::Other).set_flag(Flag::Rescan),
            std::time::Instant::now(),
        );
        let write = DebouncedEvent::new(
            Event::new(EventKind::Any).add_path(PathBuf::from("saved.txt")),
            std::time::Instant::now(),
        );

        assert!(matches!(
            change_from(vec![lost.clone()]),
            Some(Change::Rescan)
        ));
        assert!(
            matches!(change_from(vec![write.clone(), lost]), Some(Change::Rescan)),
            "a rescan is not hidden by the paths in its batch"
        );
        assert!(matches!(
            change_from(vec![write]),
            Some(Change::Paths(found)) if found == [PathBuf::from("saved.txt")]
        ));
        assert!(change_from(Vec::new()).is_none());
    }

    #[tokio::test]
    async fn a_write_under_the_root_arrives_as_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let (_watcher, mut changes) =
            watch(dir.path(), Duration::from_millis(50), "Test watcher").unwrap();

        std::fs::write(dir.path().join("saved.txt"), b"hello").unwrap();

        let seen = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                match changes.recv().await {
                    Some(Change::Paths(paths))
                        if paths.iter().any(|path| {
                            path.file_name().is_some_and(|name| name == "saved.txt")
                        }) =>
                    {
                        return;
                    }
                    Some(_) => {}
                    None => panic!("the watcher closed before it saw the write"),
                }
            }
        })
        .await;
        assert!(seen.is_ok(), "the write was never reported");
    }

    #[test]
    fn a_root_that_cannot_be_watched_is_reported_under_the_watchers_label() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone");

        let Err(error) = watch(&missing, Duration::from_millis(50), "Test watcher") else {
            panic!("a folder that does not exist cannot be watched");
        };

        assert!(
            matches!(&error, AppError::InternalError(message)
                if message.starts_with("Test watcher could not watch ")),
            "{error:?}"
        );
    }
}
