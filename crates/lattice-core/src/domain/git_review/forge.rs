//! The forge vocabulary a review needs: which code host, which project, and
//! which change request (a GitHub pull request or a GitLab merge request),
//! where that change request stands, who has said what about it, and what a
//! host lets a review do (design §11).
//!
//! Nothing here knows how either forge spells these things on the wire; the
//! adapter crate maps its JSON onto them.

use super::error::{DomainResult, GitReviewError};
use std::fmt;

/// A code host with an API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ForgeKind {
    GitHub,
    GitLab,
}

impl ForgeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "github" => Ok(Self::GitHub),
            "gitlab" => Ok(Self::GitLab),
            other => Err(GitReviewError::UnknownValue {
                kind: "forge",
                value: other.to_owned(),
            }),
        }
    }

    /// The forge's name as its own people write it, for messages.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
        }
    }
}

/// A forge's host name, lowercase, with an optional port: `github.com`,
/// `gitlab.example.com:8443`. A port is a number from 1 to 65535 and is kept
/// without leading zeros, so one host has one spelling.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ForgeHost(String);

impl ForgeHost {
    pub fn parse(value: &str) -> DomainResult<Self> {
        let value = value.trim().to_ascii_lowercase();
        let refuse = || GitReviewError::UnknownValue {
            kind: "host",
            value: value.clone(),
        };
        let (name, port) = match value.rsplit_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (value.as_str(), None),
        };
        let label_ok = |label: &str| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        // Digits only (so no sign, no space), and a port that exists: `u16`
        // is 0..=65535, and port 0 is no port.
        let port_number = match port {
            None => None,
            Some(port) if port.bytes().all(|byte| byte.is_ascii_digit()) => {
                match port.parse::<u16>() {
                    Ok(number) if number >= 1 => Some(number),
                    _ => return Err(refuse()),
                }
            }
            Some(_) => return Err(refuse()),
        };
        if name.is_empty() || name.len() > 253 || !name.split('.').all(label_ok) {
            return Err(refuse());
        }
        Ok(Self(match port_number {
            Some(number) => format!("{name}:{number}"),
            None => name.to_owned(),
        }))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ForgeHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A project's path on its forge: `owner/repo` on GitHub, and
/// `group/subgroup/project` (nested groups) on GitLab.
///
/// Both forges treat a project's path without regard to case: `Owner/Repo` and
/// `owner/repo` are one project. So two paths that differ only in ASCII case
/// are equal, hash alike and order alike; the case a person typed is kept for
/// display ([`ProjectPath::as_str`]), and [`ProjectPath::key`] is the one
/// spelling to store and compare in a database.
#[derive(Debug, Clone)]
pub struct ProjectPath(String);

impl PartialEq for ProjectPath {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for ProjectPath {}

impl std::hash::Hash for ProjectPath {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for byte in self.0.bytes() {
            state.write_u8(byte.to_ascii_lowercase());
        }
        // A terminator, as `str`'s own hash has, so a path is not a prefix of
        // another's hashed bytes.
        state.write_u8(0xff);
    }
}

impl PartialOrd for ProjectPath {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ProjectPath {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .bytes()
            .map(|byte| byte.to_ascii_lowercase())
            .cmp(other.0.bytes().map(|byte| byte.to_ascii_lowercase()))
    }
}

impl ProjectPath {
    /// Two or more segments of ASCII letters, digits, `.`, `-` and `_`; no
    /// `.` or `..` segment; a trailing `.git` is dropped.
    pub fn parse(value: &str) -> DomainResult<Self> {
        let trimmed = value.trim().trim_matches('/');
        let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
        let segment_ok = |segment: &str| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
        };
        if trimmed.split('/').count() < 2 || !trimmed.split('/').all(segment_ok) {
            return Err(GitReviewError::UnknownValue {
                kind: "project path",
                value: value.to_owned(),
            });
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path in lowercase: what two spellings of one project share, for a
    /// unique index or a map key.
    pub fn key(&self) -> String {
        self.0.to_ascii_lowercase()
    }
}

impl fmt::Display for ProjectPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One change request: host, project and number (`#12` or `!12`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangeRequestRef {
    pub host: ForgeHost,
    pub project: ProjectPath,
    pub number: u64,
}

impl ChangeRequestRef {
    pub fn new(host: ForgeHost, project: ProjectPath, number: u64) -> DomainResult<Self> {
        if number == 0 {
            return Err(GitReviewError::UnknownValue {
                kind: "change request number",
                value: "0".to_owned(),
            });
        }
        Ok(Self {
            host,
            project,
            number,
        })
    }
}

/// Where a change request stands. A draft is a state of its own, not a flag
/// on an open request: nobody is asked to review a draft, and a forge shows
/// it differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeRequestState {
    Open,
    Draft,
    Merged,
    Closed,
}

impl ChangeRequestState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "open" => Ok(Self::Open),
            "draft" => Ok(Self::Draft),
            "merged" => Ok(Self::Merged),
            "closed" => Ok(Self::Closed),
            other => Err(GitReviewError::UnknownValue {
                kind: "change request state",
                value: other.to_owned(),
            }),
        }
    }

    /// Still being worked on: open or draft. Merged and closed requests keep
    /// their discussions but take no new verdict.
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Open | Self::Draft)
    }
}

