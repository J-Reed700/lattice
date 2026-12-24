use super::super::JobRecord;
use super::{lock_unpoisoned, JobRuntime};
use crate::shared::error::Result;

/// RAII guard for an in-flight cancellation. Calls [`JobRuntime::abort_cancel`]
/// on drop unless explicitly disarmed after the cancellation slot is released.
struct CancelGuard<'a> {
    runtime: &'a JobRuntime,
    id: &'a str,
    active: bool,
}

impl<'a> CancelGuard<'a> {
    fn new(runtime: &'a JobRuntime, id: &'a str) -> Self {
        runtime.begin_cancel(id);
        Self {
            runtime,
            id,
            active: true,
        }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for CancelGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            self.runtime.abort_cancel(self.id);
        }
    }
}

impl JobRuntime {
    /// Signals a running worker to stop and blocks dispatch until settled.
    pub fn begin_cancel(&self, id: &str) {
        let token = {
            let active = lock_unpoisoned(&self.active);
            let mut cancelling = lock_unpoisoned(&self.cancelling);
            *cancelling.entry(id.to_string()).or_default() += 1;
            active.get(id).cloned()
        };
        lock_unpoisoned(&self.requeued).remove(id);
        if let Some(token) = token {
            token.cancel();
        }
    }

    pub(super) fn release_cancel(&self, id: &str) -> bool {
        let mut cancelling = lock_unpoisoned(&self.cancelling);
        match cancelling.get_mut(id) {
            Some(count) if *count > 1 => {
                *count -= 1;
                false
            }
            Some(_) => {
                cancelling.remove(id);
                true
            }
            None => true,
        }
    }

    /// Completes an in-flight cancellation after the database transition commits.
    pub async fn finish_cancel(&self, id: &str) {
        self.release_cancel(id);
        self.cancelled(id).await;
    }

    /// Clears a failed cancellation and wakes the dispatcher for suspended work.
    pub fn abort_cancel(&self, id: &str) {
        if self.release_cancel(id) {
            self.wake.notify_one();
        }
    }

    /// Signals any active worker and blocks dispatch, commits the cancellation on
    /// the urgent write lane, and publishes the cancelled state.
    pub async fn cancel(&self, id: &str) -> Result<JobRecord> {
        let mut guard = CancelGuard::new(self, id);
        self.store().cancel(id).await?;
        // Release the cancellation slot and disarm before awaiting publication
        // so dropping this future mid-publish neither leaks `cancelling` nor
        // double-releases it.
        self.release_cancel(id);
        guard.disarm();
        self.cancelled(id).await;
        self.store().get_summary(id).await
    }

    /// For a cancellation committed inside a caller's own transaction
    /// ([`JobStore::cancel_in`] or [`JobStore::reset_in`]): signals any active
    /// worker (whose conditional writes can no longer overwrite the saved
    /// status), forgets any deferral state, and publishes the status change.
    pub async fn cancelled(&self, id: &str) {
        if let Some(token) = lock_unpoisoned(&self.active).get(id) {
            token.cancel();
        }
        lock_unpoisoned(&self.deferred).remove(id);
        self.events.publish(id).await;
    }

    /// Gives up a job's turn without ending it: its worker stops, while
    /// waiting or at its next cancellation point, and the job queues again
    /// behind the work already waiting. A running job of a kind that
    /// interrupts on recovery ends as interrupted instead. A job with no
    /// worker is left alone.
    pub fn requeue(&self, id: &str) {
        if let Some(token) = lock_unpoisoned(&self.active).get(id) {
            lock_unpoisoned(&self.requeued).insert(id.to_string());
            token.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::arrivals::poll_once;
    use super::*;
    use crate::shared::persistence::Database;
    use crate::shared::runtime::jobs::{JobStatus, NewJob};

    #[tokio::test]
    async fn dropping_cancel_mid_flight_releases_cancelling_guard() {
        let db = Database::new(
            crate::shared::testing::sqlite::migrated_in_memory()
                .await
                .expect("in-memory db"),
        );
        let runtime = JobRuntime::new(db.clone());
        let admitted = runtime
            .store()
            .submit(&NewJob {
                kind: "test-cancel-drop".into(),
                subject_id: None,
                operation_id: "op-cancel-drop".into(),
                payload_hash: "hash".into(),
                requested: serde_json::json!({}),
                progress_total: 1,
                message: "Queued".into(),
            })
            .await
            .expect("submit job");

        // Hold the SQLite write turn so `runtime.cancel()` suspends inside
        // `self.store().cancel(id).await` after `CancelGuard::new` calls `begin_cancel`.
        let write_lock = db.begin_write().await.expect("hold write turn");
        {
            let mut cancel_fut = std::pin::pin!(runtime.cancel(&admitted.id));
            assert!(
                poll_once(cancel_fut.as_mut()).await.is_pending(),
                "cancel future should suspend while write turn is held"
            );
            assert!(
                lock_unpoisoned(&runtime.cancelling).contains_key(&admitted.id),
                "in-flight cancel must hold cancelling guard while pending"
            );
            // Dropping `cancel_fut` simulates caller task cancellation mid-await.
        }

        assert!(
            !lock_unpoisoned(&runtime.cancelling).contains_key(&admitted.id),
            "CancelGuard must clear cancelling entry when cancel future is dropped"
        );

        drop(write_lock);

        // The job is no longer wedged and can be cancelled cleanly afterwards.
        let record = runtime
            .cancel(&admitted.id)
            .await
            .expect("subsequent cancel succeeds");
        assert_eq!(record.status, JobStatus::Cancelled);
        assert!(!lock_unpoisoned(&runtime.cancelling).contains_key(&admitted.id));
    }
}
