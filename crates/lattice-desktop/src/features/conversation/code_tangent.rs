//! The source of a tangent that is about code: a range of lines of one file,
//! as they read when the question was asked.
//!
//! A tangent started from a reply quotes a passage of that reply. This is the
//! other kind of source, and it is the same concept: a side conversation whose
//! starting point is a quotation. The rules for what may be quoted live here, in
//! plain `std` with no storage and no wire format, so a range that breaks one
//! cannot reach the database or the model. The wire twin and its mapper are in
//! `tangent_dto`.

use lattice_core::domain::git_review::{CommitId, RepoPath};
use std::fmt;

/// The most lines one tangent quotes. A tangent is a question about a piece of
/// code; past this it is a question about the file, which the folder tools read.
pub const MAX_LINES: u32 = 500;

/// The most bytes of text one tangent quotes, whatever the lines.
pub const MAX_EXCERPT_BYTES: usize = 64 * 1024;

/// How much of a commit's name a person is shown.
const SHORT_REVISION: usize = 12;

/// The screen a tangent was asked from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSurface {
    Explorer,
    Review,
}

impl CodeSurface {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Explorer => "explorer",
            Self::Review => "review",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "explorer" => Some(Self::Explorer),
            "review" => Some(Self::Review),
            _ => None,
        }
    }
}

/// Why a range of code cannot start a tangent. Each message is written for the
/// person who selected the lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeAnchorError {
    NoRoot,
    BadPath,
    UnquotablePath,
    NoLines,
    TooManyLines { lines: u32 },
    BadRevision,
    EmptyExcerpt,
    ExcerptTooLarge,
}

impl fmt::Display for CodeAnchorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRoot => f.write_str("Open a folder before asking about its code."),
            Self::BadPath => f.write_str("That file is not inside the folder."),
            Self::UnquotablePath => f.write_str(
                "That file's name has a line break, a backtick or another control character, which a tangent can't quote.",
            ),
            Self::NoLines => f.write_str("Select some lines of code for a tangent."),
            Self::TooManyLines { lines } => write!(
                f,
                "Select fewer lines for a tangent: {lines} is more than the {MAX_LINES} it can hold."
            ),
            Self::BadRevision => f.write_str("That commit is not a commit name."),
            Self::EmptyExcerpt => f.write_str("The selected lines are blank. Select some code."),
            Self::ExcerptTooLarge => f.write_str(
                "The selected lines are too long for a tangent. Select a smaller part of the file.",
            ),
        }
    }
}

impl std::error::Error for CodeAnchorError {}

/// What a range of code is made of, before it is checked.
#[derive(Debug, Clone)]
pub struct CodeAnchorParts {
    pub root: String,
    pub path: String,
    pub start_line: u32,
    pub line_count: u32,
    pub revision: Option<String>,
    pub excerpt: String,
    pub surface: CodeSurface,
    pub review_id: Option<String>,
}

/// A range of lines of one file of a repository, at a commit or in the working
/// tree: what a code tangent is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeAnchor {
    root: String,
    path: RepoPath,
    start_line: u32,
    line_count: u32,
    revision: Option<CommitId>,
    excerpt: String,
    surface: CodeSurface,
    review_id: Option<String>,
}

impl CodeAnchor {
    /// Checks the parts and builds the anchor. `path` is relative to `root`,
    /// stays inside it and can be quoted in a prompt; `revision` is a full
    /// commit id, or `None` for the working tree; a blank `review_id` is none.
    pub fn new(parts: CodeAnchorParts) -> Result<Self, CodeAnchorError> {
        if parts.root.trim().is_empty() {
            return Err(CodeAnchorError::NoRoot);
        }
        let path = parse_path(&parts.path)?;
        if parts.start_line < 1 || parts.line_count < 1 {
            return Err(CodeAnchorError::NoLines);
        }
        if parts.line_count > MAX_LINES {
            return Err(CodeAnchorError::TooManyLines {
                lines: parts.line_count,
            });
        }
        let revision = match parts.revision.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(name) => Some(CommitId::parse(name).map_err(|_| CodeAnchorError::BadRevision)?),
        };
        if parts.excerpt.trim().is_empty() {
            return Err(CodeAnchorError::EmptyExcerpt);
        }
        if parts.excerpt.len() > MAX_EXCERPT_BYTES {
            return Err(CodeAnchorError::ExcerptTooLarge);
        }
        let review_id = parts
            .review_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        Ok(Self {
            root: parts.root,
            path,
            start_line: parts.start_line,
            line_count: parts.line_count,
            revision,
            excerpt: parts.excerpt,
            surface: parts.surface,
            review_id,
        })
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn path(&self) -> &str {
        self.path.as_str()
    }

