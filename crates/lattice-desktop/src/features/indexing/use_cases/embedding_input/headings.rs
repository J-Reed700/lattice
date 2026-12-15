//! Structural heading detection and hierarchy depth resolution.
//!
//! Distinguishes genuine document headings (explicit Markdown `#` markers,
//! chapter/part banners, and structured section numbers like `3.1.2` or
//! `706.07(a)`) from table rows of decimals (`94.2 96.1 96.4`), scientific
//! notation (`1.5 × 10`), and wrapped prose lines starting with a decimal
//! (`0.2 − 1 for diverse generations...`).

use lattice_core::domain::value_objects::section_identifier::SectionIdentifier;

/// Maximum characters a line may have to be treated as a structural heading.
/// Matches `pdf_layout::MAX_HEADING_CHARS`.
const MAX_HEADING_CHARS: usize = 140;

/// Conservative structural headings. Ordinary prose, numeric table rows, and
/// math expressions are not promoted into headings. A heading's text always
/// comes from the source.
pub(super) fn parse_heading(line: &str) -> Option<(usize, String)> {
    let line = line.trim();
    if line.is_empty() || line.chars().count() > MAX_HEADING_CHARS {
        return None;
    }
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && line.as_bytes().get(hashes) == Some(&b' ') {
        let title = line[hashes..].trim().to_owned();
        if title.is_empty() {
            return None;
        }
        let level = refine_markdown_level(hashes, &title);
        return Some((level, title));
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

/// Refine a Markdown heading's depth when its title begins with a dotted
/// section number (`3.1 Data`, `3.1.2 Mix`).
///
/// PDF layout reconstruction assigns heading levels from font-size tiers, which
/// frequently map both `3 Pre-Training` and `3.1 Pre-Training Data` to the same
/// tier when a paper typesets sections and subsections in similar sizes. Adding
/// `extra_dot_segments` (`3` → +0, `3.1` → +1, `3.1.1` → +2) restores the true
/// parent-child hierarchy while preserving sibling boundaries with unnumbered
/// headings at the base tier.
fn refine_markdown_level(hashes: usize, title: &str) -> usize {
    if hashes < 2 {
        return hashes;
    }
    let mut words = title.split_whitespace();
    let Some(first) = words.next() else {
        return hashes;
    };
    let rest_count = words.clone().count();
    if rest_count == 0 {
        return hashes;
    }
    let cleaned = first.trim_start_matches('§').trim_end_matches('.');
    let Some(id) = SectionIdentifier::parse(cleaned) else {
        return hashes;
    };
    // Only refine genuine section numbers (not leading `0.x` decimals) followed
    // by an alphabetic title word.
    let first_seg = cleaned.split('.').next().unwrap_or("");
    let next_starts_alpha = words
        .next()
        .and_then(|w| w.chars().next())
        .is_some_and(char::is_alphabetic);
    if first_seg == "0" || !next_starts_alpha {
        return hashes;
    }
    // `SectionIdentifier::depth` is `segments.len() + 1 + suffix_depth`
    // (`101` → 2, `3.1` → 3, `3.1.1` → 4), so `depth.saturating_sub(2)` is 0 for
    // single-segment numbers, 1 for `N.M`, 2 for `N.M.K`, etc.
    hashes + id.depth.saturating_sub(2)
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
    // Headings do not span multiple sentences.
    if line.contains(". ") || line.contains("? ") || line.contains("! ") {
        return None;
    }

    if !has_explicit_cue {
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
    fn refines_markdown_numbered_subsections_into_parent_child_depths() {
        let h_sec = parse_heading("#### 3 Pre-Training").unwrap();
        let h_sub = parse_heading("#### 3.1 Pre-Training Data").unwrap();
        let h_subsub = parse_heading("#### 3.1.1 Web Data Curation").unwrap();
        let h_next = parse_heading("#### 4 Post-Training").unwrap();

        assert!(h_sec.0 < h_sub.0, "{h_sec:?} vs {h_sub:?}");
        assert!(h_sub.0 < h_subsub.0, "{h_sub:?} vs {h_subsub:?}");
        assert_eq!(h_sec.0, h_next.0);
    }
}
