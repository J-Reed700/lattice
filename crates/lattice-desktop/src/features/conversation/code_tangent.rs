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

/// Single-file in-memory text OOM ceiling shared with the editor and Explorer
/// (`lattice_core::domain::file_edit::MAX_TEXT_BYTES`, 2 MiB), so any selection
/// from an openable text file can start a code tangent.
pub const MAX_EXCERPT_BYTES: usize = lattice_core::domain::file_edit::MAX_TEXT_BYTES;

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
            Self::BadRevision => f.write_str("That commit is not a commit name."),
            Self::EmptyExcerpt => f.write_str("The selected lines are blank. Select some code."),
            Self::ExcerptTooLarge => f.write_str(
                "The selected text exceeds the 2 MiB single-file editor limit. Select a smaller portion of the file.",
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

/// Fits a stored code-tangent [`CodeAnchor::quotation`] to `max_chars` when
/// replaying it into a smaller model's prompt window, keeping the header and
/// closing fence intact and stating how many lines were omitted. Returns `None`
/// when `quotation` is not a code-tangent quotation or already fits in full.
pub fn fit_quotation(quotation: &str, max_chars: usize) -> Option<String> {
    if !quotation.starts_with("The user selected ") || quotation.chars().count() <= max_chars {
        return None;
    }
    let fence_break = quotation.find("\n\n```")?;
    let after_header = &quotation[fence_break + 2..];
    let first_newline = after_header.find('\n')?;
    let open_fence_line = &after_header[..first_newline];
    let fence: String = open_fence_line.chars().take_while(|&c| c == '`').collect();
    if fence.len() < 3 || !quotation.ends_with(&fence) {
        return None;
    }
    let body_end = quotation.len().checked_sub(fence.len())?;
    let body = quotation[fence_break + 2 + first_newline + 1..body_end]
        .strip_suffix('\n')
        .unwrap_or(&quotation[fence_break + 2 + first_newline + 1..body_end]);
    let header_and_open = &quotation[..fence_break + 2 + first_newline + 1];
    let lines: Vec<&str> = body.split('\n').collect();
    let total_lines = lines.len();
    let note_for = |omitted: usize| {
        format!(
            "\n{fence}\n\n[…{omitted} lines of the selected code omitted to fit this model's context window; read_file or read_conversation_history can read the rest.]"
        )
    };
    let fixed_chars = header_and_open.chars().count() + note_for(total_lines).chars().count();
    let mut out = String::from(header_and_open);
    let mut used = fixed_chars;
    let mut kept = 0usize;
    for line in &lines {
        let cost = line.chars().count() + usize::from(kept > 0);
        if used + cost > max_chars {
            break;
        }
        if kept > 0 {
            out.push('\n');
        }
        out.push_str(line);
        used += cost;
        kept += 1;
    }
    out.push_str(&note_for(total_lines.saturating_sub(kept)));
    Some(out)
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
