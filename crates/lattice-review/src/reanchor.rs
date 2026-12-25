//! Moving every discussion's anchor to a new round (design §7.1).
//!
//! The rules are the domain's (`anchor::reanchor` and `anchor::apply`); this
//! gathers what they need. For each discussion it finds
//! its file in the new round, reads the old and the new text where git or
//! the files on disk have them, draws the exact line map between them, and
//! asks the domain where the anchored lines went.

use super::fingerprint::Sources;
use super::repository::{AnchorUpdate, StoredDiscussion};
use super::session::ReviewSession;
use lattice_core::application::ports::git_repository::TreeSource;
use lattice_core::domain::git_review::anchor::{self, NewVersion};
use lattice_core::domain::git_review::{
    Anchor, AnchorStatus, BlobId, CommitId, FileChange, LineMap, RepoPath, Side, SnapshotId,
};
use std::collections::HashMap;

/// The round the discussions are being moved from, for a review whose
/// versions are read by commit and path: a code host gives a file that way,
/// not by blob id, so without a clone it is how the version an anchor was
/// made on is found again.
pub struct Earlier<'a> {
    pub snapshot: &'a SnapshotId,
    pub sources: &'a Sources,
}

impl Earlier<'_> {
    /// Where the version `anchor` was made on can be read by commit and path:
    /// when the anchor is still on this round and that side is a commit.
    fn locate<'b>(&'b self, anchor: &'b Anchor) -> Option<(&'b CommitId, &'b RepoPath)> {
        if self.snapshot != &anchor.snapshot_id {
            return None;
        }
        let tree = match anchor.side {
            Side::Base => &self.sources.base,
            Side::Head => &self.sources.head,
        };
        match tree {
            TreeSource::Commit(commit) => Some((commit, &anchor.path)),
            _ => None,
        }
    }
}

/// Where a refresh moved the discussions' anchors.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reanchoring {
    /// One per discussion whose anchor changed, to be written with the round.
    pub updates: Vec<AnchorUpdate>,
    /// Discussions whose lines survived at new line numbers.
    pub moved: u32,
    /// Discussions whose lines changed this round (not those that already were).
    pub outdated: u32,
    /// Discussions whose file left the change set this round.
    pub file_gone: u32,
}

/// What reading the version an anchor was made on gave, for every discussion
/// made on it: its text, and the line map from it to the file's new text.
struct OldVersion {
    text: Option<String>,
    map: Option<LineMap>,
}

/// The new round's file an anchor on `side` of `path` follows to, and the
/// path it has there. A head anchor follows a rename to the file's new name
/// (not a copy, whose source is still a file of its own); a base anchor stays
/// on the base path.
///
/// A rename shows against the base only for a file the base has. A file that is
/// new in both rounds (an agent wrote it, then moved it) shows as new under
/// each name, with nothing to say it is the same file; the anchor finds it by
/// the version it was made on, when exactly one file of the round holds that
/// version.
fn find_file<'a>(
    files: &'a [FileChange],
    anchor: &Anchor,
) -> Option<(&'a FileChange, &'a RepoPath)> {
    match anchor.side {
        Side::Head => files
            .iter()
            .find(|file| file.path == anchor.path)
            .or_else(|| {
                files
                    .iter()
                    .find(|file| file.renamed_from() == Some(&anchor.path))
            })
            .or_else(|| holding_version(files, anchor))
            .map(|file| (file, &file.path)),
        Side::Base => files
            .iter()
            .find(|file| file.path_on(Side::Base) == &anchor.path)
            .map(|file| (file, file.path_on(Side::Base))),
    }
}

/// The one file of the round whose head version is the one `anchor` was made
/// on. More than one (a copy) leaves it ambiguous, so none.
fn holding_version<'a>(files: &'a [FileChange], anchor: &Anchor) -> Option<&'a FileChange> {
    let version = anchor.blob.as_ref()?;
    let mut holders = files
        .iter()
        .filter(|file| file.new.as_ref().is_some_and(|new| &new.id == version));
    let only = holders.next()?;
    holders.next().is_none().then_some(only)
}

