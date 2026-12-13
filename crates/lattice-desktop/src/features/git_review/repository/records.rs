//! How the JSON columns are written: private serde twins of the domain values
//! they hold.
//!
//! The domain has no serde, and the wire DTOs are not the storage format (a
//! renamed wire field must not strand stored rows), so each JSON column has a
//! record of its own here. Readers are lenient about fields a later version
//! adds; writers write every field.

use crate::features::git_review::errors::unreadable;
use lattice_core::domain::git_review::filter::{Filter, GlobPattern};
use lattice_core::domain::git_review::{
    Anchor, BlobId, ChangeKind, ChangeRequestRef, ComparisonSpec, DocumentSource, ForgeHost,
    GitReviewError, LineSpan, ProjectPath, RangeHead, RepoPath, RevSpec, ReviewLens,
    ReviewLensKind, Side, SnapshotId,
};
use lattice_core::shared::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DocumentSourceRecord {
    File {
        path: String,
    },
    Library {
        document_id: String,
        title: String,
    },
}

impl From<&DocumentSource> for DocumentSourceRecord {
    fn from(source: &DocumentSource) -> Self {
        match source {
            DocumentSource::File { path } => Self::File { path: path.clone() },
            DocumentSource::Library { document_id, title } => Self::Library {
                document_id: document_id.clone(),
                title: title.clone(),
            },
        }
    }
}

