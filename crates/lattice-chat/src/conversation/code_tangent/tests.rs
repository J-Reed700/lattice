use super::*;

fn parts() -> CodeAnchorParts {
    CodeAnchorParts {
        root: "/work/lattice".into(),
        path: "src/app.rs".into(),
        start_line: 40,
        line_count: 3,
        revision: None,
        excerpt: "fn main() {\n    run();\n}\n".into(),
        surface: CodeSurface::Explorer,
        review_id: None,
    }
}

fn refused(change: impl FnOnce(&mut CodeAnchorParts)) -> CodeAnchorError {
    let mut parts = parts();
    change(&mut parts);
    CodeAnchor::new(parts).unwrap_err()
}

#[test]
fn a_range_of_a_file_in_the_folder_is_an_anchor() {
    let anchor = CodeAnchor::new(parts()).unwrap();
    assert_eq!(anchor.path(), "src/app.rs");
    assert_eq!((anchor.start_line(), anchor.end_line()), (40, 42));
    assert_eq!(anchor.revision(), None);
    assert_eq!(anchor.surface(), CodeSurface::Explorer);
}

#[test]
fn a_path_outside_the_folder_is_refused() {
    for path in [
        "",
        "  ",
        "/etc/passwd",
        "\\windows",
        "../secret",
        "src/../../secret",
        "a\0b",
        "C:foo",
        "src//app.rs",
    ] {
        assert_eq!(
            refused(|p| p.path = path.into()),
            CodeAnchorError::BadPath,
            "{path:?}"
        );
    }
    CodeAnchor::new(CodeAnchorParts {
        path: "src/..hidden/a..b.rs".into(),
        ..parts()
    })
    .unwrap();
}

#[test]
fn a_path_that_could_end_the_quotation_early_is_refused() {
    for path in ["src/a`b.rs", "src/a\nb.rs", "src/a\rb.rs", "src/a\tb.rs"] {
        assert_eq!(
            refused(|p| p.path = path.into()),
            CodeAnchorError::UnquotablePath,
            "{path:?}"
        );
    }
}

#[test]
fn lines_are_counted_from_one_with_no_arbitrary_line_cap() {
    assert_eq!(refused(|p| p.start_line = 0), CodeAnchorError::NoLines);
    assert_eq!(refused(|p| p.line_count = 0), CodeAnchorError::NoLines);
    let many_lines: String = (1..=1_500).map(|n| format!("let x_{n} = {n};\n")).collect();
    let anchor = CodeAnchor::new(CodeAnchorParts {
        line_count: 1_500,
        excerpt: many_lines,
        ..parts()
    })
    .unwrap();
    assert_eq!(anchor.line_count(), 1_500);
    assert_eq!(anchor.end_line(), 1_539);
}

#[test]
fn the_last_line_of_the_last_possible_range_does_not_overflow() {
    let anchor = CodeAnchor::new(CodeAnchorParts {
        start_line: u32::MAX,
        line_count: 2,
        ..parts()
    })
    .unwrap();
    assert_eq!(anchor.end_line(), u32::MAX);
}

#[test]
fn a_revision_is_a_full_commit_id_or_nothing() {
    let named = CodeAnchor::new(CodeAnchorParts {
        revision: Some("  3FA9C1D0E7B2A8C4D5E6F7A8B9C0D1E2F3A4B5C6  ".into()),
        ..parts()
    })
    .unwrap();
    assert_eq!(
        named.revision(),
        Some("3fa9c1d0e7b2a8c4d5e6f7a8b9c0d1e2f3a4b5c6")
    );
    let working_tree = CodeAnchor::new(CodeAnchorParts {
        revision: Some("  ".into()),
        ..parts()
    })
    .unwrap();
    assert_eq!(working_tree.revision(), None);
    let too_long = "a".repeat(65);
    for name in ["main", "abc12", "3fa9c1d0e7", "g3fa9c1d", too_long.as_str()] {
        assert_eq!(
            refused(|p| p.revision = Some(name.into())),
            CodeAnchorError::BadRevision,
            "{name}"
        );
    }
}

