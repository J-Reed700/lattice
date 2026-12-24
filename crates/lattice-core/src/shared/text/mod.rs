mod claim_sentence;
pub mod fts_query;
mod ligatures;
mod quotes;
mod salience;
pub mod same_text;
pub mod segmentation;
pub mod selector;
mod sentences;
mod source_chrome;
mod value_terms;

pub use claim_sentence::claim_sentence;
pub use ligatures::normalize_typographic_text;
pub use quotes::{
    is_case_edit_bracket, quotation_inner, quotation_spans, split_bracketed_edits,
    unwrap_case_edits, QUOTE_MARKS,
};
pub use salience::{informative_terms, is_stopword, select_informative_terms};
pub use segmentation::{
    code_spans, heading_level, is_heading, is_rule, item_marker_end, opens_block, opens_fence,
    sentences,
};
pub use sentences::{plain_sentence_context, plain_text};
pub use source_chrome::strip_scraped_chrome;
pub use value_terms::{
    capitalised_words, has_digit, padded_lowercase, MONTH_MARKERS, NEGATION_MARKERS,
};

/// Case sensitivity for [`contains_word`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordCase {
    Sensitive,
    IgnoreCase,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `haystack` contains `needle` as a whole word using Unicode-aware,
/// edge-aware boundaries: whenever `needle` starts or ends with a word character
/// (`char::is_alphanumeric` or `_`), the adjacent character in `haystack`, if
/// any, must not be a word character.
pub fn contains_word(haystack: &str, needle: &str, case: WordCase) -> bool {
    if needle.is_empty() {
        return false;
    }
    let (haystack_owned, needle_owned);
    let (hay, pat) = match case {
        WordCase::Sensitive => (haystack, needle),
        WordCase::IgnoreCase => {
            haystack_owned = haystack.to_lowercase();
            needle_owned = needle.to_lowercase();
            (haystack_owned.as_str(), needle_owned.as_str())
        }
    };
    let starts_word = pat.chars().next().is_some_and(is_word_char);
    let ends_word = pat.chars().next_back().is_some_and(is_word_char);
    hay.match_indices(pat).any(|(pos, _)| {
        let left_ok = !starts_word
            || hay
                .get(..pos)
                .and_then(|head| head.chars().next_back())
                .is_none_or(|c| !is_word_char(c));
        let right_ok = !ends_word
            || hay
                .get(pos + pat.len()..)
                .and_then(|tail| tail.chars().next())
                .is_none_or(|c| !is_word_char(c));
        left_ok && right_ok
    })
}

/// A count with its thousands grouped, as the UI shows it: `12,000`.
pub fn group_digits(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// `items` as a plain list: "a", "a and b", "a, b and c".
pub fn join_plain(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Byte count in the decimal units the UI shows ("639 MB").
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let unit_name = UNITS.get(unit).copied().unwrap_or("TB");
    if value >= 100.0 {
        format!("{value:.0} {unit_name}")
    } else {
        format!("{value:.1} {unit_name}")
    }
}

/// Byte count in binary steps to one decimal place ("976.6 KB"), as the
/// model-facing file tools list sizes. The UI shows [`human_bytes`].
pub fn human_bytes_binary(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS.get(unit).copied().unwrap_or("GB"))
    }
}

/// `text` with its first character in capitals and the rest as it is.
pub fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `value` trimmed, or `None` when it is absent or blank. It never shortens:
/// what is left after trimming is kept as given.
pub fn trimmed_non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|raw| raw.trim().to_string())
        .filter(|trimmed| !trimmed.is_empty())
}

/// The body of a reply that starts with a ``` fence, without the fence, its
/// language tag or the closing fence. Text that does not start with a fence is
/// returned unchanged.
pub fn strip_code_fence(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("```") else {
        return text;
    };
    // The opening fence's line may carry a language tag.
    let body = rest
        .split_once('\n')
        .map_or("", |(_, body)| body)
        .trim_end();
    body.strip_suffix("```").unwrap_or(body).trim()
}

pub fn safe_truncate(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }

    if input.chars().count() <= max_chars {
        return input.to_string();
    }

    input.chars().take(max_chars).collect()
}

