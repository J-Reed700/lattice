//! What changed in a file between two rounds: its version at the head of an
//! earlier round against its version at the head of the latest (design §4.3,
//! §9.2 `git_review_interdiff`).
//!
//! It is the file diff over a different pair of sides. The two versions are
//! read, diffed and cached exactly as a round's own file is
//! (`ReviewSession::file_diff`: the same options, the same bounds, the same
//! cache keyed by the two blobs), so a column shows both comparisons the same
//! way.
//!
//! A head is a commit, which git keeps, or the staged files or the files on
//! disk, which it does not: the next edit overwrites them. A round made from
//! those kept the text of what it read (`kept`), so the earlier version is
//! found there, and the latest round's version is read from there too, which is
//! also how it stays the round's own after the files change. A version that
//! was never kept, because it is binary, generated or too large, or because the
//! review ran out of room, is not guessed at: the comparison says it cannot be
//! made, and why.

use super::errors::{file_not_in_round, review_not_found, unreadable};
use super::fingerprint::{is_kept, SnapshotFingerprint, Sources};
use super::kept::{BLOB_MAX_BYTES, REVIEW_MAX_BYTES};
use super::repository;
use super::service::{blocking, GitReviewService};
use super::session::ReviewSession;
use super::sources;
use lattice_core::application::contracts::git_review::{FileDiffDto, FileSideDto, TextDiffDto};
use lattice_core::application::ports::git_repository::{
    ChangeOptions, FileChangeRecord, GitDiffPort, ReadLimits, RenameOptions, TreeSource,
};
use lattice_core::domain::git_review::{
    BlobId, BlobRef, ChangeKind, ChangeStatus, CommitId, ComparisonSpec, DiffOptions, FileChange,
    HeadKind, RepoPath, ReviewId, Side,
};
use lattice_core::shared::{AppError, Result};
use tracing::debug;

/// A file as it was at the head of the earlier round.
struct Earlier {
    /// The name it had then; another one when it was renamed since.
    path: RepoPath,
    /// `None` when the file did not exist yet.
    blob: Option<BlobRef>,
    /// How alike the two names' files are, for a rename.
    similarity: Option<u8>,
    /// Where that version is read from: a commit, or the staged files or the
    /// files on disk, where only a kept copy can still give it.
    tree: TreeSource,
}

