//! Rules for review lenses and content-kind classification.

use super::error::GitReviewError;
use super::lens::{
    classify_paths, is_code_path, is_prose_path, validate_saved_lens_name, ContentKind, ReviewLens,
    ReviewLensId, ReviewLensKind, MAX_LENS_NAME_BYTES, MAX_LENS_RUBRIC_BYTES,
};

#[test]
fn lens_kinds_round_trip_through_str_display_and_serde() {
    for kind in ReviewLensKind::ALL {
        assert_eq!(ReviewLensKind::parse(kind.as_str()), Ok(kind));
        assert_eq!(kind.to_string(), kind.as_str());
        assert!(!kind.label().is_empty());

        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, format!("\"{}\"", kind.as_str()));
        let decoded: ReviewLensKind = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, kind);
    }

    assert!(matches!(
        ReviewLensKind::parse("legal"),
        Err(GitReviewError::UnknownValue {
            kind: "review lens kind",
            ..
        })
    ));
}

#[test]
fn content_kinds_round_trip_through_str_and_serde() {
    for kind in [ContentKind::Code, ContentKind::Prose, ContentKind::Mixed] {
        assert_eq!(ContentKind::parse(kind.as_str()), Ok(kind));
        assert_eq!(kind.to_string(), kind.as_str());
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(serde_json::from_str::<ContentKind>(&json).unwrap(), kind);
    }
    assert!(matches!(
        ContentKind::parse("binary"),
        Err(GitReviewError::UnknownValue {
            kind: "content kind",
            ..
        })
    ));
}

#[test]
fn default_lens_is_auto_and_resolves_by_content_kind() {
    let lens = ReviewLens::default();
    assert_eq!(lens.kind, ReviewLensKind::Auto);
    assert_eq!(lens.name, None);
    assert_eq!(lens.rubric, None);
    assert_eq!(lens.validate(), Ok(()));
    assert_eq!(lens.display_name(), "Auto");

    assert_eq!(
        lens.effective_kind(ContentKind::Code, true),
        ReviewLensKind::Code
    );
    assert_eq!(
        lens.effective_kind(ContentKind::Code, false),
        ReviewLensKind::Code
    );
    assert_eq!(
        lens.effective_kind(ContentKind::Prose, true),
        ReviewLensKind::Editorial
    );
    assert_eq!(
        lens.effective_kind(ContentKind::Prose, false),
        ReviewLensKind::Editorial
    );
    // Git reviews touching both code and prose (e.g. src/lib.rs + README.md) stay on Code.
    assert_eq!(
        lens.effective_kind(ContentKind::Mixed, true),
        ReviewLensKind::Code
    );
    // Non-Git folders with mixed code + prose resolve to General.
    assert_eq!(
        lens.effective_kind(ContentKind::Mixed, false),
        ReviewLensKind::General
    );
}

#[test]
fn explicit_lenses_keep_their_kind_regardless_of_content_kind() {
    for kind in [
        ReviewLensKind::General,
        ReviewLensKind::Code,
        ReviewLensKind::Editorial,
        ReviewLensKind::Research,
        ReviewLensKind::Contract,
        ReviewLensKind::Custom,
    ] {
        let lens = ReviewLens {
            kind,
            name: None,
            rubric: (kind == ReviewLensKind::Custom).then(|| "Check citations".to_owned()),
        };
        for content in [ContentKind::Code, ContentKind::Prose, ContentKind::Mixed] {
            for is_git in [true, false] {
                assert_eq!(lens.effective_kind(content, is_git), kind);
            }
        }
    }
}

#[test]
fn custom_lens_requires_non_empty_rubric() {
    let missing = ReviewLens {
        kind: ReviewLensKind::Custom,
        name: Some("Security".to_owned()),
        rubric: None,
    };
    assert!(matches!(
        missing.validate(),
        Err(GitReviewError::Refused(_))
    ));

    let blank = ReviewLens {
        kind: ReviewLensKind::Custom,
        name: Some("Security".to_owned()),
        rubric: Some("   \n\t  ".to_owned()),
    };
    assert!(matches!(blank.validate(), Err(GitReviewError::Refused(_))));

    let valid = ReviewLens::custom(
        Some("House Style".to_owned()),
        "Check active voice.\n\tFlag jargon.".to_owned(),
    )
    .unwrap();
    assert_eq!(valid.display_name(), "House Style");
}

