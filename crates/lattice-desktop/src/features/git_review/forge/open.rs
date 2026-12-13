//! Opening a change request as a review (design §11.2, §11.4, §11.8).
//!
//! The request is read from its host, and its files from the repository on
//! disk when the person has a clone with both commits, from the host's API
//! otherwise. The review, its first round and its link are written in one
//! unit of work. A request that already has a review is opened, not made
//! again; and a review made without a folder gets the folder of a clone the
//! person opens it from later.

use super::refusals::no_change_request_in;
use crate::features::git_review::fingerprint::{SnapshotFingerprint, Sources};
use crate::features::git_review::globs::GlobSet;
use crate::features::git_review::repository::{
    self, LinkState, ReviewRecord, SnapshotRecord, SnapshotSource, StoredValidators,
};
use crate::features::git_review::service::{
    blocking, fresh_id, root_key, GitReviewService, MAX_TITLE_CHARS,
};
use crate::features::git_review::session::{BuiltSnapshot, Resolved, ReviewSession};
use lattice_core::application::contracts::git_review::{GitReviewDto, StalenessDto};
use lattice_core::application::ports::forge::{CrRevisions, Fetched, ForgeReadPort, Validators};
use lattice_core::application::ports::git_repository::{FileChangeRecord, TreeSource};
use lattice_core::domain::git_review::comparison::default_title;
use lattice_core::domain::git_review::filter::{GlobMatcher, NoGlobs};
use lattice_core::domain::git_review::generated::classify;
use lattice_core::domain::git_review::{
    ChangeRequestRef, CommitId, ComparisonSpec, FileChange, HeadKind, ReviewId, ReviewState,
    SnapshotId,
};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::{AppError, Result};
use std::sync::Arc;

/// What the person gave to open: the address of a change request, or which
/// one it is.
#[derive(Debug, Clone)]
pub enum OpenTarget {
    Url(String),
    Ref(ChangeRequestRef),
}

/// A change request's round as read: its files, where from, and what it
/// resolved to.
pub struct ReadRound {
    pub files: Vec<FileChange>,
    pub truncated: bool,
    pub source: SnapshotSource,
    /// The merge base the request is compared from.
    pub base: CommitId,
    /// The request's head.
    pub head: CommitId,
    pub fingerprint: SnapshotFingerprint,
}

impl GitReviewService {
    /// The review of the change request `target` names, made if there is none.
    /// `root` is the folder the person opens it from: it becomes the review's
    /// folder when it is a clone of the request's project.
    pub async fn open_change_request(
        &self,
        target: OpenTarget,
        root: Option<&str>,
    ) -> Result<GitReviewDto> {
        let hub = self.forge_hub()?;
        let cr = match target {
            OpenTarget::Ref(cr) => cr,
            OpenTarget::Url(address) => hub
                .registry(&self.database)
                .await?
                .resolve_url(address.trim())
                .and_then(|location| location.change_request())
                .ok_or_else(|| no_change_request_in(&address))?,
        };
        if let Some(existing) = repository::review_of(&self.database, &cr).await? {
            if let Some(root) = root {
                self.attach_clone(&existing, &cr, root).await;
            }
            return self.get(&existing).await;
        }

        let forge = hub.forge(&self.database, &cr.host).await?;
        let Fetched::Fresh(request, validators) = forge.get(&cr, &Validators::new()).await? else {
            return Err(AppError::InternalError(
                "A code host answered 'not modified' to a request that asked nothing of the kind."
                    .to_owned(),
            ));
        };
        let local = match root {
            Some(root) => self.clone_of(root, &cr).await,
            None => None,
        };
        let globs = self.generated_globs(local.as_ref()).await?;
        let round = self
            .read_round(
                local.as_ref(),
                forge.as_ref(),
                &cr,
                &request.revisions,
                globs,
            )
            .await?;

        let now = self.now();
        let comparison = ComparisonSpec::ChangeRequest(cr.clone());
        let title = request
            .summary
            .title
            .trim()
            .chars()
            .take(MAX_TITLE_CHARS)
            .collect::<String>();
        let review = ReviewRecord {
            id: fresh_id(ReviewId::parse)?,
            root: local
                .as_ref()
                .and_then(|session| session.root())
                .map(|root| root_key(root).into_string()),
            title: if title.is_empty() {
                default_title(&comparison, None)
            } else {
                title
            },
            comparison,
            lens: lattice_core::domain::git_review::ReviewLens::default(),
            state: ReviewState::Open,
            created_at: now,
            updated_at: now,
        };
        let snapshot = snapshot_record(fresh_id(SnapshotId::parse)?, &review.id, 1, &round, now);
        let validators = StoredValidators {
            request: validators,
            threads: Validators::new(),
        };
        let created = repository::create_linked_review(
            &self.database,
            &review,
            &snapshot,
            round.source,
            &round.files,
            &cr,
            &LinkState {
                last_seen: &request,
                validators: &validators,
                synced_at: now,
            },
        )
        .await;
        match created {
            Ok(()) => self.review_dto(&review.id, StalenessDto::FRESH).await,
            // Another window opened the same request meanwhile: that review is
            // the one.
            Err(AppError::Conflict(_)) => match repository::review_of(&self.database, &cr).await? {
                Some(existing) => self.get(&existing).await,
                None => Err(AppError::Conflict(
                    "This change request is already being reviewed.".to_owned(),
                )),
            },
            Err(other) => Err(other),
        }
    }