impl GitReviewService {
    /// `path` at the head of round `from_sequence` against `path` at the head
    /// of the review's latest round, under `options`. `extended` reads past
    /// the usual size limit, as it does for a round's own file.
    ///
    /// `path` is the file's name in the latest round. When the file had
    /// another name at the earlier head, that is the one its old version is
    /// read under. (A rename is followed where git can say so: from a round
    /// whose head is a commit. For one made from the files on disk, the round
    /// listed the file under the names it had then.)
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
        let file = repository::snapshot_file(&self.database, &latest.id, path)
            .await?
            .ok_or_else(|| file_not_in_round(path))?;
        let limits = if extended {
            ReadLimits::EXTENDED
        } else {
            ReadLimits::DEFAULT
        };
        if !record.comparison.is_git() {
            return self
                .interdiff_non_git(
                    review,
                    &record.comparison,
                    &from.snapshot,
                    from_sequence,
                    &file,
                    path,
                    options,
                    limits,
                )
                .await;
        }
        let before = sources_of(&from.fingerprint)?;
        let after = sources_of(&latest.fingerprint)?;
        // A round made from the staged files or the files on disk lists the
        // versions it read, and that list is where its version of this file is
        // found. A commit says for itself.
        let listed = match from.head_kind {
            HeadKind::Commit => Vec::new(),
            HeadKind::Index | HeadKind::Worktree => {
                repository::snapshot_files(&self.database, &from.snapshot).await?
            }
        };
        let wanted: Vec<BlobId> = [
            file.new.as_ref(),
            listed
                .iter()
                .find(|earlier| &earlier.path == path)
                .and_then(|earlier| earlier.new.as_ref()),
        ]
        .into_iter()
        .flatten()
        .map(|blob| blob.id.clone())
        .collect();
        let session = self.session_for(&record).await?;
        let session = self.session_keeping(&session, review, &wanted).await?;
        let path = path.clone();
        let (path, diff) = blocking(move || {
            let earlier = match from.head_kind {
                HeadKind::Commit => {
                    let commit = from
                        .head_commit
                        .as_ref()
                        .ok_or_else(|| unreadable("round", "a head commit that is not named"))?;
                    earlier_in_commit(&session, commit, &after.head, &path, file.new.is_some())?
                }
                HeadKind::Index | HeadKind::Worktree => {
                    earlier_on_disk(&session, &before, &listed, &path, from_sequence)?
                }
            };
            let sides = Sources {
                base: earlier.tree.clone(),
                head: after.head.clone(),
            };
            // What the path's attributes say, not the latest round's own flag:
            // that one is also set when the round's base version is binary,
            // which says nothing of these two versions (a binary file that was
            // replaced by text before the earlier round).
            let binary = session
                .git()
                .and_then(|git| git.attributes(&path))
                .is_ok_and(|attributes| !attributes.diff);
            let between = FileChange {
                status: status_between(&earlier, file.new.as_ref()),
                old_path: (earlier.path != path).then(|| earlier.path.clone()),
                old: earlier.blob.clone(),
                new: file.new.clone(),
                path,
                stats: None,
                whitespace_only: None,
                binary,
                generated: file.generated,
                language: file.language.clone(),
            };
            // A version of the files on disk or the staged files that is not
            // kept can be read only while those files still hold exactly it.
            if earlier.blob.is_some()
                && !is_kept(&earlier.tree)
                && session
                    .side_text_within(&earlier.tree, &between, Side::Base, &limits)
                    .is_none()
            {
                return Err(not_kept(from_sequence, &between.path));
            }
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

    #[allow(clippy::too_many_arguments)]
    async fn interdiff_non_git(
        &self,
        review: &ReviewId,
        comparison: &ComparisonSpec,
        from_snapshot: &lattice_core::domain::git_review::SnapshotId,
        from_sequence: u32,
        file: &FileChange,
        path: &RepoPath,
        options: DiffOptions,
        limits: ReadLimits,
    ) -> Result<FileDiffDto> {
        let mut earlier = repository::snapshot_file(&self.database, from_snapshot, path).await?;
        if earlier.is_none()
            && from_sequence > 1
            && matches!(comparison, ComparisonSpec::FolderBaseline { .. })
        {
            if let Some(baseline) =
                repository::snapshot_files_by_sequence(&self.database, review, 1).await?
            {
                earlier = baseline
                    .into_iter()
                    .find(|candidate| &candidate.path == path);
            }
        }
        let earlier_blob = earlier.as_ref().and_then(|row| row.new.clone());
        let earlier_binary = earlier.as_ref().is_some_and(|row| row.binary);
        let wanted: Vec<BlobId> = [earlier_blob.as_ref(), file.new.as_ref()]
            .into_iter()
            .flatten()
            .map(|blob| blob.id.clone())
            .collect();
        let kept = repository::kept_texts(&self.database, review, &wanted).await?;
        let session = self.kept_only_session(kept);
        let between = FileChange {
            status: match (&earlier_blob, &file.new) {
                (None, Some(_)) => ChangeStatus::Added,
                (Some(_), None) => ChangeStatus::Deleted,
                _ => ChangeStatus::Modified,
            },
            old_path: None,
            old: earlier_blob,
            new: file.new.clone(),
            path: path.clone(),
            stats: None,
            whitespace_only: None,
            binary: earlier_binary || file.binary,
            generated: file.generated,
            language: file.language.clone(),
        };
        let path_owned = path.clone();
        let diff = blocking(move || {
            session.file_diff(&sources::non_git_sources(), &between, &options, &limits)
        })
        .await?;
        Ok(FileDiffDto {
            path: path_owned.as_str().to_owned(),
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

/// Where a round's two sides were, from what it recorded.
fn sources_of(fingerprint: &str) -> Result<Sources> {
    SnapshotFingerprint::parse(fingerprint)
        .map(|fingerprint| fingerprint.sources())
        .ok_or_else(|| unreadable("round", "its fingerprint"))
}

/// The file at the commit `before`: under the name it has now, or, when
/// nothing is there and the file exists now, under the name git's rename
/// detection says it had between that commit and the latest head. A file that
/// exists under neither is new since that round.
fn earlier_in_commit(
    session: &ReviewSession,
    before: &CommitId,
    after: &TreeSource,
    path: &RepoPath,
    exists_now: bool,
) -> Result<Earlier> {
    let tree = TreeSource::Commit(before.clone());
    if let Some(entry) = session.entry_at(before, path)? {
        return Ok(Earlier {
            path: path.clone(),
            blob: Some(entry),
            similarity: None,
            tree,
        });
    }
    // Rename detection is git's, and best effort: a review with no folder, or
    // whose clone does not have these commits (a change request's are not all
    // fetched), can't follow a file that was renamed between the rounds, so
    // the file reads as new.
    if let (true, Ok(git)) = (exists_now, session.git()) {
        let renamed = renamed_since(git, before, after, path)
            .inspect_err(|error| debug!(%error, "Could not look for a rename between two rounds"))
            .ok()
            .flatten();
        if let Some(record) = renamed {
            if let Some(old_path) = record.old_path {
                return Ok(Earlier {
                    path: old_path,
                    blob: record.old,
                    similarity: record.status.similarity(),
                    tree,
                });
            }
        }
    }
    Ok(Earlier {
        path: path.clone(),
        blob: None,
        similarity: None,
        tree,
    })
}

/// The change that renamed a file to `path` between the commit `before` and the
/// latest head, if git's rename detection finds one.
///
/// Only a file that is gone at `after` can have been renamed to `path`, and
/// which files are gone is a plain comparison of the two trees. Pairing a gone
/// file with a new one by how alike they are is far costlier, so it is done
/// only when something is gone: a file added since is the common case, and it
/// has no earlier name to look for. Copies are not looked for, since a copy
/// leaves its source where it was.
fn renamed_since(
    git: &dyn GitDiffPort,
    before: &CommitId,
    after: &TreeSource,
    path: &RepoPath,
) -> Result<Option<FileChangeRecord>> {
    let (from, to) = (TreeSource::Commit(before.clone()), after.clone());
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

/// The file at the head of a round made from the staged files or the files on
/// disk, from the files that round listed. A file it did not list was the same
/// as at its base, which git has when the base is a commit. A file it listed
/// as renamed away from `path` is not there under that name. A round whose
/// base was the staged files kept nothing of the files it did not list, so a
/// file it did not list cannot be read as it was.
fn earlier_on_disk(
    session: &ReviewSession,
    sources: &Sources,
    listed: &[FileChange],
    path: &RepoPath,
    from_sequence: u32,
) -> Result<Earlier> {
    let here = |blob: Option<BlobRef>, tree: TreeSource| Earlier {
        path: path.clone(),
        blob,
        similarity: None,
        tree,
    };
    if let Some(row) = listed.iter().find(|row| &row.path == path) {
        return Ok(here(row.new.clone(), sources.head.clone()));
    }
    let renamed_away = listed
        .iter()
        .any(|row| row.status.kind() == ChangeKind::Renamed && row.old_path.as_ref() == Some(path));
    match &sources.base {
        _ if renamed_away => Ok(here(None, TreeSource::Empty)),
        TreeSource::Commit(base) => Ok(here(
            session.entry_at(base, path)?,
            TreeSource::Commit(base.clone()),
        )),
        TreeSource::Empty => Ok(here(None, TreeSource::Empty)),
        // The staged files were this round's base, and nothing kept says what
        // they held for a file the round did not list.
        TreeSource::Index | TreeSource::Worktree { .. } => Err(not_kept(from_sequence, path)),
    }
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

fn not_kept(from_sequence: u32, path: &RepoPath) -> AppError {
    AppError::InvalidState(format!(
        "Round {from_sequence}'s version of {path} wasn't kept, so it can't be compared with the latest round. \
         Lattice keeps a file it read from your working folder only while the review has room for it \
         ({} MiB for the review, {} MiB for one file), and never a binary or generated one.",
        REVIEW_MAX_BYTES / (1024 * 1024),
        BLOB_MAX_BYTES / (1024 * 1024),
    ))
}
