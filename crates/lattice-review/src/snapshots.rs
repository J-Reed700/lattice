//! Rounds: making a review's first, appending the next, and saying when the
//! repository has moved on from the latest (design §4.3, §7.1).
//!
//! A review is pinned. Nothing here runs by itself: a round is made when the
//! person asks (create, refresh, a new comparison), and every discussion is
//! re-anchored in the same unit of work that writes it, so a crash never
//! leaves a round whose discussions are anchored to the one before. The
//! versions of files that git does not keep (the staged files, the files on
//! disk) that the round read are written in that unit of work too (`kept`),
//! and the old text a discussion is followed from is read from them when git
//! has none.

use super::errors::{needs_code_host, review_not_found};
use super::fingerprint::SnapshotFingerprint;
use super::globs::GlobSet;
use super::kept::{self, Keep, KeptBlob};
use super::reanchor::{reanchor_discussions, Reanchoring};
use super::repository::{self, ReviewRecord, SnapshotAppend, SnapshotRecord};
use super::service::{blocking, folder_key, fresh_id, root_key, validated_title, GitReviewService};
use super::session::{Captured, ReviewSession};
use super::sources;
use lattice_core::application::contracts::git_review::{
    GitReviewDto, RefreshOutcomeDto, StalenessDto,
};
use lattice_core::domain::git_review::comparison::default_title;
use lattice_core::domain::git_review::{
    BlobId, ComparisonSpec, DiscussionId, FileChange, ReviewId, ReviewLens, ReviewState, Side,
    SnapshotId,
};
use lattice_core::shared::{AppError, Result};
use std::collections::HashSet;
use std::sync::Arc;

/// What a refresh found.
enum Round {
    /// Nothing the review shows has changed, so no round is made. Carries
    /// what the repository is like now, for the staleness check to compare
    /// with from here on.
    Unchanged(Box<SnapshotFingerprint>),
    Next {
        captured: Box<Captured>,
        reanchoring: Reanchoring,
        /// The versions of the new round's files that git does not keep.
        kept: Vec<KeptBlob>,
    },
}

impl GitReviewService {
    /// Makes a review of `asked` in the repository at `root`, with its first
    /// round and the default [`ReviewLens::default`].
    pub async fn create(
        &self,
        root: &str,
        asked: ComparisonSpec,
        title: Option<String>,
    ) -> Result<GitReviewDto> {
        self.create_with_lens(Some(root), asked, title, None).await
    }

    /// Makes a review of `asked` (Git repository, document, document
    /// comparison, or Git-less folder), with its first round and optional
    /// [`ReviewLens`].
    pub async fn create_with_lens(
        &self,
        root: Option<&str>,
        asked: ComparisonSpec,
        title: Option<String>,
        lens: Option<ReviewLens>,
    ) -> Result<GitReviewDto> {
        asked.validate()?;
        refuse_change_request(&asked)?;
        let lens = lens.unwrap_or_default();
        lens.validate()?;
        let title = title
            .filter(|title| !title.trim().is_empty())
            .map(|title| validated_title(&title))
            .transpose()?;
        if !asked.is_git() {
            return self.create_non_git(asked, title, lens).await;
        }
        let Some(root) = root.filter(|value| !value.trim().is_empty()) else {
            return Err(AppError::InvalidInput(
                "Choose a folder by its full path.".to_owned(),
            ));
        };
        let session = self.session(root).await?;
        let root = folder_key(&session)?;
        let settings = self.settings(&root).await?;
        let (captured, kept) = self.capture(&session, &asked, &settings).await?;
        let now = self.now();
        let review = ReviewRecord {
            id: fresh_id(ReviewId::parse)?,
            root: Some(root.into_string()),
            title: title
                .unwrap_or_else(|| default_title(&asked, captured.default_branch.as_deref())),
            comparison: asked,
            lens,
            state: ReviewState::Open,
            created_at: now,
            updated_at: now,
        };
        let snapshot = snapshot_record(fresh_id(SnapshotId::parse)?, &review.id, 1, &captured, now);
        let keep = Keep {
            blobs: &kept,
            review_bytes: self.kept_limits.review_bytes,
        };
        repository::create_review(&self.database, &review, &snapshot, &captured.files, &keep)
            .await?;
        self.review_dto(&review.id, StalenessDto::FRESH).await
    }

