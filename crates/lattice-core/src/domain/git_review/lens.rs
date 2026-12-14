//! Review lenses and content-kind classification.
//!
//! A lens frames how a review evaluates content — whether source code, prose,
//! research manuscripts, legal/contract text, or a custom user rubric. When a
//! review uses [`ReviewLensKind::Auto`], the domain resolves it from the
//! reviewed paths' [`ContentKind`].

use super::error::{DomainResult, GitReviewError};
pub use super::ids::ReviewLensId;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Physical/storage guard for a single-line lens name (512 UTF-8 bytes).
///
/// Lens names appear inline in every review summary row and selector pill; this
/// prevents unbounded single-row label payloads in SQLite and IPC summaries
/// without constraining realistic names.
pub const MAX_LENS_NAME_BYTES: usize = 512;

/// Physical prompt-budget and SQLite row-allocation guard for a lens rubric
/// (256 KiB).
///
/// Rubrics are injected into the LLM system prompt and stored inline in
/// `git_reviews.lens_json` / `review_lenses.rubric`. 256 KiB comfortably holds
/// full multi-page editorial/engineering style guides while guarding against
/// accidental multi-megabyte pastes exhausting prompt context or SQLite row
/// memory.
pub const MAX_LENS_RUBRIC_BYTES: usize = 256 * 1024;

/// Which review framing applies to a review.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewLensKind {
    /// Resolve automatically from the reviewed content's [`ContentKind`].
    #[default]
    Auto,
    /// Domain-neutral review for mixed or general content.
    General,
    /// Software engineering / source-code review.
    Code,
    /// Prose, manuscript, documentation, and editorial review.
    Editorial,
    /// Academic, technical, or empirical research review.
    Research,
    /// Legal, policy, or contract review.
    Contract,
    /// User-supplied custom rubric.
    Custom,
}

impl ReviewLensKind {
    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::General,
        Self::Code,
        Self::Editorial,
        Self::Research,
        Self::Contract,
        Self::Custom,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::General => "general",
            Self::Code => "code",
            Self::Editorial => "editorial",
            Self::Research => "research",
            Self::Contract => "contract",
            Self::Custom => "custom",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "auto" => Ok(Self::Auto),
            "general" => Ok(Self::General),
            "code" => Ok(Self::Code),
            "editorial" => Ok(Self::Editorial),
            "research" => Ok(Self::Research),
            "contract" => Ok(Self::Contract),
            "custom" => Ok(Self::Custom),
            other => Err(GitReviewError::UnknownValue {
                kind: "review lens kind",
                value: other.to_owned(),
            }),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::General => "General",
            Self::Code => "Code",
            Self::Editorial => "Editorial",
            Self::Research => "Research",
            Self::Contract => "Contract",
            Self::Custom => "Custom",
        }
    }
}

impl fmt::Display for ReviewLensKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Coarse classification of a review's files used to resolve [`ReviewLensKind::Auto`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Code,
    Prose,
    Mixed,
}

impl ContentKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Prose => "prose",
            Self::Mixed => "mixed",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "code" => Ok(Self::Code),
            "prose" => Ok(Self::Prose),
            "mixed" => Ok(Self::Mixed),
            other => Err(GitReviewError::UnknownValue {
                kind: "content kind",
                value: other.to_owned(),
            }),
        }
    }
}

impl fmt::Display for ContentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The lens attached to a review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewLens {
    pub kind: ReviewLensKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rubric: Option<String>,
}

impl Default for ReviewLens {
    fn default() -> Self {
        Self {
            kind: ReviewLensKind::Auto,
            name: None,
            rubric: None,
        }
    }
}

impl ReviewLens {
    /// A built-in lens with no custom name or extra rubric.
    pub const fn preset(kind: ReviewLensKind) -> Self {
        Self {
            kind,
            name: None,
            rubric: None,
        }
    }

    /// Build and validate a custom lens with user-authored rubric instructions.
    pub fn custom(name: Option<String>, rubric: String) -> DomainResult<Self> {
        let lens = Self {
            kind: ReviewLensKind::Custom,
            name,
            rubric: Some(rubric),
        };
        lens.validate()?;
        Ok(lens)
    }

    /// Resolve [`ReviewLensKind::Auto`] against the reviewed content's kind and
    /// whether the review is backed by a Git repository.
    ///
    /// For Git reviews, [`ContentKind::Mixed`] (for example source code plus
    /// `README.md` or `CHANGELOG.md`) stays on [`ReviewLensKind::Code`] so
    /// existing Git code reviews retain the code-review prompt. Non-Git mixed
    /// folders resolve to [`ReviewLensKind::General`]. Explicit lenses stay
    /// unchanged.
    pub const fn effective_kind(&self, content_kind: ContentKind, is_git: bool) -> ReviewLensKind {
        match self.kind {
            ReviewLensKind::Auto => match content_kind {
                ContentKind::Code => ReviewLensKind::Code,
                ContentKind::Prose => ReviewLensKind::Editorial,
                ContentKind::Mixed if is_git => ReviewLensKind::Code,
                ContentKind::Mixed => ReviewLensKind::General,
            },
            other => other,
        }
    }

