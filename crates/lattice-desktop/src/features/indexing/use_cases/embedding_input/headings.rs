//! Structural heading detection and hierarchy depth resolution.
//!
//! Distinguishes genuine document headings (explicit Markdown `#` markers,
//! chapter/part banners, and structured section numbers like `3.1.2` or
//! `706.07(a)`) from table rows of decimals (`94.2 96.1 96.4`), scientific
//! notation (`1.5 × 10`), and wrapped prose lines starting with a decimal
//! (`0.2 − 1 for diverse generations...`).

use crate::features::indexing::engine::extraction::MAX_HEADING_CHARS;
use lattice_core::domain::value_objects::section_identifier::SectionIdentifier;

/// Conservative structural headings. Ordinary prose, numeric table rows, and
/// math expressions are not promoted into headings. A heading's text always
/// comes from the source.
pub(super) fn parse_heading(line: &str) -> Option<(usize, String)> {
    let line = line.trim();
    if line.is_empty() || line.chars().count() > MAX_HEADING_CHARS {
        return None;
    }
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if let Some(rest) = line
        .get(hashes..)
        .filter(|_| (1..=6).contains(&hashes))
        .and_then(|s| s.strip_prefix(' '))
    {
        let title = rest.trim().to_owned();
        if title.is_empty() {
            return None;
        }
        return Some((hashes, title));
    }

    let lower = line.to_lowercase();
    if ["chapter ", "part ", "volume ", "book "]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return Some((1, line.to_owned()));
    }
    if ["introduction", "foreword", "preface", "table of contents"].contains(&lower.as_str()) {
        return Some((1, line.to_owned()));
    }

    parse_bare_numbered_heading(line)
}

/// Whether `text` contains a sentence break (`? `, `! `, or `. ` immediately
/// after a multi-letter word such as `generations. With`), while sparing short
/// title abbreviations (`Dr. Smith`, `U.S. Code`, `St. Louis`, `No. 4`).
fn has_sentence_break(text: &str) -> bool {
    if text.contains("? ") || text.contains("! ") {
        return true;
    }
    for (dot_pos, _) in text.match_indices(". ") {
        let Some(before) = text.get(..dot_pos) else {
            continue;
        };
        let token = before
            .rsplit(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("");
        // Abbreviations like `Dr.`, `St.`, `U.S.`, `No.` are short or contain
        // internal periods; a real sentence-ending word has >= 4 letters and
        // no internal period.
        let alpha_count = token.chars().filter(|c| c.is_alphabetic()).count();
        if alpha_count >= 4 && !token.contains('.') {
            return true;
        }
    }
    false
}

/// Parse an unmarked numbered heading (`101 Access`, `3.1.2 Determining the
/// Data Mix`, `§ 706.07(b) Second action`) while rejecting table rows of numbers,
/// scientific notation, and prose sentences that happen to wrap onto a decimal.
fn parse_bare_numbered_heading(line: &str) -> Option<(usize, String)> {
    let (has_explicit_cue, stripped) = strip_section_cue(line);
    let mut words = stripped.split_whitespace();
    let raw_id = words.next()?.trim_start_matches('§');
    let identifier = SectionIdentifier::parse(raw_id)?;

    let rest_words: Vec<&str> = words.collect();
    if rest_words.is_empty() || rest_words.len() > 16 {
        return None;
    }
    if line.ends_with(['.', ';', ',']) || line.contains("....") {
        return None;
    }

    if !has_explicit_cue {
        // Headings without an explicit `Section`/`§` cue do not span multiple
        // sentences.
        if has_sentence_break(line) {
            return None;
        }
        let first_seg = raw_id.split('.').next().unwrap_or("");
        // No document uses section `0.x` without an explicit cue; leading `0.`
        // in body text is a decimal probability, threshold, or table cell.
        if first_seg == "0" {
            return None;
        }
        // The first title token after the identifier must start with a letter
        // (rejects `60.5 86.0 79.9`, `1.5 × 10`, `0.2 − 1`, `3.14 = ...`).
        let first_title_char = rest_words.first()?.chars().next()?;
        if !first_title_char.is_alphabetic() {
            return None;
        }
        // Require at least one alphabetic word of length >= 2 (rejects `1.2 x`).
        let has_real_word = rest_words
            .iter()
            .any(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 2);
        if !has_real_word {
            return None;
        }
        // For bare two-segment decimals (`N.M`, no parenthesized legal suffix),
        // require the title to start with an uppercase or caseless (e.g. CJK)
        // character so wrapped prose like `1.5 million tokens` is rejected.
        let is_bare_two_segment_decimal = raw_id.matches('.').count() == 1 && !raw_id.contains('(');
        if is_bare_two_segment_decimal && first_title_char.is_lowercase() {
            return None;
        }
    }

    Some((identifier.depth, line.to_owned()))
}

fn strip_section_cue(line: &str) -> (bool, &str) {
    if let Some(rest) = line
        .strip_prefix("Section ")
        .or_else(|| line.strip_prefix("SECTION "))
        .or_else(|| line.strip_prefix("section "))
    {
        return (true, rest.trim_start_matches('§').trim_start());
    }
    if let Some(rest) = line.strip_prefix('§') {
        return (true, rest.trim_start());
    }
    (false, line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_decimal_table_rows_math_and_wrapped_prose() {
        for false_heading in [
            "60.5 86.0 79.9 69.8 88.6 78.7",
            "85.4 88.7 88.3",
            "94.2 96.1 96.4",
            "1.5 × 10",
            "0.2 − 1 for diverse generations in early rounds of post-training. With high temperature, responses",
            "3.2 Results of the trial. Next we explain the protocol",
            "0.05 significance threshold",
            "1.5 million tokens were processed",
            "3.14 = pi approximation",
            "1. Do this first.",
            "706..07 Broken heading",
        ] {
            assert!(
                parse_heading(false_heading).is_none(),
                "must not treat as heading: {false_heading:?}"
            );
        }
    }

    #[test]
    fn accepts_genuine_numbered_and_legal_headings() {
        for valid in [
            "Chapter 1 Foundations",
            "101 Access",
            "101.1 Exceptions",
            "706.07 Rejection on Prior Art",
            "706.07(a) First action",
            "§ 706.07(b) Second action",
            "§ 706.07(a) U.S. Code",
            "3.2 Dr. Smith's Findings",
            "3.1.2 Determining the Data Mix",
            "3.2 Model Architecture",
            "Section 0.1 Overview",
        ] {
            assert!(
                parse_heading(valid).is_some(),
                "expected heading: {valid:?}"
            );
        }
    }

    #[test]
    fn preserves_explicit_markdown_heading_levels_verbatim() {
        assert_eq!(
            parse_heading("## 3.1 Data"),
            Some((2, "3.1 Data".to_owned()))
        );
        assert_eq!(
            parse_heading("### Sources"),
            Some((3, "Sources".to_owned()))
        );
    }
}
