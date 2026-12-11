//! A file's diff in a round, a file at another commit, and "viewed" marks
//! (design §6.5, §6.6, §7.2).
//!
//! A round whose sides are commits can be read again at any time. One whose
//! sides are the staged files or the files on disk can only be read while it
//! is the latest, because git keeps neither. Even then a version is shown only
//! while it is the one the round recorded (the same id); an edit made since
//! is refused until the review is refreshed, so the diff under the cursor
//! never changes by itself. (Keeping the versions is later work.)

use super::errors::{file_not_in_round, review_not_found, snapshot_not_found, unreadable};
use super::fingerprint::SnapshotFingerprint;
use super::repository::{self, FileStats};
use super::service::{blocking, GitReviewService};
use super::session::{Measured, ReviewSession};
use lattice_core::application::contracts::git_review::{FileDiffDto, FileSideDto, TextDiffDto};
use lattice_core::application::ports::git_repository::{FileText, ReadLimits};
use lattice_core::domain::git_review::{
    ChangeKind, DiffOptions, FileChange, RepoPath, RevSpec, ReviewId, SnapshotId,
};
use lattice_core::shared::{AppError, Result};

impl GitReviewService {
    /// A file's two versions and the diff between them, under `options`.
    /// `extended` reads past the usual size limit, for a file the page said
    /// was too large and the person asked to load anyway.
    pub async fn file_diff(
        &self,
        review: &ReviewId,
        snapshot: &SnapshotId,
        path: &RepoPath,
        options: DiffOptions,
        extended: bool,
    ) -> Result<FileDiffDto> {
        let context = repository::snapshot_context(&self.database, review, snapshot)
            .await?
            .ok_or_else(snapshot_not_found)?;
        let file = repository::snapshot_file(&self.database, &context.snapshot.id, path)
            .await?
            .ok_or_else(|| file_not_in_round(path))?;
        let sources = SnapshotFingerprint::parse(&context.snapshot.fingerprint)
            .ok_or_else(|| unreadable("round", "its fingerprint"))?
            .sources();
        if !sources.are_kept() && context.snapshot.sequence != context.latest_sequence {
            return Err(AppError::InvalidState(
                "This earlier round showed files from your working folder, and Lattice doesn't keep those versions. Refresh to see the files as they are now."
                    .to_owned(),
            ));
        }
        let session = self.session_for(&context.review).await?;
        let limits = if extended {
            ReadLimits::EXTENDED
        } else {
            ReadLimits::DEFAULT
        };
        // Counting runs two more diffs, so it stays on the blocking pool
        // with the read.
        let counts = options == DiffOptions::default();
        let (diff, learned) = {
            let file = file.clone();
            blocking(move || {
                let diff = session.file_diff(&sources, &file, &options, &limits)?;
                let learned = counts
                    .then(|| learned(&session, &file, &diff.base, &diff.head))
                    .flatten();
                Ok((diff, learned))
            })
            .await?
        };
        if let Some(learned) = learned {
            // The page has its diff; a failed write leaves the stats for the
            // next look.
            if let Err(error) =
                repository::update_stats(&self.database, &context.snapshot.id, &[learned]).await
            {
                tracing::warn!(%error, "Could not keep a file's stats");
            }
        }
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

    /// `path` as it was at `commit`, which is any revision the repository
    /// can resolve.
    pub async fn file_at(
        &self,
        review: &ReviewId,
        path: RepoPath,
        commit: RevSpec,
    ) -> Result<FileSideDto> {
        let review = repository::review_record(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        let session = self.session_for(&review).await?;
        let file = path.clone();
        let found = blocking(move || {
            let commit = session.repository().resolve(&commit)?;
            session.file_at(&commit, &file, &ReadLimits::DEFAULT)
        })
        .await?;
        found
            .map(|(text, lfs)| FileSideDto::new(&text, lfs))
            .ok_or_else(|| AppError::NotFound(format!("{path} doesn't exist at that commit.")))
    }

    /// Marks the file viewed at the version the latest round shows, or, with
    /// `viewed: false`, clears the mark. The mark is about that version: when
    /// the file changes in a later round it reads as changed since viewed.
    pub async fn set_viewed(&self, review: &ReviewId, path: &RepoPath, viewed: bool) -> Result<()> {
        let (_, latest) = repository::review_with_latest(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        let file = repository::snapshot_file(&self.database, &latest.id, path)
            .await?
            .ok_or_else(|| file_not_in_round(path))?;
        let blob = if viewed {
            Some(file.viewed_blob().cloned().ok_or_else(|| {
                AppError::InvalidState(format!("{path} has no version to mark as viewed."))
            })?)
        } else {
            None
        };
        repository::set_viewed(&self.database, review, path, blob.as_ref(), self.now()).await
    }
}

/// What this look at `file` taught that the round did not know: its stats,
/// its whitespace-only flag, or that it is binary, counted as the round
/// counts them whatever options the page asked for. Nothing for a file the
/// round already counted. (A version read from the index or the disk that is
/// not the one the round recorded never gets here: the read is refused.)
fn learned(
    session: &ReviewSession,
    file: &FileChange,
    base: &Option<FileText>,
    head: &Option<FileText>,
) -> Option<FileStats> {
    if file.stats.is_some() || file.binary || file.status.kind() == ChangeKind::Submodule {
        return None;
    }
    let Measured {
        stats,
        whitespace_only,
        binary,
    } = session.measured(file, base, head)?;
    Some(FileStats {
        path: file.path.clone(),
        stats,
        whitespace_only,
        binary,
    })
}