/// What one reviewer has said about a change request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewerVerdict {
    Approved,
    ChangesRequested,
    /// Left comments without a verdict.
    Commented,
    /// Asked to review, hasn't yet.
    Requested,
}

impl ReviewerVerdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
            Self::Commented => "commented",
            Self::Requested => "requested",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "approved" => Ok(Self::Approved),
            "changes_requested" => Ok(Self::ChangesRequested),
            "commented" => Ok(Self::Commented),
            "requested" => Ok(Self::Requested),
            other => Err(GitReviewError::UnknownValue {
                kind: "reviewer verdict",
                value: other.to_owned(),
            }),
        }
    }

    /// An approval or a request for changes: the verdicts that count.
    pub const fn is_decisive(self) -> bool {
        matches!(self, Self::Approved | Self::ChangesRequested)
    }

    /// A reviewer's standing after another review of theirs. A later
    /// decisive verdict replaces an earlier one, but a plain comment never
    /// takes back an approval or a request for changes: that is how both
    /// forges show a reviewer who approved and then left a remark.
    pub const fn after(previous: Option<Self>, review: Self) -> Self {
        match (previous, review) {
            (Some(held), Self::Commented) if held.is_decisive() => held,
            (_, review) => review,
        }
    }
}

/// The verdict a user attaches when submitting a review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewVerdict {
    Comment,
    Approve,
    RequestChanges,
}

impl ReviewVerdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Approve => "approve",
            Self::RequestChanges => "request_changes",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "comment" => Ok(Self::Comment),
            "approve" => Ok(Self::Approve),
            "request_changes" => Ok(Self::RequestChanges),
            other => Err(GitReviewError::UnknownValue {
                kind: "review verdict",
                value: other.to_owned(),
            }),
        }
    }
}

/// What a host lets a review do (design §11.2). The adapter fills it in; a
/// button never asks which forge it is on, only whether the host can.
///
/// The default says nothing can be done, so a capability exists only where
/// an adapter has said so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ForgeCapabilities {
    pub approve: bool,
    pub request_changes: bool,
    pub resolve_threads: bool,
    /// A comment may cover several lines.
    pub multi_line: bool,
    /// A comment may belong to a file rather than to lines.
    pub file_comments: bool,
    /// A comment may carry a suggested replacement.
    pub suggestions: bool,
    /// Comments may be gathered into one review and published together.
    pub pending_reviews: bool,
    /// The host is read-only: the token can't write, or the user chose so.
    pub read_only: bool,
}