/// `text` with the Latin combining diacritics (U+0300 to U+036F) taken off
/// its letters, so `café` reads `cafe`. This is what SQLite FTS5's
/// `unicode61` tokenizer does by default when it indexes a word, so a word
/// looked up in such an index's vocabulary has to be folded the same way.
/// Other scripts recompose as they were: only the Latin marks go.
pub fn fold_diacritics(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .nfc()
        .collect()
}

/// The runs of alphanumeric characters in `text`, in order, each lower-cased
/// one character at a time (so a Greek capital sigma always becomes `σ`).
/// Everything else separates words; nothing is deduplicated or dropped.
///
/// `char::is_alphanumeric` rather than `is_ascii_alphanumeric`, so a Cyrillic
/// or Han run survives instead of being treated as punctuation.
pub fn alphanumeric_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
        } else if !current.is_empty() {
            terms.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        terms.push(current);
    }
    terms
}

/// The words of `text`, lowercased, in order: runs of letters and digits, so
/// punctuation and hyphens only separate them. Nothing is stemmed or dropped.
/// Each word is lower-cased as a whole, so unlike [`alphanumeric_terms`] a
/// Greek final sigma stays final.
pub fn lowercase_words(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether `words` holds `run` as consecutive words. An empty run is never
/// held.
pub fn contains_run(words: &[String], run: &[String]) -> bool {
    !run.is_empty() && words.windows(run.len()).any(|window| window == run)
}

/// Normalize whitespace by collapsing all runs of whitespace into single spaces.
pub fn normalize_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The form under which two texts are the same text: Unicode NFKC, lower
/// case, every whitespace run read as one space. Texts that differ in any
/// other character keep different forms, so equal forms never hide a
/// different fact.
pub fn identity_form(input: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    normalize_whitespace(
        &input
            .nfkc()
            .flat_map(char::to_lowercase)
            .collect::<String>(),
    )
}

/// Extract highlight terms from a query string.
///
/// - Lowercases and de-duplicates terms
/// - Drops short tokens (<3 chars)
/// - Limits total terms to `max_terms`
pub fn extract_highlight_terms(query: &str, max_terms: usize) -> Vec<String> {
    if max_terms == 0 {
        return Vec::new();
    }

    let mut tokens = Vec::new();
    let mut current = String::new();

    for ch in query.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            tokens.push(current);
            current = String::new();
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    let mut deduped = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for token in tokens {
        if token.len() < 3 || !token.chars().any(|ch| ch.is_ascii_alphabetic()) {
            continue;
        }
        if seen.insert(token.clone()) {
            deduped.push(token);
        }
    }

    if deduped.is_empty() {
        return Vec::new();
    }

    let mut ranked: Vec<(String, f32)> = deduped
        .into_iter()
        .map(|term| {
            let score = salience::term_salience(&term);
            (term, score)
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });

    let best_score = ranked.first().map(|(_, score)| *score).unwrap_or(0.0);
    if best_score <= f32::EPSILON {
        return ranked
            .into_iter()
            .take(max_terms)
            .map(|(term, _)| term)
            .collect();
    }

    let mut selected: Vec<String> = ranked
        .iter()
        .filter_map(|(term, score)| (*score >= best_score * 0.45).then_some(term.clone()))
        .take(max_terms)
        .collect();

    if selected.is_empty() {
        selected = ranked
            .into_iter()
            .take(max_terms)
            .map(|(term, _)| term)
            .collect();
    }

    selected
}

/// Build a query-aware excerpt from content.
///
/// - Normalizes whitespace
/// - Centers excerpt around the first matching highlight term
/// - Expands to sentence boundaries when possible
/// - Adds ellipses when truncated
pub fn build_excerpt(content: &str, highlight_terms: &[String], max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }

    let normalized = normalize_whitespace(content);
    if normalized.is_empty() {
        return String::new();
    }

    let chars: Vec<char> = normalized.chars().collect();
    let total_chars = chars.len();

    if total_chars <= max_chars {
        return normalized;
    }

    let mut best_char_index: Option<usize> = None;

    for term in highlight_terms {
        if term.is_empty() {
            continue;
        }

        let term_index = find_term_char_index(&normalized, term);
        if let Some(char_idx) = term_index {
            best_char_index = Some(match best_char_index {
                Some(best) => best.min(char_idx),
                None => char_idx,
            });
        }
    }

    let center = best_char_index.unwrap_or(max_chars / 2);
    let half = max_chars / 2;
    let mut start = center.saturating_sub(half);
    let mut end = (start + max_chars).min(total_chars);

    // Adjust start to a sentence boundary within 80 chars, if available.
    let start_scan = start.saturating_sub(80);
    for i in (start_scan..start).rev() {
        if chars
            .get(i)
            .is_some_and(|ch| matches!(ch, '.' | '?' | '!' | '\n'))
        {
            start = (i + 1).min(total_chars.saturating_sub(1));
            break;
        }
    }

    // Adjust end forward to sentence boundary within 80 chars, if available.
    let end_scan = (end + 80).min(total_chars);
    for (i, ch) in chars.iter().enumerate().take(end_scan).skip(end) {
        if matches!(ch, '.' | '?' | '!' | '\n') {
            end = (i + 1).min(total_chars);
            break;
        }
    }

    if start >= end || end > total_chars {
        return safe_truncate(&normalized, max_chars);
    }

    let Some(excerpt_chars) = chars.get(start..end) else {
        return safe_truncate(&normalized, max_chars);
    };
    let excerpt: String = excerpt_chars.iter().collect();
    let trimmed = excerpt.trim();

    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < total_chars { "…" } else { "" };

    format!("{prefix}{trimmed}{suffix}")
}

