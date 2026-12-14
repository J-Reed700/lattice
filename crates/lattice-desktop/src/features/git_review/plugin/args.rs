//! What the page sends, as domain values: each argument is checked by the
//! domain's own constructor, and a refusal reaches the person in the domain's
//! words. Nothing past a command's edge handles a raw string for a path, an
//! id or a revision.

use lattice_core::application::contracts::git_review::ReviewStateDto;
use lattice_core::domain::git_review::{
    PresetId, RepoPath, RevSpec, ReviewId, ReviewLensId, ReviewState, SnapshotId,
};
use lattice_core::shared::Result;

pub(super) fn review_id(value: &str) -> Result<ReviewId> {
    Ok(ReviewId::parse(value)?)
}

pub(super) fn snapshot_id(value: &str) -> Result<SnapshotId> {
    Ok(SnapshotId::parse(value)?)
}

pub(super) fn preset_id(value: &str) -> Result<PresetId> {
    Ok(PresetId::parse(value)?)
}

pub(super) fn lens_id(value: &str) -> Result<ReviewLensId> {
    Ok(ReviewLensId::parse(value)?)
}

/// A path inside the repository, as git names it.
pub(super) fn repo_path(value: &str) -> Result<RepoPath> {
    Ok(RepoPath::parse(value)?)
}

pub(super) fn rev_spec(value: &str) -> Result<RevSpec> {
    Ok(RevSpec::parse(value)?)
}

/// A revision a picker may leave empty: blank is none.
pub(super) fn optional_rev(value: Option<String>) -> Result<Option<RevSpec>> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(|value| rev_spec(&value))
        .transpose()
}

pub(super) fn optional_path(value: Option<String>) -> Result<Option<RepoPath>> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(|value| repo_path(&value))
        .transpose()
}

pub(super) fn review_state(state: ReviewStateDto) -> ReviewState {
    match state {
        ReviewStateDto::Open => ReviewState::Open,
        ReviewStateDto::Done => ReviewState::Done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::shared::AppError;

    #[test]
    fn a_path_that_leaves_the_repository_is_refused_before_anything_reads_it() {
        for path in ["../secrets", "/etc/passwd", "a/../../b", "a//b", ""] {
            assert!(
                matches!(repo_path(path), Err(AppError::InvalidInput(_))),
                "{path:?} must be refused"
            );
        }
        assert_eq!(repo_path("src/a.rs").unwrap().as_str(), "src/a.rs");
    }

    #[test]
    fn an_id_is_a_domain_id_or_it_is_refused() {
        assert!(review_id("0b6f8f9e-2c1a-4d7e-9a43-5f0e1c2d3b4a").is_ok());
        for bad in ["", "a/b", "'; DROP TABLE git_reviews; --"] {
            assert!(
                matches!(review_id(bad), Err(AppError::InvalidInput(_))),
                "{bad:?}"
            );
            assert!(snapshot_id(bad).is_err());
            assert!(preset_id(bad).is_err());
        }
    }

    #[test]
    fn a_revision_cannot_be_mistaken_for_an_option() {
        assert!(rev_spec("main").is_ok());
        assert!(matches!(
            rev_spec("--output=x"),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn a_picker_left_empty_is_no_value() {
        assert!(optional_rev(None).unwrap().is_none());
        assert!(optional_rev(Some("  ".to_owned())).unwrap().is_none());
        assert!(optional_path(Some(String::new())).unwrap().is_none());
        assert!(optional_rev(Some("-x".to_owned())).is_err());
        assert!(optional_path(Some("../x".to_owned())).is_err());
    }

    #[test]
    fn a_state_keeps_its_name() {
        assert_eq!(review_state(ReviewStateDto::Done), ReviewState::Done);
        assert_eq!(review_state(ReviewStateDto::Open), ReviewState::Open);
    }
}
