use super::*;

#[test]
fn a_review_is_marked_by_its_submission_and_nothing_else() {
    let first = review_marker("submission-1");
    assert_eq!(
        first,
        review_marker("submission-1"),
        "the same across retries"
    );
    assert_ne!(
        first,
        review_marker("submission-2"),
        "new for a new submission"
    );
    assert!(first.starts_with("<!-- lattice-review:") && first.ends_with(" -->"));
    assert!(
        !first.contains("submission"),
        "the caller's value is not shown: {first}"
    );
    assert!(!first.contains('\n'));
}

#[test]
fn a_comment_is_marked_by_its_local_id() {
    assert_eq!(comment_marker("c3"), "<!-- lattice-comment:c3 -->");
    assert_eq!(
        comment_marker("0b6f8f9e-2c1a-4d7e-9a43-5f0e1c2d3b4a"),
        "<!-- lattice-comment:0b6f8f9e-2c1a-4d7e-9a43-5f0e1c2d3b4a -->"
    );
    assert_ne!(comment_marker("c3"), comment_marker("c4"));
}

#[test]
fn an_id_that_could_end_a_comment_early_is_hashed() {
    let long = "a".repeat(65);
    for odd in ["", "a b", "x-->y", "line\nbreak", long.as_str()] {
        let marker = comment_marker(odd);
        assert_eq!(marker.matches("-->").count(), 1, "{odd:?} -> {marker}");
        assert!(!marker.contains('\n'));
        assert!(marker.starts_with("<!-- lattice-comment:h-"), "{marker}");
        assert_eq!(marker, comment_marker(odd), "stable");
    }
    assert_ne!(comment_marker("a b"), comment_marker("a  b"));
}

#[test]
fn a_marker_goes_after_the_text_on_its_own_line() {
    assert_eq!(
        with_marker("Fix this.\n", "<!-- lattice-comment:c1 -->"),
        "Fix this.\n\n<!-- lattice-comment:c1 -->"
    );
    assert_eq!(with_marker("  \n", "<!-- m -->"), "<!-- m -->");
}

#[test]
fn markers_are_taken_out_of_what_is_imported() {
    let posted = with_marker("Fix this.", &comment_marker("c1"));
    assert_eq!(strip_markers(&posted), "Fix this.");
    let review = with_marker("Overall: good.", &review_marker("s1"));
    assert_eq!(strip_markers(&review), "Overall: good.");
    assert_eq!(strip_markers(&review_marker("s1")), "");
    // Even in the middle, and more than one.
    assert_eq!(
        strip_markers("a <!-- lattice-comment:c1 --> b <!-- lattice-review:abc --> c"),
        "a  b  c"
    );
}

#[test]
fn text_that_holds_no_marker_is_untouched() {
    for text in [
        "",
        "  plain  \n",
        "<!-- somebody else's comment -->\n\n",
        "<!-- lattice-other:1 -->\n",
        "<!-- lattice-comment:unterminated",
        "<!-- lattice-comment:a\nb -->",
        "<!-- lattice- and then -->",
    ] {
        assert_eq!(strip_markers(text), text, "{text:?}");
    }
}

#[test]
fn what_looks_like_a_marker_but_is_not_stays_beside_a_real_one() {
    let text = "<!-- lattice-other:1 --> keep\n\n<!-- lattice-comment:c1 -->";
    assert_eq!(strip_markers(text), "<!-- lattice-other:1 --> keep");
}
