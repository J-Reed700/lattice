//! A file's two versions and the text diff between them (design §6.6, §9.1).
//!
//! The wire diff carries both full texts, not hunks only: a column needs the
//! whole file to highlight syntax and to expand collapsed context without
//! another round trip.

use crate::application::ports::git_repository::{FileText, LineEnding};
use crate::domain::git_review::{
    DiffOptions, Eol, InlineEdit, LineChange, LineSpan, TextDiff, Whitespace,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum WhitespaceDto {
    Exact,
    IgnoreTrailing,
    IgnoreAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum EolDto {
    Exact,
    Normalize,
}

/// How two texts are compared. The default ignores trailing whitespace and
/// line-ending differences, so a CRLF-only change doesn't read as a rewrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffOptionsDto {
    pub whitespace: WhitespaceDto,
    pub eol: EolDto,
}

impl Default for DiffOptionsDto {
    fn default() -> Self {
        DiffOptions::default().into()
    }
}

impl From<DiffOptionsDto> for DiffOptions {
    fn from(options: DiffOptionsDto) -> Self {
        Self {
            whitespace: match options.whitespace {
                WhitespaceDto::Exact => Whitespace::Exact,
                WhitespaceDto::IgnoreTrailing => Whitespace::IgnoreTrailing,
                WhitespaceDto::IgnoreAll => Whitespace::IgnoreAll,
            },
            eol: match options.eol {
                EolDto::Exact => Eol::Exact,
                EolDto::Normalize => Eol::Normalize,
            },
        }
    }
}

impl From<DiffOptions> for DiffOptionsDto {
    fn from(options: DiffOptions) -> Self {
        Self {
            whitespace: match options.whitespace {
                Whitespace::Exact => WhitespaceDto::Exact,
                Whitespace::IgnoreTrailing => WhitespaceDto::IgnoreTrailing,
                Whitespace::IgnoreAll => WhitespaceDto::IgnoreAll,
            },
            eol: match options.eol {
                Eol::Exact => EolDto::Exact,
                Eol::Normalize => EolDto::Normalize,
            },
        }
    }
}

/// What a file's line breaks were before the text was normalized to `\n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum LineEndingDto {
    Lf,
    CrLf,
    Mixed,
}

impl From<LineEnding> for LineEndingDto {
    fn from(ending: LineEnding) -> Self {
        match ending {
            LineEnding::Lf => Self::Lf,
            LineEnding::CrLf => Self::CrLf,
            LineEnding::Mixed => Self::Mixed,
        }
    }
}

/// One version of a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileSideDto {
    /// The text with `\r\n` normalized to `\n` (`line_ending` says what it
    /// was). `None` when the file is binary or too large to read.
    pub text: Option<String>,
    pub binary: bool,
    /// Over the read limit; the text was not read.
    pub too_large: bool,
    /// Not valid UTF-8; the text is decoded lossily.
    pub lossy: bool,
    /// Tracked by Git LFS: the text is the pointer file, nothing was
    /// downloaded.
    pub lfs: bool,
    pub line_ending: LineEndingDto,
    pub line_count: u32,
    /// Bytes.
    pub size: u64,
}

impl FileSideDto {
    pub fn new(file: &FileText, lfs: bool) -> Self {
        Self {
            text: file.text.as_deref().map(|text| text.replace("\r\n", "\n")),
            binary: file.binary,
            too_large: file.too_large,
            lossy: file.lossy,
            lfs,
            line_ending: file.line_ending.into(),
            line_count: file.line_count,
            size: file.size,
        }
    }
}

/// Lines `start ..= start + count - 1`, 1-based. A `count` of 0 is the empty
/// side of a pure insertion or deletion, and `start` is the line it sits
/// before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LineSpanDto {
    pub start: u32,
    pub count: u32,
}

impl From<LineSpan> for LineSpanDto {
    fn from(span: LineSpan) -> Self {
        Self {
            start: span.start(),
            count: span.count(),
        }
    }
}

/// A token-level edit inside one changed line pair. Columns are UTF-16 code
/// units, half-open, so they are an editor's offsets without conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InlineEditDto {
    pub old_line: u32,
    pub old_from: u32,
    pub old_to: u32,
    pub new_line: u32,
    pub new_from: u32,
    pub new_to: u32,
}

impl From<&InlineEdit> for InlineEditDto {
    fn from(edit: &InlineEdit) -> Self {
        Self {
            old_line: edit.old_line,
            old_from: edit.old_from,
            old_to: edit.old_to,
            new_line: edit.new_line,
            new_from: edit.new_from,
            new_to: edit.new_to,
        }
    }
}

