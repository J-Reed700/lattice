//! A linked review's next round, and whether the change request has moved on
//! from the latest (design §11.2, §11.4).
//!
//! The request is read again from its host. When its head and merge base are
//! the round's, nothing is made. When they are not, the files are read again
//! (from the repository if it has both commits now, from the host if not: a
//! force-push the clone hasn't fetched, say), every discussion is re-anchored
//! to the new round as for any other review, and the round is written with
//! the link in one unit of work. The host's threads are then placed again in
//! the new round by a sync.
//!
//! Whether a request has moved on is read from what the last sync saw, so
//! asking is free and works offline; a sync is what makes it current.

use super::open::snapshot_record;
use super::refusals::not_linked;
use crate::features::git_review::errors::review_not_found;
use crate::features::git_review::fingerprint::SnapshotFingerprint;
use crate::features::git_review::kept::Keep;
use crate::features::git_review::reanchor::{reanchor_discussions, Earlier};
use crate::features::git_review::repository::{
    self, LinkState, ReviewRecord, SnapshotAppend, SnapshotRecord, StoredValidators,
};
use crate::features::git_review::service::{blocking, fresh_id, GitReviewService};
use lattice_core::application::contracts::git_review::{RefreshOutcomeDto, StalenessDto};
use lattice_core::application::ports::forge::{Fetched, Validators};
use lattice_core::domain::git_review::{
    ChangeRequestRef, ComparisonSpec, DiscussionId, ReviewId, SnapshotId,
};
use lattice_core::shared::Result;

impl GitReviewService {
    /// Refreshes `id` when it is a review of a change request. `None` for any
    /// other review, which the caller refreshes as it always has.
    pub(in crate::features::git_review) async fn refresh_change_request(
        &self,
        id: &ReviewId,
    ) -> Result<Option<RefreshOutcomeDto>> {
        let (review, latest) = repository::review_with_latest(&self.database, id)
            .await?
            .ok_or_else(review_not_found)?;
        let ComparisonSpec::ChangeRequest(cr) = review.comparison.clone() else {
            return Ok(None);
        };
        self.refresh_linked(review, latest, cr).await.map(Some)
    }

    async fn refresh_linked(
        &self,
        review: ReviewRecord,
        latest: SnapshotRecord,
        cr: ChangeRequestRef,
    ) -> Result<RefreshOutcomeDto> {
        let id = review.id.clone();
        let link = repository::link(&self.database, &id, &cr)
            .await?
            .ok_or_else(not_linked)?;
        let forge = self.forge_for(&cr.host).await?;
        let (request, request_validators) = match forge.get(&cr, &link.validators.request).await? {
            Fetched::Fresh(request, validators) => (request, validators),
            Fetched::NotModified => (link.last_seen.clone(), link.validators.request.clone()),
        };
        let now = self.now();
        let mut validators = StoredValidators {
            request: request_validators,
            threads: link.validators.threads.clone(),
        };
        let state = LinkState {
            last_seen: &request,
            validators: &validators,
            synced_at: now,
        };
        let revisions = request.revisions.clone();
        let unchanged = latest.base_commit.as_ref() == Some(&revisions.base)
            && latest.head_commit.as_ref() == Some(&revisions.head);
        if unchanged {
            repository::save_state(&self.database, &id, &state).await?;
            return Ok(RefreshOutcomeDto {
                review: self.review_dto(&id, StalenessDto::FRESH).await?,
                moved: 0,
                outdated: 0,
                file_gone: 0,
            });
        }

        let local = match review.root.as_deref() {
            Some(root) => self.session(root).await.ok(),
            None => None,
        };
        let globs = self.generated_globs(local.as_ref()).await?;
        let round = self
            .read_round(local.as_ref(), forge.as_ref(), &cr, &revisions, globs)
            .await?;
        let session = self.change_request_session(&review, &cr).await?;
        let stored = repository::review_discussions(&self.database, &id).await?;
        let read: Vec<DiscussionId> = stored.iter().map(|found| found.id.clone()).collect();
        let next = fresh_id(SnapshotId::parse)?;
        let reanchoring = {
            let (files, sources, next) = (
                round.files.clone(),
                round.fingerprint.sources(),
                next.clone(),
            );
            // The round the discussions leave, so a version the clone doesn't
            // hold is read from the host by its commit.
            let from = (
                latest.id.clone(),
                SnapshotFingerprint::parse(&latest.fingerprint),
            );
            blocking(move || {
                let earlier = from.1.as_ref().map(SnapshotFingerprint::sources);
                let earlier = earlier.as_ref().map(|sources| Earlier {
                    snapshot: &from.0,
                    sources,
                });
                Ok(reanchor_discussions(
                    &session,
                    &stored,
                    &files,
                    &sources,
                    &next,
                    earlier.as_ref(),
                ))
            })
            .await?
        };
        let snapshot = snapshot_record(next, &id, latest.sequence.saturating_add(1), &round, now);
        // The sync that follows places the threads again in the new round,
        // which a host that answers "not modified" to the old round's
        // validator would have it skip.
        validators.threads = Validators::new();
        let state = LinkState {
            last_seen: &request,
            validators: &validators,
            synced_at: now,
        };
        repository::append_linked_snapshot(
            &self.database,
            &SnapshotAppend {
                review: &id,
                snapshot: &snapshot,
                files: &round.files,
                comparison: None,
                root: None,
                title: None,
                anchors: &reanchoring.updates,
                discussions_read: &read,
                // A change request's rounds are commits, which git keeps.
                keep: &Keep {
                    blobs: &[],
                    review_bytes: self.kept_limits.review_bytes,
                },
                now,
            },
            round.source,
            &state,
        )
        .await?;
        // The host's threads are where the host puts them in the new round.
        if let Err(error) = self.sync_forge(&id).await {
            tracing::debug!(%error, "A refreshed review could not read its threads again");
        }
        Ok(RefreshOutcomeDto {
            review: self.review_dto(&id, StalenessDto::FRESH).await?,
            moved: reanchoring.moved,
            outdated: reanchoring.outdated,
            file_gone: reanchoring.file_gone,
        })
    }

    /// Whether the request has moved on from the round, as the last sync saw
    /// it: its head is another commit, or the merge base it is compared from
    /// is.
    pub(in crate::features::git_review) async fn change_request_staleness(
        &self,
        review: &ReviewRecord,
        snapshot: &SnapshotRecord,
        cr: &ChangeRequestRef,
    ) -> Result<StalenessDto> {
        let Some(link) = repository::link(&self.database, &review.id, cr).await? else {
            return Ok(StalenessDto {
                stale: true,
                head_moved: false,
                files_changed: true,
                new_commits: None,
            });
        };
        let seen = &link.last_seen.revisions;
        let head_moved = snapshot.head_commit.as_ref() != Some(&seen.head);
        let base_moved = snapshot.base_commit.as_ref() != Some(&seen.base);
        Ok(StalenessDto {
            stale: head_moved || base_moved,
            head_moved,
            files_changed: base_moved,
            new_commits: None,
        })
    }
}