    async fn create_non_git(
        &self,
        asked: ComparisonSpec,
        title: Option<String>,
        lens: ReviewLens,
    ) -> Result<GitReviewDto> {
        let documents = self.documents_port()?;
        let sink = sources::BlobSink::for_new_review(self.kept_limits.folder_batch_bytes);
        let captured = sources::capture_non_git(
            &asked,
            documents.as_ref(),
            self.diff_port().as_ref(),
            None,
            sink,
        )
        .await?;
        let now = self.now();
        let review = ReviewRecord {
            id: fresh_id(ReviewId::parse)?,
            root: captured.root,
            title: title.unwrap_or_else(|| default_title(&asked, None)),
            comparison: asked,
            lens,
            state: ReviewState::Open,
            created_at: now,
            updated_at: now,
        };
        let snapshot = SnapshotRecord {
            id: fresh_id(SnapshotId::parse)?,
            review_id: review.id.clone(),
            sequence: 1,
            base_commit: None,
            merge_base: None,
            head_kind: captured.head_kind,
            head_commit: None,
            fingerprint: captured.fingerprint,
            truncated: captured.truncated,
            created_at: now,
        };
        let (inline_blobs, spooled_blobs) = captured.blobs.into_parts();
        let keep = Keep {
            blobs: &inline_blobs,
            review_bytes: self.kept_limits.review_bytes,
        };
        repository::create_review(&self.database, &review, &snapshot, &captured.files, &keep)
            .await?;
        if let Some(spool) = spooled_blobs {
            if let Err(error) = spool
                .flush_to_database(&self.database, &review.id, now)
                .await
            {
                let _ = repository::delete_review(&self.database, &review.id).await;
                return Err(error);
            }
        }
        self.review_dto(&review.id, StalenessDto::FRESH).await
    }

    /// Resolves the comparison again and, when what it shows has changed,
    /// makes the next round, moving every discussion with it.
    pub async fn refresh(&self, id: &ReviewId) -> Result<RefreshOutcomeDto> {
        // A review of a change request reads the request again from its host.
        if let Some(outcome) = self.refresh_change_request(id).await? {
            return Ok(outcome);
        }
        self.next_round(id, None).await
    }

    /// Changes what the review compares and makes a round of it.
    pub async fn set_comparison(
        self: &Arc<Self>,
        id: &ReviewId,
        asked: ComparisonSpec,
    ) -> Result<RefreshOutcomeDto> {
        asked.validate()?;
        refuse_change_request(&asked)?;
        let outcome = self.next_round(id, Some(asked)).await?;
        // What is watched depends on the kind of head the comparison has.
        self.rewatch(id).await;
        Ok(outcome)
    }