    /// Human-facing label: the lens's own name when set and non-blank,
    /// otherwise the kind's built-in label.
    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.kind.label())
    }

    /// Enforce invariants for a review lens:
    /// - [`ReviewLensKind::Custom`] requires a non-empty rubric.
    /// - `name`, when present, must be non-blank, free of control characters,
    ///   and within [`MAX_LENS_NAME_BYTES`].
    /// - `rubric`, when present, must be free of non-whitespace control
    ///   characters (such as NUL) and within [`MAX_LENS_RUBRIC_BYTES`].
    pub fn validate(&self) -> DomainResult<()> {
        if let Some(name) = self.name.as_deref() {
            validate_lens_name(name)?;
        }
        if let Some(rubric) = self.rubric.as_deref() {
            validate_lens_rubric(rubric)?;
        }
        if self.kind == ReviewLensKind::Custom
            && self
                .rubric
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(GitReviewError::Refused(
                "A custom review lens requires rubric instructions.".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Validate a required name for a saved reusable lens, returning its trimmed
/// spelling.
pub fn validate_saved_lens_name(name: &str) -> DomainResult<String> {
    validate_lens_name(name)?;
    Ok(name.trim().to_owned())
}

fn validate_lens_name(name: &str) -> DomainResult<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(GitReviewError::Refused(
            "A review lens name cannot be empty.".to_owned(),
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(GitReviewError::Refused(
            "A review lens name cannot contain control characters.".to_owned(),
        ));
    }
    if trimmed.len() > MAX_LENS_NAME_BYTES {
        return Err(GitReviewError::Refused(format!(
            "A review lens name cannot exceed {MAX_LENS_NAME_BYTES} bytes."
        )));
    }
    Ok(())
}

fn validate_lens_rubric(rubric: &str) -> DomainResult<()> {
    if rubric
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(GitReviewError::Refused(
            "A review lens rubric cannot contain control characters.".to_owned(),
        ));
    }
    if rubric.len() > MAX_LENS_RUBRIC_BYTES {
        return Err(GitReviewError::Refused(format!(
            "A review lens rubric cannot exceed {MAX_LENS_RUBRIC_BYTES} bytes."
        )));
    }
    Ok(())
}

/// Whether `path` names a prose, document, or markup text file.
///
/// Tabular formats (`.csv`, `.tsv`) are excluded so large datasets render in
/// the virtualized code diff view rather than prose redlines.
pub fn is_prose_path(path: &str) -> bool {
    let Some(ext) = extension_lowercase(path) else {
        return false;
    };
    matches!(
        ext.as_str(),
        "md" | "markdown"
            | "txt"
            | "docx"
            | "doc"
            | "pdf"
            | "odt"
            | "rtf"
            | "tex"
            | "rst"
            | "org"
            | "adoc"
            | "html"
            | "htm"
    )
}

/// Whether `path` names a source-code or build/configuration code file.
pub fn is_code_path(path: &str) -> bool {
    let file_name = file_name_of(path);
    if file_name.is_empty() {
        return false;
    }
    if is_prose_path(path) {
        return false;
    }
    if matches!(
        file_name,
        "Makefile"
            | "GNUmakefile"
            | "Dockerfile"
            | "Containerfile"
            | "Justfile"
            | "Jenkinsfile"
            | "Vagrantfile"
            | "Rakefile"
            | "Gemfile"
            | "Podfile"
            | "Procfile"
            | "Brewfile"
            | "BUILD"
            | "WORKSPACE"
    ) {
        return true;
    }
    let Some(ext) = extension_lowercase(path) else {
        return false;
    };
    matches!(
        ext.as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "pyi"
            | "go"
            | "java"
            | "kt"
            | "kts"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
            | "hh"
            | "cs"
            | "rb"
            | "php"
            | "swift"
            | "m"
            | "mm"
            | "scala"
            | "clj"
            | "cljs"
            | "cljc"
            | "ex"
            | "exs"
            | "erl"
            | "hrl"
            | "hs"
            | "ml"
            | "mli"
            | "fs"
            | "fsx"
            | "zig"
            | "nim"
            | "dart"
            | "lua"
            | "r"
            | "jl"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "ps1"
            | "bat"
            | "cmd"
            | "sql"
            | "graphql"
            | "gql"
            | "proto"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "vue"
            | "svelte"
            | "astro"
            | "xml"
            | "json"
            | "jsonc"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "dockerfile"
            | "cmake"
            | "mk"
            | "gradle"
            | "nix"
            | "tf"
            | "hcl"
            | "sol"
            | "vy"
            | "wasm"
            | "wat"
            | "asm"
            | "s"
            | "v"
            | "sv"
            | "vhd"
            | "vhdl"
            | "groovy"
            | "pl"
            | "pm"
            | "tcl"
    )
}

/// Classify a collection of paths into [`ContentKind::Code`],
/// [`ContentKind::Prose`], or [`ContentKind::Mixed`].
///
/// Empty sets and sets containing only unrecognized file types classify as
/// [`ContentKind::Mixed`] so [`ReviewLensKind::Auto`] resolves to
/// [`ReviewLensKind::General`].
pub fn classify_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> ContentKind {
    let mut has_prose = false;
    let mut has_code = false;
    for path in paths {
        if is_prose_path(path) {
            has_prose = true;
        } else if is_code_path(path) {
            has_code = true;
        }
        if has_prose && has_code {
            return ContentKind::Mixed;
        }
    }
    match (has_code, has_prose) {
        (true, false) => ContentKind::Code,
        (false, true) => ContentKind::Prose,
        _ => ContentKind::Mixed,
    }
}

fn file_name_of(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or("")
}

fn extension_lowercase(path: &str) -> Option<String> {
    let file_name = file_name_of(path);
    let (stem, ext) = file_name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}