/// Re-anchors every discussion in `stored` to the round whose files are
/// `files` and whose sides are `sources`.
///
/// Every anchor is looked at, outdated and gone ones too: a discussion whose
/// lines were rewritten is a quote of the version it was made on, and it
/// attaches again if those lines come back, or becomes `FileGone` if its file
/// leaves. Such an anchor keeps its original blob, so the old text (and the
/// line map from it to today's file) is that version's, never the previous
/// round's. An anchor is counted as outdated, or as gone, only on the round it
/// becomes so.
pub fn reanchor_discussions(
    session: &ReviewSession,
    stored: &[StoredDiscussion],
    files: &[FileChange],
    sources: &Sources,
    snapshot: &SnapshotId,
    earlier: Option<&Earlier<'_>>,
) -> Reanchoring {
    let mut result = Reanchoring::default();
    // A file read for one discussion serves the others in it, and so does an
    // earlier version of it that several were made on.
    let mut new_texts: HashMap<(RepoPath, Side), Option<String>> = HashMap::new();
    let mut old_versions: HashMap<(RepoPath, Side, BlobId), OldVersion> = HashMap::new();
    for discussion in stored {
        let old = &discussion.anchor;
        // The file is still a change, but a file deleted in the new round has
        // no version on the head side (and an added one none on the base side):
        // the version the anchor is on no longer exists, which is the file
        // being gone (design §7.1, rule 3), not its lines having changed.
        let present = find_file(files, old).filter(|(file, _)| file.blob_on(old.side).is_some());
        let (moved, status) = match present {
            None => anchor::apply(
                old,
                &anchor::Reanchored::FileGone,
                snapshot,
                NewVersion::Gone,
            ),
            Some((file, path)) => {
                let blob = file.blob_on(old.side).map(|blob| &blob.id);
                // The side's blob is the one the anchor was made on: the
                // domain finds it `Same`, and nothing needs to be read.
                let same_blob =
                    matches!((old.blob.as_ref(), blob), (Some(seen), Some(now)) if seen == now);
                let tree = match old.side {
                    Side::Base => &sources.base,
                    Side::Head => &sources.head,
                };
                let (old_text, new_text, map) = if same_blob {
                    (None, None, None)
                } else {
                    let new_text = new_texts
                        .entry((path.clone(), old.side))
                        .or_insert_with(|| session.side_text(tree, file, old.side))
                        .as_deref();
                    let (old_text, map) = match old.blob.as_ref() {
                        None => (None, None),
                        Some(seen) => {
                            let version = old_versions
                                .entry((path.clone(), old.side, seen.clone()))
                                .or_insert_with(|| {
                                    let text = session.blob_text(
                                        seen,
                                        earlier.and_then(|earlier| earlier.locate(old)),
                                    );
                                    let map = text
                                        .as_deref()
                                        .zip(new_text)
                                        .map(|(before, after)| session.line_map(before, after));
                                    OldVersion { text, map }
                                });
                            (version.text.as_deref(), version.map.as_ref())
                        }
                    };
                    (old_text, new_text, map)
                };
                let new = NewVersion::Present {
                    path,
                    blob,
                    text: new_text,
                };
                let outcome = anchor::reanchor(old, old_text, new, map);
                anchor::apply(old, &outcome, snapshot, new)
            }
        };
        match status {
            AnchorStatus::Moved => result.moved = result.moved.saturating_add(1),
            AnchorStatus::Outdated if discussion.status != AnchorStatus::Outdated => {
                result.outdated = result.outdated.saturating_add(1);
            }
            AnchorStatus::FileGone if discussion.status != AnchorStatus::FileGone => {
                result.file_gone = result.file_gone.saturating_add(1);
            }
            AnchorStatus::Current | AnchorStatus::Outdated | AnchorStatus::FileGone => {}
        }
        if &moved != old || status != discussion.status {
            result.updates.push(AnchorUpdate {
                discussion: discussion.id.clone(),
                anchor: moved,
                status,
            });
        }
    }
    result
}
