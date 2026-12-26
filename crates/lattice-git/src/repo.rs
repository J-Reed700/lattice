//! An opened repository (design §5.3, §6.3).
//!
//! `GixRepository` holds gix's thread-safe repository and hands each call its
//! own thread-local handle, so the port can be shared across the blocking pool
//! without a lock. Opening is where the "read-only, runs nothing" guarantee is
//! set up (see [`lock_down`]); every other module reads through [`handle`].
//!
//! [`handle`]: GixRepository::handle

use crate::error::{
    bare_repository, folder_error, not_a_folder, not_a_repository, read_failed, unrepresentable,
    unsupported_object_format, worktree_elsewhere,
};
use crate::ids::{self, blob_id, commit_id, object_id};
use crate::{
    attributes, blame, blobs, changes, fingerprint, ignored, lookup, refs, remotes, resolve, view,
};
use gix::sec::Permission;
use lattice_core::application::ports::git_repository::{
    BlameSpan, BlobSource, ChangeOptions, ChangeSet, CommitDetail, CommitRange, CommitSummary,
    FileText, FingerprintOptions, GitDiffPort, GitHistoryPort, GitRepoIdentity, GitWorktreePort,
    PathAttributes, ReadLimits, RefFilter, RefSummary, Remote, RepoFingerprint, TreeSource,
};
use lattice_core::domain::git_review::{
    BlobRef, CommitId, FileMode, HeadState, LineSpan, ObjectFormat, RefName, RepoPath, RevSpec,
};
use lattice_core::shared::error::{AppError, Result};
use std::path::{Path, PathBuf};

/// How much decoded object data a handle keeps for repeated lookups. Commit
/// walks and tree diffs read the same trees again and again.
const OBJECT_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Config sections that name programs: `filter.<driver>.clean/smudge/process`
/// and `diff.<driver>.command/textconv`. gix would run a configured driver
/// whenever an attribute names it, so none of them is loaded.
const PROGRAM_SECTIONS: [&str; 2] = ["filter", "diff"];

#[derive(Debug)]
pub(crate) struct GixRepository {
    /// The canonical worktree root.
    pub(crate) root: PathBuf,
    /// The canonical git directory and common directory, as gix resolved them.
    git_dir: PathBuf,
    common_dir: PathBuf,
    repo: gix::ThreadSafeRepository,
    object_format: ObjectFormat,
}

impl GixRepository {
    /// Discovers the repository containing `path`.
    pub(crate) fn open(path: &Path, isolate_user_config: bool) -> Result<Self> {
        let path = std::fs::canonicalize(path).map_err(|err| folder_error(path, &err))?;
        if !path.is_dir() {
            return Err(not_a_folder(&path));
        }
        let found = gix::ThreadSafeRepository::discover_opts(
            &path,
            gix::discover::upwards::Options::default(),
            |options, trust| options.permissions(reading_permissions(trust, isolate_user_config)),
        )
        .map_err(|err| {
            if err.is_not_found() {
                not_a_repository()
            } else if err.is_permission_denied() {
                AppError::PermissionDenied(format!(
                    "Lattice isn't allowed to read the repository in {}.",
                    path.display()
                ))
            } else {
                read_failed("the repository", err)
            }
        })?;
        let mut repo = found.to_thread_local();
        let Some(workdir) = repo.workdir() else {
            return Err(bare_repository());
        };
        if repo.is_bare() {
            return Err(bare_repository());
        }
        let root = std::fs::canonicalize(workdir)
            .map_err(|err| read_failed("the repository's folder", err))?;
        // `core.worktree` can send a repository's files elsewhere; a review of
        // the folder that was opened must not end up reading another one.
        if !path.starts_with(&root) {
            return Err(worktree_elsewhere(&path, &root));
        }
        let hash = repo.object_hash();
        let Some(object_format) = ids::object_format(hash) else {
            return Err(unsupported_object_format(&hash.to_string()));
        };
        lock_down(&mut repo)?;
        let canonical = |dir: &Path| {
            std::fs::canonicalize(dir)
                .map_err(|err| read_failed("the repository's git directory", err))
        };
        let git_dir = canonical(repo.git_dir())?;
        let common_dir = canonical(repo.common_dir())?;
        Ok(Self {
            root,
            git_dir,
            common_dir,
            repo: repo.into_sync(),
            object_format,
        })
    }

