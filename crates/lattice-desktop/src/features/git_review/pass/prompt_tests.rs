//! What the pass asks the model: the files it reads, and the drafts it checks.

use super::*;
use crate::features::git_review::pass::draft::prepare;
use crate::features::git_review::pass::reply::Finding;
use lattice_core::domain::git_review::{CommentKind, RepoPath, Side, SnapshotId};

fn piece(path: &str, text: &str, clipped: usize) -> Piece {
    Piece {
        path: path.to_owned(),
        label: format!("M {path} +2 −1"),
        language: Some("rust".to_owned()),
        text: text.to_owned(),
        clipped_lines: clipped,
        last: true,
    }
}

#[test]
fn the_question_names_the_review_the_round_and_every_file() {
    let text = review(
        "Add the strip",
        2,
        &[
            piece(
                "src/a.rs",
                "@@ base 1–2 · head 1–2 @@\n   1   1 │ fn a() {}",
                0,
            ),
            piece("src/b.rs", "@@ base 4–4 · head 4–5 @@", 0),
        ],
    );

    assert!(text.contains("\"Add the strip\" (round 2)"));
    assert!(text.contains(
        "### M src/a.rs +2 −1 (rust)\n@@ base 1–2 · head 1–2 @@\n   1   1 │ fn a() {}\n"
    ));
    assert!(text.contains("### M src/b.rs +2 −1 (rust)\n"));
    assert!(text.ends_with("or an empty list if there is nothing."));
    assert!(!text.contains("left out"));
}

#[test]
fn a_cut_change_says_how_much_was_cut() {
    let text = review("r", 1, &[piece("a.rs", "@@ x @@", 7)]);

    assert!(
        text.contains("[7 more lines of this change were left out to fit; they are not shown.]")
    );
}

#[test]
fn the_instructions_name_no_language_or_project() {
    for words in [REVIEW_SYSTEM, VERIFY_SYSTEM] {
        for named in [
            "Rust",
            "Python",
            "JavaScript",
            "TypeScript",
            "Java ",
            "Lattice",
            "React",
        ] {
            assert!(!words.contains(named), "{named} in the instructions");
        }
    }
}

#[test]
fn the_instructions_ask_for_the_shape_the_reply_reader_reads() {
    for field in [
        "path",
        "side",
        "start_line",
        "end_line",
        "kind",
        "comment",
        "suggestion",
    ] {
        assert!(REVIEW_SYSTEM.contains(field), "{field}");
    }
    for kind in ["must_fix", "question", "nit", "comment", "praise"] {
        assert!(REVIEW_SYSTEM.contains(kind), "{kind}");
    }
    assert!(VERIFY_SYSTEM.contains("\"n\"") && VERIFY_SYSTEM.contains("\"keep\""));
}

fn draft(
    first: u32,
    last: u32,
    body: &str,
    suggestion: Option<&str>,
) -> super::super::draft::Prepared {
    let file = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
    prepare(
        &SnapshotId::parse("s1").unwrap(),
        &RepoPath::parse("src/a.rs").unwrap(),
        &Finding {
            path: None,
            side: Side::Head,
            first,
            last,
            kind: CommentKind::MustFix,
            body: body.to_owned(),
            suggestion: suggestion.map(str::to_owned),
        },
        file,
    )
    .unwrap()
}

#[test]
fn a_check_numbers_the_drafts_and_marks_the_lines_each_is_about() {
    let text = verify(
        "Add the strip",
        2,
        &[
            draft(5, 6, "Two lines.", None),
            draft(2, 2, "One line.", Some("TWO")),
        ],
    );

    assert!(text.contains("[1] src/a.rs, head lines 5–6, must_fix\n"));
    assert!(text.contains("[2] src/a.rs, head lines 2–2, must_fix\n"));
    // Three lines of context above the first draft's lines, the lines, and three below.
    assert!(text.contains("     2 │ two\n     3 │ three\n     4 │ four\n>    5 │ five\n>    6 │ six\n     7 │ seven\n     8 │ eight\n"));
    assert!(text.contains("     1 │ one\n>    2 │ two\n     3 │ three\n"));
    assert!(text.contains("Comment: Two lines.\n"));
    assert!(text.contains("Suggested replacement for the marked lines:\nTWO\n"));
}
