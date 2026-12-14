//! Review lenses and source-kind DTOs on the wire.

use crate::domain::git_review::{
    validate_saved_lens_name, ReviewLens, ReviewLensKind, ReviewSourceKind,
};
use crate::shared::error::AppError;
use serde::{Deserialize, Serialize};

/// Which review framing applies to a review, on the wire.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ReviewLensKindDto {
    #[default]
    Auto,
    General,
    Code,
    Editorial,
    Research,
    Contract,
    Custom,
}

impl From<ReviewLensKind> for ReviewLensKindDto {
    fn from(kind: ReviewLensKind) -> Self {
        match kind {
            ReviewLensKind::Auto => Self::Auto,
            ReviewLensKind::General => Self::General,
            ReviewLensKind::Code => Self::Code,
            ReviewLensKind::Editorial => Self::Editorial,
            ReviewLensKind::Research => Self::Research,
            ReviewLensKind::Contract => Self::Contract,
            ReviewLensKind::Custom => Self::Custom,
        }
    }
}

impl From<ReviewLensKindDto> for ReviewLensKind {
    fn from(kind: ReviewLensKindDto) -> Self {
        match kind {
            ReviewLensKindDto::Auto => Self::Auto,
            ReviewLensKindDto::General => Self::General,
            ReviewLensKindDto::Code => Self::Code,
            ReviewLensKindDto::Editorial => Self::Editorial,
            ReviewLensKindDto::Research => Self::Research,
            ReviewLensKindDto::Contract => Self::Contract,
            ReviewLensKindDto::Custom => Self::Custom,
        }
    }
}

/// The lens attached to a review, on the wire.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewLensDto {
    pub kind: ReviewLensKindDto,
    pub name: Option<String>,
    pub rubric: Option<String>,
}

impl From<&ReviewLens> for ReviewLensDto {
    fn from(lens: &ReviewLens) -> Self {
        Self {
            kind: lens.kind.into(),
            name: lens.name.clone(),
            rubric: lens.rubric.clone(),
        }
    }
}

impl From<ReviewLens> for ReviewLensDto {
    fn from(lens: ReviewLens) -> Self {
        Self {
            kind: lens.kind.into(),
            name: lens.name,
            rubric: lens.rubric,
        }
    }
}

impl TryFrom<ReviewLensDto> for ReviewLens {
    type Error = AppError;

    fn try_from(dto: ReviewLensDto) -> Result<Self, AppError> {
        let name = dto
            .name
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let rubric = dto.rubric.filter(|value| !value.trim().is_empty());
        let lens = Self {
            kind: dto.kind.into(),
            name,
            rubric,
        };
        lens.validate()?;
        Ok(lens)
    }
}

/// A saved reusable review lens stored in `review_lenses`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SavedReviewLensDto {
    pub id: String,
    pub name: String,
    pub kind: ReviewLensKindDto,
    pub rubric: String,
    /// Where it sits in the list; lower comes first.
    pub position: u32,
    /// Unix milliseconds.
    pub created_at: i64,
    /// Unix milliseconds.
    pub updated_at: i64,
}

/// Input for creating or updating a saved reusable review lens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SaveReviewLensInputDto {
    /// When present, updates that saved lens; when `None`, creates a new one.
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub kind: ReviewLensKindDto,
    #[serde(default)]
    pub rubric: String,
    /// Optional explicit ordering position; when `None`, appends on create or
    /// preserves the existing position on update.
    #[serde(default)]
    pub position: Option<u32>,
}

impl SaveReviewLensInputDto {
    /// Validate this input through domain rules, returning the trimmed name
    /// and validated [`ReviewLens`].
    pub fn to_domain_lens(&self) -> Result<(String, ReviewLens), AppError> {
        let name = validate_saved_lens_name(&self.name)?;
        let rubric = (!self.rubric.trim().is_empty()).then(|| self.rubric.clone());
        let lens = ReviewLens {
            kind: self.kind.into(),
            name: Some(name.clone()),
            rubric,
        };
        lens.validate()?;
        Ok((name, lens))
    }
}

/// The high-level source family a review reads from, on the wire.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ReviewSourceKindDto {
    #[default]
    Git,
    ChangeRequest,
    Document,
    DocumentComparison,
    FolderBaseline,
    FolderComparison,
}

impl From<ReviewSourceKind> for ReviewSourceKindDto {
    fn from(kind: ReviewSourceKind) -> Self {
        match kind {
            ReviewSourceKind::Git => Self::Git,
            ReviewSourceKind::ChangeRequest => Self::ChangeRequest,
            ReviewSourceKind::Document => Self::Document,
            ReviewSourceKind::DocumentComparison => Self::DocumentComparison,
            ReviewSourceKind::FolderBaseline => Self::FolderBaseline,
            ReviewSourceKind::FolderComparison => Self::FolderComparison,
        }
    }
}

