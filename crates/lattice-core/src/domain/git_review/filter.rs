//! What the columns show and what they hide (design §7.3).
//!
//! One rule, used by the file rail, the columns and the model's
//! `review_files` tool, so "what the user can see" means one thing. A filter
//! never hides a file without saying why: every hidden file is counted under
//! exactly one reason.
//!
//! Globs are `.gitignore` syntax, but the domain doesn't compile them. The
//! feature does (with the `ignore` crate) and passes the result in through
//! [`GlobMatcher`], so this module stays free of dependencies.

use super::change::{ChangeKind, FileChange};
use super::error::{DomainResult, GitReviewError};
use super::path::RepoPath;
use super::viewed::Viewed;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A path pattern in `.gitignore` syntax: trimmed, not empty, at most
/// [`Self::MAX_CHARS`] characters, without a NUL, and not starting with `#`
/// (`.gitignore` reads that as a comment, so the pattern would match nothing;
/// `\#` is a literal `#`). Whether the rest of the syntax is valid is for
/// whoever compiles it.
///
/// A pattern starting with `!` takes files back out of what the patterns
/// before it matched. A list of patterns needs one that doesn't: see
/// [`Self::check_list`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GlobPattern(String);

impl GlobPattern {
    pub const MAX_CHARS: usize = 512;

    pub fn parse(value: &str) -> DomainResult<Self> {
        let pattern = value.trim();
        let refuse = |reason: &'static str| GitReviewError::InvalidGlob {
            // A pattern far over the limit isn't worth echoing whole.
            pattern: pattern.chars().take(80).collect(),
            reason,
        };
        if pattern.is_empty() {
            return Err(refuse("it is empty"));
        }
        if pattern.contains('\0') {
            return Err(refuse("it contains a null byte"));
        }
        if pattern.chars().count() > Self::MAX_CHARS {
            return Err(refuse("it is longer than 512 characters"));
        }
        if pattern.starts_with('#') {
            return Err(refuse(
                "a pattern starting with # is a comment and matches nothing; \
                 write \\# to match a name that starts with #",
            ));
        }
        Ok(Self(pattern.to_owned()))
    }

    /// Whether the pattern starts with `!`: it takes files back out instead of
    /// matching them.
    pub fn is_negation(&self) -> bool {
        self.0.starts_with('!')
    }

    /// Refuses a list that has patterns but none that matches anything: with
    /// only `!` patterns there is nothing for them to take back, so an include
    /// list would hide every file and an exclude list would do nothing, and
    /// either way without a word. An empty list is fine; it is no rule.
    pub fn check_list(patterns: &[Self]) -> DomainResult<()> {
        if patterns.is_empty() || patterns.iter().any(|pattern| !pattern.is_negation()) {
            return Ok(());
        }
        Err(GitReviewError::Refused(
            "A list of patterns needs at least one that doesn't start with !, since a ! pattern \
             only takes files back out of what the others match."
                .to_owned(),
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GlobPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Globs compiled by the caller: whether a path matches any of them.
pub trait GlobMatcher {
    fn is_match(&self, path: &RepoPath) -> bool;
}

impl<F: Fn(&RepoPath) -> bool> GlobMatcher for F {
    fn is_match(&self, path: &RepoPath) -> bool {
        self(path)
    }
}

/// No globs at all: matches nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoGlobs;

impl GlobMatcher for NoGlobs {
    fn is_match(&self, _path: &RepoPath) -> bool {
        false
    }
}

/// What the columns show. The default shows everything.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filter {
    /// Only these kinds of change; `None` is every kind. An empty set shows
    /// nothing.
    pub statuses: Option<BTreeSet<ChangeKind>>,
    /// Only paths matching one of these; empty is every path.
    pub include: Vec<GlobPattern>,
    /// Never paths matching one of these.
    pub exclude: Vec<GlobPattern>,
    /// Only paths whose path or old path contains this, ignoring case. Text
    /// that is blank once trimmed is no rule.
    pub path_text: Option<String>,
    /// Only these languages, as `shared::fs::language` names them; `None` is
    /// every language. A file with no known language is not in any set. An
    /// empty set shows nothing.
    pub languages: Option<BTreeSet<String>>,
    pub hide_generated: bool,
    /// Hides only files known to change nothing but whitespace.
    pub hide_whitespace_only: bool,
    /// Hides files viewed at their current version; a file changed since it
    /// was viewed stays.
    pub hide_viewed: bool,
    pub with_discussions_only: bool,
    pub with_unresolved_only: bool,
}

impl Filter {
    /// Refuses a filter whose include or exclude patterns could never match
    /// anything (see [`GlobPattern::check_list`]).
    pub fn validate(&self) -> DomainResult<()> {
        GlobPattern::check_list(&self.include)?;
        GlobPattern::check_list(&self.exclude)
    }

    /// How many rules the filter holds, for "Filter: 3 rules": the status set,
    /// the language set and the text each count one, every glob counts one,
    /// and so does every switch that is on.
    pub fn rule_count(&self) -> u32 {
        let switches = [
            self.hide_generated,
            self.hide_whitespace_only,
            self.hide_viewed,
            self.with_discussions_only,
            self.with_unresolved_only,
        ];
        let rules = [
            self.statuses.is_some(),
            self.languages.is_some(),
            self.path_text().is_some(),
        ];
        let globs = self.include.len().saturating_add(self.exclude.len());
        let on = rules.into_iter().chain(switches).filter(|on| *on).count();
        u32::try_from(on.saturating_add(globs)).unwrap_or(u32::MAX)
    }

    /// No rules: shows every file.
    pub fn is_empty(&self) -> bool {
        self.rule_count() == 0
    }

    /// The text to look for, when there is some.
    fn path_text(&self) -> Option<&str> {
        self.path_text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    }
}

/// Why a file is hidden. The order is the order the rules are tried in, so a
/// file that several rules hide is counted under the first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HiddenReason {
    Status,
    Path,
    PathText,
    Language,
    Generated,
    WhitespaceOnly,
    Viewed,
    NoDiscussions,
    NoUnresolved,
}

impl HiddenReason {
    pub const ALL: [Self; 9] = [
        Self::Status,
        Self::Path,
        Self::PathText,
        Self::Language,
        Self::Generated,
        Self::WhitespaceOnly,
        Self::Viewed,
        Self::NoDiscussions,
        Self::NoUnresolved,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Path => "path",
            Self::PathText => "pathText",
            Self::Language => "language",
            Self::Generated => "generated",
            Self::WhitespaceOnly => "whitespaceOnly",
            Self::Viewed => "viewed",
            Self::NoDiscussions => "noDiscussions",
            Self::NoUnresolved => "noUnresolved",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
            .ok_or_else(|| GitReviewError::UnknownValue {
                kind: "filter reason",
                value: value.to_owned(),
            })
    }
}

/// What a file's reviewing state adds to the filter's inputs. The caller
/// holds the marks and the discussions; the filter only reads the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileFacts {
    pub viewed: Viewed,
    /// Discussions anchored in the file.
    pub discussions: u32,
    /// Of those, the ones still open.
    pub unresolved: u32,
}

