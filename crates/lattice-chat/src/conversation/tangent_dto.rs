//! Tangents are ordinary conversation transcripts with a parent and a source:
//! a passage of a message, or a range of code.

use super::code_tangent::{CodeAnchor, CodeAnchorError, CodeAnchorParts, CodeSurface};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateTangentRequestDto {
    pub conversation_id: String,
    pub message_id: String,
    pub selected_text: String,
}

/// The screen a code tangent was asked from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum CodeSurfaceDto {
    Explorer,
    Review,
}

impl From<CodeSurfaceDto> for CodeSurface {
    fn from(surface: CodeSurfaceDto) -> Self {
        match surface {
            CodeSurfaceDto::Explorer => Self::Explorer,
            CodeSurfaceDto::Review => Self::Review,
        }
    }
}

impl From<CodeSurface> for CodeSurfaceDto {
    fn from(surface: CodeSurface) -> Self {
        match surface {
            CodeSurface::Explorer => Self::Explorer,
            CodeSurface::Review => Self::Review,
        }
    }
}

/// A range of code a tangent is about: lines of one file of a repository, as
/// they read at a commit (`revision`) or in the working tree (`null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CodeAnchorDto {
    /// The repository's folder.
    pub root: String,
    /// Relative to `root`.
    pub path: String,
    /// 1-based.
    pub start_line: u32,
    pub line_count: u32,
    pub revision: Option<String>,
    /// The lines themselves, as they read when the tangent was asked.
    pub excerpt: String,
    pub surface: CodeSurfaceDto,
    pub review_id: Option<String>,
}

impl TryFrom<CodeAnchorDto> for CodeAnchor {
    type Error = CodeAnchorError;

    fn try_from(dto: CodeAnchorDto) -> Result<Self, Self::Error> {
        CodeAnchor::new(CodeAnchorParts {
            root: dto.root,
            path: dto.path,
            start_line: dto.start_line,
            line_count: dto.line_count,
            revision: dto.revision,
            excerpt: dto.excerpt,
            surface: dto.surface.into(),
            review_id: dto.review_id,
        })
    }
}

/// Opens a tangent on a range of code, from a thread of the screen it is asked
/// on: the review's chat, or the folder's.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateCodeTangentRequestDto {
    pub parent_conversation_id: String,
    pub anchor: CodeAnchorDto,
}

/// The tangents on one file of a repository.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ListCodeTangentsRequestDto {
    pub root: String,
    pub path: String,
}

/// The tangents on every file of a repository, counted.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ListCodeTangentSummariesRequestDto {
    pub root: String,
}

/// How many tangents one version of one file has: what a list of files shows
/// beside a name, without reading the tangents themselves. A version is a
/// commit (`revision`) or the working tree (`null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CodeTangentSummaryDto {
    /// Relative to the repository's folder.
    pub path: String,
    pub revision: Option<String>,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConversationTangentDto {
    pub conversation_id: String,
    pub parent_conversation_id: String,
    /// The conversation the tangent was started from: the one whose reply was
    /// quoted, or, for code, the thread it was asked in.
    pub source_conversation_id: String,
    /// The reply a passage was selected in; none for a tangent on code.
    pub source_message_id: Option<String>,
    /// The passage, or, for code, the quoted lines.
    pub selected_text: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    /// The inherited transcript is context, not the tangent's own discussion.
    pub context_message_count: i64,
    /// Answers the tangent's own discussion has, not counting what it inherited.
    pub reply_count: u32,
    /// Set when the tangent is about a range of code.
    pub code: Option<CodeAnchorDto>,
}
