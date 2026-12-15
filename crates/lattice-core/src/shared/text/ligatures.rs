//! Decomposition of Unicode typographic presentation-form ligatures and
//! invisible layout characters emitted by PDF typesetters (LaTeX/pdflatex/XeTeX).
//!
//! SQLite FTS5's `unicode61` tokenizer does not perform NFKC compatibility
//! decomposition, so a PDF word typeset as `artiﬁcial` (U+FB01) or `ﬂagship`
//! (U+FB02) returns zero lexical matches for `artificial` or `flagship`.
//! Decomposing these presentation forms once at extraction time (and on query
//! input for copy-pasted text) keeps stored text, chunk offsets, embeddings,
//! and FTS5 tokens aligned while leaving meaningful Unicode scripts untouched.

use std::borrow::Cow;

/// Expand a single typographic presentation-form ligature or PDF layout space
/// into its canonical plain-text form, or `None` when the character should be
/// kept verbatim.
#[inline]
fn replacement(ch: char) -> Option<&'static str> {
    match ch {
        '\u{FB00}' => Some("ff"),
        '\u{FB01}' => Some("fi"),
        '\u{FB02}' => Some("fl"),
        '\u{FB03}' => Some("ffi"),
        '\u{FB04}' => Some("ffl"),
        '\u{FB05}' | '\u{FB06}' => Some("st"),
        // Soft hyphen (invisible line-break hint in typeset PDFs that splits
        // words into broken tokens in lexical search).
        '\u{00AD}' => Some(""),
        // Non-breaking / figure / narrow non-breaking spaces normalized to
        // ASCII spaces for consistent plain-text matching and copy-paste.
        '\u{00A0}' | '\u{2007}' | '\u{202F}' => Some(" "),
        _ => None,
    }
}

/// Decompose Unicode typographic ligatures (`ﬀ`, `ﬁ`, `ﬂ`, `ﬃ`, `ﬄ`, `ﬅ`, `ﬆ`),
/// strip soft hyphens, and normalize non-breaking spaces to ASCII spaces.
///
/// Zero-allocation fast path when `text` contains no characters needing
/// normalization.
pub fn normalize_typographic_text(text: &str) -> Cow<'_, str> {
    if !text.chars().any(|ch| replacement(ch).is_some()) {
        return Cow::Borrowed(text);
    }

    // Every replacement is no longer in UTF-8 bytes than the code point it replaces.
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match replacement(ch) {
            Some(expanded) => out.push_str(expanded),
            None => out.push(ch),
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_text_borrows_without_allocation() {
        let input = "Llama 3 405B uses RoPE (θ = 500,000) and 日本語 / кириллица.";
        let result = normalize_typographic_text(input);
        assert!(matches!(result, Cow::Borrowed(_)));
        assert_eq!(result.as_ref(), input);
    }

    #[test]
    fn decomposes_all_latin_presentation_ligatures() {
        let input = "Modern artiﬁcial ﬂagship efﬁcient diﬀerent baﬄe ﬅyle ﬆandard";
        let result = normalize_typographic_text(input);
        assert_eq!(
            result.as_ref(),
            "Modern artificial flagship efficient different baffle style standard"
        );
    }

    #[test]
    fn strips_soft_hyphens_and_normalizes_non_breaking_spaces() {
        let input = "trans\u{00AD}former\u{00A0}weights\u{202F}100%";
        let result = normalize_typographic_text(input);
        assert_eq!(result.as_ref(), "transformer weights 100%");
    }
}
