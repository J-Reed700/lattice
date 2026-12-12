//! What changed in a file between two rounds: its version at the head of an
//! earlier round against its version at the head of the latest (design §4.3,
//! §9.2 `git_review_interdiff`).
//!
//! It is the file diff over a different pair of sides. The two versions are
//! read, diffed and cached exactly as a round's own file is
//! (`ReviewSession::file_diff`: the same options, the same bounds, the same
//! cache keyed by the two blobs), so a column shows both comparisons the same
//! way. Only commits can be compared: git keeps them, and keeps nothing of the
//! files on disk or the staged files an earlier round was made from.

use super::errors::{file_not_in_round, review_not_found};
use super::fingerprint::Sources;
use super::repository;
use super::service::{blocking, GitReviewService};
use lattice_core::application::contracts::git_review::{FileDiffDto, FileSideDto, TextDiffDto};
use lattice_core::application::ports::git_repository::{
    ChangeOptions, FileChangeRecord, GitRepositoryPort, ReadLimits, RenameOptions, TreeSource,
};
use lattice_core::domain::git_review::{
    BlobRef, ChangeKind, ChangeStatus, CommitId, DiffOptions, FileChange, HeadKind, RepoPath,
    ReviewId,
};
use lattice_core::shared::{AppError, Result};

/// A file as it was at the head of the earlier round.
struct Earlier {
    /// The name it had then; another one when it was renamed since.
    path: RepoPath,
    /// `None` when the file did not exist yet.
    blob: Option<BlobRef>,
    /// How alike the two names' files are, for a rename.
    similarity: Option<u8>,
}

