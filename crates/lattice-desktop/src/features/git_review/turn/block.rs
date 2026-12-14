//! Building the review prompt block and its sections for a [`ReviewTurn`].

use super::{ReviewTurn, NAMED_LISTED};
use crate::features::git_review::binding_repository;
use crate::features::git_review::notes::{self, one_line, NAME_CHARS};
use crate::features::git_review::prompt::{
    self, CommitLabel, DiscussionNote, Ends, FilterNote, Focus, FocusBody, Header, LensPrompt,
    Sections,
};
use crate::features::git_review::references::ReviewNames;
use crate::features::git_review::service::blocking;
use lattice_core::application::contracts::git_review::{
    DiscussionStateDto, FileChangeDto, FileChangeListDto, FileSideDto,
};
use lattice_core::application::ports::git_repository::CommitRange;
use lattice_core::application::services::tool_handles::{RevisionFileRef, RevisionSide};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{
    classify_paths, ChangeKind, CommitId, DiffOptions, HeadKind, HeadState, RepoPath, Side,
    SnapshotId,
};
use lattice_core::shared::fs::CanonicalRoot;
use lattice_core::shared::Result;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use tracing::debug;

impl ReviewTurn {
    /// The review block, within `budget` characters.
    pub(super) async fn review_block(&self, budget: usize, tools_offered: bool) -> Result<String> {
        let sections = self.sections(tools_offered).await?;
        Ok(prompt::render(&sections, budget))
    }

    async fn sections(&self, tools_offered: bool) -> Result<Sections> {
        let everything = self
            .service
            .files(&self.review.id, &self.snapshot.id, &Filter::default())
            .await?;
        let page_filter = self.focus.as_ref().and_then(|focus| focus.filter.as_ref());
        let filtered = match page_filter {
            Some(filter) => Some(
                self.service
                    .files(&self.review.id, &self.snapshot.id, filter)
                    .await?,
            ),
            None => None,
        };
        let shown = filtered.as_ref().unwrap_or(&everything);
        let ends = self.ends().await;
        let header = Header {
            title: self.review.title.clone(),
            repository: self.repository_name(),
            ends,
            files: everything.total,
            added: counted(&everything, |file| file.added),
            removed: counted(&everything, |file| file.removed),
            stats_pending: everything.files.iter().any(pending_stats),
            truncated: everything.truncated,
            round: self.snapshot.sequence,
            since: self.since(&everything).await,
            filter: filtered.as_ref().map(|list| FilterNote {
                shown: u32::try_from(list.files.len()).unwrap_or(u32::MAX),
                hidden: prompt::hidden_counts(&list.hidden_by),
            }),
        };
        let working_tree = match (&self.inner, self.snapshot.head_kind) {
            (Some(_), HeadKind::Commit | HeadKind::Index) => self
                .checked_out()
                .await
                .map(|checked_out| prompt::working_tree_note(&checked_out)),
            _ => None,
        };
        // A linked review's block also names the request and quotes its
        // description (design §11.11).
        let header_text = match self.service.change_request_block(&self.review).await {
            Ok(Some(request)) => format!("{}\n{request}", header.text()),
            Ok(None) => header.text(),
            Err(error) => {
                debug!(%error, "Could not read the change request for the review block");
                header.text()
            }
        };
        let content_kind = classify_paths(everything.files.iter().map(|file| file.path.as_str()));
        let lens = Some(LensPrompt {
            lens: self.review.lens.clone(),
            content_kind,
            is_git: self.review.comparison.is_git(),
            is_single_document: self.review.comparison.is_single_document(),
        });
        Ok(Sections {
            header: header_text,
            lens,
            working_tree,
            files: shown.files.iter().map(prompt::file_line).collect(),
            focus: self.focus_section(&everything).await,
            discussions: self.open_discussions().await?,
            named: self.named_versions(),
            folder_tools: self.inner.is_some(),
            tools_offered,
            history_tools: self.has_repository(),
        })
    }

    /// The name of the folder the repository is in, or a neutral label for
    /// standalone non-Git reviews without a folder root.
    fn repository_name(&self) -> String {
        let fallback = if self.review.comparison.is_git() {
            "the repository"
        } else {
            "this review"
        };
        Path::new(self.review.root.as_deref().unwrap_or_default())
            .file_name()
            .map_or_else(
                || fallback.to_owned(),
                |name| name.to_string_lossy().into_owned(),
            )
    }

