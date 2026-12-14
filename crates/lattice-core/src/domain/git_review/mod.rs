//! # Review (`git_review`)
//!
//! The rules of reviewing changes and documents (docs/design/2026-12-11-review.md):
//! what a comparison or document source is, review lenses and content
//! classification, what changed, where a discussion is anchored and how it
//! follows the text to a new round, what "viewed" means, what a filter shows
//! and hides, which files are generated, and how an anchor becomes a forge's
//! comment position.
//!
//! Pure: this module depends on nothing outside it, not even the rest of the
//! crate. No I/O, no `AppError`. Ports, contracts, adapters and the feature
//! depend on it; it depends on none of them. Capabilities a rule needs from
//! outside (matching a glob) come in through small traits defined here.

pub mod anchor;
pub mod change;
pub mod comment;
pub mod comparison;
pub mod error;
pub mod filter;
pub mod forge;
pub mod forge_position;
pub mod generated;
pub mod ids;
pub mod lens;
pub mod lines;
pub mod path;
pub mod quote;
pub mod review;
pub mod viewed;

pub use anchor::{
    capture, reanchor, Anchor, AnchorStatus, NewVersion, Reanchored, ANCHOR_CONTEXT_LINES,
};
pub use change::{
    BlobRef, ChangeKind, ChangeStatus, FileChange, FileMode, HeadKind, HeadState, LineStats,
};
pub use comment::{
    Author, Comment, CommentBody, CommentKind, CommentStatus, Discussion, DiscussionState, Origin,
    PublishState, Removed, Suggestion,
};
pub use comparison::{
    check_resolved, default_title, effective, ComparisonSpec, DocumentSource, RangeHead,
    ResolvedHead, ReviewSourceKind,
};
pub use error::{DomainResult, GitReviewError};
pub use filter::{FileFacts, Filter, Filtered, GlobMatcher, GlobPattern, HiddenReason, NoGlobs};
pub use forge::{ChangeRequestRef, ForgeAuthor, ForgeHost, ForgeKind, ProjectPath};
pub use generated::{classify, BuiltIn, GeneratedReason, BUILT_IN};
pub use ids::{
    BlobId, CommentId, CommitId, DiscussionId, ObjectFormat, PresetId, RefName, RevSpec, ReviewId,
    ReviewLensId, SnapshotId, TreeId,
};
pub use lens::{
    classify_paths, is_code_path, is_prose_path, validate_saved_lens_name, ContentKind, ReviewLens,
    ReviewLensKind, MAX_LENS_NAME_BYTES, MAX_LENS_RUBRIC_BYTES,
};
pub use lines::{
    line_count, text_lines, DiffOptions, Eol, InlineEdit, LineChange, LineMap, LineRun, LineSpan,
    Side, TextDiff, Whitespace,
};
pub use path::RepoPath;
pub use quote::check_quotes;
pub use review::ReviewState;
pub use viewed::{is_viewed, Mark, Viewed};

#[cfg(test)]
mod anchor_tests;
#[cfg(test)]
mod comment_tests;
#[cfg(test)]
mod comparison_tests;
#[cfg(test)]
mod filter_tests;
#[cfg(test)]
mod lens_tests;
#[cfg(test)]
mod quote_tests;
