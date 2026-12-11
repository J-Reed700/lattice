//! Conversions between gix's values and the port's.
//!
//! gix names objects with its own `ObjectId` and paths with byte strings; the
//! port names them with validated strings. Everything that crosses goes
//! through here, so a value that can't be represented (a path that isn't text,
//! an id of a length no repository uses) is one decision in one place.

use crate::error::unrepresentable;
use gix::bstr::{BStr, ByteSlice};
use gix::ObjectId;
use lattice_core::application::ports::git_repository::Signature;
use lattice_core::domain::git_review::{BlobId, CommitId, ObjectFormat, RefName, RepoPath, TreeId};
use lattice_core::shared::error::Result;

/// An object id as lowercase hex.
pub(crate) fn hex(id: &gix::oid) -> String {
    id.to_hex().to_string()
}

pub(crate) fn commit_id(id: &gix::oid) -> Result<CommitId> {
    CommitId::parse(&hex(id)).map_err(|err| unrepresentable("A commit id", err))
}

pub(crate) fn tree_id(id: &gix::oid) -> Result<TreeId> {
    TreeId::parse(&hex(id)).map_err(|err| unrepresentable("A tree id", err))
}

pub(crate) fn blob_id(id: &gix::oid) -> Result<BlobId> {
    BlobId::parse(&hex(id)).map_err(|err| unrepresentable("A file version id", err))
}

/// gix's id for a port id. Fails only for a string that is not hex of a known
/// length, which the port's own types never hold.
pub(crate) fn object_id(hex: &str) -> Result<ObjectId> {
    ObjectId::from_hex(hex.as_bytes()).map_err(|err| unrepresentable("An object id", err))
}

/// The hash a repository uses, in the port's terms. `None` for a hash this
/// build of gix doesn't know (the kind enum is open-ended).
pub(crate) fn object_format(kind: gix::hash::Kind) -> Option<ObjectFormat> {
    match kind {
        gix::hash::Kind::Sha1 => Some(ObjectFormat::Sha1),
        gix::hash::Kind::Sha256 => Some(ObjectFormat::Sha256),
        _ => None,
    }
}

/// A full ref name in the port's terms; `None` for a name that isn't text or
/// breaks the port's ref-name rules (such a ref isn't listed).
pub(crate) fn ref_name(name: &gix::refs::FullNameRef) -> Option<RefName> {
    RefName::parse(name.as_bstr().to_str().ok()?).ok()
}

/// A path as git stores it, in the port's terms. `None` for a name that isn't
/// valid UTF-8 or that the port refuses (`a\..\b`); such a path cannot be
/// shown, so the caller leaves it out and says so in the log.
pub(crate) fn repo_path(path: &BStr) -> Option<RepoPath> {
    RepoPath::parse(path.to_str().ok()?).ok()
}

/// The path bytes git expects for a port path.
pub(crate) fn path_bytes(path: &RepoPath) -> &BStr {
    path.as_str().as_bytes().as_bstr()
}

/// Unix seconds to the port's milliseconds, saturating at the ends.
pub(crate) fn millis(seconds: i64) -> i64 {
    seconds.saturating_mul(1000)
}

pub(crate) fn signature(sig: gix::actor::SignatureRef<'_>) -> Signature {
    Signature {
        name: sig.name.to_str_lossy().into_owned(),
        email: sig.email.to_str_lossy().into_owned(),
        at: millis(sig.seconds()),
    }
}

/// The subject of a commit message, as `git log --oneline` shows it: its first
/// paragraph, up to the first blank line, with a wrapped subject's lines
/// joined by a space.
pub(crate) fn subject(message: &BStr) -> String {
    let text = message.to_str_lossy();
    text.lines()
        .map(str::trim)
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The whole message as text, undecodable bytes replaced.
pub(crate) fn message_text(message: &BStr) -> String {
    message.to_str_lossy().into_owned()
}

#[cfg(test)]
mod tests;