    /// A handle for one call: thread-local, with a cache for repeated lookups,
    /// and with object writes kept in memory. Nothing here writes an object;
    /// the memory is a second guard, so a write that slipped in could never
    /// reach the repository.
    pub(crate) fn handle(&self) -> gix::Repository {
        let mut handle = self.repo.to_thread_local().with_object_memory();
        handle.object_cache_size_if_unset(OBJECT_CACHE_BYTES);
        handle
    }

    pub(crate) fn head_state(&self) -> Result<HeadState> {
        let handle = self.handle();
        let mut head = handle.head().map_err(|err| read_failed("HEAD", err))?;
        let name = head.referent_name().and_then(ids::ref_name);
        let (detached, unborn) = (head.is_detached(), head.is_unborn());
        let peeled = head
            .try_peel_to_id()
            .map_err(|err| read_failed("the commit HEAD points to", err))?;
        let commit = peeled.map(|id| commit_id(&id)).transpose()?;
        let missing = |what: &str| unrepresentable("HEAD", format!("it has no {what}"));
        if detached {
            Ok(HeadState::Detached {
                commit: commit.ok_or_else(|| missing("commit"))?,
            })
        } else if unborn {
            Ok(HeadState::Unborn {
                name: name.ok_or_else(|| missing("branch name"))?,
            })
        } else {
            Ok(HeadState::Branch {
                name: name.ok_or_else(|| missing("branch name"))?,
                commit: commit.ok_or_else(|| missing("commit"))?,
            })
        }
    }
}

/// What gix may read from the environment. `GIT_*` variables are not read: a
/// process started from a git hook carries `GIT_DIR` and `GIT_INDEX_FILE`, and
/// those must not redirect which repository a review reads. The home folder
/// and XDG folders are, so a person's own git config applies.
///
/// A repository someone else owns (`trust` is reduced) follows no `[include]`
/// or `[includeIf]`: gix reads those files while it loads the configuration,
/// before it filters anything by trust, so a path the repository's own config
/// names (a device, a pipe) would be opened. Its owner's own config files go
/// without their includes too, which is a small price for a repository the
/// person did not make.
fn reading_permissions(
    trust: gix::sec::Trust,
    isolate_user_config: bool,
) -> gix::open::Permissions {
    use gix::open::permissions::{Attributes, Config, Environment};
    if isolate_user_config {
        return gix::open::Permissions {
            env: Environment {
                xdg_config_home: Permission::Deny,
                home: Permission::Deny,
                git_prefix: Permission::Deny,
                ..Environment::all()
            },
            config: Config {
                includes: trust == gix::sec::Trust::Full,
                ..Config::isolated()
            },
            attributes: Attributes::isolated(),
        };
    }
    gix::open::Permissions {
        env: Environment {
            git_prefix: Permission::Deny,
            ..Environment::all()
        },
        config: Config {
            env: false,
            includes: trust == gix::sec::Trust::Full,
            ..Config::all()
        },
        attributes: Attributes::all(),
    }
}

/// Makes a freshly opened repository safe to read, in memory only.
///
/// 1. Config sections that name programs are dropped. gix would otherwise run
///    a configured `filter.lfs.clean` or a `diff` driver's `textconv` when a
///    `.gitattributes` line names it, and a status walk reads files through
///    those filters. With no driver configured an attribute naming one does
///    nothing.
/// 2. `core.symlinks` is pinned to its effective value. When it is unset, gix
///    decides by creating a temporary symlink inside the worktree, which is a
///    write; a pinned value is used as is. The value is read as gix reads it
///    itself, leaving out what a repository without full trust says: what is
///    pinned is trusted, so an unfiltered read would trust that repository's
///    word.
fn lock_down(repo: &mut gix::Repository) -> Result<()> {
    let symlinks = repo
        .config_snapshot()
        .plumbing()
        .boolean_filter("core.symlinks", gix::config::section::is_trusted)
        .ok()
        .flatten()
        .unwrap_or(cfg!(not(windows)));
    let mut config = repo.config_snapshot_mut();
    for name in PROGRAM_SECTIONS {
        // `[diff]` itself holds `diff.renames` and the like; only its drivers
        // (`[diff "name"]`) name programs.
        let drivers: Vec<_> = config
            .sections_and_ids_by_name(name)
            .into_iter()
            .flatten()
            .filter(|(section, _)| name != "diff" || section.header().subsection_name().is_some())
            .map(|(_, id)| id)
            .collect();
        for id in drivers {
            config.remove_section_by_id(id);
        }
    }
    config
        .append_config(
            [format!("core.symlinks={symlinks}")],
            gix::config::Source::Api,
        )
        .map_err(|err| read_failed("the repository's configuration", err))?;
    config
        .commit()
        .map_err(|err| read_failed("the repository's configuration", err))?;
    Ok(())
}