impl ForgeCapabilities {
    /// These capabilities on a host that is, or isn't, read-only. A read-only
    /// host keeps what it can read and loses every write capability, so the
    /// publish controls have nothing to offer.
    pub fn on_host(self, read_only: bool) -> Self {
        if read_only {
            Self {
                approve: false,
                request_changes: false,
                resolve_threads: false,
                multi_line: false,
                file_comments: false,
                suggestions: false,
                pending_reviews: false,
                read_only: true,
            }
        } else {
            Self {
                read_only: false,
                ..self
            }
        }
    }

    /// Whether anything may be sent to the host.
    pub const fn can_publish(self) -> bool {
        !self.read_only
    }

    /// Whether a review may be submitted with this verdict.
    pub const fn allows(self, verdict: ReviewVerdict) -> bool {
        if self.read_only {
            return false;
        }
        match verdict {
            ReviewVerdict::Comment => true,
            ReviewVerdict::Approve => self.approve,
            ReviewVerdict::RequestChanges => self.request_changes,
        }
    }
}

/// Where a change request's checks (GitHub) or pipeline (GitLab) stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChecksState {
    Passed,
    Failed,
    Pending,
}

impl ChecksState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Pending => "pending",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "passed" => Ok(Self::Passed),
            "failed" => Ok(Self::Failed),
            "pending" => Ok(Self::Pending),
            other => Err(GitReviewError::UnknownValue {
                kind: "checks state",
                value: other.to_owned(),
            }),
        }
    }

    /// The state the counts add up to: one failure fails the lot, otherwise
    /// anything still running keeps it pending. `None` when there are no
    /// checks at all.
    pub const fn of(passed: u32, failed: u32, pending: u32) -> Option<Self> {
        if failed > 0 {
            Some(Self::Failed)
        } else if pending > 0 {
            Some(Self::Pending)
        } else if passed > 0 {
            Some(Self::Passed)
        } else {
            None
        }
    }
}

/// A person on a code host, as a comment imported from it shows them
/// (design §11.6). Every address is a web address or absent: what a host
/// sends is untrusted, and these end up as links and pictures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeAuthor {
    /// The name they sign in with. Never empty.
    pub login: String,
    /// The name they go by, when they have set one.
    pub name: Option<String>,
    /// Where their picture is. The page never loads it: the backend does.
    pub avatar_url: Option<String>,
    /// Their page on the host.
    pub web_url: Option<String>,
}

impl ForgeAuthor {
    /// The longest address kept, in bytes (standard RFC/browser URL bound for
    /// untrusted avatar and profile links).
    pub const MAX_URL_BYTES: usize = 2_048;

    /// Trims everything; a login that is empty or contains control characters
    /// is refused, a name that is empty or contains control characters is none,
    /// and an address that is not a short `http` or `https` address with no
    /// spaces or control characters is none.
    pub fn new(
        login: &str,
        name: Option<&str>,
        avatar_url: Option<&str>,
        web_url: Option<&str>,
    ) -> DomainResult<Self> {
        let login = login.trim();
        if login.is_empty() || login.chars().any(char::is_control) {
            return Err(GitReviewError::Refused(
                "A person on the code host needs a name.".to_owned(),
            ));
        }
        Ok(Self {
            login: login.to_owned(),
            name: name
                .map(str::trim)
                .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
                .map(str::to_owned),
            avatar_url: avatar_url.and_then(web_address),
            web_url: web_url.and_then(web_address),
        })
    }

    /// The name to show: the one they go by, else their login.
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.login)
    }
}

/// `value` when it is a plausible web address.
fn web_address(value: &str) -> Option<String> {
    let value = value.trim();
    let scheme_ok = value.starts_with("https://") || value.starts_with("http://");
    let clean = value.len() <= ForgeAuthor::MAX_URL_BYTES
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace());
    (scheme_ok && clean).then(|| value.to_owned())
}

/// How a change request is named in the UI and in text: `#12` on GitHub,
/// `!12` on GitLab.
pub fn forge_reference(kind: ForgeKind, number: u64) -> String {
    match kind {
        ForgeKind::GitHub => format!("#{number}"),
        ForgeKind::GitLab => format!("!{number}"),
    }
}

#[cfg(test)]
#[path = "forge_tests.rs"]
mod tests;
