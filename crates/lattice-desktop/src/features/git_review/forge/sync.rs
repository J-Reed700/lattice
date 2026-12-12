//! Asking the host what is new (design §11.2, §11.6).
//!
//! A sync reads the change request and its code threads with the validators
//! the last one kept, so a host that has nothing new answers "not modified"
//! (on GitHub that does not count against the rate limit). What it finds is
//! written in one unit of work: the threads merged into the discussions, the
//! request as last read, and what to send next time. It never makes a round:
//! when the request has commits the latest round lacks, it says so
//! (`head_moved`) and the person refreshes.

use super::linked::Linked;
use super::merge::{merge, Imported};
use super::place::{place, Round, SessionReader};
use crate::features::git_review::errors::unreadable;
use crate::features::git_review::fingerprint::SnapshotFingerprint;
use crate::features::git_review::repository::{self, LinkState, StoredValidators, ThreadWrites};
use crate::features::git_review::service::{blocking, GitReviewService};
use lattice_core::application::contracts::git_review::{ReviewChangedDto, SyncOutcomeDto};
use lattice_core::application::ports::forge::{Fetched, ForgeThread, Validators};
use lattice_core::domain::git_review::{Origin, ReviewId};
use lattice_core::shared::Result;

/// The threads of a sync that found some, to merge.
struct Found {
    imported: Vec<Imported>,
    /// The host's list is only part of its threads.
    truncated: bool,
    validators: Validators,
}

impl GitReviewService {
    /// Reads what is new on the host of the review's change request and
    /// writes it down. While the review is being published nothing is read:
    /// the comments going out would be found on the host before they are
    /// written down here, and imported as someone else's. The sync that ends
    /// the publication reads them.
    pub async fn sync_forge(&self, id: &ReviewId) -> Result<SyncOutcomeDto> {
        let hub = self.forge_hub()?;
        let Some(_turn) = hub.publishing().try_begin(id) else {
            return self.sync_skipped(id).await;
        };
        self.read_forge(id).await
    }

    /// What a sync says when it was not made: nothing changed, and the head is
    /// as the last sync left it.
    async fn sync_skipped(&self, id: &ReviewId) -> Result<SyncOutcomeDto> {
        let linked = self.linked_review(id).await?;
        Ok(SyncOutcomeDto {
            changed: false,
            new_threads: 0,
            updated_threads: 0,
            removed_threads: 0,
            head_moved: linked.latest.head_commit.as_ref()
                != Some(&linked.link.last_seen.revisions.head),
        })
    }

    /// [`Self::sync_forge`] for a caller that has the review's turn to
    /// publish already: the submission that reads the threads it just sent.
    pub(super) async fn read_forge(&self, id: &ReviewId) -> Result<SyncOutcomeDto> {
        let Linked {
            review,
            latest,
            cr,
            link,
        } = self.linked_review(id).await?;
        let forge = self.forge_for(&cr.host).await?;
        let now = self.now();

        let (request, request_validators, request_changed) =
            match forge.get(&cr, &link.validators.request).await? {
                Fetched::Fresh(request, validators) => {
                    let changed = request != link.last_seen;
                    (request, validators, changed)
                }
                Fetched::NotModified => (
                    link.last_seen.clone(),
                    link.validators.request.clone(),
                    false,
                ),
            };
        let head_moved = latest.head_commit.as_ref() != Some(&request.revisions.head);

        let found = match forge.threads(&cr, &link.validators.threads).await? {
            Fetched::NotModified => None,
            Fetched::Fresh(listing, validators) => Some(Found {
                imported: self.place_threads(&review, &latest, listing.items).await?,
                truncated: listing.truncated,
                validators,
            }),
        };

        let validators = StoredValidators {
            request: request_validators,
            threads: found.as_ref().map_or_else(
                || link.validators.threads.clone(),
                |found| found.validators.clone(),
            ),
        };
        let state = LinkState {
            last_seen: &request,
            validators: &validators,
            synced_at: now,
        };
        let me = repository::find_host(&self.database, &cr.host)
            .await?
            .and_then(|host| host.username);
        let writes = match &found {
            Some(found) => {
                repository::apply_sync(
                    &self.database,
                    id,
                    &latest.id,
                    Some(&state),
                    now,
                    |stored| {
                        let mut ids = || uuid::Uuid::new_v4().to_string();
                        Ok(merge(
                            stored,
                            &found.imported,
                            found.truncated,
                            id,
                            me.as_deref(),
                            &mut ids,
                        ))
                    },
                )
                .await?
            }
            None if request_changed || validators != link.validators => {
                repository::save_state(&self.database, id, &state).await?;
                ThreadWrites::default()
            }
            None => {
                repository::touch_synced(&self.database, id, now).await?;
                ThreadWrites::default()
            }
        };

        let outcome = outcome_of(&writes, request_changed, head_moved);
        if outcome.changed {
            self.events()
                .changed(&ReviewChangedDto::forge(id, head_moved));
        }
        Ok(outcome)
    }

    /// Places each of the host's threads in the review's latest round.
    async fn place_threads(
        &self,
        review: &repository::ReviewRecord,
        latest: &repository::SnapshotRecord,
        threads: Vec<ForgeThread>,
    ) -> Result<Vec<Imported>> {
        if threads.is_empty() {
            return Ok(Vec::new());
        }
        let session = self.session_for(review).await?;
        let files = repository::snapshot_files(&self.database, &latest.id).await?;
        let sources = SnapshotFingerprint::parse(&latest.fingerprint)
            .ok_or_else(|| unreadable("round", "its fingerprint"))?
            .sources();
        let (snapshot, head) = (latest.id.clone(), latest.head_commit.clone());
        blocking(move || {
            let reader = SessionReader {
                session: &session,
                sources: &sources,
            };
            let round = Round {
                snapshot: &snapshot,
                head: head.as_ref(),
                files: &files,
            };
            Ok(threads
                .into_iter()
                .map(|thread| {
                    let placed = place(&thread, &round, &reader);
                    Imported { thread, placed }
                })
                .collect())
        })
        .await
    }
}

/// What a sync that wrote `writes` says it did.
fn outcome_of(writes: &ThreadWrites, request_changed: bool, head_moved: bool) -> SyncOutcomeDto {
    // A thread whose host copy is gone but whose local replies stay is
    // removed from the host all the same.
    let kept_without_host = writes
        .updates
        .iter()
        .filter(|update| {
            update.before.origin == Origin::Forge && update.after.origin == Origin::Local
        })
        .count();
    let count = |amount: usize| u32::try_from(amount).unwrap_or(u32::MAX);
    SyncOutcomeDto {
        changed: request_changed || !writes.is_empty(),
        new_threads: count(writes.inserts.len()),
        updated_threads: count(writes.updates.len().saturating_sub(kept_without_host)),
        removed_threads: count(writes.deletes.len().saturating_add(kept_without_host)),
        head_moved,
    }
}