#[test]
fn lens_validation_checks_name_and_rubric_guards() {
    let blank_name = ReviewLens {
        kind: ReviewLensKind::Editorial,
        name: Some("   ".to_owned()),
        rubric: None,
    };
    assert!(matches!(
        blank_name.validate(),
        Err(GitReviewError::Refused(_))
    ));

    let control_name = ReviewLens {
        kind: ReviewLensKind::Editorial,
        name: Some("Line1\nLine2".to_owned()),
        rubric: None,
    };
    assert!(matches!(
        control_name.validate(),
        Err(GitReviewError::Refused(_))
    ));

    let oversized_name = ReviewLens {
        kind: ReviewLensKind::Editorial,
        name: Some("a".repeat(MAX_LENS_NAME_BYTES + 1)),
        rubric: None,
    };
    assert!(matches!(
        oversized_name.validate(),
        Err(GitReviewError::Refused(_))
    ));

    let nul_rubric = ReviewLens {
        kind: ReviewLensKind::Custom,
        name: None,
        rubric: Some("Check\0this".to_owned()),
    };
    assert!(matches!(
        nul_rubric.validate(),
        Err(GitReviewError::Refused(_))
    ));

    let oversized_rubric = ReviewLens {
        kind: ReviewLensKind::Custom,
        name: None,
        rubric: Some("x".repeat(MAX_LENS_RUBRIC_BYTES + 1)),
    };
    assert!(matches!(
        oversized_rubric.validate(),
        Err(GitReviewError::Refused(_))
    ));

    assert_eq!(
        validate_saved_lens_name("  Grant Review  ").unwrap(),
        "Grant Review"
    );
    assert!(validate_saved_lens_name("   ").is_err());
}

#[test]
fn lens_serde_defaults_missing_fields_to_auto() {
    let decoded: ReviewLens = serde_json::from_str("{}").unwrap();
    assert_eq!(decoded, ReviewLens::default());

    let encoded = serde_json::to_value(&decoded).unwrap();
    assert_eq!(encoded, serde_json::json!({ "kind": "auto" }));
}

#[test]
fn prose_extensions_are_classified_case_insensitively() {
    for path in [
        "README.md",
        "notes/draft.MARKDOWN",
        "chapter1.txt",
        "Manuscript/Draft.docx",
        "legacy.doc",
        "paper.PDF",
        "proposal.odt",
        "memo.rtf",
        "paper.tex",
        "docs/guide.rst",
        "journal.org",
        "spec.adoc",
        "index.html",
        "page.htm",
        r"C:\Docs\Contract.DOCX",
    ] {
        assert!(is_prose_path(path), "{path} must be classified as prose");
        assert!(!is_code_path(path), "{path} must not be classified as code");
    }

    for tabular in ["data/results.csv", "table.tsv", "export.CSV"] {
        assert!(
            !is_prose_path(tabular),
            "{tabular} must not be classified as prose"
        );
    }
}

#[test]
fn directory_dots_and_hidden_files_do_not_misclassify() {
    assert!(!is_prose_path("v1.md/main.rs"));
    assert!(is_code_path("v1.md/main.rs"));
    assert!(!is_prose_path(".md"));
    assert!(!is_prose_path("Makefile"));
    assert!(is_code_path("Makefile"));
    assert!(is_code_path("src/lib.rs"));
    assert!(is_code_path("web/App.tsx"));
}

#[test]
fn classify_paths_distinguishes_code_prose_and_mixed() {
    assert_eq!(
        classify_paths(["src/main.rs", "src/lib.rs", "Cargo.toml"]),
        ContentKind::Code
    );
    assert_eq!(
        classify_paths(["chapter1.md", "appendix.pdf", "notes.txt", "figure.png"]),
        ContentKind::Prose
    );
    assert_eq!(
        classify_paths(["src/main.rs", "README.md"]),
        ContentKind::Mixed
    );
    assert_eq!(
        classify_paths(std::iter::empty::<&str>()),
        ContentKind::Mixed
    );
    assert_eq!(
        classify_paths(["diagram.png", "archive.zip"]),
        ContentKind::Mixed
    );
}

#[test]
fn review_lens_id_follows_record_id_rules() {
    assert!(ReviewLensId::parse("lens_01-abc").is_ok());
    assert!(ReviewLensId::parse("").is_err());
    assert!(ReviewLensId::parse("lens/bad").is_err());
}