/// The files a filter shows, in their order, and how many it hid for each
/// reason: shown plus hidden is every file given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filtered<'f> {
    pub shown: Vec<&'f FileChange>,
    pub hidden_by: BTreeMap<HiddenReason, u32>,
}

impl Filtered<'_> {
    /// Files hidden, whatever the reason.
    pub fn hidden(&self) -> u32 {
        self.hidden_by
            .values()
            .fold(0, |total, count| total.saturating_add(*count))
    }
}

/// Applies `filter` to `files`. `include` and `exclude` are the filter's
/// globs, compiled; an empty `filter.include` shows every path and never asks
/// `include`. Globs are matched against the file's path. `facts` is asked
/// only for files that get as far as a rule that needs it.
pub fn apply<'f>(
    filter: &Filter,
    include: &dyn GlobMatcher,
    exclude: &dyn GlobMatcher,
    files: &'f [FileChange],
    facts: impl Fn(&FileChange) -> FileFacts,
) -> Filtered<'f> {
    let needle = filter.path_text().map(str::to_lowercase);
    let mut filtered = Filtered {
        shown: Vec::new(),
        hidden_by: BTreeMap::new(),
    };
    for file in files {
        match hidden_reason(filter, needle.as_deref(), include, exclude, file, &facts) {
            None => filtered.shown.push(file),
            Some(reason) => {
                let count = filtered.hidden_by.entry(reason).or_insert(0);
                *count = count.saturating_add(1);
            }
        }
    }
    filtered
}

/// The first rule that hides `file`, in [`HiddenReason`]'s order.
fn hidden_reason(
    filter: &Filter,
    needle: Option<&str>,
    include: &dyn GlobMatcher,
    exclude: &dyn GlobMatcher,
    file: &FileChange,
    facts: &dyn Fn(&FileChange) -> FileFacts,
) -> Option<HiddenReason> {
    if let Some(kinds) = &filter.statuses {
        if !kinds.contains(&file.status.kind()) {
            return Some(HiddenReason::Status);
        }
    }
    let left_out = !filter.include.is_empty() && !include.is_match(&file.path);
    let excluded = !filter.exclude.is_empty() && exclude.is_match(&file.path);
    if left_out || excluded {
        return Some(HiddenReason::Path);
    }
    if let Some(needle) = needle {
        let mentions = |path: &RepoPath| path.as_str().to_lowercase().contains(needle);
        if !(mentions(&file.path) || file.old_path.as_ref().is_some_and(mentions)) {
            return Some(HiddenReason::PathText);
        }
    }
    if let Some(languages) = &filter.languages {
        let listed = file
            .language
            .as_ref()
            .is_some_and(|language| languages.contains(language));
        if !listed {
            return Some(HiddenReason::Language);
        }
    }
    if filter.hide_generated && file.generated.is_some() {
        return Some(HiddenReason::Generated);
    }
    if filter.hide_whitespace_only && file.whitespace_only == Some(true) {
        return Some(HiddenReason::WhitespaceOnly);
    }
    if !(filter.hide_viewed || filter.with_discussions_only || filter.with_unresolved_only) {
        return None;
    }
    let facts = facts(file);
    if filter.hide_viewed && facts.viewed == Viewed::Yes {
        return Some(HiddenReason::Viewed);
    }
    if filter.with_discussions_only && facts.discussions == 0 {
        return Some(HiddenReason::NoDiscussions);
    }
    if filter.with_unresolved_only && facts.unresolved == 0 {
        return Some(HiddenReason::NoUnresolved);
    }
    None
}
