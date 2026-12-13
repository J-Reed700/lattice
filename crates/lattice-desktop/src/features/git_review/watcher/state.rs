//! Live watch registry and setup-coordination state (`Watches`, `Arming`,
//! `Armed`, `Looks`, `Known`).

use super::RoundKey;
use crate::infrastructure::fs_watch::FsWatcher;
use lattice_core::application::contracts::git_review::StalenessDto;
use lattice_core::domain::git_review::{HeadKind, ReviewId};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
#[cfg(test)]
use tokio::sync::mpsc;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

/// What the last look found.
pub(super) struct Known {
    pub(super) round: Option<RoundKey>,
    /// How the repository stood against that round.
    pub(super) staleness: StalenessDto,
    /// The digest of the repository's refs, to tell when a ref moved.
    pub(super) refs: Option<String>,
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

/// What a live watch's looks and `get` share.
pub(in crate::features::git_review) struct Looks {
    /// What the last look found. Held only to read and to write it, never
    /// across a walk of the repository, so `get` does not wait for one.
    pub(super) known: AsyncMutex<Known>,
    /// Held for the whole of a look, so looks go one at a time.
    pub(super) one_at_a_time: AsyncMutex<()>,
    /// How many looks have finished.
    pub(super) done: AtomicU32,
}

impl Looks {
    pub(super) fn new() -> Self {
        Self {
            known: AsyncMutex::new(Known::new()),
            one_at_a_time: AsyncMutex::new(()),
            done: AtomicU32::new(0),
        }
    }
}

/// A live watch: the debounced watchers, the tasks that turn their changes
/// into looks, and what the looks found. Dropping it stops all of them.
pub(in crate::features::git_review) struct Armed {
    /// The kind of head it was set up for, which decides whether the files on
    /// disk are watched.
    pub(super) head: HeadKind,
    pub(super) tasks: Vec<JoinHandle<()>>,
    pub(super) _watchers: Vec<FsWatcher>,
    /// Asks for a look, as a change under a watched path does: what tests
    /// stand in for the watchers with.
    #[cfg(test)]
    pub(super) nudge: mpsc::Sender<()>,
    pub(super) looks: Arc<Looks>,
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
    /// The setup under way, by its number. `None` when no one is setting the
    /// watch up.
    arming: Option<u64>,
    /// `None` while arming, or when there is nothing to watch (the folder is
    /// gone): the page still opens, it just isn't told about changes.
    armed: Option<Armed>,
}

/// The reviews being watched.
#[derive(Default)]
pub(in crate::features::git_review) struct Watches {
    live: Mutex<HashMap<ReviewId, Entry>>,
    /// Numbers the setups, each higher than the one before.
    setups: AtomicU64,
}

/// The right to set a review's watch up, held while it is done. It ends in
/// [`finish`](Self::finish), with what the setup made. One dropped before that
/// (its caller gave up) gives the right back, so the review can be set up
/// again rather than wait forever for a setup that will never arrive.
pub(in crate::features::git_review) struct Arming<'a> {
    watches: &'a Watches,
    review: ReviewId,
    number: u64,
    finished: bool,
}

impl Arming<'_> {
    /// Hands in what the setup made, which is taken unless the setup was
    /// overtaken: every window let go of the review meanwhile, or a newer
    /// setup was begun. It replaces the watch the review had, if any. Returns
    /// what the new watch's looks share when it was taken, for its first look.
    pub(in crate::features::git_review) fn finish(
        mut self,
        armed: Option<Armed>,
    ) -> Option<Arc<Looks>> {
        self.finished = true;
        let (taken, spare) = {
            let mut live = self.watches.live.lock();
            match live.get_mut(&self.review) {
                Some(entry) if entry.arming == Some(self.number) => {
                    entry.arming = None;
                    match armed {
                        Some(armed) => (Some(Arc::clone(&armed.looks)), entry.armed.replace(armed)),
                        None => (None, None),
                    }
                }
                _ => (None, armed),
            }
        };
        // Stopping a watch can wait on its thread: not under the lock.
        drop(spare);
        taken
    }
}

impl Drop for Arming<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let mut live = self.watches.live.lock();
        if let Some(entry) = live.get_mut(&self.review) {
            if entry.arming == Some(self.number) {
                entry.arming = None;
            }
        }
    }
}

impl Watches {
    /// Counts one more window on the review. `Some` when the caller is the one
    /// to set the watch up.
    pub(in crate::features::git_review) fn join(&self, review: &ReviewId) -> Option<Arming<'_>> {
        let mut live = self.live.lock();
        let entry = live.entry(review.clone()).or_default();
        entry.holders = entry.holders.saturating_add(1);
        if entry.armed.is_some() || entry.arming.is_some() {
            return None;
        }
        Some(self.begin(review, entry))
    }

    /// Asks to set up again the watch of a review that is watched, for a head
    /// of kind `head`. `None` when nobody watches the review, or its watch is
    /// already one for that kind of head. A setup under way is overtaken: it
    /// may have been begun for the head the review had.
    pub(in crate::features::git_review) fn renew(
        &self,
        review: &ReviewId,
        head: HeadKind,
    ) -> Option<Arming<'_>> {
        let mut live = self.live.lock();
        let entry = live.get_mut(review)?;
        let current =
            entry.arming.is_none() && entry.armed.as_ref().is_some_and(|armed| armed.head == head);
        if current {
            return None;
        }
        Some(self.begin(review, entry))
    }

    fn begin(&self, review: &ReviewId, entry: &mut Entry) -> Arming<'_> {
        let number = self
            .setups
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        entry.arming = Some(number);
        Arming {
            watches: self,
            review: review.clone(),
            number,
            finished: false,
        }
    }

    /// Takes one window off the review; the watch ends with the last.
    pub(in crate::features::git_review) fn leave(&self, review: &ReviewId) {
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

    /// Ends the review's watch whoever holds it: the review is gone. The
    /// windows' own `unwatch`es then find nothing to take.
    pub(super) fn end(&self, review: &ReviewId) {
        let ended = self.live.lock().remove(review);
        // Stopping a watch can wait on its thread: not under the lock.
        drop(ended);
    }

    pub(super) fn looks_of(&self, review: &ReviewId) -> Option<Arc<Looks>> {
        let live = self.live.lock();
        let armed = live.get(review)?.armed.as_ref()?;
        Some(Arc::clone(&armed.looks))
    }

    #[cfg(test)]
    pub(in crate::features::git_review) fn holders(&self, review: &ReviewId) -> u32 {
        self.live
            .lock()
            .get(review)
            .map_or(0, |entry| entry.holders)
    }

    /// Asks for a look as a change in the repository would. False when the
    /// review has no live watch.
    #[cfg(test)]
    pub(in crate::features::git_review) fn nudge(&self, review: &ReviewId) -> bool {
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
    pub(in crate::features::git_review) fn looks(&self, review: &ReviewId) -> Option<u32> {
        Some(self.looks_of(review)?.done.load(Ordering::SeqCst))
    }

    /// The kind of head the review's watch was set up for.
    #[cfg(test)]
    pub(in crate::features::git_review) fn head_of(&self, review: &ReviewId) -> Option<HeadKind> {
        let live = self.live.lock();
        Some(live.get(review)?.armed.as_ref()?.head)
    }

    /// Whether a setup of the review's watch is under way.
    #[cfg(test)]
    pub(in crate::features::git_review) fn arming(&self, review: &ReviewId) -> bool {
        self.live
            .lock()
            .get(review)
            .is_some_and(|entry| entry.arming.is_some())
    }
}
