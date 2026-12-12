//! A reply as the frontend draws it: text between references.

pub use crate::domain::citation::Relation;
use serde::{Deserialize, Serialize};

/// A line range a reference names inside what it points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LinesDto {
    pub first: u32,
    pub last: u32,
}

/// A span of a source version's saved text, in UTF-8 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ByteSpanDto {
    pub start: usize,
    pub end: usize,
}

/// The words a citation rests on, with where they stand when that is known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct QuoteDto {
    pub exact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<ByteSpanDto>,
}

/// How a marker uses its source, and the words it rests on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SupportDto {
    pub relation: Relation,
    pub anchors: Vec<QuoteDto>,
}

impl Default for SupportDto {
    fn default() -> Self {
        Self {
            relation: Relation::Cites,
            anchors: Vec::new(),
        }
    }
}

impl SupportDto {
    /// Unchecked citation support carrying one anchor per non-empty excerpt.
    pub fn cites<I, S>(excerpts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let anchors = excerpts
            .into_iter()
            .filter_map(|excerpt| {
                let trimmed = excerpt.as_ref().trim();
                (!trimmed.is_empty()).then(|| QuoteDto {
                    exact: trimmed.to_string(),
                    span: None,
                })
            })
            .collect();
        Self {
            relation: Relation::Cites,
            anchors,
        }
    }

    /// Check `quote` against `full_text` with `same_text`: if found, emit
    /// `Relation::Quotes` with the exact UTF-8 byte span in `full_text`;
    /// otherwise emit `Relation::Cites`.
    pub fn verify_quote(full_text: Option<&str>, quote: &str) -> Self {
        let trimmed = quote.trim();
        if trimmed.is_empty() {
            return Self::default();
        }
        if let Some((text, (start, end))) = full_text
            .and_then(|text| crate::shared::text::same_text::find(text, trimmed).map(|s| (text, s)))
        {
            if let Some(exact) = text.get(start..end) {
                return Self {
                    relation: Relation::Quotes,
                    anchors: vec![QuoteDto {
                        exact: exact.to_string(),
                        span: Some(ByteSpanDto { start, end }),
                    }],
                };
            }
        }
        Self {
            relation: Relation::Cites,
            anchors: vec![QuoteDto {
                exact: trimmed.to_string(),
                span: None,
            }],
        }
    }
}

/// Which side of a file's change a version of it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum RevisionSideDto {
    Base,
    Head,
}

/// The version of a file in a review that a reference points at: a side of
/// the file in one round of the review, or the file as one commit holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "at", rename_all = "camelCase")]
pub enum RevisionTargetDto {
    InSnapshot {
        #[serde(rename = "snapshotId")]
        snapshot_id: String,
        side: RevisionSideDto,
        path: String,
    },
    AtCommit {
        commit: String,
        path: String,
    },
}

/// A marker of a reply that resolved, as the frontend draws it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReplyReferenceDto {
    /// The handle as written, `[s12]` or `[f2:10-20]`.
    pub written: String,
    /// `source`, `file` or `revision`.
    pub kind: String,
    /// The handle's own number.
    pub number: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<LinesDto>,
    /// What a kind drawn by name shows: a file's path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Which version of a file in a review a `revision` reference points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<RevisionTargetDto>,
    /// How the marked sentence uses its source; none when nothing says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<SupportDto>,
}

/// One piece of a reply, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum ReplyPieceDto {
    Text { text: String },
    Reference { reference: ReplyReferenceDto },
    Quoted { text: String },
}

#[cfg(test)]
mod support_tests {
    use super::{ByteSpanDto, Relation, SupportDto};

    #[test]
    fn verify_quote_returns_quotes_with_utf8_byte_span_when_found() {
        let full = "Intro — résumé section.\nExact words matter here.";
        let support = SupportDto::verify_quote(Some(full), "Exact  words\nmatter");
        assert_eq!(support.relation, Relation::Quotes);
        assert_eq!(support.anchors.len(), 1);
        assert_eq!(support.anchors[0].exact, "Exact words matter");
        let start = full.find("Exact words").unwrap();
        let end = start + "Exact words matter".len();
        assert_eq!(support.anchors[0].span, Some(ByteSpanDto { start, end }));
    }

    #[test]
    fn verify_quote_falls_back_to_cites_when_unmatched_or_missing_text() {
        let missing = SupportDto::verify_quote(Some("Different text."), "Not present");
        assert_eq!(missing.relation, Relation::Cites);
        assert_eq!(missing.anchors.len(), 1);
        assert_eq!(missing.anchors[0].exact, "Not present");
        assert_eq!(missing.anchors[0].span, None);

        let no_text = SupportDto::verify_quote(None, "Cited wording");
        assert_eq!(no_text.relation, Relation::Cites);
        assert_eq!(no_text.anchors.len(), 1);
        assert_eq!(no_text.anchors[0].span, None);

        let blank = SupportDto::verify_quote(Some("Text"), "   ");
        assert_eq!(blank.relation, Relation::Cites);
        assert!(blank.anchors.is_empty());
    }
}

#[cfg(test)]
mod revision_tests {
    use super::{RevisionSideDto, RevisionTargetDto};

    #[test]
    fn a_version_in_a_round_and_one_at_a_commit_have_their_own_shapes() {
        let in_round = RevisionTargetDto::InSnapshot {
            snapshot_id: "s1".to_owned(),
            side: RevisionSideDto::Head,
            path: "src/a.rs".to_owned(),
        };
        let json = serde_json::to_value(&in_round).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "at": "inSnapshot", "snapshotId": "s1", "side": "head", "path": "src/a.rs"
            })
        );
        assert_eq!(
            serde_json::from_value::<RevisionTargetDto>(json).unwrap(),
            in_round
        );

        let at_commit = RevisionTargetDto::AtCommit {
            commit: "a".repeat(40),
            path: "src/a.rs".to_owned(),
        };
        let json = serde_json::to_value(&at_commit).unwrap();
        assert_eq!(json["at"], "atCommit");
        assert_eq!(
            serde_json::from_value::<RevisionTargetDto>(json).unwrap(),
            at_commit
        );
    }
}
