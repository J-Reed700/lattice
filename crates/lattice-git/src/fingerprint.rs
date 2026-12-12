//! The staleness fingerprint (design §6.7): cheap to compute, and different
//! whenever anything a review could show has changed.
//!
//! Three digests, so the caller can say what moved: every ref and `HEAD`'s
//! target (all of them, not only the ones a review names: it says "something
//! in the refs moved"); the index's entries (path, mode, id, stage and the
//! intent-to-add, skip-worktree and assume-unchanged flags, and not the file,
//! so a `git status` that refreshes stat data in the index moves nothing); and
//! the worktree's changed paths with their sizes and modification times and
//! the commit each submodule is at. The worktree part comes from a status walk
//! that reads a file's contents only when its size and time don't settle
//! whether it changed, and it never writes the index back.

use crate::config::Config;
use crate::error::read_failed;
use crate::limits::FINGERPRINT_STAT_PATHS;
use crate::repo::GixRepository;
use crate::view;
use crate::worktree::{self, Files, Reach, Seen, Smallest, Tracked};
use gix::index::entry::Flags;
use gix::refs::TargetRef;
use lattice_core::application::ports::git_repository::{FingerprintOptions, RepoFingerprint};
use lattice_core::domain::git_review::{HeadState, RepoPath};
use lattice_core::shared::error::Result;
use sha2::{Digest, Sha256};
use std::fs::Metadata;
use std::time::UNIX_EPOCH;

pub(crate) fn of(repo: &GixRepository, options: &FingerprintOptions) -> Result<RepoFingerprint> {
    let handle = repo.handle();
    let head = match repo.head_state()? {
        HeadState::Branch { commit, .. } | HeadState::Detached { commit } => Some(commit),
        HeadState::Unborn { .. } => None,
    };
    let index = if options.index {
        Some(index_digest(&handle)?)
    } else {
        None
    };
    let worktree = match options.worktree {
        Some(request) => {
            let files = Files::new(&repo.root, &handle)?;
            Some(worktree_digest(
                &handle,
                &files,
                request.untracked && Config::read(&handle).untracked,
            )?)
        }
        None => None,
    };
    Ok(RepoFingerprint {
        head,
        refs: refs_digest(&handle)?,
        index,
        worktree,
    })
}

fn finish(hasher: Sha256) -> String {
    hex::encode(hasher.finalize())
}