#[test]
fn the_excerpt_accepts_large_openable_selections_and_bounds_at_editor_text_ceiling() {
    assert_eq!(
        refused(|p| p.excerpt = " \n\t\n".into()),
        CodeAnchorError::EmptyExcerpt
    );
    // Selections well over 64 KiB from openable files succeed.
    let large = "fn work() {}\n".repeat(10_000);
    assert!(large.len() > 100 * 1024);
    let anchor = CodeAnchor::new(CodeAnchorParts {
        line_count: 10_000,
        excerpt: large,
        ..parts()
    })
    .unwrap();
    assert_eq!(anchor.line_count(), 10_000);
    assert_eq!(
        refused(|p| p.excerpt = "x".repeat(MAX_EXCERPT_BYTES + 1)),
        CodeAnchorError::ExcerptTooLarge
    );
}

#[test]
fn a_blank_review_id_is_none() {
    let anchor = CodeAnchor::new(CodeAnchorParts {
        surface: CodeSurface::Review,
        review_id: Some("  ".into()),
        ..parts()
    })
    .unwrap();
    assert_eq!(anchor.review_id(), None);
    let anchor = CodeAnchor::new(CodeAnchorParts {
        surface: CodeSurface::Review,
        review_id: Some(" r-1 ".into()),
        ..parts()
    })
    .unwrap();
    assert_eq!(anchor.review_id(), Some("r-1"));
}

#[test]
fn a_surface_round_trips_through_its_name() {
    for surface in [CodeSurface::Explorer, CodeSurface::Review] {
        assert_eq!(CodeSurface::parse(surface.as_str()), Some(surface));
    }
    assert_eq!(CodeSurface::parse("chat"), None);
}

#[test]
fn the_title_names_the_file_and_the_lines() {
    assert_eq!(
        CodeAnchor::new(parts()).unwrap().title(),
        "app.rs · lines 40–42"
    );
    let one = CodeAnchor::new(CodeAnchorParts {
        line_count: 1,
        ..parts()
    })
    .unwrap();
    assert_eq!(one.title(), "app.rs · line 40");
}

#[test]
fn the_quotation_fences_the_lines_and_says_where_they_are_from() {
    let quoted = CodeAnchor::new(parts()).unwrap().quotation();
    assert!(quoted.contains("lines 40–42 of `src/app.rs`"));
    assert!(quoted.contains("```rs\nfn main() {\n    run();\n}\n```"));
    assert!(!quoted.contains("commit"), "{quoted}");

    let at_commit = CodeAnchor::new(CodeAnchorParts {
        revision: Some("3fa9c1d0e7b2a8c4d5e6f7a8b9c0d1e2f3a4b5c6".into()),
        ..parts()
    })
    .unwrap()
    .quotation();
    assert!(
        at_commit.contains("as the commit 3fa9c1d0e7b2 has them"),
        "{at_commit}"
    );
}

#[test]
fn the_fence_is_longer_than_any_run_of_backticks_in_the_code() {
    let quoted = CodeAnchor::new(CodeAnchorParts {
        path: "README".into(),
        excerpt: "```sh\nls\n```\n".into(),
        ..parts()
    })
    .unwrap()
    .quotation();
    assert!(quoted.contains("\n````\n```sh\nls\n```\n````"), "{quoted}");
}

#[test]
fn a_huge_quotation_fits_within_a_prompt_budget_and_closes_its_fence() {
    let excerpt: String = (1..=800)
        .map(|n| format!("let line_{n} = {n};\n"))
        .collect();
    let quotation = CodeAnchor::new(CodeAnchorParts {
        start_line: 1,
        line_count: 800,
        excerpt,
        ..parts()
    })
    .unwrap()
    .quotation();
    assert_eq!(fit_quotation(&quotation, quotation.len() + 100), None);
    let fitted = fit_quotation(&quotation, 1_200).expect("cut to fit");
    assert!(
        fitted.chars().count() <= 1_200,
        "{}",
        fitted.chars().count()
    );
    assert!(fitted.contains("```rs\nlet line_1 = 1;\n"));
    assert!(fitted.contains("\n```\n\n[…"));
    assert!(fitted.contains("lines of the selected code omitted"));
}
