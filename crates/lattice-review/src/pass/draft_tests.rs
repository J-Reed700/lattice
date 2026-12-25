//! The checks a comment passes before it becomes a draft: the ones
//! `propose_comment` makes.

use super::*;
use lattice_core::domain::git_review::Side;

const FILE: &str = "fn main() {\n    let a = 1;\n    let b = a + 2;\n    println!(\"{b}\");\n}\n";

fn snapshot() -> SnapshotId {
    SnapshotId::parse("s1").unwrap()
}

fn path() -> RepoPath {
    RepoPath::parse("src/main.rs").unwrap()
}

fn finding(first: u32, last: u32, body: &str) -> Finding {
    Finding {
        path: None,
        side: Side::Head,
        first,
        last,
        kind: CommentKind::MustFix,
        body: body.to_owned(),
        suggestion: None,
    }
}

#[test]
fn a_comment_on_lines_of_the_file_becomes_a_draft_with_its_lines_and_context() {
    let draft = prepare(&snapshot(), &path(), &finding(3, 3, "Why `a + 2`?"), FILE).unwrap();

    assert_eq!(draft.place.snapshot_id, "s1");
    assert_eq!(draft.place.path, "src/main.rs");
    assert_eq!((draft.place.start_line, draft.place.line_count), (3, 1));
    assert_eq!(draft.lines, ["    let b = a + 2;"]);
    assert_eq!(draft.above, ["fn main() {", "    let a = 1;"]);
    assert_eq!(draft.below, ["    println!(\"{b}\");", "}"]);
    assert_eq!(draft.kind, CommentKind::MustFix);
    assert_eq!(draft.body.as_str(), "Why `a + 2`?");
    assert!(draft.suggestion.is_none());
}

#[test]
fn lines_outside_the_file_are_refused() {
    let refused = prepare(&snapshot(), &path(), &finding(9, 9, "Late."), FILE).unwrap_err();

    assert!(refused.to_string().contains("has 5 lines"), "{refused}");
}

#[test]
fn lines_that_are_not_a_span_are_refused() {
    assert!(prepare(&snapshot(), &path(), &finding(0, 1, "Zero."), FILE).is_err());
    assert!(prepare(&snapshot(), &path(), &finding(3, 2, "Backwards."), FILE).is_err());
}

#[test]
fn a_comment_about_too_many_lines_is_refused() {
    let long = "x\n".repeat(300);

    let refused =
        prepare(&snapshot(), &path(), &finding(1, 250, "Everything."), &long).unwrap_err();

    assert!(
        refused.to_string().contains("at most 200 lines"),
        "{refused}"
    );
    assert!(prepare(&snapshot(), &path(), &finding(1, 200, "Fine."), &long).is_ok());
}

#[test]
fn code_in_backticks_must_be_in_the_lines_or_the_three_around_them() {
    let in_the_lines = finding(3, 3, "`a + 2` is odd.");
    let in_the_context = finding(3, 3, "`let a = 1;` is not used.");
    let nowhere = finding(3, 3, "`let c = 3;` is missing.");

    assert!(prepare(&snapshot(), &path(), &in_the_lines, FILE).is_ok());
    assert!(prepare(&snapshot(), &path(), &in_the_context, FILE).is_ok());
    let refused = prepare(&snapshot(), &path(), &nowhere, FILE).unwrap_err();
    assert!(refused.to_string().contains("let c = 3;"), "{refused}");
}

#[test]
fn a_suggestion_rides_along_unless_it_is_blank() {
    let mut with = finding(2, 2, "Use a constant.");
    with.suggestion = Some("    let a = ONE;".to_owned());
    let mut blank = finding(2, 2, "Use a constant.");
    blank.suggestion = Some("   ".to_owned());

    assert_eq!(
        prepare(&snapshot(), &path(), &with, FILE)
            .unwrap()
            .suggestion
            .unwrap()
            .as_str(),
        "    let a = ONE;"
    );
    assert!(prepare(&snapshot(), &path(), &blank, FILE)
        .unwrap()
        .suggestion
        .is_none());
}

#[test]
fn an_empty_comment_is_refused() {
    assert!(prepare(&snapshot(), &path(), &finding(2, 2, "  "), FILE).is_err());
}

#[test]
fn the_base_side_is_checked_against_the_base_text() {
    let mut on_base = finding(1, 1, "`fn main() {` moved.");
    on_base.side = Side::Base;

    let draft = prepare(&snapshot(), &path(), &on_base, "fn main() {\n}\n").unwrap();

    assert_eq!(draft.place.side, SideDto::Base);
}

#[test]
fn a_finding_listed_twice_is_one_comment_but_other_words_or_lines_are_another() {
    let draft = |first: u32, body: &str| {
        prepare(&snapshot(), &path(), &finding(first, first, body), FILE).unwrap()
    };

    assert!(says_the_same(&draft(3, "Why?"), &draft(3, "Why?")));
    assert!(!says_the_same(&draft(3, "Why?"), &draft(3, "How?")));
    assert!(!says_the_same(&draft(3, "Why?"), &draft(2, "Why?")));
}

#[test]
fn a_draft_weighs_its_lines_its_words_and_its_replacement() {
    let mut with = finding(3, 3, "Why?");
    with.suggestion = Some("let b = 1;".to_owned());

    let plain = prepare(&snapshot(), &path(), &finding(3, 3, "Why?"), FILE).unwrap();
    let replaced = prepare(&snapshot(), &path(), &with, FILE).unwrap();

    let lines: usize = FILE.lines().map(str::len).sum();
    assert_eq!(plain.size(), lines + "Why?".len());
    assert_eq!(replaced.size(), plain.size() + "let b = 1;".len());
}