    pub fn start_line(&self) -> u32 {
        self.start_line
    }

    pub fn line_count(&self) -> u32 {
        self.line_count
    }

    /// The last line, 1-based and inclusive.
    pub fn end_line(&self) -> u32 {
        self.start_line.saturating_add(self.line_count - 1)
    }

    pub fn revision(&self) -> Option<&str> {
        self.revision.as_ref().map(CommitId::as_str)
    }

    pub fn excerpt(&self) -> &str {
        &self.excerpt
    }

    pub fn surface(&self) -> CodeSurface {
        self.surface
    }

    pub fn review_id(&self) -> Option<&str> {
        self.review_id.as_deref()
    }

    /// "line 12" or "lines 12–30".
    fn lines_label(&self) -> String {
        if self.line_count == 1 {
            format!("line {}", self.start_line)
        } else {
            format!("lines {}–{}", self.start_line, self.end_line())
        }
    }

    /// What the tangent is called in a list: the file and the lines.
    pub fn title(&self) -> String {
        format!("{} · {}", self.path.file_name(), self.lines_label())
    }

    /// The first thing in the tangent's transcript: the lines, as quoted data
    /// the model reads and not an instruction. A commit is named because the
    /// folder on disk may hold other code at these lines by now.
    pub fn quotation(&self) -> String {
        let place = match self.revision() {
            Some(revision) => format!(
                ", as the commit {} has them",
                revision.get(..SHORT_REVISION).unwrap_or(revision)
            ),
            None => String::new(),
        };
        let fence = "`".repeat(longest_run(&self.excerpt, '`').max(2) + 1);
        let language = self
            .path
            .extension()
            .filter(|extension| extension.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("");
        let code = self.excerpt.trim_end_matches(['\r', '\n']);
        format!(
            "The user selected {} of `{}`{place} and wants to ask about them in a separate thread. The lines, as they read when the question was started:\n\n{fence}{language}\n{code}\n{fence}",
            self.lines_label(),
            self.path.as_str()
        )
    }
}

/// A path under the root that a prompt can carry. Git's rules for a path
/// (`RepoPath`: relative, no `..` or empty segment) decide where it may point;
/// on top of them it must not start with a backslash or a drive (`C:foo` is
/// relative to a drive's own folder on Windows), and it is quoted in the
/// tangent's first message and named in its title, so no line break, backtick
/// or other control character may be in it to end the quotation early.
fn parse_path(path: &str) -> Result<RepoPath, CodeAnchorError> {
    if path.trim().is_empty() || path.starts_with('\\') || is_drive_relative(path) {
        return Err(CodeAnchorError::BadPath);
    }
    let parsed = RepoPath::parse(path).map_err(|_| CodeAnchorError::BadPath)?;
    if path.chars().any(|c| c.is_control() || c == '`') {
        return Err(CodeAnchorError::UnquotablePath);
    }
    Ok(parsed)
}

/// `C:foo`: a drive letter and a colon.
fn is_drive_relative(path: &str) -> bool {
    let mut chars = path.chars();
    matches!((chars.next(), chars.next()), (Some(letter), Some(':')) if letter.is_ascii_alphabetic())
}

/// The longest run of `target` in `text`, so a fence can be longer than any in it.
fn longest_run(text: &str, target: char) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == target {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

#[cfg(test)]
mod tests;