impl From<ReviewSourceKindDto> for ReviewSourceKind {
    fn from(kind: ReviewSourceKindDto) -> Self {
        match kind {
            ReviewSourceKindDto::Git => Self::Git,
            ReviewSourceKindDto::ChangeRequest => Self::ChangeRequest,
            ReviewSourceKindDto::Document => Self::Document,
            ReviewSourceKindDto::DocumentComparison => Self::DocumentComparison,
            ReviewSourceKindDto::FolderBaseline => Self::FolderBaseline,
            ReviewSourceKindDto::FolderComparison => Self::FolderComparison,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_lens_kind_round_trips_through_domain_and_wire() {
        for kind in ReviewLensKind::ALL {
            let dto = ReviewLensKindDto::from(kind);
            assert_eq!(ReviewLensKind::from(dto), kind);
            let encoded = serde_json::to_value(dto).unwrap();
            assert_eq!(encoded, json!(kind.as_str()));
            assert_eq!(
                serde_json::from_value::<ReviewLensKindDto>(encoded).unwrap(),
                dto
            );
        }
    }

    #[test]
    fn review_lens_dto_defaults_and_round_trips() {
        let decoded: ReviewLensDto = serde_json::from_value(json!({})).unwrap();
        assert_eq!(decoded, ReviewLensDto::default());
        assert_eq!(
            ReviewLens::try_from(decoded).unwrap(),
            ReviewLens::default()
        );

        let custom = ReviewLensDto {
            kind: ReviewLensKindDto::Custom,
            name: Some("  Peer Review  ".to_owned()),
            rubric: Some("Verify statistical power and citations.".to_owned()),
        };
        let domain = ReviewLens::try_from(custom).unwrap();
        assert_eq!(domain.name.as_deref(), Some("Peer Review"));
        assert_eq!(
            ReviewLensDto::from(&domain),
            ReviewLensDto {
                kind: ReviewLensKindDto::Custom,
                name: Some("Peer Review".to_owned()),
                rubric: Some("Verify statistical power and citations.".to_owned()),
            }
        );
    }

    #[test]
    fn invalid_custom_lens_is_invalid_input() {
        let missing = ReviewLensDto {
            kind: ReviewLensKindDto::Custom,
            name: Some("Empty".to_owned()),
            rubric: Some("   ".to_owned()),
        };
        assert!(matches!(
            ReviewLens::try_from(missing),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn save_review_lens_input_validates_and_uses_camel_case() {
        let input: SaveReviewLensInputDto = serde_json::from_value(json!({
            "name": "Grant Review",
            "kind": "research",
            "rubric": "Check methodology and budget realism."
        }))
        .unwrap();
        let (name, lens) = input.to_domain_lens().unwrap();
        assert_eq!(name, "Grant Review");
        assert_eq!(lens.kind, ReviewLensKind::Research);

        let blank_name = SaveReviewLensInputDto {
            id: None,
            name: "   ".to_owned(),
            kind: ReviewLensKindDto::Editorial,
            rubric: String::new(),
            position: None,
        };
        assert!(matches!(
            blank_name.to_domain_lens(),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn saved_review_lens_wire_names_are_camel_case() {
        let saved = SavedReviewLensDto {
            id: "lens-1".to_owned(),
            name: "Legal".to_owned(),
            kind: ReviewLensKindDto::Contract,
            rubric: "Flag indemnity traps.".to_owned(),
            position: 0,
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_000_100,
        };
        let value = serde_json::to_value(&saved).unwrap();
        assert_eq!(value["kind"], "contract");
        assert!(value.get("createdAt").is_some());
        assert!(value.get("updatedAt").is_some());
    }

    #[test]
    fn source_kind_dto_round_trips_through_domain_and_wire() {
        for kind in [
            ReviewSourceKind::Git,
            ReviewSourceKind::ChangeRequest,
            ReviewSourceKind::Document,
            ReviewSourceKind::DocumentComparison,
            ReviewSourceKind::FolderBaseline,
            ReviewSourceKind::FolderComparison,
        ] {
            let dto = ReviewSourceKindDto::from(kind);
            assert_eq!(ReviewSourceKind::from(dto), kind);
            let encoded = serde_json::to_value(dto).unwrap();
            assert_eq!(encoded, json!(kind.as_str()));
            assert_eq!(
                serde_json::from_value::<ReviewSourceKindDto>(encoded).unwrap(),
                dto
            );
        }
    }
}
