//! Why a review's rule refused a value or a transition.
//!
//! The domain's own error. It names no layer: the application maps it onto
//! `AppError` with a message written for the user.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitReviewError {
    /// Not a git object id: 40 or 64 hex characters.
    InvalidObjectId { kind: &'static str, value: String },
    /// Not a full ref name (`refs/heads/main`).
    InvalidRefName(String),
    /// Not a revision a user could type: empty, too long, or holding a
    /// control character.
    InvalidRevSpec(String),
    /// Not a record id: empty, too long, or holding something other than
    /// ASCII letters, digits, `-` and `_`.
    InvalidRecordId { kind: &'static str, value: String },
    /// Not a path inside a repository.
    InvalidRepoPath { path: String, reason: &'static str },
    /// Not a path pattern a filter can use: empty, too long or holding a NUL.
    InvalidGlob {
        pattern: String,
        reason: &'static str,
    },
    /// Not a line span: lines are 1-based.
    InvalidLineSpan { start: u32, count: u32 },
    /// A line map whose unchanged runs overlap or run backwards.
    InvalidLineMap,
    /// A spelling the domain doesn't know, such as an unknown comment kind.
    UnknownValue { kind: &'static str, value: String },
    /// A comparison that compares nothing or can't be resolved as asked.
    InvalidComparison(String),
    /// An anchor that doesn't fit the version it names.
    InvalidAnchor(String),
    /// A state change the rules don't allow, e.g. publishing a draft.
    InvalidTransition {
        entity: &'static str,
        from: &'static str,
        to: &'static str,
    },
    /// A rule refused the value, with the reason written for the user.
    Refused(String),
}

impl fmt::Display for GitReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidObjectId { kind, value } => {
                write!(f, "Not a git {kind} id: {value}")
            }
            Self::InvalidRefName(value) => write!(f, "Not a full ref name: {value}"),
            Self::InvalidRevSpec(value) => write!(f, "Not a revision: {value}"),
            Self::InvalidRecordId { kind, value } => write!(f, "Not a {kind} id: {value}"),
            Self::InvalidRepoPath { path, reason } => {
                write!(f, "Not a path in the repository ({reason}): {path}")
            }
            Self::InvalidGlob { pattern, reason } => {
                write!(f, "Not a usable path pattern ({reason}): {pattern}")
            }
            Self::InvalidLineSpan { start, count } => {
                write!(f, "Not a line span: start {start}, {count} lines")
            }
            Self::InvalidLineMap => f.write_str("The line map's runs overlap or run backwards"),
            Self::UnknownValue { kind, value } => write!(f, "Unknown {kind}: {value}"),
            Self::InvalidComparison(reason) => f.write_str(reason),
            Self::InvalidAnchor(reason) => f.write_str(reason),
            // The one refusal a user fixes by acting, so it says how.
            Self::InvalidTransition {
                entity: "comment",
                from: "draft",
                to: "pending",
            } => f.write_str("A draft must be accepted before it can be pending"),
            Self::InvalidTransition { entity, from, to } => {
                write!(f, "A {entity} can't go from {from} to {to}")
            }
            Self::Refused(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for GitReviewError {}

pub type DomainResult<T> = std::result::Result<T, GitReviewError>;
