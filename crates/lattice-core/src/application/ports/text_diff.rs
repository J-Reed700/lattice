//! Diffing two texts (design §6.1, §6.6). Separate from the repository port:
//! comparing two texts has nothing to do with where they came from, and the
//! anchoring rules and their tests use it without a repository.
//!
//! Every line diff in a review comes from one implementation, so stats,
//! anchors, the model's tools and the columns all agree on what changed.

use crate::domain::git_review::{DiffOptions, LineMap, TextDiff};

pub trait TextDiffPort: Send + Sync {
    /// The line changes from `old` to `new`, in order, with inline (token)
    /// edits inside changed blocks up to the adapter's bound. Lines are
    /// counted by `domain::git_review::text_lines`; a `\r\n` terminator is
    /// compared only under `Eol::Exact`.
    fn diff(&self, old: &str, new: &str, options: &DiffOptions) -> TextDiff;

    /// For each old line, the new line it became if it survived unchanged: a
    /// line survives when its `text_lines` content is the same, whitespace
    /// included; how it ended (`\r\n`, `\n`, or no terminator at the end of
    /// the file) does not count. A file gaining a final newline or converting
    /// to LF keeps every line. Byte-exact gaps, where a caller needs them,
    /// are `TextDiff::line_map` of a diff computed with `DiffOptions::EXACT`.
    fn line_map(&self, old: &str, new: &str) -> LineMap;
}
