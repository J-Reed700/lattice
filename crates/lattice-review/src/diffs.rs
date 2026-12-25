//! A file's diff in a round, a file at another commit, and "viewed" marks
//! (design §6.5, §6.6, §7.2).
//!
//! A round whose sides are commits can be read again at any time. One whose
//! sides are the staged files or the files on disk is not in git, so a version
//! is shown only if it is the one the round recorded (the same id): the
//! review's own copy of it (`kept`) when it kept one, so an edit made since, or
//! a later round, does not change what is shown, else the file itself while it
//! still holds exactly that version. A version that was not kept and has been
//! edited is refused until the review is refreshed, so the diff under the
//! cursor never changes by itself.

use super::diff_cache::FileDiff;
use super::errors::{file_not_in_round, review_not_found, snapshot_not_found, unreadable};
use super::fingerprint::SnapshotFingerprint;
use super::repository::{self, FileStats};
use super::service::{blocking, GitReviewService};
use super::session::{Measured, ReviewSession};
use super::sources;
use lattice_core::application::contracts::git_review::{FileDiffDto, FileSideDto, TextDiffDto};
use lattice_core::application::ports::git_repository::ReadLimits;
use lattice_core::domain::git_review::{
    BlobId, ChangeKind, DiffOptions, FileChange, RepoPath, RevSpec, ReviewId, SnapshotId,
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
        let limits = if extended {
            ReadLimits::EXTENDED
        } else {
            ReadLimits::DEFAULT
        };
        if !context.review.comparison.is_git() {
            let versions: Vec<BlobId> = [file.old.as_ref(), file.new.as_ref()]
                .into_iter()
                .flatten()
                .map(|blob| blob.id.clone())
                .collect();
            let mut kept = repository::kept_texts(&self.database, review, &versions).await?;
            if !file.binary && versions.iter().any(|id| kept.text(id).is_none()) {
                if let Ok(documents) = self.documents_port() {
                    sources::fallback_kept_texts(
                        &context.review.comparison,
                        &file,
                        documents.as_ref(),
                        &mut kept,
                    )
                    .await;
                }
            }
            let session = self.kept_only_session(kept);
            let sources = sources::non_git_sources();
            let path = path.clone();
            return blocking(move || {
                let diff = session.file_diff(&sources, &file, &options, &limits)?;
                Ok(file_diff_dto(&path, &diff))
            })
            .await;
        }
        let sources = SnapshotFingerprint::parse(&context.snapshot.fingerprint)
            .ok_or_else(|| unreadable("round", "its fingerprint"))?
            .sources();
        let session = self.session_for(&context.review).await?;
        let session = self
            .session_reading(&session, review, &sources, &file)
            .await?;
        // Everything that costs, the reading, the diff, counting the file for
        // the round and shaping the answer (two texts of up to 8 MiB are
        // copied to normalize their line breaks), stays on the blocking pool.
        let (dto, learned) = {
            let path = path.clone();
            blocking(move || {
                let diff = session.file_diff(&sources, &file, &options, &limits)?;
                let learned = learned(&session, &file, &diff, &options);
                Ok((file_diff_dto(&path, &diff), learned))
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
        Ok(dto)
    }

    /// `path` as it was at `commit`, which is any revision the repository
    /// can resolve; for a review with no folder, a full commit id.
    pub async fn file_at(
        &self,
        review: &ReviewId,
        path: RepoPath,
        commit: RevSpec,
    ) -> Result<FileSideDto> {
        let review = repository::review_record(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        if !review.comparison.is_git() {
            return Err(AppError::InvalidState(
                "This review does not have Git commit history.".to_owned(),
            ));
        }
        let session = self.session_for(&review).await?;
        let file = path.clone();
        let found = blocking(move || {
            let commit = session.commit_of(&commit)?;
            Ok(session
                .file_at(&commit, &file, &ReadLimits::DEFAULT)?
                .map(|(text, lfs)| FileSideDto::new(&text, lfs)))
        })
        .await?;
        found.ok_or_else(|| AppError::NotFound(format!("{path} doesn't exist at that commit.")))
    }

    /// Marks the file viewed at the version the latest round shows, or, with
    /// `viewed: false`, clears the mark. The mark is about that version: when
    /// the file changes in a later round it reads as changed since viewed.
    pub async fn set_viewed(&self, review: &ReviewId, path: &RepoPath, viewed: bool) -> Result<()> {
        repository::set_viewed(&self.database, review, path, viewed, self.now()).await
    }
}

/// The file as the page gets it. Both versions' line breaks are normalized
/// here, which is why this runs where the file was read.
fn file_diff_dto(path: &RepoPath, diff: &FileDiff) -> FileDiffDto {
    FileDiffDto {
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
    seen: &FileDiff,
    options: &DiffOptions,
) -> Option<FileStats> {
    if file.stats.is_some() || file.binary || file.status.kind() == ChangeKind::Submodule {
        return None;
    }
    // The round counts under the default options: a diff made under them is
    // the count already, and under others it is made once more.
    let shown = (*options == DiffOptions::default()).then_some(&seen.diff);
    let Measured {
        stats,
        whitespace_only,
        binary,
    } = session.measured(file, &seen.base, &seen.head, shown)?;
    Some(FileStats {
        path: file.path.clone(),
        stats,
        whitespace_only,
        binary,
    })
}