fn find_term_char_index(haystack: &str, term: &str) -> Option<usize> {
    if term.is_empty() {
        return None;
    }

    // Fast path: direct match (case-sensitive)
    if let Some(byte_idx) = haystack.find(term) {
        return haystack
            .get(..byte_idx)
            .map(|prefix| prefix.chars().count());
    }

    // Unicode-safe fallback: case-insensitive search without relying on byte offsets
    let needle = term.to_lowercase();
    for (byte_idx, _) in haystack.char_indices() {
        let Some(slice) = haystack.get(byte_idx..) else {
            continue;
        };
        if slice.to_lowercase().starts_with(&needle) {
            return haystack
                .get(..byte_idx)
                .map(|prefix| prefix.chars().count());
        }
    }

    None
}

pub fn redact_log(input: &str) -> String {
    const MAX_CHARS: usize = 20;
    if input.chars().count() <= MAX_CHARS {
        input.to_string()
    } else {
        format!("{}...", safe_truncate(input, MAX_CHARS))
    }
}

/// Largest byte index `<= index` that sits on a char boundary of `text`, so a
/// byte-budgeted prefix can be sliced without panicking inside a multibyte
/// character. `std::str::floor_char_boundary` is still unstable.
pub fn floor_char_boundary(text: &str, index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    (0..=index)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0)
}

/// The longest prefix of `text` that is at most `max_bytes` long and ends on a
/// char boundary.
pub fn byte_prefix(text: &str, max_bytes: usize) -> &str {
    text.get(..floor_char_boundary(text, max_bytes))
        .unwrap_or_default()
}

/// Cuts `text` in place to [`byte_prefix`] and says whether anything was cut.
pub fn truncate_to_bytes(text: &mut String, max_bytes: usize) -> bool {
    if text.len() <= max_bytes {
        return false;
    }
    text.truncate(floor_char_boundary(text, max_bytes));
    true
}

/// `text` in consecutive parts of at most `max_chars` characters that
/// together are exactly `text`: for material too long for one model call,
/// which is read in parts rather than cut. A part ends at a line break, or
/// failing that a space, in its last fifth where there is one, so a part
/// rarely ends mid-word.
pub fn split_into_parts(text: &str, max_chars: usize) -> Vec<&str> {
    let size = max_chars.max(1);
    let mut parts = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest
            .char_indices()
            .nth(size)
            .map_or(rest.len(), |(offset, _)| offset);
        let mut cut = end;
        if end < rest.len() {
            let floor = rest
                .char_indices()
                .nth(size - size / 5)
                .map_or(end, |(offset, _)| offset)
                .min(end);
            if let Some(window) = rest.get(floor..end) {
                if let Some(found) = window.rfind('\n').or_else(|| window.rfind(' ')) {
                    cut = floor + found + 1;
                }
            }
        }
        let Some((head, tail)) = rest.split_at_checked(cut) else {
            parts.push(rest);
            break;
        };
        parts.push(head);
        rest = tail;
    }
    parts
}

