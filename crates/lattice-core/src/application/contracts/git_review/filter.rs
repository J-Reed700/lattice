//! Filters, the presets that save them, and a repository's review settings
//! (design §7.3, §9.1).

use super::files::ChangeKindDto;
use crate::domain::git_review::filter::{Filter, GlobPattern};
use crate::domain::git_review::ChangeKind;
use crate::shared::error::AppError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// What the columns show. Mirrors the domain's `Filter`; globs are strings in
/// `.gitignore` syntax. The default shows everything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct FilterDto {
    /// Only these kinds of change; `None` is every kind.
    pub statuses: Option<Vec<ChangeKindDto>>,
    /// Only paths matching one of these; empty is every path.
    pub include: Vec<String>,
    /// Never paths matching one of these.
    pub exclude: Vec<String>,
    /// Only paths containing this text, ignoring case.
    pub path_text: Option<String>,
    /// Only these languages, as the viewer names them; `None` is every
    /// language.
    pub languages: Option<Vec<String>>,
    pub hide_generated: bool,
    /// Hides only files known to change nothing but whitespace.
    pub hide_whitespace_only: bool,
    pub hide_viewed: bool,
    pub with_discussions_only: bool,
    pub with_unresolved_only: bool,
}

impl TryFrom<FilterDto> for Filter {
    type Error = AppError;

    fn try_from(dto: FilterDto) -> Result<Self, AppError> {
        let globs = |patterns: Vec<String>| {
            patterns
                .iter()
                .map(|pattern| GlobPattern::parse(pattern))
                .collect::<Result<Vec<_>, _>>()
        };
        let filter = Self {
            statuses: dto.statuses.map(|kinds| {
                kinds
                    .into_iter()
                    .map(ChangeKind::from)
                    .collect::<BTreeSet<_>>()
            }),
            include: globs(dto.include)?,
            exclude: globs(dto.exclude)?,
            path_text: dto.path_text.filter(|text| !text.trim().is_empty()),
            languages: dto
                .languages
                .map(|languages| languages.into_iter().collect::<BTreeSet<_>>()),
            hide_generated: dto.hide_generated,
            hide_whitespace_only: dto.hide_whitespace_only,
            hide_viewed: dto.hide_viewed,
            with_discussions_only: dto.with_discussions_only,
            with_unresolved_only: dto.with_unresolved_only,
        };
        // Whatever a filter is made from, it is checked the same way, so a
        // pattern list that could never match is refused here and not applied.
        filter.validate()?;
        Ok(filter)
    }
}

impl From<&Filter> for FilterDto {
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
                .map(|kinds| kinds.iter().copied().map(ChangeKindDto::from).collect()),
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

/// A named, saved filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PresetDto {
    pub id: String,
    /// The repository it belongs to; `None` is every repository.
    pub root: Option<String>,
    pub name: String,
    pub filter: FilterDto,
    /// Where it sits in the list; lower comes first.
    pub position: u32,
}

/// What Review keeps per repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositorySettingsDto {
    pub root: String,
    /// Overrides the detected default branch as a `branch` review's base.
    pub default_base: Option<String>,
    /// Paths that count as generated in this repository, in `.gitignore`
    /// syntax (`src/lib/bindings.ts`, `*.lock`, `vendor/`).
    pub generated_globs: Vec<String>,
    /// The preset the repository's filter bar last applied.
    pub last_preset_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_filter_shows_everything() {
        let filter = Filter::try_from(FilterDto::default()).unwrap();
        assert!(filter.is_empty());
        assert_eq!(FilterDto::from(&filter), FilterDto::default());
    }

    #[test]
    fn a_filter_round_trips_through_the_domain() {
        let dto = FilterDto {
            statuses: Some(vec![ChangeKindDto::Added, ChangeKindDto::Renamed]),
            include: vec!["src/**".to_owned()],
            exclude: vec!["*.snap".to_owned(), "vendor/".to_owned()],
            path_text: Some("auth".to_owned()),
            languages: Some(vec!["rust".to_owned()]),
            hide_generated: true,
            hide_whitespace_only: true,
            hide_viewed: true,
            with_discussions_only: false,
            with_unresolved_only: true,
        };
        let filter = Filter::try_from(dto.clone()).unwrap();
        assert_eq!(FilterDto::from(&filter), dto);
        assert_eq!(filter.rule_count(), 10);
    }

    #[test]
    fn a_blank_search_box_is_no_rule() {
        let filter = Filter::try_from(FilterDto {
            path_text: Some("   ".to_owned()),
            ..FilterDto::default()
        })
        .unwrap();
        assert!(filter.path_text.is_none());
    }

    #[test]
    fn a_pattern_the_domain_refuses_is_invalid_input() {
        let refused = Filter::try_from(FilterDto {
            exclude: vec!["  ".to_owned()],
            ..FilterDto::default()
        });
        assert!(matches!(refused, Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn a_pattern_list_that_could_never_match_is_refused_before_it_hides_everything() {
        let only_negations = Filter::try_from(FilterDto {
            include: vec!["!src/**".to_owned()],
            ..FilterDto::default()
        });
        assert!(matches!(only_negations, Err(AppError::InvalidInput(_))));
        // A comment in .gitignore syntax matches nothing; the domain says so.
        let comment = Filter::try_from(FilterDto {
            exclude: vec!["#vendor".to_owned()],
            ..FilterDto::default()
        });
        assert!(matches!(comment, Err(AppError::InvalidInput(_))));
        // A negation beside a pattern that matches is a refinement.
        assert!(Filter::try_from(FilterDto {
            include: vec!["src/**".to_owned(), "!src/gen/**".to_owned()],
            ..FilterDto::default()
        })
        .is_ok());
    }

    #[test]
    fn a_filter_may_leave_out_fields_it_does_not_use() {
        let dto: FilterDto = serde_json::from_value(serde_json::json!({
            "hideGenerated": true,
            "statuses": ["added", "type_changed"]
        }))
        .unwrap();
        assert!(dto.hide_generated);
        assert_eq!(
            dto.statuses,
            Some(vec![ChangeKindDto::Added, ChangeKindDto::TypeChanged])
        );
        assert!(dto.include.is_empty());
    }
}
