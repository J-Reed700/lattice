//! The names a review conversation gives what its model is shown (design
//! §10.7): the versions of files it can point at, `[r2]`, and the
//! discussions its tools take, `[k3]`.
//!
//! A tool takes a name back and the app resolves it; no id and no snapshot
//! is ever written by the model. The names are kept with the conversation,
//! so a name an earlier turn showed still means the same version later.

use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::reply::{self, Lines, Piece, Reference};
use lattice_core::application::services::model_contract::shown::Kind;
use lattice_core::application::services::model_contract::tools::{
    ArgumentError, Arguments, Parameters,
};
use lattice_core::application::services::tool_handles::{
    Discussion as DiscussionHandle, RevisionFile, RevisionFileRef, RevisionSide,
};
use lattice_core::domain::git_review::{DiscussionId, RepoPath, Side, SnapshotId};
use lattice_core::shared::{AppError, Result};
use serde_json::Value;
use std::sync::Arc;

/// The names one conversation gives a review's versions and discussions.
#[derive(Clone)]
pub struct ReviewNames(Arc<TurnNames>);

impl ReviewNames {
    pub fn new(names: Arc<TurnNames>) -> Self {
        Self(names)
    }

    /// One side of a file in a round, as a reply's reference names it.
    pub fn in_round(snapshot: &SnapshotId, side: Side, path: &RepoPath) -> RevisionFileRef {
        RevisionFileRef::InSnapshot {
            snapshot_id: snapshot.as_str().to_owned(),
            side: match side {
                Side::Base => RevisionSide::Base,
                Side::Head => RevisionSide::Head,
            },
            path: path.as_str().to_owned(),
        }
    }

    /// The bracketed name `version` is shown under, given the first time it is
    /// shown: `[r2]`.
    pub fn version(&self, version: &RevisionFileRef) -> Result<String> {
        self.written(version, None)
    }

    /// The name of `version` with lines, as a reply writes it: `[r2:11-12]`,
    /// `[r2:11]` for one.
    pub fn version_lines(
        &self,
        version: &RevisionFileRef,
        first: u32,
        last: u32,
    ) -> Result<String> {
        self.written(version, Some(Lines { first, last }))
    }

    /// The bracketed name a discussion is shown under: `[k3]`.
    pub fn discussion(&self, discussion: &DiscussionId) -> Result<String> {
        Ok(self
            .0
            .name(DiscussionHandle(discussion.as_str().to_owned()))?
            .bracketed())
    }

    fn written(&self, version: &RevisionFileRef, lines: Option<Lines>) -> Result<String> {
        let handle = self.0.name(RevisionFile(version.clone()))?;
        let reference = serde_json::to_value(version).map_err(|error| {
            AppError::InternalError(format!("A file version could not be named: {error}"))
        })?;
        Ok(reply::written(&[Piece::Reference(Reference {
            prefix: RevisionFile::PREFIX,
            number: handle.number(),
            reference,
            drawn: RevisionFile::DRAWN,
            lines,
        })]))
    }

    /// The version a name written without lines stands for, when the
    /// conversation gave it one.
    pub fn version_named(&self, written: &str) -> Result<RevisionFileRef> {
        let arguments = serde_json::json!({ VERSION: written });
        self.read(&version_parameters(), &arguments, |args| {
            args.handle::<RevisionFile>(VERSION)
        })
        .map(|picked| picked.reference)
    }

    /// The arguments of one call read against the conversation's names; a
    /// name that resolves to nothing is tool-error text the model can act on.
    pub fn read<T>(
        &self,
        parameters: &Parameters,
        arguments: &Value,
        read: impl FnOnce(&Arguments<'_>) -> std::result::Result<T, ArgumentError>,
    ) -> Result<T> {
        self.0
            .with(|scope| read(&parameters.read(arguments, scope)))
            .map_err(|error| AppError::InvalidInput(error.0))
    }

    /// Keeps the names given since they were last kept. Fails when they
    /// cannot be: a name the model was shown must mean the same thing in a
    /// later turn.
    pub async fn keep(&self) -> Result<()> {
        self.0.save().await
    }

    /// The names this conversation has given to versions of files, as
    /// (bracketed name, version), oldest first.
    pub fn held_versions(&self) -> Vec<(String, RevisionFileRef)> {
        self.0.with(|scope| {
            scope
                .held::<RevisionFile>()
                .into_iter()
                .map(|(handle, version)| (handle.bracketed(), version))
                .collect()
        })
    }
}

/// The parameter a name of a version is read under, when it stands alone.
pub(super) const VERSION: &str = "version";

/// The parameters that read a version's name on its own.
pub(super) fn version_parameters() -> Parameters {
    Parameters::new().handle::<RevisionFile>(
        VERSION,
        "The bracketed name of a version of a file, such as [r2].",
    )
}