    async fn next_round(
        &self,
        id: &ReviewId,
        asked: Option<ComparisonSpec>,
    ) -> Result<RefreshOutcomeDto> {
        let (review, latest) = repository::review_with_latest(&self.database, id)
            .await?
            .ok_or_else(review_not_found)?;
        if let Some(next_spec) = asked.as_ref() {
            review.comparison.check_replaceable_with(next_spec)?;
        }
        let comparison = asked.unwrap_or_else(|| review.comparison.clone());
        let comparison_changes = comparison != review.comparison;
        if !comparison.is_git() {
            return self
                .next_non_git_round(&review, &latest, comparison, comparison_changes)
                .await;
        }
        let session = self.session_for(&review).await?;
        let settings = self.settings(&folder_key(&session)?).await?;
        let stored = repository::review_discussions(&self.database, id).await?;
        let read: Vec<DiscussionId> = stored
            .iter()
            .map(|discussion| discussion.id.clone())
            .collect();
        let before = repository::snapshot_files(&self.database, &latest.id).await?;
        let next = fresh_id(SnapshotId::parse)?;
        let globs = GlobSet::compile(&settings.generated_globs)?;
        // The versions the discussions were made on, where git no longer has
        // them: the old text their lines are followed from (design §7.1).
        let anchored: Vec<BlobId> = stored
            .iter()
            .filter_map(|discussion| discussion.anchor.blob.clone())
            .collect();
        let session = self.session_keeping(&session, id, &anchored).await?;
        let round = {
            let (session, comparison, next) =
                (Arc::clone(&session), comparison.clone(), next.clone());
            let (default_base, budget) = (settings.default_base.clone(), self.stats_budget);
            let limits = self.kept_limits;
            let latest = latest.clone();
            blocking(move || {
                let captured =
                    session.capture(&comparison, default_base.as_ref(), &globs, budget)?;
                if !comparison_changes && unchanged(&latest, &before, &captured) {
                    return Ok(Round::Unchanged(Box::new(captured.fingerprint)));
                }
                let sources = captured.resolved.sources();
                // The repository holds every version these discussions were
                // made on, or the review kept it: no host is asked for one.
                let reanchoring =
                    reanchor_discussions(&session, &stored, &captured.files, &sources, &next, None);
                let kept = kept::collect(&session, &sources, &captured.files, &limits);
                Ok(Round::Next {
                    captured: Box::new(captured),
                    reanchoring,
                    kept,
                })
            })
            .await?
        };
        let (captured, reanchoring, kept) = match round {
            Round::Next {
                captured,
                reanchoring,
                kept,
            } => (captured, reanchoring, kept),
            Round::Unchanged(fingerprint) => {
                // The files on disk or the index moved without changing what
                // the review shows (a file touched, a change staged): the
                // round stands, and the repository stops being ahead of it.
                let current = fingerprint.encode();
                if current != latest.fingerprint {
                    repository::update_fingerprint(&self.database, &latest.id, &current).await?;
                }
                return Ok(RefreshOutcomeDto {
                    review: self.review_dto(id, StalenessDto::FRESH).await?,
                    moved: 0,
                    outdated: 0,
                    file_gone: 0,
                });
            }
        };
        let now = self.now();
        let title = comparison_changes
            .then(|| retitled(&review, &comparison, captured.default_branch.as_deref()))
            .flatten();
        let snapshot = snapshot_record(next, id, latest.sequence.saturating_add(1), &captured, now);
        let keep = Keep {
            blobs: &kept,
            review_bytes: self.kept_limits.review_bytes,
        };
        repository::append_snapshot(
            &self.database,
            &SnapshotAppend {
                review: id,
                snapshot: &snapshot,
                files: &captured.files,
                comparison: comparison_changes.then_some(&comparison),
                root: None,
                title: title.as_deref(),
                anchors: &reanchoring.updates,
                discussions_read: &read,
                keep: &keep,
                now,
            },
        )
        .await?;
        Ok(RefreshOutcomeDto {
            review: self.review_dto(id, StalenessDto::FRESH).await?,
            moved: reanchoring.moved,
            outdated: reanchoring.outdated,
            file_gone: reanchoring.file_gone,
        })
    }

    /// Resolves `asked` in `session` and reads the round it makes, with the
    /// repository's generated-file globs, and the versions of its files that
    /// git does not keep.
    async fn capture(
        &self,
        session: &Arc<ReviewSession>,
        asked: &ComparisonSpec,
        settings: &repository::RepositorySettings,
    ) -> Result<(Captured, Vec<KeptBlob>)> {
        let globs = GlobSet::compile(&settings.generated_globs)?;
        let (session, asked) = (Arc::clone(session), asked.clone());
        let (default_base, budget) = (settings.default_base.clone(), self.stats_budget);
        let limits = self.kept_limits;
        blocking(move || {
            let captured = session.capture(&asked, default_base.as_ref(), &globs, budget)?;
            let kept = kept::collect(
                &session,
                &captured.resolved.sources(),
                &captured.files,
                &limits,
            );
            Ok((captured, kept))
        })
        .await
    }

