//! Where a review of a change request reads its files from (design §11.3,
//! §11.4).
//!
//! A change request's commits are in the repository on disk when the person
//! has cloned it and fetched them, and on the host otherwise. The session
//! reads the repository first and asks the host only for what the repository
//! doesn't have, so a clone makes reading faster and works offline, and a
//! review opened from a link alone still works. Both give the same text for
//! the same commit and path, and the same blob id for it, so a viewed mark, a
//! cached diff and an anchor made on one source hold on the other.
//!
//! The session is synchronous work on the blocking pool; a host's API is
//! async. [`ForgeVersions`] is the one bridge: it waits for the host's answer
//! on the runtime the work was started from.

use super::refusals::no_folder;
use crate::features::git_review::repository::ReviewRecord;
use crate::features::git_review::service::GitReviewService;
use crate::features::git_review::session::ReviewSession;
use lattice_core::application::ports::forge::{ForgePort, ForgeProject};
use lattice_core::application::ports::git_repository::{
    BlameSpan, BlobSource, ChangeOptions, ChangeSet, CommitDetail, CommitRange, CommitSummary,
    FileText, FingerprintOptions, GitRepositoryPort, PathAttributes, ReadLimits, RefFilter,
    RefSummary, Remote, RepoFingerprint, TreeSource,
};
use lattice_core::domain::git_review::{
    BlobRef, ChangeRequestRef, CommitId, HeadState, LineSpan, ObjectFormat, RefName, RepoPath,
    RevSpec,
};
use lattice_core::shared::{AppError, Result};
use std::path::Path;
use std::sync::Arc;
use tokio::runtime::Handle;

/// Reads a file at a commit from somewhere other than the repository.
pub trait RemoteVersions: Send + Sync + std::fmt::Debug {
    /// `path` at `commit` as text. Waits for the answer, so it is called from
    /// the blocking pool and never from async code.
    fn read(&self, commit: &CommitId, path: &RepoPath, limits: &ReadLimits) -> Result<FileText>;
}

/// A change request's host as a place to read files from.
#[derive(Debug)]
pub struct ForgeVersions {
    forge: Arc<dyn ForgePort>,
    project: ForgeProject,
    runtime: Handle,
}

impl ForgeVersions {
    /// Reads through `forge`, which serves the project of `cr`. Made from
    /// async code, so the runtime it waits on is the one it was made on.
    pub fn new(forge: Arc<dyn ForgePort>, cr: &ChangeRequestRef) -> Result<Self> {
        let runtime = Handle::try_current().map_err(|_| {
            AppError::InternalError("Reading from a code host needs the app's runtime.".to_owned())
        })?;
        Ok(Self {
            project: ForgeProject {
                host: cr.host.clone(),
                kind: forge.kind(),
                path: cr.project.clone(),
                // A file is read by host, project, commit and path; the
                // project's web address is for links, which this makes none of.
                web_url: String::new(),
            },
            forge,
            runtime,
        })
    }
}

impl RemoteVersions for ForgeVersions {
    fn read(&self, commit: &CommitId, path: &RepoPath, limits: &ReadLimits) -> Result<FileText> {
        self.runtime
            .block_on(self.forge.read(&self.project, commit, path, limits))
    }
}

/// The repository of a review that has no folder: every question that needs
/// one says so. What a review of a change request reads goes through
/// [`RemoteVersions`], which a session asks when the repository can't answer.
#[derive(Debug, Default)]
pub struct NoRepository;

impl GitRepositoryPort for NoRepository {
    fn root(&self) -> &Path {
        Path::new("")
    }

    fn object_format(&self) -> ObjectFormat {
        ObjectFormat::Sha1
    }

    fn head(&self) -> Result<HeadState> {
        Err(no_folder())
    }

    fn default_branch(&self) -> Result<Option<RefName>> {
        Err(no_folder())
    }

    fn refs(&self, _filter: &RefFilter, _limit: usize) -> Result<Vec<RefSummary>> {
        Err(no_folder())
    }

    fn resolve(&self, _spec: &RevSpec) -> Result<CommitId> {
        Err(no_folder())
    }

    fn merge_base(&self, _a: &CommitId, _b: &CommitId) -> Result<Option<CommitId>> {
        Err(no_folder())
    }

    fn commits(
        &self,
        _range: &CommitRange,
        _path: Option<&RepoPath>,
        _limit: usize,
    ) -> Result<Vec<CommitSummary>> {
        Err(no_folder())
    }

    fn commit(&self, _id: &CommitId) -> Result<CommitDetail> {
        Err(no_folder())
    }

    fn changes(
        &self,
        _from: &TreeSource,
        _to: &TreeSource,
        _options: &ChangeOptions,
    ) -> Result<ChangeSet> {
        Err(no_folder())
    }

    fn entry_at(&self, _commit: &CommitId, _path: &RepoPath) -> Result<Option<BlobRef>> {
        Err(no_folder())
    }

    fn index_is_empty(&self) -> Result<bool> {
        Err(no_folder())
    }

    fn read(&self, _source: &BlobSource, _limits: &ReadLimits) -> Result<FileText> {
        Err(no_folder())
    }

    fn attributes(&self, _path: &RepoPath) -> Result<PathAttributes> {
        Err(no_folder())
    }

    fn ignored(&self, _paths: &[RepoPath]) -> Result<Vec<bool>> {
        Err(no_folder())
    }

    fn blame(&self, _at: &CommitId, _path: &RepoPath, _lines: LineSpan) -> Result<Vec<BlameSpan>> {
        Err(no_folder())
    }

    fn fingerprint(&self, _options: &FingerprintOptions) -> Result<RepoFingerprint> {
        Err(no_folder())
    }

    fn remotes(&self) -> Result<Vec<Remote>> {
        Err(no_folder())
    }
}

impl GitReviewService {
    /// The session a review of `cr` reads through: its repository when the
    /// review has a folder that is still one, and the host's API for what the
    /// repository doesn't have. Without a folder, the host alone. Refused, in
    /// words for the person, when neither can be had.
    pub(in crate::features::git_review) async fn change_request_session(
        &self,
        review: &ReviewRecord,
        cr: &ChangeRequestRef,
    ) -> Result<Arc<ReviewSession>> {
        let local = match review.root.as_deref() {
            Some(root) => self.session(root).await,
            None => Err(no_folder()),
        };
        let remote = match self.forge_for(&cr.host).await {
            Ok(forge) => ForgeVersions::new(forge, cr)?,
            // Without the host there is the repository alone, if it is there;
            // else the person is told to add the host.
            Err(refused) => return local.map_err(|_| refused),
        };
        Ok(Arc::new(match local {
            Ok(local) => local.with_remote(Arc::new(remote)),
            Err(_) => self.remote_only_session(Arc::new(remote)),
        }))
    }
}