    /// What the comparison resolved to: the commits at its two ends and how
    /// many lie between. What cannot be read is left out of the sentence.
    async fn ends(&self) -> Ends {
        let default_branch = match self.review.root.as_deref() {
            Some(root) => self
                .service
                .settings(&CanonicalRoot::from_canonical_path(Path::new(root)))
                .await
                .ok()
                .and_then(|settings| settings.default_base)
                .map(|base| base.as_str().to_owned()),
            None => None,
        };
        let asked = self.review.comparison.clone();
        // No repository, no subjects or counts to read: the ends are the
        // commits the round names, and nothing is spent looking.
        if !self.has_repository() {
            let bare = |id: &CommitId| CommitLabel {
                id: id.clone(),
                subject: None,
            };
            return Ends {
                asked,
                default_branch,
                base: self.snapshot.base_commit.as_ref().map(bare),
                head: (self.snapshot.head_kind == HeadKind::Commit)
                    .then(|| self.snapshot.head_commit.as_ref().map(bare))
                    .flatten(),
                commits: None,
            };
        }
        let session = Arc::clone(&self.session);
        let snapshot = self.snapshot.clone();
        let read = blocking(move || {
            let repository = session.git()?;
            let label = |id: &CommitId| CommitLabel {
                id: id.clone(),
                subject: repository
                    .commit(id)
                    .ok()
                    .map(|detail| detail.summary.subject),
            };
            let base = snapshot.base_commit.as_ref().map(label);
            let head = (snapshot.head_kind == HeadKind::Commit)
                .then(|| snapshot.head_commit.as_ref().map(label))
                .flatten();
            let commits = match (&snapshot.base_commit, &head) {
                (Some(base), Some(head)) => repository
                    .commits(
                        &CommitRange {
                            head: head.id.clone(),
                            exclude: vec![base.clone()],
                        },
                        None,
                        1_000,
                    )
                    .ok()
                    .map(|found| u32::try_from(found.len()).unwrap_or(u32::MAX)),
                _ => None,
            };
            let detected = session
                .describe()
                .ok()
                .and_then(|described| described.default_branch)
                .map(|name| name.short().to_owned());
            Ok((base, head, commits, detected))
        })
        .await;
        let (base, head, commits, detected) = read.unwrap_or_else(|error| {
            debug!(%error, "Could not read the commits the review compares");
            (None, None, None, None)
        });
        Ends {
            asked,
            default_branch: default_branch.or(detected),
            base,
            head,
            commits,
        }
    }

    /// How many files changed since the round before, when there was one.
    async fn since(&self, now: &FileChangeListDto) -> Option<(u32, u32)> {
        let before = self
            .snapshot
            .sequence
            .checked_sub(1)
            .filter(|round| *round > 0)?;
        let earlier =
            binding_repository::round_versions(&self.service.database, &self.review.id, before)
                .await
                .inspect_err(|error| debug!(%error, "Could not read the round before"))
                .ok()
                .flatten()?;
        Some((before, files_changed_since(&earlier, &now.files)))
    }

    /// Where the folder's files are, in a few words, for the working-tree note.
    async fn checked_out(&self) -> Option<String> {
        self.session.root()?;
        let session = Arc::clone(&self.session);
        let head = blocking(move || session.git()?.head()).await.ok()?;
        Some(match head {
            HeadState::Branch { name, .. } => format!(
                "where `{}` is checked out",
                one_line(name.short(), NAME_CHARS)
            ),
            HeadState::Detached { commit } => {
                format!("where HEAD is detached at `{}`", commit.short())
            }
            HeadState::Unborn { .. } => "where no commit is checked out yet".to_owned(),
        })
    }

    /// The file in focus as its diff, when the page focused one that the
    /// round still holds.
    async fn focus_section(&self, round: &FileChangeListDto) -> Option<Focus> {
        let file = self.focus.as_ref()?.file.as_ref()?;
        let listed = round
            .files
            .iter()
            .find(|candidate| candidate.path == file.path.as_str())?;
        let diff = self
            .service
            .file_diff(
                &self.review.id,
                &self.snapshot.id,
                &file.path,
                DiffOptions::default(),
                false,
            )
            .await
            .inspect_err(|error| debug!(%error, "Could not read the focused file's diff"))
            .ok()?;
        let name = |side: Side, present: bool| -> Option<String> {
            present
                .then(|| {
                    self.names
                        .version(&ReviewNames::in_round(&self.snapshot.id, side, &file.path))
                        .inspect_err(|error| debug!(%error, "Could not name a version"))
                        .ok()
                })
                .flatten()
        };
        let body = match [&diff.base, &diff.head]
            .into_iter()
            .flatten()
            .find(|side| side.text.is_none())
        {
            Some(side) => FocusBody::NoText(why_no_text(listed, side)),
            None => FocusBody::Diff {
                base: diff
                    .base
                    .as_ref()
                    .and_then(|side| side.text.clone())
                    .unwrap_or_default(),
                head: diff
                    .head
                    .as_ref()
                    .and_then(|side| side.text.clone())
                    .unwrap_or_default(),
                changes: diff.diff.changes.clone(),
            },
        };
        Some(Focus {
            path: file.path.clone(),
            base: name(Side::Base, diff.base.is_some()),
            head: name(Side::Head, diff.head.is_some()),
            side: file.side,
            selection: file.selection,
            body,
        })
    }

