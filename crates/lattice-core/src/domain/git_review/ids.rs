//! Identities in a review: git's object ids, ref names and revisions as the
//! user typed them, and the ids of the review's own records.

use super::error::{DomainResult, GitReviewError};
use std::fmt;

/// The hash a repository names its objects with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

impl ObjectFormat {
    pub const fn hex_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
        }
    }

    pub const fn from_hex_len(len: usize) -> Option<Self> {
        match len {
            40 => Some(Self::Sha1),
            64 => Some(Self::Sha256),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "sha1" => Ok(Self::Sha1),
            "sha256" => Ok(Self::Sha256),
            other => Err(GitReviewError::UnknownValue {
                kind: "object format",
                value: other.to_owned(),
            }),
        }
    }
}

macro_rules! object_id {
    ($(#[$doc:meta])* $name:ident, $kind:literal) => {
        $(#[$doc])*
        ///
        /// Lowercase hex, 40 (SHA-1) or 64 (SHA-256) characters, checked when
        /// it is made.
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            pub fn parse(value: &str) -> DomainResult<Self> {
                let value = value.trim();
                let well_formed = ObjectFormat::from_hex_len(value.len()).is_some()
                    && value.bytes().all(|byte| byte.is_ascii_hexdigit());
                if !well_formed {
                    return Err(GitReviewError::InvalidObjectId {
                        kind: $kind,
                        value: value.to_owned(),
                    });
                }
                Ok(Self(value.to_ascii_lowercase()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn format(&self) -> ObjectFormat {
                if self.0.len() == ObjectFormat::Sha256.hex_len() {
                    ObjectFormat::Sha256
                } else {
                    ObjectFormat::Sha1
                }
            }

            /// The first seven characters, as git abbreviates for display.
            pub fn short(&self) -> &str {
                self.0.get(..7).unwrap_or(&self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

object_id!(
    /// A commit's id.
    CommitId,
    "commit"
);
object_id!(
    /// A tree's id.
    TreeId,
    "tree"
);
object_id!(
    /// A blob's id: git's hash of a file's bytes. For a worktree or index
    /// version it is the hash git would give the file, computed without
    /// writing it; for a submodule entry it is the commit the entry names.
    BlobId,
    "blob"
);

/// A full ref name, such as `refs/heads/main` or `refs/remotes/origin/main`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RefName(String);

impl RefName {
    /// Checks the parts of git's ref-name rules that matter for reading:
    /// under `refs/`, no empty, `.`-led or `.lock` component, no `..`, no
    /// control character, space or any of `~^:?*[\`, and no `@{`.
    pub fn parse(value: &str) -> DomainResult<Self> {
        let invalid = || GitReviewError::InvalidRefName(value.to_owned());
        let Some(rest) = value.strip_prefix("refs/") else {
            return Err(invalid());
        };
        let bad_char = |c: char| {
            c.is_control() || c == ' ' || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
        };
        if rest.is_empty()
            || value.contains("..")
            || value.contains("@{")
            || value.chars().any(bad_char)
            || value.ends_with('.')
        {
            return Err(invalid());
        }
        for component in rest.split('/') {
            if component.is_empty() || component.starts_with('.') || component.ends_with(".lock") {
                return Err(invalid());
            }
        }
        Ok(Self(value.to_owned()))
    }

    /// A local branch's full name from its short name (`main` →
    /// `refs/heads/main`).
    pub fn branch(short: &str) -> DomainResult<Self> {
        Self::parse(&format!("refs/heads/{short}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name as `git branch` shows it: `refs/heads/` and `refs/tags/`
    /// dropped, `refs/remotes/` dropped to `origin/main`.
    pub fn short(&self) -> &str {
        ["refs/heads/", "refs/tags/", "refs/remotes/"]
            .iter()
            .find_map(|prefix| self.0.strip_prefix(prefix))
            .or_else(|| self.0.strip_prefix("refs/"))
            .unwrap_or(&self.0)
    }

    pub fn is_local_branch(&self) -> bool {
        self.0.starts_with("refs/heads/")
    }

    pub fn is_remote_branch(&self) -> bool {
        self.0.starts_with("refs/remotes/")
    }

    pub fn is_tag(&self) -> bool {
        self.0.starts_with("refs/tags/")
    }
}

impl fmt::Display for RefName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A revision as the user typed or picked it: a ref name, a short name, an id
/// prefix or `HEAD~2`-style navigation. Only a repository can resolve it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RevSpec(String);

impl RevSpec {
    /// Trimmed, non-empty, no control character, and not starting with `-`
    /// (never mistaken for an option).
    pub fn parse(value: &str) -> DomainResult<Self> {
        let value = value.trim();
        if value.is_empty() || value.starts_with('-') || value.chars().any(char::is_control) {
            return Err(GitReviewError::InvalidRevSpec(value.to_owned()));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RevSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

macro_rules! record_id {
    ($(#[$doc:meta])* $name:ident, $kind:literal) => {
        $(#[$doc])*
        ///
        /// Made by the layer that stores it (a UUID today); the domain only
        /// checks it is 1–64 ASCII letters, digits, `-` or `_`.
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            pub fn parse(value: &str) -> DomainResult<Self> {
                let well_formed = !value.is_empty()
                    && value.len() <= 64
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
                if !well_formed {
                    return Err(GitReviewError::InvalidRecordId {
                        kind: $kind,
                        value: value.to_owned(),
                    });
                }
                Ok(Self(value.to_owned()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

record_id!(
    /// A review.
    ReviewId,
    "review"
);
record_id!(
    /// One resolution of a review's comparison (a "round" in the UI).
    SnapshotId,
    "snapshot"
);
record_id!(
    /// A discussion: a thread of comments on one anchor.
    DiscussionId,
    "discussion"
);
record_id!(
    /// One comment in a discussion.
    CommentId,
    "comment"
);
record_id!(
    /// A saved filter.
    PresetId,
    "preset"
);
record_id!(
    /// A saved review lens.
    ReviewLensId,
    "review lens"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_ids_take_both_formats_and_lowercase() {
        let sha1 = CommitId::parse("A1B2C3D4E5F60718293A4B5C6D7E8F9012345678").unwrap();
        assert_eq!(sha1.as_str(), "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678");
        assert_eq!(sha1.format(), ObjectFormat::Sha1);
        assert_eq!(sha1.short(), "a1b2c3d");
        let sha256 = BlobId::parse(&"ab".repeat(32)).unwrap();
        assert_eq!(sha256.format(), ObjectFormat::Sha256);
    }

    #[test]
    fn object_ids_refuse_other_lengths_and_non_hex() {
        assert!(CommitId::parse("abc").is_err());
        assert!(CommitId::parse(&"g".repeat(40)).is_err());
        assert!(TreeId::parse(&"a".repeat(41)).is_err());
        assert!(TreeId::parse("").is_err());
    }

    #[test]
    fn ref_names_follow_git_rules() {
        let name = RefName::parse("refs/remotes/origin/feat/x").unwrap();
        assert_eq!(name.short(), "origin/feat/x");
        assert!(name.is_remote_branch());
        assert_eq!(RefName::branch("main").unwrap().short(), "main");
        for bad in [
            "main",
            "refs/",
            "refs/heads/a..b",
            "refs/heads/.hidden",
            "refs/heads/x.lock",
            "refs/heads/a b",
            "refs/heads/a~1",
            "refs/heads//a",
            "refs/heads/a@{1}",
            "refs/heads/a.",
        ] {
            assert!(RefName::parse(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn rev_specs_refuse_options_and_control_characters() {
        assert_eq!(RevSpec::parse("  HEAD~2 ").unwrap().as_str(), "HEAD~2");
        let deep_branch = format!("refs/heads/{}", "segment/".repeat(60));
        assert_eq!(RevSpec::parse(&deep_branch).unwrap().as_str(), deep_branch);
        assert!(RevSpec::parse("").is_err());
        assert!(RevSpec::parse("--output=x").is_err());
        assert!(RevSpec::parse("a\nb").is_err());
        assert!(RevSpec::parse("a\0b").is_err());
    }

    #[test]
    fn record_ids_are_plain_ascii() {
        assert!(ReviewId::parse("0b6f8f9e-2c1a-4d7e-9a43-5f0e1c2d3b4a").is_ok());
        assert!(CommentId::parse("").is_err());
        assert!(CommentId::parse("a/b").is_err());
        assert!(CommentId::parse(&"a".repeat(65)).is_err());
    }
}