#[cfg(test)]
mod tests {
    #[test]
    fn digits_group_in_threes_from_the_right() {
        for (count, grouped) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (12_000, "12,000"),
            (1_048_576, "1,048,576"),
            (u64::MAX, "18,446,744,073,709,551,615"),
        ] {
            assert_eq!(super::group_digits(count), grouped);
        }
    }

    #[test]
    fn a_list_reads_as_plain_words() {
        let list = |items: &[&str]| {
            super::join_plain(&items.iter().map(|i| (*i).to_owned()).collect::<Vec<_>>())
        };
        assert_eq!(list(&[]), "");
        assert_eq!(list(&["30"]), "30");
        assert_eq!(list(&["30", "seconds"]), "30 and seconds");
        assert_eq!(
            list(&["30", "seconds", "retry once"]),
            "30, seconds and retry once"
        );
    }

    #[test]
    fn parts_are_bounded_lossless_and_break_between_words() {
        let text: String = (0..500).map(|index| format!("word{index} ")).collect();
        let parts = super::split_into_parts(&text, 100);
        assert!(parts.len() > 1);
        assert_eq!(parts.concat(), text);
        assert!(parts.iter().all(|part| part.chars().count() <= 100));
        assert!(parts[..parts.len() - 1]
            .iter()
            .all(|part| part.ends_with(' ')));
        assert_eq!(super::split_into_parts("short", 100), vec!["short"]);
        assert!(super::split_into_parts("", 100).is_empty());
        // No break to use: a hard cut on a character boundary.
        assert_eq!(super::split_into_parts("時時時時", 3), vec!["時時時", "時"]);
    }

    #[test]
    fn floor_char_boundary_never_splits_a_character() {
        let text = "ab時cd"; // '時' spans bytes 2..5
        assert_eq!(super::floor_char_boundary(text, 0), 0);
        assert_eq!(super::floor_char_boundary(text, 2), 2);
        assert_eq!(super::floor_char_boundary(text, 3), 2);
        assert_eq!(super::floor_char_boundary(text, 4), 2);
        assert_eq!(super::floor_char_boundary(text, 5), 5);
        assert_eq!(super::floor_char_boundary(text, 99), text.len());
        assert!(text.get(..super::floor_char_boundary(text, 4)).is_some());
    }

    use super::*;

    #[test]
    fn a_byte_clip_backs_off_to_a_char_boundary() {
        assert_eq!(byte_prefix("hello", 10), "hello");
        assert_eq!(byte_prefix("hello", 3), "hel");
        // 'é' is two bytes; cutting inside it backs off to the boundary.
        assert_eq!(byte_prefix("aé", 2), "a");
        let mut owned = "aé".to_string();
        assert!(!truncate_to_bytes(&mut owned, 3));
        assert!(truncate_to_bytes(&mut owned, 2));
        assert_eq!(owned, "a");
    }

    #[test]
    fn folding_takes_latin_marks_off_and_leaves_other_scripts_whole() {
        assert_eq!(fold_diacritics("Café Ñandú"), "Cafe Nandu");
        assert_eq!(fold_diacritics("한국어 日本語"), "한국어 日本語");
        assert_eq!(fold_diacritics("plain_ascii"), "plain_ascii");
    }

    #[test]
    fn test_safe_truncate_ascii() {
        assert_eq!(safe_truncate("hello world", 5), "hello");
    }

    #[test]
    fn test_safe_truncate_unicode() {
        let input = "こんにちは世界";
        assert_eq!(safe_truncate(input, 4), "こんにち");
    }

    #[test]
    fn test_safe_truncate_exact_length() {
        let input = "abcd";
        assert_eq!(safe_truncate(input, 4), "abcd");
    }

    #[test]
    fn test_redact_log_short() {
        let input = "short message";
        assert_eq!(redact_log(input), "short message");
    }

    #[test]
    fn test_redact_log_long() {
        let input = "this is a very long message for redaction";
        assert_eq!(redact_log(input), "this is a very long ...");
    }

    #[test]
    fn alphanumeric_terms_split_on_everything_else_and_lowercase_each_character() {
        assert_eq!(
            alphanumeric_terms("ERR-4012, ΟΔΟΣ  日本語!"),
            ["err", "4012", "οδοσ", "日本語"]
        );
        assert!(alphanumeric_terms(" -- ").is_empty());
    }

    #[test]
    fn lowercase_words_keep_a_final_sigma_and_split_on_punctuation() {
        assert_eq!(
            lowercase_words("Sliding-window ΟΔΟΣ!"),
            ["sliding", "window", "οδος"]
        );
        assert!(lowercase_words("...").is_empty());
    }

    #[test]
    fn a_run_is_held_only_as_consecutive_words() {
        let words = lowercase_words("two pointers from both ends");
        assert!(contains_run(&words, &lowercase_words("pointers from")));
        assert!(!contains_run(&words, &lowercase_words("two ends")));
        assert!(!contains_run(&words, &[]));
    }

    #[test]
    fn binary_sizes_step_by_1024() {
        assert_eq!(human_bytes_binary(512), "512 B");
        assert_eq!(human_bytes_binary(1023), "1023 B");
        assert_eq!(human_bytes_binary(2048), "2.0 KB");
        assert_eq!(human_bytes_binary(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(human_bytes_binary(1024), "1.0 KB");
        assert_eq!(human_bytes_binary(1_000_000), "976.6 KB");
        assert_eq!(human_bytes_binary(5 << 40), "5120.0 GB");
    }

    #[test]
    fn capitalize_first_changes_only_the_first_character() {
        assert_eq!(capitalize_first("hello"), "Hello");
        assert_eq!(capitalize_first("HELLO"), "HELLO");
        assert_eq!(capitalize_first("a_b"), "A_b");
        assert_eq!(capitalize_first(""), "");
    }

    #[test]
    fn blank_text_reads_as_absent() {
        assert_eq!(
            trimmed_non_empty(Some("  a b ".into())).as_deref(),
            Some("a b")
        );
        assert_eq!(trimmed_non_empty(Some(" \n\t".into())), None);
        assert_eq!(trimmed_non_empty(None), None);
    }

    #[test]
    fn a_leading_code_fence_and_its_language_tag_come_off() {
        assert_eq!(strip_code_fence("```json\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(strip_code_fence("```\nbody"), "body");
        assert_eq!(strip_code_fence("```json"), "");
        assert_eq!(strip_code_fence("no fence ```"), "no fence ```");
    }

    #[test]
    fn test_normalize_whitespace() {
        let input = "Hello   world\nThis\tis  a test";
        assert_eq!(normalize_whitespace(input), "Hello world This is a test");
    }

    #[test]
    fn test_extract_highlight_terms() {
        let terms = extract_highlight_terms("The quick brown fox jumps over the lazy dog", 5);
        assert!(!terms.contains(&"the".to_string()));
        assert!(terms.contains(&"quick".to_string()));
        assert!(terms.contains(&"brown".to_string()));
        assert!(terms.len() <= 5);
    }

    #[test]
    fn test_build_excerpt_basic() {
        let content = "This is a long piece of text about climate change impacts on glaciers.";
        let terms = vec!["climate".to_string()];
        let excerpt = build_excerpt(content, &terms, 40);
        assert!(excerpt.to_lowercase().contains("climate"));
    }

    #[test]
    fn contains_word_respects_unicode_underscores_and_multi_byte_boundaries() {
        assert!(!contains_word(
            "documo_prod",
            "documo",
            WordCase::IgnoreCase
        ));
        assert!(contains_word(
            "use documo today",
            "Documo",
            WordCase::IgnoreCase
        ));
        assert!(!contains_word(
            "use documo today",
            "Documo",
            WordCase::Sensitive
        ));
        assert!(contains_word(
            "Émile_x then Émile.",
            "Émile",
            WordCase::Sensitive
        ));
        assert!(contains_word(
            "Émile_x then Émile.",
            "émile",
            WordCase::IgnoreCase
        ));
        assert!(!contains_word("caféine", "café", WordCase::IgnoreCase));
        assert!(contains_word("un café!", "café", WordCase::IgnoreCase));
    }

    #[test]
    fn term_entropy_counts_unicode_characters_not_utf8_bytes() {
        // "日" has 1 distinct char: entropy must be 0.0 (not positive from 3 UTF-8 bytes)
        assert_eq!(salience::term_entropy("日"), 0.0);
        // "日本語" has 3 distinct chars of equal frequency: log2(3)
        let e = salience::term_entropy("日本語");
        assert!((e - 3.0_f32.log2()).abs() < 1e-5, "got {e}");
    }
}