    /// The change request's files for `revisions`: from `local` when it has
    /// both commits, from `forge` otherwise.
    pub(super) async fn read_round(
        &self,
        local: Option<&Arc<ReviewSession>>,
        forge: &dyn ForgeReadPort,
        cr: &ChangeRequestRef,
        revisions: &CrRevisions,
        globs: Box<dyn GlobMatcher + Send + Sync>,
    ) -> Result<ReadRound> {
        let sides = Sources {
            base: TreeSource::Commit(revisions.base.clone()),
            head: TreeSource::Commit(revisions.head.clone()),
        };
        let fingerprint = SnapshotFingerprint {
            base: sides.base.clone(),
            head: sides.head.clone(),
            head_commit: Some(revisions.head.clone()),
            index: None,
            worktree: None,
        };
        if let Some(session) = local {
            if has_both_commits(session, revisions).await {
                let resolved = Resolved {
                    base: sides.base,
                    head: sides.head,
                    base_commit: Some(revisions.base.clone()),
                    merge_base: Some(revisions.base.clone()),
                    head_kind: HeadKind::Commit,
                    head_commit: Some(revisions.head.clone()),
                };
                let (session, budget) = (Arc::clone(session), self.stats_budget);
                let BuiltSnapshot { files, truncated } =
                    blocking(move || session.build_snapshot(&resolved, globs.as_ref(), budget))
                        .await?;
                return Ok(ReadRound {
                    files,
                    truncated,
                    source: SnapshotSource::Local,
                    base: revisions.base.clone(),
                    head: revisions.head.clone(),
                    fingerprint,
                });
            }
        }
        let listed = forge.files(cr, revisions).await?;
        Ok(ReadRound {
            files: listed
                .files
                .into_iter()
                .map(|record| file_change(record, globs.as_ref()))
                .collect(),
            truncated: listed.truncated || listed.untracked_truncated,
            source: SnapshotSource::Forge,
            base: revisions.base.clone(),
            head: revisions.head.clone(),
            fingerprint,
        })
    }

    /// The generated-file patterns of the repository `local` is, or none.
    pub(super) async fn generated_globs(
        &self,
        local: Option<&Arc<ReviewSession>>,
    ) -> Result<Box<dyn GlobMatcher + Send + Sync>> {
        let Some(root) = local.and_then(|session| session.root()) else {
            return Ok(Box::new(NoGlobs));
        };
        let settings = self.settings(&root_key(root)).await?;
        Ok(Box::new(GlobSet::compile(&settings.generated_globs)?))
    }

    /// The session of `root` when it is a clone of the project `cr` is in:
    /// one of its remotes is on the request's host, at its project.
    pub(super) async fn clone_of(
        &self,
        root: &str,
        cr: &ChangeRequestRef,
    ) -> Option<Arc<ReviewSession>> {
        let session = self.session(root).await.ok()?;
        let registry = self.forge_hub().ok()?.registry(&self.database).await.ok()?;
        let remotes = {
            let session = Arc::clone(&session);
            blocking(move || session.git()?.remotes()).await.ok()?
        };
        remotes
            .iter()
            .any(|remote| {
                registry
                    .resolve_url(&remote.fetch_url)
                    .is_some_and(|place| place.host == cr.host && place.project == cr.project)
            })
            .then_some(session)
    }

    /// Gives a review made without a folder the folder of a clone, when
    /// `root` is one. Failing to is not a failure to open the review.
    async fn attach_clone(&self, review: &ReviewId, cr: &ChangeRequestRef, root: &str) {
        let Some(session) = self.clone_of(root, cr).await else {
            return;
        };
        let Some(root) = session.root().map(root_key) else {
            return;
        };
        if let Err(error) =
            repository::attach_root(&self.database, review, root.as_str(), self.now()).await
        {
            tracing::debug!(%error, "Could not give a review the folder of its clone");
        }
    }
}

/// Whether the repository holds both commits a round compares.
async fn has_both_commits(session: &Arc<ReviewSession>, revisions: &CrRevisions) -> bool {
    let (session, base, head) = (
        Arc::clone(session),
        revisions.base.clone(),
        revisions.head.clone(),
    );
    blocking(move || {
        Ok(session.git().is_ok_and(|repository| {
            repository.commit(&base).is_ok() && repository.commit(&head).is_ok()
        }))
    })
    .await
    .unwrap_or(false)
}

/// A file the host listed, as a round's. What `.gitattributes` says of it is
/// not known without a repository, so it reads as an ordinary text file until
/// it is read.
fn file_change(record: FileChangeRecord, globs: &dyn GlobMatcher) -> FileChange {
    FileChange {
        generated: classify(&record.path, None, globs),
        binary: false,
        language: language_for(record.path.as_str()),
        stats: None,
        whitespace_only: None,
        path: record.path,
        old_path: record.old_path,
        status: record.status,
        old: record.old,
        new: record.new,
    }
}

pub(super) fn snapshot_record(
    id: SnapshotId,
    review: &ReviewId,
    sequence: u32,
    round: &ReadRound,
    now: i64,
) -> SnapshotRecord {
    SnapshotRecord {
        id,
        review_id: review.clone(),
        sequence,
        base_commit: Some(round.base.clone()),
        merge_base: Some(round.base.clone()),
        head_kind: HeadKind::Commit,
        head_commit: Some(round.head.clone()),
        fingerprint: round.fingerprint.encode(),
        truncated: round.truncated,
        created_at: now,
    }
}