/// One changed block: lines `old` became lines `new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LineChangeDto {
    pub old: LineSpanDto,
    pub new: LineSpanDto,
    pub inline: Vec<InlineEditDto>,
}

impl From<&LineChange> for LineChangeDto {
    fn from(change: &LineChange) -> Self {
        Self {
            old: change.old.into(),
            new: change.new.into(),
            inline: change.inline.iter().map(InlineEditDto::from).collect(),
        }
    }
}

/// The line changes between two texts, in order, with their totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TextDiffDto {
    pub changes: Vec<LineChangeDto>,
    pub added: u32,
    pub removed: u32,
    /// Every change disappears when whitespace is ignored.
    pub whitespace_only: bool,
}

impl From<&TextDiff> for TextDiffDto {
    fn from(diff: &TextDiff) -> Self {
        Self {
            changes: diff.changes.iter().map(LineChangeDto::from).collect(),
            added: diff.added,
            removed: diff.removed,
            whitespace_only: diff.whitespace_only,
        }
    }
}

/// One file in one round: both versions and the diff between them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffDto {
    pub path: String,
    /// `None` when the file has no base version (it was added).
    pub base: Option<FileSideDto>,
    /// `None` when the file has no head version (it was deleted).
    pub head: Option<FileSideDto>,
    /// Empty when a side is binary or too large to read.
    pub diff: TextDiffDto,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::git_review::BlobId;

    fn blob() -> BlobId {
        BlobId::parse(&"a".repeat(40)).unwrap()
    }

    fn file_text(text: &str, line_ending: LineEnding) -> FileText {
        FileText {
            id: blob(),
            text: Some(text.to_owned()),
            binary: false,
            too_large: false,
            lossy: false,
            line_ending,
            line_count: 2,
            size: text.len() as u64,
        }
    }

    #[test]
    fn a_side_arrives_with_unix_line_breaks_and_says_what_they_were() {
        let side = FileSideDto::new(&file_text("a\r\nb\r\n", LineEnding::CrLf), false);
        assert_eq!(side.text.as_deref(), Some("a\nb\n"));
        assert_eq!(side.line_ending, LineEndingDto::CrLf);
        assert_eq!(side.size, 6);
        let json = serde_json::to_value(&side).unwrap();
        assert_eq!(json["lineEnding"], "crlf");
        assert_eq!(json["tooLarge"], false);
    }

    #[test]
    fn a_lone_carriage_return_is_text_and_stays() {
        let side = FileSideDto::new(&file_text("a\rb\n", LineEnding::Lf), true);
        assert_eq!(side.text.as_deref(), Some("a\rb\n"));
        assert!(side.lfs);
    }

    #[test]
    fn an_unread_side_has_no_text() {
        let side = FileSideDto::new(
            &FileText {
                id: blob(),
                text: None,
                binary: false,
                too_large: true,
                lossy: false,
                line_ending: LineEnding::Lf,
                line_count: 0,
                size: 9_000_000,
            },
            false,
        );
        assert!(side.text.is_none());
        assert!(side.too_large);
    }

    #[test]
    fn options_round_trip_and_default_to_the_domain_default() {
        assert_eq!(
            DiffOptions::from(DiffOptionsDto::default()),
            DiffOptions::default()
        );
        let options = DiffOptions {
            whitespace: Whitespace::IgnoreAll,
            eol: Eol::Exact,
        };
        assert_eq!(DiffOptions::from(DiffOptionsDto::from(options)), options);
        assert_eq!(
            serde_json::to_value(DiffOptionsDto::from(options)).unwrap(),
            serde_json::json!({ "whitespace": "ignoreAll", "eol": "exact" })
        );
    }

    #[test]
    fn a_diff_keeps_its_spans_and_inline_columns() {
        let diff = TextDiff {
            changes: vec![LineChange {
                old: LineSpan::new(2, 1).unwrap(),
                new: LineSpan::new(2, 0).unwrap(),
                inline: vec![InlineEdit {
                    old_line: 2,
                    old_from: 1,
                    old_to: 4,
                    new_line: 2,
                    new_from: 1,
                    new_to: 1,
                }],
            }],
            added: 0,
            removed: 1,
            whitespace_only: false,
        };
        let dto = TextDiffDto::from(&diff);
        assert_eq!(dto.changes.len(), 1);
        assert_eq!(dto.changes[0].new, LineSpanDto { start: 2, count: 0 });
        assert_eq!(dto.changes[0].inline[0].old_to, 4);
        assert_eq!(dto.removed, 1);
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["changes"][0]["inline"][0]["oldFrom"], 1);
        assert_eq!(json["whitespaceOnly"], false);
    }
}
