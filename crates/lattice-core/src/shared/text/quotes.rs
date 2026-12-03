//! Quotation span detection and bracketed case-edit helpers.

use std::ops::Range;

/// Double quotation marks recognized by [`quotation_spans`].
/// Single quotes are treated as apostrophes or possessives, never quotation marks.
pub const QUOTE_MARKS: &[char] = &['"', '\u{201c}', '\u{201d}'];

/// Returns the byte ranges of balanced double quotations in `text`, in order,
/// each from its opening mark through its closing mark inclusive.
///
/// Nested quotations are merged into their enclosing outer quotation. Unmatched
/// marks (such as inch/second marks like `6" pipe`) are ignored.
pub fn quotation_spans(text: &str) -> Vec<Range<usize>> {
    let mut spans: Vec<Range<usize>> = Vec::new();
    let mut open: Vec<(usize, char)> = Vec::new();
    let mut before: Option<char> = None;
    let mut chars = text.char_indices().peekable();

    while let Some((at, c)) = chars.next() {
        let after = chars.peek().map(|&(_, next)| next);
        if QUOTE_MARKS.contains(&c) {
            let opens = match c {
                '\u{201c}' => true,
                '\u{201d}' => false,
                _ => {
                    before.is_none_or(|b| !b.is_alphanumeric())
                        && after.is_some_and(|a| !a.is_whitespace())
                }
            };
            if opens {
                open.push((at, c));
            } else if let Some(depth) = open
                .iter()
                .rposition(|&(_, opener)| (opener == '"') == (c == '"'))
            {
                if let Some((from, _)) = open.drain(depth..).next() {
                    spans.retain(|range| range.start < from);
                    spans.push(from..at + c.len_utf8());
                }
            }
        }
        before = Some(c);
    }
    spans
}

/// The inner text between the opening and closing quote marks of `span` in `text`.
pub fn quotation_inner(text: &str, span: Range<usize>) -> Option<&str> {
    let mut chars = text.get(span)?.chars();
    chars.next()?;
    chars.next_back()?;
    Some(chars.as_str())
}

/// Whether the text inside `[...]` is a single alphabetic character changing case
/// (such as `[t]he` or `[T]he`).
pub fn is_case_edit_bracket(inside: &str) -> bool {
    inside.chars().count() == 1 && inside.chars().all(char::is_alphabetic)
}

/// Unwraps single-letter bracketed case edits like `[t]he` into `the`, leaving
/// longer bracketed editorial insertions like `[must]` intact.
pub fn unwrap_case_edits(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel_open) = text.get(cursor..).and_then(|rest| rest.find('[')) {
        let open = cursor + rel_open;
        let Some((inside, _)) = text.get(open + 1..).and_then(|rest| rest.split_once(']')) else {
            break;
        };
        if is_case_edit_bracket(inside) {
            out.push_str(text.get(cursor..open).unwrap_or_default());
            out.push_str(inside);
            cursor = open + inside.len() + 2;
        } else {
            let end = open + 1;
            out.push_str(text.get(cursor..end).unwrap_or_default());
            cursor = end;
        }
    }
    out.push_str(text.get(cursor..).unwrap_or_default());
    out
}

/// Splits `text` around non-case-edit bracketed insertions such as `[must]`,
/// keeping single-letter case edits like `[t]he` intact within their slice.
pub fn split_bracketed_edits(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (open, _) in text.match_indices('[') {
        if open < start {
            continue;
        }
        let Some((inside, _)) = text.get(open + 1..).and_then(|rest| rest.split_once(']')) else {
            break;
        };
        if is_case_edit_bracket(inside) {
            continue;
        }
        parts.push(text.get(start..open).unwrap_or_default());
        start = open + inside.len() + 2;
    }
    parts.push(text.get(start..).unwrap_or_default());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotation_spans_handles_straight_curly_nested_and_inch_marks() {
        let text = r#"He said "hello world" and measured a 6" pipe."#;
        let spans = quotation_spans(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(text.get(spans[0].clone()), Some("\"hello world\""));
        assert_eq!(quotation_inner(text, spans[0].clone()), Some("hello world"));

        let nested = "She noted \u{201c}outer \u{201c}inner\u{201d} end\u{201d}.";
        let nested_spans = quotation_spans(nested);
        assert_eq!(nested_spans.len(), 1);
        assert_eq!(
            quotation_inner(nested, nested_spans[0].clone()),
            Some("outer \u{201c}inner\u{201d} end")
        );

        let inch_inside = r#"He said "use 5" pipes" today."#;
        let inch_spans = quotation_spans(inch_inside);
        assert_eq!(inch_spans.len(), 1);
        assert_eq!(inch_inside.get(inch_spans[0].clone()), Some("\"use 5\""));
    }

    #[test]
    fn case_edit_helpers_unwrap_single_letter_and_split_insertions() {
        assert_eq!(
            unwrap_case_edits("[T]he [must] stay and [t]his too"),
            "The [must] stay and this too"
        );
        assert_eq!(
            split_bracketed_edits("[T]he [must] stay"),
            vec!["[T]he ", " stay"]
        );
    }
}