    /// Refreshes or switches a non-Git review (document, document comparison,
    /// folder baseline, or folder comparison) and re-anchors its discussions
    /// atomically using `kept_blobs`.
    async fn next_non_git_round(
        &self,
        review: &ReviewRecord,
        latest: &SnapshotRecord,
        comparison: ComparisonSpec,
        comparison_changes: bool,
    ) -> Result<RefreshOutcomeDto> {
        let documents = self.documents_port()?;
        let stored = repository::review_discussions(&self.database, &review.id).await?;
        let discussed_paths: HashSet<lattice_core::domain::git_review::RepoPath> = stored
            .iter()
            .map(|discussion| discussion.anchor.path.clone())
            .collect();
        let same_folder_baseline = !comparison_changes
            && matches!(
                (&review.comparison, &comparison),
                (
                    ComparisonSpec::FolderBaseline { root: prev },
                    ComparisonSpec::FolderBaseline { root: next },
                ) if prev == next
            );
        let baseline_files = if same_folder_baseline {
            repository::latest_folder_baseline_files(&self.database, &review.id).await?
        } else {
            None
        };
        let baseline_ref = baseline_files
            .as_deref()
            .map(|files| sources::FolderBaselineInput {
                files,
                discussed_paths: &discussed_paths,
                db: &self.database,
                review_id: &review.id,
            });
        let now = self.now();
        let sink = sources::BlobSink::for_existing_review(
            &self.database,
            &review.id,
            now,
            self.kept_limits.folder_batch_bytes,
        );
        let captured = sources::capture_non_git(
            &comparison,
            documents.as_ref(),
            self.diff_port().as_ref(),
            baseline_ref,
            sink,
        )
        .await?;
        if !comparison_changes
            && same_non_git_fingerprint(&latest.fingerprint, &captured.fingerprint)
        {
            return Ok(RefreshOutcomeDto {
                review: self.review_dto(&review.id, StalenessDto::FRESH).await?,
                moved: 0,
                outdated: 0,
                file_gone: 0,
            });
        }

        let (inline_blobs, _) = captured.blobs.into_parts();
        let read: Vec<DiscussionId> = stored
            .iter()
            .map(|discussion| discussion.id.clone())
            .collect();
        let next = fresh_id(SnapshotId::parse)?;
        let reanchoring = if stored.is_empty() {
            Reanchoring::default()
        } else {
            let anchored_blobs: HashSet<BlobId> = stored
                .iter()
                .filter_map(|discussion| discussion.anchor.blob.clone())
                .collect();
            let mut needed_set: HashSet<BlobId> = anchored_blobs.clone();
            for file in &captured.files {
                let touches_discussion = discussed_paths.contains(&file.path)
                    || file
                        .renamed_from()
                        .is_some_and(|old| discussed_paths.contains(old))
                    || discussed_paths.contains(file.path_on(Side::Base))
                    || file
                        .new
                        .as_ref()
                        .is_some_and(|new| anchored_blobs.contains(&new.id));
                if touches_discussion {
                    if let Some(old) = &file.old {
                        needed_set.insert(old.id.clone());
                    }
                    if let Some(new) = &file.new {
                        needed_set.insert(new.id.clone());
                    }
                }
            }
            let needed_blobs: Vec<BlobId> = needed_set.iter().cloned().collect();
            let mut kept_texts =
                repository::kept_texts(&self.database, &review.id, &needed_blobs).await?;
            for blob in &inline_blobs {
                if needed_set.contains(&blob.id) {
                    kept_texts.insert(blob.id.clone(), blob.text.clone());
                }
            }
            let session = self.kept_only_session(kept_texts);
            let files = captured.files.clone();
            let next_id = next.clone();
            blocking(move || {
                Ok(reanchor_discussions(
                    &session,
                    &stored,
                    &files,
                    &sources::non_git_sources(),
                    &next_id,
                    None,
                ))
            })
            .await?
        };
        let title = comparison_changes
            .then(|| retitled(review, &comparison, None))
            .flatten();
        let snapshot = SnapshotRecord {
            id: next,
            review_id: review.id.clone(),
            sequence: latest.sequence.saturating_add(1),
            base_commit: None,
            merge_base: None,
            head_kind: captured.head_kind,
            head_commit: None,
            fingerprint: captured.fingerprint,
            truncated: captured.truncated,
            created_at: now,
        };
        let keep = Keep {
            blobs: &inline_blobs,
            review_bytes: self.kept_limits.review_bytes,
        };
        repository::append_snapshot(
            &self.database,
            &SnapshotAppend {
                review: &review.id,
                snapshot: &snapshot,
                files: &captured.files,
                comparison: comparison_changes.then_some(&comparison),
                root: comparison_changes.then_some(captured.root.as_deref()),
                title: title.as_deref(),
                anchors: &reanchoring.updates,
                discussions_read: &read,
                keep: &keep,
                now,
            },
        )
        .await?;
        Ok(RefreshOutcomeDto {
            review: self.review_dto(&review.id, StalenessDto::FRESH).await?,
            moved: reanchoring.moved,
            outdated: reanchoring.outdated,
            file_gone: reanchoring.file_gone,
        })
    }