    /// The open discussions the model should see: those in the focused file
    /// and the columns on screen, or all of them when the page said neither.
    async fn open_discussions(&self) -> Result<Vec<DiscussionNote>> {
        let all = self.service.discussions(&self.review.id, None).await?;
        let focused = self
            .focus
            .as_ref()
            .and_then(|focus| focus.file.as_ref())
            .map(|file| file.path.as_str().to_owned());
        let visible: BTreeSet<&str> = self
            .focus
            .as_ref()
            .map(|focus| focus.visible.iter().map(RepoPath::as_str).collect())
            .unwrap_or_default();
        let scoped = focused.is_some() || !visible.is_empty();
        let mut open: Vec<_> = all
            .iter()
            .filter(|discussion| discussion.state == DiscussionStateDto::Open)
            .filter(|discussion| {
                !scoped
                    || focused.as_deref() == Some(discussion.anchor.path.as_str())
                    || visible.contains(discussion.anchor.path.as_str())
            })
            .collect();
        // The focused file's first, then in file order.
        open.sort_by(|a, b| {
            let rank = |path: &str| usize::from(focused.as_deref() != Some(path));
            (rank(&a.anchor.path), &a.anchor.path, a.anchor.start_line).cmp(&(
                rank(&b.anchor.path),
                &b.anchor.path,
                b.anchor.start_line,
            ))
        });
        open.into_iter()
            .map(|discussion| notes::note(&self.names, &self.snapshot.id, discussion))
            .collect()
    }

    /// The versions this conversation has named, newest first.
    fn named_versions(&self) -> Vec<String> {
        let mut held = self.names.held_versions();
        held.reverse();
        held.into_iter()
            .take(NAMED_LISTED)
            .map(|(name, version)| version_line(&name, &version, &self.snapshot.id))
            .collect()
    }
}

/// Lines added or removed over the files that are not generated, as the
/// review's summary counts them.
pub(super) fn counted(list: &FileChangeListDto, of: impl Fn(&FileChangeDto) -> Option<u32>) -> u32 {
    list.files
        .iter()
        .filter(|file| file.generated.is_none())
        .filter_map(of)
        .fold(0u32, |total, lines| total.saturating_add(lines))
}

/// Whether a file's lines are still to be counted.
pub(super) fn pending_stats(file: &FileChangeDto) -> bool {
    file.added.is_none()
        && !file.binary
        && file.generated.is_none()
        && ChangeKind::from(file.status) != ChangeKind::Submodule
}

/// How many paths differ between an earlier round's files (each as its path
/// and its head blob) and these: a file added, left out, or whose head
/// version is another.
pub(super) fn files_changed_since(
    earlier: &[(String, Option<String>)],
    now: &[FileChangeDto],
) -> u32 {
    let before: BTreeSet<(&str, Option<&str>)> = earlier
        .iter()
        .map(|(path, blob)| (path.as_str(), blob.as_deref()))
        .collect();
    let after: BTreeSet<(&str, Option<&str>)> = now
        .iter()
        .map(|file| (file.path.as_str(), file.new_blob.as_deref()))
        .collect();
    let differing: BTreeSet<&str> = before
        .symmetric_difference(&after)
        .map(|(path, _)| *path)
        .collect();
    u32::try_from(differing.len()).unwrap_or(u32::MAX)
}

/// Why the focused file has no diff to show, in a few words.
fn why_no_text(file: &FileChangeDto, side: &FileSideDto) -> String {
    let what = if side.binary {
        "binary"
    } else if side.too_large {
        "too large to read here"
    } else {
        "not text"
    };
    let lfs = if side.lfs {
        "; Git LFS tracks it, so only a pointer is here"
    } else {
        ""
    };
    format!(
        "{} is {what}{lfs}, so there is no text diff",
        one_line(&file.path, NAME_CHARS)
    )
}

/// A version of a file the conversation has named, as the list of names says
/// what it is.
pub(super) fn version_line(name: &str, version: &RevisionFileRef, latest: &SnapshotId) -> String {
    match version {
        RevisionFileRef::InSnapshot {
            snapshot_id,
            side,
            path,
        } => {
            let side = match side {
                RevisionSide::Base => "base",
                RevisionSide::Head => "head",
            };
            let round = if snapshot_id == latest.as_str() {
                "this round"
            } else {
                "an earlier round"
            };
            format!(
                "{name} {}, {side} version, {round}",
                one_line(path, NAME_CHARS)
            )
        }
        RevisionFileRef::AtCommit { commit, path } => {
            format!(
                "{name} {} at commit {}",
                one_line(path, NAME_CHARS),
                commit.get(..7).unwrap_or(commit)
            )
        }
    }
}