/// Every ref and what it points at, and what `HEAD` points at: switching to
/// another branch at the same commit changes it.
fn refs_digest(handle: &gix::Repository) -> Result<String> {
    let mut lines = Vec::new();
    let head = handle
        .try_find_reference("HEAD")
        .map_err(|err| read_failed("HEAD", err))?;
    lines.push(match &head {
        Some(head) => format!("HEAD {}", describe(head.target())),
        None => "HEAD".to_string(),
    });
    let platform = handle
        .references()
        .map_err(|err| read_failed("the repository's refs", err))?;
    let all = platform
        .all()
        .map_err(|err| read_failed("the repository's refs", err))?;
    for reference in all {
        lines.push(match reference {
            Ok(reference) => format!(
                "{} {}",
                reference.name().as_bstr(),
                describe(reference.target())
            ),
            // A ref that can't be read still counts: fixing it changes the digest.
            Err(err) => format!("unreadable {err}"),
        });
    }
    lines.sort();
    let mut hasher = Sha256::new();
    for line in &lines {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    Ok(finish(hasher))
}

fn describe(target: TargetRef<'_>) -> String {
    match target {
        TargetRef::Object(id) => id.to_hex().to_string(),
        TargetRef::Symbolic(name) => format!("ref: {}", name.as_bstr()),
    }
}

/// The index's entries: for each, its path, mode, id, stage and the flags that
/// change what a review shows. The index file itself is not digested: its
/// checksum, size and time move whenever anything (`git status`, an editor's
/// git integration) refreshes the stat data it caches, with the same files
/// staged. A sparse index's collapsed folders are entries like the rest.
fn index_digest(handle: &gix::Repository) -> Result<String> {
    let mut hasher = Sha256::new();
    let index = handle
        .index_or_empty()
        .map_err(|err| read_failed("the staged files", err))?;
    let state: &gix::index::State = &index;
    hasher.update(b"index");
    for entry in state.entries() {
        hasher.update(entry.path(state));
        hasher.update(b"\0");
        hasher.update(entry.mode.bits().to_le_bytes());
        hasher.update(entry.id.as_bytes());
        hasher.update(entry.stage_raw().to_le_bytes());
        hasher.update([
            u8::from(entry.flags.contains(Flags::INTENT_TO_ADD)),
            u8::from(entry.flags.contains(Flags::SKIP_WORKTREE)),
            u8::from(entry.flags.contains(Flags::ASSUME_VALID)),
        ]);
    }
    Ok(finish(hasher))
}

/// The paths that differ from the index, and untracked ones if asked, each
/// with its size, modification time and whether it is executable, and the
/// commit each submodule is at.
///
/// The walk finds paths in no particular order, so the digest is built from
/// the smallest [`FINGERPRINT_STAT_PATHS`] of them, statted in path order, and
/// the others only add their name to a sum that doesn't depend on order: nothing
/// grows with the number of paths, and the digest is the same for the same
/// worktree however the walk went.
fn worktree_digest(handle: &gix::Repository, files: &Files, untracked: bool) -> Result<String> {
    let mut kept: Smallest<(String, u8)> = Smallest::new(FINGERPRINT_STAT_PATHS);
    let mut beyond = Lanes::default();
    worktree::stream(handle, untracked, |seen| {
        let (path, marker) = match seen {
            Seen::Tracked(path, Tracked::Gone) => (path, b'g'),
            Seen::Tracked(path, Tracked::Differs { content: true }) => (path, b'c'),
            Seen::Tracked(path, Tracked::Differs { content: false }) => (path, b'm'),
            Seen::Untracked(path) => (path, b'n'),
        };
        if let Some((path, marker)) = kept.push((path, marker)) {
            beyond.add(&path, marker);
        }
    })?;
    let mut hasher = Sha256::new();
    for (path, marker) in kept.into_sorted() {
        hasher.update([marker]);
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        if marker == b'g' {
            continue;
        }
        // Through the folder's scope like every other read of the worktree: a
        // path that leads out of the repository is not stat-ed, and is
        // digested as absent, as one that can't be shown is.
        let reached = RepoPath::parse(&path).ok().map(|path| files.reach(&path));
        match reached {
            Some(Reach::At(_, metadata)) => {
                hasher.update(metadata.len().to_le_bytes());
                hasher.update(modified_nanos(&metadata).to_le_bytes());
                hasher.update([u8::from(is_executable(&metadata))]);
            }
            Some(Reach::Absent | Reach::Outside) | None => hasher.update(b"absent"),
        }
    }
    // Paths past the bound still count, so a burst of new files moves it.
    hasher.update(beyond.bytes());
    for (path, _recorded) in view::submodules(handle)? {
        if let Some(head) = files.submodule_head(path.as_str()) {
            hasher.update(b"submodule:");
            hasher.update(path.as_str().as_bytes());
            hasher.update(b"\0");
            hasher.update(head.as_bytes());
        }
    }
    Ok(finish(hasher))
}

/// A sum of digests: adding is commutative, so the order paths arrive in
/// doesn't matter.
#[derive(Default)]
struct Lanes {
    lanes: [u64; 4],
    count: u64,
}

impl Lanes {
    fn add(&mut self, path: &str, marker: u8) {
        let mut hasher = Sha256::new();
        hasher.update([marker]);
        hasher.update(path.as_bytes());
        let digest = hasher.finalize();
        let (chunks, _) = digest.as_chunks::<8>();
        for (lane, chunk) in self.lanes.iter_mut().zip(chunks) {
            *lane = lane.wrapping_add(u64::from_le_bytes(*chunk));
        }
        self.count = self.count.saturating_add(1);
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(40);
        for lane in self.lanes {
            out.extend_from_slice(&lane.to_le_bytes());
        }
        out.extend_from_slice(&self.count.to_le_bytes());
        out
    }
}

/// Modification time as nanoseconds since the epoch; 0 where unavailable.
fn modified_nanos(metadata: &Metadata) -> u128 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_nanos())
}

#[cfg(unix)]
fn is_executable(metadata: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o100 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &Metadata) -> bool {
    false
}
