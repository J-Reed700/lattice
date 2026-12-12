//! The quote check (design §10.6): code a comment quotes in backticks must be
//! in the lines it is attached to, or the ones around them.

use super::error::GitReviewError;
use super::quote::check_quotes;

const ANCHORED: [&str; 2] = ["let total = items.len();", "    total * 2"];
const AROUND: [&str; 5] = [
    "fn double(items: &[u32]) -> usize {",
    "let total = items.len();",
    "    total * 2",
    "}",
    "// end",
];

fn check(body: &str) -> Result<(), GitReviewError> {
    check_quotes(body, &ANCHORED, &AROUND)
}

fn refusal(body: &str) -> String {
    match check(body) {
        Err(GitReviewError::Refused(reason)) => reason,
        other => panic!("expected a refusal for {body:?}, got {other:?}"),
    }
}

#[test]
fn a_comment_that_quotes_nothing_passes() {
    assert_eq!(check("This needs a closer look."), Ok(()));
    assert_eq!(check(""), Ok(()));
    assert_eq!(check_quotes("no lines at all", &[], &[]), Ok(()));
}

#[test]
fn a_span_in_the_anchored_lines_passes() {
    assert_eq!(check("`items.len()` can be zero here."), Ok(()));
    assert_eq!(check("Why `total * 2`?"), Ok(()));
    assert_eq!(check("`let total = items.len();`"), Ok(()));
    assert!(check("Why not `total + total`?").is_err());
}

#[test]
fn a_span_in_the_lines_around_passes() {
    assert_eq!(
        check("The signature `fn double(items: &[u32])` is odd."),
        Ok(())
    );
    assert_eq!(check("What does `// end` mark?"), Ok(()));
}

#[test]
fn a_span_in_neither_is_refused_by_name() {
    let reason = refusal("Should this call `items.count()` instead?");
    assert!(reason.contains("`items.count()`"), "{reason}");
    assert!(reason.contains("isn't in the lines"), "{reason}");
    assert!(reason.contains("3 lines around"), "{reason}");
    assert!(reason.contains("`suggestion`"), "{reason}");
}

#[test]
fn the_refusal_is_a_refusal() {
    assert!(matches!(check("`nope`"), Err(GitReviewError::Refused(_))));
}

#[test]
fn a_span_is_trimmed_and_then_matched_verbatim() {
    assert_eq!(check("`  items.len()  `"), Ok(()));
    // Verbatim: case and inner spacing matter.
    assert!(check("`Items.len()`").is_err());
    assert!(check("`items .len()`").is_err());
    // Part of a longer line is still in it.
    assert_eq!(check("`total`"), Ok(()));
}

#[test]
fn spans_with_punctuation_and_unicode_are_matched_as_text() {
    let lines = ["let s = \"héllo\"; a[0].b(c)?;"];
    assert_eq!(
        check_quotes("`\"héllo\"` and `a[0].b(c)?`", &lines, &[]),
        Ok(())
    );
    assert!(check_quotes("`\"hello\"`", &lines, &[]).is_err());
}

#[test]
fn an_empty_or_blank_span_quotes_nothing() {
    assert_eq!(check("An empty `` pair and a blank `   ` one."), Ok(()));
}

#[test]
fn every_span_must_be_there_and_all_the_missing_ones_are_named() {
    let reason = refusal("`items.len()` is fine but `missing_one` and `missing_two` are not.");
    assert!(reason.contains("`missing_one`, `missing_two`"), "{reason}");
    assert!(reason.contains("those aren't in the lines"), "{reason}");
    assert!(!reason.contains("`items.len()`"), "{reason}");
}

#[test]
fn a_span_quoted_twice_is_named_once() {
    let reason = refusal("`gone` here and `gone` again");
    assert_eq!(reason.matches("`gone`").count(), 1, "{reason}");
    assert!(reason.contains("that isn't in the lines"), "{reason}");
}

#[test]
fn a_long_list_of_missing_spans_is_cut_short_and_counted() {
    let body = (1..=8)
        .map(|n| format!("`m{n}`"))
        .collect::<Vec<_>>()
        .join(" ");
    let reason = refusal(&body);
    assert!(
        reason.contains("`m1`, `m2`, `m3`, `m4`, `m5` and 3 more"),
        "{reason}"
    );
    assert!(!reason.contains("`m6`"), "{reason}");
}