    /// Whether the repository has moved on from the round, and how: a head
    /// that is another commit (with how many new commits it has), or a base,
    /// staged files or files on disk that differ.
    ///
    /// A comparison that no longer resolves (the branch was deleted, the
    /// folder is gone) counts as stale, so the page offers the refresh that
    /// explains why.
    pub(super) async fn staleness(
        &self,
        review: &ReviewRecord,
        snapshot: &SnapshotRecord,
    ) -> Result<StalenessDto> {
        if !review.comparison.is_git() {
            return Ok(StalenessDto::FRESH);
        }
        if let ComparisonSpec::ChangeRequest(request) = &review.comparison {
            return self
                .change_request_staleness(review, snapshot, request)
                .await;
        }
        let Some(stored) = SnapshotFingerprint::parse(&snapshot.fingerprint) else {
            return Ok(unresolvable());
        };
        // A folder that is gone (or no longer a repository) leaves the review
        // readable from what it stored; it is only that it can't be compared.
        let session = match self.session_for(review).await {
            Ok(session) => session,
            Err(error) => {
                tracing::debug!(%error, "A review's repository can't be opened, so it can't be compared");
                return Ok(unresolvable());
            }
        };
        // Without a folder there is nothing to compare the round with.
        let Some(root) = session.root().map(root_key) else {
            return Ok(unresolvable());
        };
        let settings = self.settings(&root).await?;
        let comparison = review.comparison.clone();
        blocking(move || {
            let now = session
                .resolve(&comparison, settings.default_base.as_ref())
                .and_then(|resolved| session.fingerprint(&resolved));
            let now = match now {
                Ok(now) => now,
                Err(error) => {
                    tracing::debug!(%error, "A review's comparison no longer resolves");
                    return Ok(unresolvable());
                }
            };
            let moved = stored.moved_since(&now);
            let new_commits = match (moved.head, &stored.head_commit, &now.head_commit) {
                (true, Some(before), Some(after)) => session.commits_since(before, after).ok(),
                _ => None,
            };
            Ok(StalenessDto {
                stale: moved.head || moved.files,
                head_moved: moved.head,
                files_changed: moved.files,
                new_commits,
            })
        })
        .await
    }
}

/// Compares two non-Git snapshot fingerprints, treating `folder-base:<hash>`
/// (clean baseline capture) and `folder:<hash>` (refresh capture) as identical
/// when the tree hash matches so an unchanged refresh stays on the current
/// round.
fn same_non_git_fingerprint(stored: &str, current: &str) -> bool {
    fn normalize(fp: &str) -> Option<&str> {
        fp.strip_prefix("folder-base:")
            .or_else(|| fp.strip_prefix("folder:"))
    }
    match (normalize(stored), normalize(current)) {
        (Some(a), Some(b)) => a == b,
        _ => stored == current,
    }
}

/// The title a new comparison gives the review, when the old one's own title
/// is still what it was made with: a review the person named keeps its name.
fn retitled(
    review: &ReviewRecord,
    new: &ComparisonSpec,
    default_branch: Option<&str>,
) -> Option<String> {
    (review.title == default_title(&review.comparison, default_branch))
        .then(|| default_title(new, default_branch))
}

/// A change request needs a code host, which this build has none of.
fn refuse_change_request(asked: &ComparisonSpec) -> Result<()> {
    match asked {
        ComparisonSpec::ChangeRequest(_) => Err(needs_code_host()),
        _ => Ok(()),
    }
}

/// What a review says when what it compares cannot be looked at now.
fn unresolvable() -> StalenessDto {
    StalenessDto {
        stale: true,
        head_moved: false,
        files_changed: true,
        new_commits: None,
    }
}

fn snapshot_record(
    id: SnapshotId,
    review: &ReviewId,
    sequence: u32,
    captured: &Captured,
    now: i64,
) -> SnapshotRecord {
    SnapshotRecord {
        id,
        review_id: review.clone(),
        sequence,
        base_commit: captured.resolved.base_commit.clone(),
        merge_base: captured.resolved.merge_base.clone(),
        head_kind: captured.resolved.head_kind,
        head_commit: captured.resolved.head_commit.clone(),
        fingerprint: captured.fingerprint.encode(),
        truncated: captured.truncated,
        created_at: now,
    }
}

/// The round a refresh found is the latest one: the same commits on both
/// sides and the same changed files with the same versions of each, read the
/// same way.
fn unchanged(latest: &SnapshotRecord, before: &[FileChange], captured: &Captured) -> bool {
    let resolved = &captured.resolved;
    latest.base_commit == resolved.base_commit
        && latest.merge_base == resolved.merge_base
        && latest.head_commit == resolved.head_commit
        && latest.head_kind == resolved.head_kind
        && before.len() == captured.files.len()
        && before.iter().zip(&captured.files).all(|(old, new)| {
            old.path == new.path
                && old.old_path == new.old_path
                && old.status == new.status
                && old.old == new.old
                && old.new == new.new
                // The same versions of the same files, read as generated or
                // binary differently (new globs, a changed .gitattributes),
                // are a different round to look at.
                && old.generated == new.generated
                && old.binary == new.binary
        })
}