impl GitReviewService {
    /// `path` at the head of round `from_sequence` against `path` at the head
    /// of the review's latest round, under `options`. `extended` reads past
    /// the usual size limit, as it does for a round's own file.
    ///
    /// `path` is the file's name in the latest round. When the file had
    /// another name at the earlier head, that is the one its old version is
    /// read under.
    pub async fn interdiff(
        &self,
        review: &ReviewId,
        path: &RepoPath,
        from_sequence: u32,
        options: DiffOptions,
        extended: bool,
    ) -> Result<FileDiffDto> {
        let (record, latest) = repository::review_with_latest(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        if from_sequence >= latest.sequence {
            return Err(AppError::InvalidInput(
                "Pick a round before the latest one to compare it with.".to_owned(),
            ));
        }
        let from = repository::round_head(&self.database, review, from_sequence)
            .await?
            .ok_or_else(|| {
                AppError::NotFound(format!("This review has no round {from_sequence}."))
            })?;
        let before = commit_head(from.head_kind, from.head_commit).ok_or_else(|| {
            AppError::InvalidState(
                "This round's files on disk weren't kept, so it can't be compared with the latest round."
                    .to_owned(),
            )
        })?;
        let after = commit_head(latest.head_kind, latest.head_commit.clone()).ok_or_else(|| {
            AppError::InvalidState(
                "The latest round shows the files on disk, so an earlier round can't be compared with it."
                    .to_owned(),
            )
        })?;
        let file = repository::snapshot_file(&self.database, &latest.id, path)
            .await?
            .ok_or_else(|| file_not_in_round(path))?;
        let session = self.session_for(&record).await?;
        let limits = if extended {
            ReadLimits::EXTENDED
        } else {
            ReadLimits::DEFAULT
        };
        let path = path.clone();
        let (path, diff) = blocking(move || {
            let earlier = earlier_version(
                session.repository(),
                &before,
                &after,
                &path,
                file.new.is_some(),
            )?;
            let sides = Sources {
                base: TreeSource::Commit(before),
                head: TreeSource::Commit(after),
            };
            // What the path's attributes say, not the latest round's own flag:
            // that one is also set when the round's base version is binary,
            // which says nothing of these two versions (a binary file that was
            // replaced by text before the earlier round).
            let binary = session
                .repository()
                .attributes(&path)
                .is_ok_and(|attributes| !attributes.diff);
            let between = FileChange {
                status: status_between(&earlier, file.new.as_ref()),
                old_path: (earlier.path != path).then(|| earlier.path.clone()),
                old: earlier.blob,
                new: file.new.clone(),
                path,
                stats: None,
                whitespace_only: None,
                binary,
                generated: file.generated,
                language: file.language.clone(),
            };
            let diff = session.file_diff(&sides, &between, &options, &limits)?;
            Ok((between.path, diff))
        })
        .await?;
        Ok(FileDiffDto {
            path: path.as_str().to_owned(),
            base: diff
                .base
                .as_ref()
                .map(|side| FileSideDto::new(side, diff.lfs)),
            head: diff
                .head
                .as_ref()
                .map(|side| FileSideDto::new(side, diff.lfs)),
            diff: TextDiffDto::from(&diff.diff),
        })
    }
}

/// The commit a head is, when it is one git keeps.
fn commit_head(kind: HeadKind, commit: Option<CommitId>) -> Option<CommitId> {
    match kind {
        HeadKind::Commit => commit,
        HeadKind::Index | HeadKind::Worktree => None,
    }
}

/// The file at `before`: under the name it has now, or, when nothing is there
/// and the file exists now, under the name git's rename detection says it had.
/// A file that exists under neither is new since that round.
fn earlier_version(
    git: &dyn GitRepositoryPort,
    before: &CommitId,
    after: &CommitId,
    path: &RepoPath,
    exists_now: bool,
) -> Result<Earlier> {
    if let Some(entry) = git.entry_at(before, path)? {
        return Ok(Earlier {
            path: path.clone(),
            blob: Some(entry),
            similarity: None,
        });
    }
    if exists_now {
        if let Some(record) = renamed_since(git, before, after, path)? {
            if let Some(old_path) = record.old_path {
                return Ok(Earlier {
                    path: old_path,
                    blob: record.old,
                    similarity: record.status.similarity(),
                });
            }
        }
    }
    Ok(Earlier {
        path: path.clone(),
        blob: None,
        similarity: None,
    })
}

/// The change that renamed a file to `path` between the two commits, if git's
/// rename detection finds one.
///
/// Only a file that is gone at `after` can have been renamed to `path`, and
/// which files are gone is a plain comparison of the two trees. Pairing a gone
/// file with a new one by how alike they are is far costlier, so it is done
/// only when something is gone: a file added since is the common case, and it
/// has no earlier name to look for. Copies are not looked for, since a copy
/// leaves its source where it was.
fn renamed_since(
    git: &dyn GitRepositoryPort,
    before: &CommitId,
    after: &CommitId,
    path: &RepoPath,
) -> Result<Option<FileChangeRecord>> {
    let (from, to) = (
        TreeSource::Commit(before.clone()),
        TreeSource::Commit(after.clone()),
    );
    let plain = git.changes(
        &from,
        &to,
        &ChangeOptions {
            renames: None,
            ..ChangeOptions::default()
        },
    )?;
    if !plain
        .files
        .iter()
        .any(|record| record.status.kind() == ChangeKind::Deleted)
    {
        return Ok(None);
    }
    let detected = git.changes(
        &from,
        &to,
        &ChangeOptions {
            renames: Some(RenameOptions {
                copies: false,
                ..RenameOptions::default()
            }),
            ..ChangeOptions::default()
        },
    )?;
    Ok(detected
        .files
        .into_iter()
        .find(|record| &record.path == path && record.status.kind() == ChangeKind::Renamed))
}

/// How the file changed from its earlier version to the latest.
fn status_between(earlier: &Earlier, now: Option<&BlobRef>) -> ChangeStatus {
    match (&earlier.blob, now) {
        (None, Some(_)) => ChangeStatus::Added,
        (Some(_), None) => ChangeStatus::Deleted,
        _ => earlier
            .similarity
            .map_or(ChangeStatus::Modified, |similarity| ChangeStatus::Renamed {
                similarity,
            }),
    }
}