#[test]
fn a_very_long_span_is_clipped_in_the_message_without_splitting_a_character() {
    let long = "é".repeat(200);
    let reason = refusal(&format!("`{long}`"));
    assert!(
        reason.contains(&format!("`{}…`", "é".repeat(80))),
        "{reason}"
    );
    assert!(!reason.contains(&"é".repeat(81)), "{reason}");
}

// ---- fences ----------------------------------------------------------------------------

#[test]
fn code_in_a_fenced_block_is_not_checked() {
    let body =
        "Use this instead:\n\n```rust\nlet n = `not a quote` + invented();\n```\n\nThat's all.";
    assert_eq!(check(body), Ok(()));
    // A span outside the fence still is.
    let reason = refusal("`outside`\n```\n`inside`\n```");
    assert!(
        reason.contains("`outside`") && !reason.contains("`inside`"),
        "{reason}"
    );
    let reason = refusal("```\n`inside`\n```\nand then `after`");
    assert!(
        reason.contains("`after`") && !reason.contains("`inside`"),
        "{reason}"
    );
}

#[test]
fn a_fence_can_be_tildes_indented_up_to_three_spaces_or_closed_by_a_longer_one() {
    assert_eq!(check("~~~\n`one`\n~~~"), Ok(()));
    assert_eq!(check("   ```\n`two`\n   ```"), Ok(()));
    assert_eq!(check("````\n`three`\n```\n`still inside`\n````"), Ok(()));
    // Four spaces make it indented code, not a fence: not a fence at all, so
    // the span inside is outside any fence.
    assert!(check("    ```\n`four`\n    ```").is_err());
}

#[test]
fn a_fence_is_closed_only_by_its_own_kind() {
    // The tilde line does not close a backtick fence.
    assert_eq!(check("```\n`a`\n~~~\n`b`\n```"), Ok(()));
    // A closing fence carries nothing after it but spaces.
    assert_eq!(check("```\n`a`\n``` text\n`b`\n```"), Ok(()));
    assert!(check("```\n`a`\n```   \n`qux`").is_err());
}

#[test]
fn an_unclosed_fence_runs_to_the_end() {
    assert_eq!(check("```\n`a`\n`b`"), Ok(()));
}

#[test]
fn a_fence_in_a_comment_written_with_crlf_endings_is_still_a_fence() {
    assert_eq!(check("```\r\n`a`\r\n```\r\n"), Ok(()));
    assert!(check("`qux`\r\n").is_err());
}

#[test]
fn three_backticks_with_more_on_the_line_are_inline_code_not_a_fence() {
    // "```x```" opens no fence, so the next line's span is checked.
    assert!(check("```x```\n`outside`").is_err());
}

// ---- pairing ------------------------------------------------------------------------------------

#[test]
fn only_single_backtick_spans_are_checked() {
    // A double-backtick span is another way to write code; it is not checked,
    // and the single backticks inside it are not spans of their own.
    assert_eq!(check("``x `y` z``"), Ok(()));
    assert_eq!(check("``a``"), Ok(()));
    assert_eq!(check("```x```"), Ok(()));
}

#[test]
fn a_backtick_with_no_partner_is_plain_text() {
    assert_eq!(check("a stray ` mark"), Ok(()));
    assert_eq!(check("two strays ` on ``` one line"), Ok(()));
    // A span does not run on to the next line.
    assert_eq!(check("starts here `a\nand `b ends"), Ok(()));
}

#[test]
fn spans_are_found_after_a_run_that_has_no_partner() {
    let reason = refusal("a `` b `real` c");
    assert!(reason.contains("`real`"), "{reason}");
}

#[test]
fn spans_pair_as_markdown_pairs_them() {
    let reason = refusal("`total` `nope`");
    assert!(
        reason.contains("`nope`") && !reason.contains("`total`"),
        "{reason}"
    );
    // A longer run inside a span does not close it: the span is
    // "total``total", and that is not in the lines.
    let reason = refusal("`total``total`");
    assert!(reason.contains("`total``total`"), "{reason}");
}
