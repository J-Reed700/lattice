//! A path inside a repository, as git names it.

use super::error::{DomainResult, GitReviewError};
use std::fmt;

/// Relative and `/`-separated, as git stores paths: no leading `/` or `\`
/// (which also rules out a UNC path), no drive (`C:x`), no empty, `.` or `..`
/// segment, no NUL. A backslash separates segments here as it does on Windows,
/// so none of those is hidden behind one (`a\..\b`, `a\\b`). Every path from
/// the frontend or the model is one of these before anything reads it;
/// worktree reads still go through the folder's scope, which also refuses a
/// symlink pointing out.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoPath(String);

impl RepoPath {
    pub fn parse(value: &str) -> DomainResult<Self> {
        let refuse = |reason: &'static str| GitReviewError::InvalidRepoPath {
            path: value.to_owned(),
            reason,
        };
        if value.is_empty() {
            return Err(refuse("empty"));
        }
        if value.contains('\0') {
            return Err(refuse("contains a null byte"));
        }
        // Joined under a folder on Windows, a rooted path (`\x`, `\\server\share`)
        // or one with a drive (`C:x`) replaces the folder instead of going
        // into it, so they are refused everywhere, as `C:/x` is.
        if value.starts_with(['/', '\\']) || is_drive_prefixed(value) {
            return Err(refuse("absolute"));
        }
        for segment in value.split(['/', '\\']) {
            if segment.is_empty() {
                return Err(refuse("has an empty segment"));
            }
            if segment == "." {
                return Err(refuse("has a `.` segment"));
            }
            if is_parent_segment(segment) {
                return Err(refuse("steps to a parent folder"));
            }
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The last segment.
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// Everything before the last segment; `None` at the top level.
    pub fn parent(&self) -> Option<&str> {
        self.0.rsplit_once('/').map(|(parent, _)| parent)
    }

    /// The file name's extension without the dot, if it has one and the
    /// name is not only an extension (`.gitignore` has none).
    pub fn extension(&self) -> Option<&str> {
        let name = self.file_name();
        match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => Some(extension),
            _ => None,
        }
    }

    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `..`, and on Windows any segment of only dots and spaces but `.`, since
/// Windows strips trailing dots and spaces (`.. ` steps up there).
fn is_parent_segment(segment: &str) -> bool {
    segment == ".."
        || (cfg!(windows)
            && segment != "."
            && segment.contains('.')
            && segment.chars().all(|c| c == '.' || c == ' '))
}

/// A drive letter and a colon: `C:/x` and `C:\x` are absolute on Windows, and
/// `C:x` is relative to that drive's current folder, which is not this one.
/// Refused everywhere.
fn is_drive_prefixed(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_git_paths() {
        let path = RepoPath::parse("src/features/a.rs").unwrap();
        assert_eq!(path.file_name(), "a.rs");
        assert_eq!(path.parent(), Some("src/features"));
        assert_eq!(path.extension(), Some("rs"));
        assert_eq!(RepoPath::parse("Cargo.lock").unwrap().parent(), None);
        assert_eq!(RepoPath::parse(".gitignore").unwrap().extension(), None);
        // Two dots inside a name are not a parent step.
        assert!(RepoPath::parse("notes/v1..v2.md").is_ok());
        // A backslash inside a name, and a colon that is not after a drive letter.
        assert!(RepoPath::parse("dir\\file.txt").is_ok());
        assert!(RepoPath::parse("notes/c:x").is_ok());
        assert!(RepoPath::parse("ab:c").is_ok());
    }

    #[test]
    fn refuses_escapes_and_malformed_paths() {
        for bad in [
            "",
            "/etc/passwd",
            "a//b",
            "a/",
            "./a",
            "a/./b",
            "../a",
            "a/../b",
            "a\\..\\b",
            "a\0b",
            "C:/x",
            "c:\\x",
            "C:x",
            "c:",
            "\\x",
            "\\\\server\\share\\x",
            "a\\.\\b",
            "a\\\\b",
            "a\\",
        ] {
            assert!(RepoPath::parse(bad).is_err(), "{bad:?} must be refused");
        }
    }
}