impl From<DocumentSourceRecord> for DocumentSource {
    fn from(record: DocumentSourceRecord) -> Self {
        match record {
            DocumentSourceRecord::File { path } => Self::File { path },
            DocumentSourceRecord::Library { document_id, title } => {
                Self::Library { document_id, title }
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum ComparisonRecord {
    Uncommitted {
        untracked: bool,
    },
    Staged,
    Unstaged {
        untracked: bool,
    },
    Branch {
        head: String,
        base: Option<String>,
    },
    Commit {
        commit: String,
    },
    Range {
        base: String,
        head: RangeHeadRecord,
        three_dot: bool,
    },
    ChangeRequest {
        host: String,
        project: String,
        number: u64,
    },
    Document {
        head: DocumentSourceRecord,
    },
    DocumentComparison {
        base: DocumentSourceRecord,
        head: DocumentSourceRecord,
    },
    FolderBaseline {
        root: String,
    },
    FolderComparison {
        base_root: String,
        head_root: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RangeHeadRecord {
    Rev(String),
    Worktree,
}

impl From<&ComparisonSpec> for ComparisonRecord {
    fn from(spec: &ComparisonSpec) -> Self {
        match spec {
            ComparisonSpec::Uncommitted { untracked } => Self::Uncommitted {
                untracked: *untracked,
            },
            ComparisonSpec::Staged => Self::Staged,
            ComparisonSpec::Unstaged { untracked } => Self::Unstaged {
                untracked: *untracked,
            },
            ComparisonSpec::Branch { head, base } => Self::Branch {
                head: head.as_str().to_owned(),
                base: base.as_ref().map(|base| base.as_str().to_owned()),
            },
            ComparisonSpec::Commit { commit } => Self::Commit {
                commit: commit.as_str().to_owned(),
            },
            ComparisonSpec::Range {
                base,
                head,
                three_dot,
            } => Self::Range {
                base: base.as_str().to_owned(),
                head: match head {
                    RangeHead::Rev(rev) => RangeHeadRecord::Rev(rev.as_str().to_owned()),
                    RangeHead::Worktree => RangeHeadRecord::Worktree,
                },
                three_dot: *three_dot,
            },
            ComparisonSpec::ChangeRequest(request) => Self::ChangeRequest {
                host: request.host.as_str().to_owned(),
                project: request.project.as_str().to_owned(),
                number: request.number,
            },
            ComparisonSpec::Document { head } => Self::Document { head: head.into() },
            ComparisonSpec::DocumentComparison { base, head } => Self::DocumentComparison {
                base: base.into(),
                head: head.into(),
            },
            ComparisonSpec::FolderBaseline { root } => Self::FolderBaseline { root: root.clone() },
            ComparisonSpec::FolderComparison {
                base_root,
                head_root,
            } => Self::FolderComparison {
                base_root: base_root.clone(),
                head_root: head_root.clone(),
            },
        }
    }
}

impl ComparisonRecord {
    fn into_spec(self) -> Result<ComparisonSpec> {
        let spec = match self {
            Self::Uncommitted { untracked } => ComparisonSpec::Uncommitted { untracked },
            Self::Staged => ComparisonSpec::Staged,
            Self::Unstaged { untracked } => ComparisonSpec::Unstaged { untracked },
            Self::Branch { head, base } => ComparisonSpec::Branch {
                head: RevSpec::parse(&head).map_err(bad_comparison)?,
                base: base
                    .map(|base| RevSpec::parse(&base))
                    .transpose()
                    .map_err(bad_comparison)?,
            },
            Self::Commit { commit } => ComparisonSpec::Commit {
                commit: RevSpec::parse(&commit).map_err(bad_comparison)?,
            },
            Self::Range {
                base,
                head,
                three_dot,
            } => ComparisonSpec::Range {
                base: RevSpec::parse(&base).map_err(bad_comparison)?,
                head: match head {
                    RangeHeadRecord::Rev(rev) => {
                        RangeHead::Rev(RevSpec::parse(&rev).map_err(bad_comparison)?)
                    }
                    RangeHeadRecord::Worktree => RangeHead::Worktree,
                },
                three_dot,
            },
            Self::ChangeRequest {
                host,
                project,
                number,
            } => ComparisonSpec::ChangeRequest(
                ChangeRequestRef::new(
                    ForgeHost::parse(&host).map_err(bad_comparison)?,
                    ProjectPath::parse(&project).map_err(bad_comparison)?,
                    number,
                )
                .map_err(bad_comparison)?,
            ),
            Self::Document { head } => ComparisonSpec::Document { head: head.into() },
            Self::DocumentComparison { base, head } => ComparisonSpec::DocumentComparison {
                base: base.into(),
                head: head.into(),
            },
            Self::FolderBaseline { root } => ComparisonSpec::FolderBaseline { root },
            Self::FolderComparison {
                base_root,
                head_root,
            } => ComparisonSpec::FolderComparison {
                base_root,
                head_root,
            },
        };
        spec.validate().map_err(bad_comparison)?;
        Ok(spec)
    }
}

fn bad_comparison(error: GitReviewError) -> AppError {
    unreadable("comparison", error)
}

fn bad_lens(error: GitReviewError) -> AppError {
    unreadable("review lens", error)
}

fn bad_anchor(error: GitReviewError) -> AppError {
    unreadable("anchor", error)
}

fn bad_filter(error: GitReviewError) -> AppError {
    unreadable("filter", error)
}

pub(super) fn comparison_to_json(spec: &ComparisonSpec) -> Result<String> {
    serde_json::to_string(&ComparisonRecord::from(spec)).map_err(serialization_error)
}

pub(super) fn comparison_from_json(json: &str) -> Result<ComparisonSpec> {
    serde_json::from_str::<ComparisonRecord>(json)
        .map_err(|error| unreadable("comparison", error))?
        .into_spec()
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LensRecord {
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rubric: Option<String>,
}

impl Default for LensRecord {
    fn default() -> Self {
        Self {
            kind: ReviewLensKind::Auto.as_str().to_owned(),
            name: None,
            rubric: None,
        }
    }
}

impl From<&ReviewLens> for LensRecord {
    fn from(lens: &ReviewLens) -> Self {
        Self {
            kind: lens.kind.as_str().to_owned(),
            name: lens.name.clone(),
            rubric: lens.rubric.clone(),
        }
    }
}

impl LensRecord {
    fn into_lens(self) -> Result<ReviewLens> {
        let lens = ReviewLens {
            kind: ReviewLensKind::parse(&self.kind).map_err(bad_lens)?,
            name: self.name,
            rubric: self.rubric,
        };
        lens.validate().map_err(bad_lens)?;
        Ok(lens)
    }
}

pub(super) fn lens_to_json(lens: &ReviewLens) -> Result<String> {
    serde_json::to_string(&LensRecord::from(lens)).map_err(serialization_error)
}

pub(super) fn lens_from_json(json: Option<&str>) -> Result<ReviewLens> {
    let Some(raw) = json.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(ReviewLens::default());
    };
    serde_json::from_str::<LensRecord>(raw)
        .map_err(|error| unreadable("review lens", error))?
        .into_lens()
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnchorRecord {
    snapshot_id: String,
    side: String,
    path: String,
    start_line: u32,
    line_count: u32,
    blob: Option<String>,
    #[serde(default)]
    text: Vec<String>,
    #[serde(default)]
    before: Vec<String>,
    #[serde(default)]
    after: Vec<String>,
}

impl From<&Anchor> for AnchorRecord {
    fn from(anchor: &Anchor) -> Self {
        Self {
            snapshot_id: anchor.snapshot_id.as_str().to_owned(),
            side: anchor.side.as_str().to_owned(),
            path: anchor.path.as_str().to_owned(),
            start_line: anchor.lines.start(),
            line_count: anchor.lines.count(),
            blob: anchor.blob.as_ref().map(|blob| blob.as_str().to_owned()),
            text: anchor.text.clone(),
            before: anchor.before.clone(),
            after: anchor.after.clone(),
        }
    }
}

impl AnchorRecord {
    fn into_anchor(self) -> Result<Anchor> {
        let anchor = Anchor {
            snapshot_id: SnapshotId::parse(&self.snapshot_id).map_err(bad_anchor)?,
            side: Side::parse(&self.side).map_err(bad_anchor)?,
            path: RepoPath::parse(&self.path).map_err(bad_anchor)?,
            lines: LineSpan::new(self.start_line, self.line_count).map_err(bad_anchor)?,
            blob: self
                .blob
                .map(|blob| BlobId::parse(&blob))
                .transpose()
                .map_err(bad_anchor)?,
            text: self.text,
            before: self.before,
            after: self.after,
        };
        anchor.validate().map_err(bad_anchor)?;
        Ok(anchor)
    }
}

pub(super) fn anchor_to_json(anchor: &Anchor) -> Result<String> {
    serde_json::to_string(&AnchorRecord::from(anchor)).map_err(serialization_error)
}

pub(super) fn anchor_from_json(json: &str) -> Result<Anchor> {
    serde_json::from_str::<AnchorRecord>(json)
        .map_err(|error| unreadable("anchor", error))?
        .into_anchor()
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct FilterRecord {
    statuses: Option<Vec<String>>,
    include: Vec<String>,
    exclude: Vec<String>,
    path_text: Option<String>,
    languages: Option<Vec<String>>,
    hide_generated: bool,
    hide_whitespace_only: bool,
    hide_viewed: bool,
    with_discussions_only: bool,
    with_unresolved_only: bool,
}

impl From<&Filter> for FilterRecord {
    fn from(filter: &Filter) -> Self {
        let globs = |patterns: &[GlobPattern]| {
            patterns
                .iter()
                .map(|pattern| pattern.as_str().to_owned())
                .collect()
        };
        Self {
            statuses: filter
                .statuses
                .as_ref()
                .map(|kinds| kinds.iter().map(|kind| kind.as_str().to_owned()).collect()),
            include: globs(&filter.include),
            exclude: globs(&filter.exclude),
            path_text: filter.path_text.clone(),
            languages: filter
                .languages
                .as_ref()
                .map(|languages| languages.iter().cloned().collect()),
            hide_generated: filter.hide_generated,
            hide_whitespace_only: filter.hide_whitespace_only,
            hide_viewed: filter.hide_viewed,
            with_discussions_only: filter.with_discussions_only,
            with_unresolved_only: filter.with_unresolved_only,
        }
    }
}

impl FilterRecord {
    fn into_filter(self) -> Result<Filter> {
        let globs = |patterns: Vec<String>| {
            patterns
                .iter()
                .map(|pattern| GlobPattern::parse(pattern))
                .collect::<std::result::Result<Vec<_>, _>>()
        };
        let filter = Filter {
            statuses: self
                .statuses
                .map(|kinds| {
                    kinds
                        .iter()
                        .map(|kind| ChangeKind::parse(kind))
                        .collect::<std::result::Result<BTreeSet<_>, _>>()
                })
                .transpose()
                .map_err(bad_filter)?,
            include: globs(self.include).map_err(bad_filter)?,
            exclude: globs(self.exclude).map_err(bad_filter)?,
            path_text: self.path_text,
            languages: self
                .languages
                .map(|languages| languages.into_iter().collect()),
            hide_generated: self.hide_generated,
            hide_whitespace_only: self.hide_whitespace_only,
            hide_viewed: self.hide_viewed,
            with_discussions_only: self.with_discussions_only,
            with_unresolved_only: self.with_unresolved_only,
        };
        filter.validate().map_err(bad_filter)?;
        Ok(filter)
    }
}

pub(super) fn filter_to_json(filter: &Filter) -> Result<String> {
    serde_json::to_string(&FilterRecord::from(filter)).map_err(serialization_error)
}

pub(super) fn filter_from_json(json: &str) -> Result<Filter> {
    serde_json::from_str::<FilterRecord>(json)
        .map_err(|error| unreadable("filter", error))?
        .into_filter()
}

/// The patterns of a repository's generated-file globs, as the JSON array
/// they are stored in.
pub(super) fn globs_to_json(globs: &[GlobPattern]) -> Result<String> {
    let patterns: Vec<&str> = globs.iter().map(GlobPattern::as_str).collect();
    serde_json::to_string(&patterns).map_err(serialization_error)
}

pub(super) fn globs_from_json(json: &str) -> Result<Vec<GlobPattern>> {
    serde_json::from_str::<Vec<String>>(json)
        .map_err(|error| unreadable("generated globs", error))?
        .iter()
        .map(|pattern| GlobPattern::parse(pattern))
        .collect::<std::result::Result<_, _>>()
        .map_err(|error| unreadable("generated globs", error))
}

fn serialization_error(error: serde_json::Error) -> AppError {
    AppError::Serialization(format!("Could not store the review's data: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rev(text: &str) -> RevSpec {
        RevSpec::parse(text).unwrap()
    }

    #[test]
    fn every_comparison_survives_storage() {
        for spec in [
            ComparisonSpec::Uncommitted { untracked: true },
            ComparisonSpec::Staged,
            ComparisonSpec::Unstaged { untracked: false },
            ComparisonSpec::Branch {
                head: rev("feat/x"),
                base: None,
            },
            ComparisonSpec::Branch {
                head: rev("feat/x"),
                base: Some(rev("develop")),
            },
            ComparisonSpec::Commit {
                commit: rev("abc123"),
            },
            ComparisonSpec::Range {
                base: rev("v1"),
                head: RangeHead::Rev(rev("v2")),
                three_dot: false,
            },
            ComparisonSpec::Range {
                base: rev("main"),
                head: RangeHead::Worktree,
                three_dot: true,
            },
            ComparisonSpec::ChangeRequest(
                ChangeRequestRef::new(
                    ForgeHost::parse("github.com").unwrap(),
                    ProjectPath::parse("o/r").unwrap(),
                    7,
                )
                .unwrap(),
            ),
            ComparisonSpec::Document {
                head: DocumentSource::File {
                    path: "/docs/essay.md".to_owned(),
                },
            },
            ComparisonSpec::DocumentComparison {
                base: DocumentSource::Library {
                    document_id: "doc-1".to_owned(),
                    title: "Draft 1".to_owned(),
                },
                head: DocumentSource::Library {
                    document_id: "doc-2".to_owned(),
                    title: "Draft 2".to_owned(),
                },
            },
            ComparisonSpec::FolderBaseline {
                root: "/docs/manuscript".to_owned(),
            },
            ComparisonSpec::FolderComparison {
                base_root: "/docs/v1".to_owned(),
                head_root: "/docs/v2".to_owned(),
            },
        ] {
            let json = comparison_to_json(&spec).unwrap();
            assert_eq!(comparison_from_json(&json).unwrap(), spec, "{json}");
        }
    }

    #[test]
    fn review_lens_survives_storage_and_null_defaults_to_auto() {
        assert_eq!(lens_from_json(None).unwrap(), ReviewLens::default());
        assert_eq!(lens_from_json(Some("")).unwrap(), ReviewLens::default());
        let custom = ReviewLens::custom(
            Some("Peer Review".to_owned()),
            "Check methodology and citations.".to_owned(),
        )
        .unwrap();
        let encoded = lens_to_json(&custom).unwrap();
        assert_eq!(lens_from_json(Some(&encoded)).unwrap(), custom);
        assert!(matches!(
            lens_from_json(Some(r#"{"kind":"custom","rubric":""}"#)),
            Err(AppError::InvalidData(_))
        ));
    }

    #[test]
    fn a_stored_value_that_no_longer_parses_is_a_data_error_not_a_panic() {
        assert!(matches!(
            comparison_from_json(r#"{"mode":"commit","commit":"--x"}"#),
            Err(AppError::InvalidData(_))
        ));
        assert!(matches!(
            comparison_from_json("not json"),
            Err(AppError::InvalidData(_))
        ));
        assert!(matches!(
            anchor_from_json(
                r#"{"snapshotId":"s","side":"head","path":"../x","startLine":1,"lineCount":1,"blob":null}"#
            ),
            Err(AppError::InvalidData(_))
        ));
    }

    #[test]
    fn a_stored_value_the_rules_refuse_is_a_data_error_too() {
        // Two sides spelled the same: no comparison made it, so none is read.
        assert!(matches!(
            comparison_from_json(r#"{"mode":"branch","head":"main","base":"main"}"#),
            Err(AppError::InvalidData(_))
        ));
        // Two lines anchored, one quoted.
        assert!(matches!(
            anchor_from_json(
                r#"{"snapshotId":"s","side":"head","path":"a.rs","startLine":3,"lineCount":2,"blob":null,"text":["x"]}"#
            ),
            Err(AppError::InvalidData(_))
        ));
        // A list of patterns that only take files back out.
        assert!(matches!(
            filter_from_json(r#"{"include":["!src/**"]}"#),
            Err(AppError::InvalidData(_))
        ));
    }

    #[test]
    fn an_anchor_keeps_its_text_and_context() {
        let anchor = Anchor {
            snapshot_id: SnapshotId::parse("s1").unwrap(),
            side: Side::Head,
            path: RepoPath::parse("src/a.rs").unwrap(),
            lines: LineSpan::new(10, 2).unwrap(),
            blob: Some(BlobId::parse(&"c".repeat(40)).unwrap()),
            text: vec!["let a = 1;".to_owned(), "".to_owned()],
            before: vec!["fn x() {".to_owned()],
            after: vec!["}".to_owned()],
        };
        let json = anchor_to_json(&anchor).unwrap();
        assert_eq!(anchor_from_json(&json).unwrap(), anchor);
    }

    #[test]
    fn a_filter_survives_storage_and_tolerates_fields_added_later() {
        let filter = Filter {
            statuses: Some(
                [ChangeKind::Added, ChangeKind::Deleted]
                    .into_iter()
                    .collect(),
            ),
            include: vec![GlobPattern::parse("src/**").unwrap()],
            exclude: vec![GlobPattern::parse("*.snap").unwrap()],
            path_text: Some("auth".to_owned()),
            languages: Some(["rust".to_owned()].into_iter().collect()),
            hide_generated: true,
            hide_whitespace_only: false,
            hide_viewed: true,
            with_discussions_only: false,
            with_unresolved_only: true,
        };
        let json = filter_to_json(&filter).unwrap();
        assert_eq!(filter_from_json(&json).unwrap(), filter);
        assert_eq!(filter_from_json("{}").unwrap(), Filter::default());
        assert!(
            filter_from_json(r#"{"hideViewed":true,"somethingNew":1}"#)
                .unwrap()
                .hide_viewed
        );
    }

    #[test]
    fn generated_globs_survive_storage() {
        let globs = vec![
            GlobPattern::parse("src/lib/bindings.ts").unwrap(),
            GlobPattern::parse("crates/*/.sqlx/**").unwrap(),
        ];
        assert_eq!(
            globs_from_json(&globs_to_json(&globs).unwrap()).unwrap(),
            globs
        );
        assert!(globs_from_json("[]").unwrap().is_empty());
    }
}