impl GitRepoIdentity for GixRepository {
    fn root(&self) -> &Path {
        &self.root
    }

    fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    fn object_format(&self) -> ObjectFormat {
        self.object_format
    }

    fn head(&self) -> Result<HeadState> {
        self.head_state()
    }

    fn default_branch(&self) -> Result<Option<RefName>> {
        refs::default_branch(self)
    }

    fn remotes(&self) -> Result<Vec<Remote>> {
        Ok(remotes::configured(&self.handle()))
    }
}

impl GitHistoryPort for GixRepository {
    fn refs(&self, filter: &RefFilter, limit: usize) -> Result<Vec<RefSummary>> {
        refs::list(self, filter, limit)
    }

    fn resolve(&self, spec: &RevSpec) -> Result<CommitId> {
        resolve::resolve(self, spec)
    }

    fn merge_base(&self, a: &CommitId, b: &CommitId) -> Result<Option<CommitId>> {
        resolve::merge_base(self, a, b)
    }

    fn commits(
        &self,
        range: &CommitRange,
        path: Option<&RepoPath>,
        limit: usize,
    ) -> Result<Vec<CommitSummary>> {
        resolve::commits(self, range, path, limit)
    }

    fn commit(&self, id: &CommitId) -> Result<CommitDetail> {
        resolve::commit(self, id)
    }

    fn blame(&self, at: &CommitId, path: &RepoPath, lines: LineSpan) -> Result<Vec<BlameSpan>> {
        blame::blame(self, at, path, lines)
    }
}

impl GitDiffPort for GixRepository {
    fn changes(
        &self,
        from: &TreeSource,
        to: &TreeSource,
        options: &ChangeOptions,
    ) -> Result<ChangeSet> {
        changes::changes(self, from, to, options)
    }

    fn entry_at(&self, commit: &CommitId, path: &RepoPath) -> Result<Option<BlobRef>> {
        let handle = self.handle();
        let Some((id, mode)) = lookup::entry_at(&handle, object_id(commit.as_str())?, path)? else {
            return Ok(None);
        };
        // A folder or a submodule's commit has no file to read.
        let mode = match view::file_mode(mode.kind()) {
            Some(FileMode::Submodule) | None => return Ok(None),
            Some(mode) => mode,
        };
        // The size would cost a look into the object; whoever reads the blob
        // learns it then.
        Ok(Some(BlobRef {
            id: blob_id(&id)?,
            mode,
            size: None,
        }))
    }

    fn index_is_empty(&self) -> Result<bool> {
        // No index file is the state of a repository nothing has been staged
        // in yet.
        let index = self
            .handle()
            .try_index()
            .map_err(|err| read_failed("the staged files", err))?;
        Ok(index.is_none_or(|index| index.entries().is_empty()))
    }

    fn read(&self, source: &BlobSource, limits: &ReadLimits) -> Result<FileText> {
        blobs::read(self, source, limits)
    }

    fn attributes(&self, path: &RepoPath) -> Result<PathAttributes> {
        attributes::of(self, path)
    }

    fn attributes_for(&self, paths: &[RepoPath]) -> Vec<Result<PathAttributes>> {
        attributes::of_all(self, paths)
    }
}

impl GitWorktreePort for GixRepository {
    fn ignored(&self, paths: &[RepoPath]) -> Result<Vec<bool>> {
        ignored::of(self, paths)
    }

    fn fingerprint(&self, options: &FingerprintOptions) -> Result<RepoFingerprint> {
        fingerprint::of(self, options)
    }
}

#[cfg(test)]
mod tests;
