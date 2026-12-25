//! What a round resolved to, in the one string a snapshot stores
//! (`git_review_snapshots.fingerprint`).
//!
//! It holds the base and head as the repository named them, the commit the
//! head stands for, and the digests of the staged and on-disk files that the
//! head kind depends on. Two things read it back: staleness, which compares a
//! fresh one with the stored one to say what moved, and a later look at an
//! old round, which needs to know whether its sides are commits (readable
//! again) or the index and the files on disk (not).

use lattice_core::application::ports::git_repository::TreeSource;
use lattice_core::domain::git_review::CommitId;

const VERSION: &str = "v1";
const NONE: &str = "-";

/// The two sides of a round: where each side's files are read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sources {
    pub base: TreeSource,
    pub head: TreeSource,
}

impl Sources {
    /// Both sides are commits (or the empty tree), which git keeps: the round
    /// can be read again whatever happens to the files on disk.
    pub fn are_kept(&self) -> bool {
        is_kept(&self.base) && is_kept(&self.head)
    }
}

/// A commit (or the empty tree) never changes; the staged files and the files
/// on disk do.
pub fn is_kept(source: &TreeSource) -> bool {
    matches!(source, TreeSource::Empty | TreeSource::Commit(_))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotFingerprint {
    pub base: TreeSource,
    pub head: TreeSource,
    /// The commit the head names, or the one `HEAD` was at for an index or
    /// on-disk head; `None` for an unborn branch.
    pub head_commit: Option<CommitId>,
    /// A digest of the staged files (index and on-disk heads, and a base that
    /// is the index).
    pub index: Option<String>,
    /// A digest of the changed files on disk (on-disk heads).
    pub worktree: Option<String>,
}

/// What differs between a stored fingerprint and a fresh one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    /// The head commit is another one.
    pub head: bool,
    /// The base, the staged files or the files on disk differ.
    pub files: bool,
}

impl SnapshotFingerprint {
    pub fn encode(&self) -> String {
        format!(
            "{VERSION} base={} head={} head_commit={} index={} worktree={}",
            encode_source(&self.base),
            encode_source(&self.head),
            self.head_commit.as_ref().map_or(NONE, CommitId::as_str),
            self.index.as_deref().unwrap_or(NONE),
            self.worktree.as_deref().unwrap_or(NONE),
        )
    }

    /// `None` for text this version did not write.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split_whitespace();
        if parts.next()? != VERSION {
            return None;
        }
        let base = decode_source(field(&mut parts, "base")?)?;
        let head = decode_source(field(&mut parts, "head")?)?;
        let head_commit = match optional(field(&mut parts, "head_commit")?) {
            Some(id) => Some(CommitId::parse(id).ok()?),
            None => None,
        };
        let index = optional(field(&mut parts, "index")?).map(str::to_owned);
        let worktree = optional(field(&mut parts, "worktree")?).map(str::to_owned);
        parts.next().is_none().then_some(Self {
            base,
            head,
            head_commit,
            index,
            worktree,
        })
    }

    /// What moved between this (stored) fingerprint and `now`.
    pub fn moved_since(&self, now: &Self) -> Moved {
        Moved {
            head: self.head_commit != now.head_commit,
            files: self.base != now.base
                || self.index != now.index
                || self.worktree != now.worktree,
        }
    }

    pub fn sources(&self) -> Sources {
        Sources {
            base: self.base.clone(),
            head: self.head.clone(),
        }
    }
}

/// The value of the next `name=value` part.
fn field<'a>(parts: &mut impl Iterator<Item = &'a str>, name: &str) -> Option<&'a str> {
    parts.next()?.strip_prefix(name)?.strip_prefix('=')
}

fn optional(value: &str) -> Option<&str> {
    (value != NONE).then_some(value)
}

fn encode_source(source: &TreeSource) -> String {
    match source {
        TreeSource::Empty => "empty".to_owned(),
        TreeSource::Commit(id) => format!("commit:{id}"),
        TreeSource::Index => "index".to_owned(),
        TreeSource::Worktree { untracked: true } => "worktree:untracked".to_owned(),
        TreeSource::Worktree { untracked: false } => "worktree:tracked".to_owned(),
    }
}

fn decode_source(text: &str) -> Option<TreeSource> {
    match text {
        "empty" => Some(TreeSource::Empty),
        "index" => Some(TreeSource::Index),
        "worktree:untracked" => Some(TreeSource::Worktree { untracked: true }),
        "worktree:tracked" => Some(TreeSource::Worktree { untracked: false }),
        other => CommitId::parse(other.strip_prefix("commit:")?)
            .ok()
            .map(TreeSource::Commit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(seed: char) -> CommitId {
        CommitId::parse(&seed.to_string().repeat(40)).unwrap()
    }

    fn worktree_review() -> SnapshotFingerprint {
        SnapshotFingerprint {
            base: TreeSource::Commit(commit('a')),
            head: TreeSource::Worktree { untracked: true },
            head_commit: Some(commit('a')),
            index: Some("1f".to_owned()),
            worktree: Some("9c".to_owned()),
        }
    }

    #[test]
    fn a_fingerprint_reads_back_as_it_was_written() {
        let committed = SnapshotFingerprint {
            base: TreeSource::Empty,
            head: TreeSource::Commit(commit('b')),
            head_commit: Some(commit('b')),
            index: None,
            worktree: None,
        };
        for fingerprint in [
            worktree_review(),
            committed,
            SnapshotFingerprint {
                base: TreeSource::Index,
                head: TreeSource::Worktree { untracked: false },
                head_commit: None,
                index: Some("00".to_owned()),
                worktree: None,
            },
        ] {
            let text = fingerprint.encode();
            assert_eq!(
                SnapshotFingerprint::parse(&text),
                Some(fingerprint),
                "{text}"
            );
        }
    }

    #[test]
    fn text_that_is_not_a_fingerprint_is_not_read() {
        for text in [
            "",
            "v2 base=empty head=index head_commit=- index=- worktree=-",
            "v1 base=empty head=index",
            "v1 base=nowhere head=index head_commit=- index=- worktree=-",
            "v1 base=commit:abc head=index head_commit=- index=- worktree=-",
            "v1 base=empty head=index head_commit=- index=- worktree=- extra=1",
        ] {
            assert_eq!(SnapshotFingerprint::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_new_commit_moves_the_head_and_an_edit_moves_the_files() {
        let stored = worktree_review();
        assert_eq!(
            stored.moved_since(&stored.clone()),
            Moved {
                head: false,
                files: false
            }
        );
        let edited = SnapshotFingerprint {
            worktree: Some("aa".to_owned()),
            ..stored.clone()
        };
        assert_eq!(
            stored.moved_since(&edited),
            Moved {
                head: false,
                files: true
            }
        );
        let committed = SnapshotFingerprint {
            head_commit: Some(commit('c')),
            ..stored.clone()
        };
        assert_eq!(
            stored.moved_since(&committed),
            Moved {
                head: true,
                files: false
            }
        );
    }

    #[test]
    fn only_rounds_of_commits_can_be_read_again() {
        assert!(!worktree_review().sources().are_kept());
        let committed = SnapshotFingerprint {
            base: TreeSource::Empty,
            head: TreeSource::Commit(commit('b')),
            ..worktree_review()
        };
        assert!(committed.sources().are_kept());
        let staged = SnapshotFingerprint {
            head: TreeSource::Index,
            ..committed
        };
        assert!(!staged.sources().are_kept());
    }
}
