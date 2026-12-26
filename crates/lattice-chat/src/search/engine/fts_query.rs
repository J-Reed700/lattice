//! Direct search's half of turning free text into an FTS5 `MATCH` expression.
//!
//! The tokenizing and quoting rules live in
//! [`lattice_core::shared::text::fts_query`], which chat's keyword branch and
//! the hub's search use as they are. [`BM25Search`] alone lets hand-written
//! FTS5 syntax through, and recognizes the error when FTS5 refuses it.
//!
//! [`BM25Search`]: super::bm25::BM25Search

use lattice_core::shared::text::fts_query::{contains_cjk, strict_tokenize, FtsIndex, FtsQuery};
use lattice_core::shared::text::normalize_typographic_text;

/// Normalize free-text input into an FTS5 query, or `None` when the input has
/// no searchable term and the lexical branch should simply be skipped.
///
/// FTS5 treats whitespace as implicit AND. For natural language we prefer OR
/// semantics to preserve recall. Input that already uses FTS5 operators is
/// passed through unchanged so a deliberate phrase or boolean query still
/// works — except when it contains CJK, which has to reach the trigram index.
pub fn normalize(query: &str) -> Option<FtsQuery> {
    let normalized = normalize_typographic_text(query);
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }

    if !contains_cjk(trimmed) && looks_like_explicit_fts_syntax(trimmed) {
        return Some(FtsQuery {
            index: FtsIndex::Words,
            match_expression: trimmed.to_string(),
        });
    }

    strict_tokenize(trimmed)
}

/// Whether an error message is FTS5 rejecting the `MATCH` expression, as
/// opposed to any other database failure.
pub fn is_syntax_error_message(message: &str) -> bool {
    message.contains("fts5: syntax error")
        || message.contains("malformed MATCH expression")
        || message.contains("unterminated string")
        // Prose that merely contains a `*` or a quote is taken for
        // hand-written FTS syntax and passed through raw, where
        // `rules - The Silo` parses as a column filter on a column named
        // `The`. That is as much the query's fault as a syntax error, and
        // without the retry the keyword half of the search was lost.
        || message.contains("no such column")
        // A leading `*` (e.g. `*.rs`, `*config`) is parsed by FTS5 as a
        // special query and rejected with `unknown special query: <token>`.
        || message.contains("unknown special query")
}

fn looks_like_explicit_fts_syntax(query: &str) -> bool {
    query.contains('"')
        || query.contains('*')
        || query.contains(" OR ")
        || query.contains(" AND ")
        || query.contains(" NOT ")
        || query.contains(" NEAR ")
        || query.contains(" NEAR(")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms_of(query: &str) -> Vec<String> {
        let built = normalize(query).expect("query produced no terms");
        built
            .match_expression
            .split(" OR ")
            .map(|term| term.trim_matches('"').to_string())
            .collect()
    }

    #[test]
    fn empty_and_punctuation_only_queries_skip_the_lexical_branch() {
        for query in ["", "   ", "???", "-- ...!!", "()"] {
            assert_eq!(normalize(query), None, "{query:?} should yield no query");
        }
    }

    #[test]
    fn every_term_is_emitted_as_a_quoted_string() {
        let built = normalize("immigration and customs enforcement").expect("terms");
        for part in built.match_expression.split(" OR ") {
            assert!(part.starts_with('"') && part.ends_with('"'), "{part}");
        }
    }

    #[test]
    fn cyrillic_and_greek_queries_reach_the_word_index() {
        for query in ["политика хранения", "πολιτική διατήρησης"]
        {
            let built = normalize(query).expect("terms");
            assert_eq!(built.index, FtsIndex::Words);
            assert!(!built.match_expression.is_empty());
        }
    }

    #[test]
    fn accented_latin_survives_normalization() {
        let terms = terms_of("¿Hay alguna línea en español disponible los sábados?");
        assert!(terms.iter().any(|t| t == "español"));
        assert!(terms.iter().any(|t| t == "línea" || t == "sábados"));
    }

    #[test]
    fn a_digits_only_query_is_searchable() {
        let built = normalize("4012").expect("digits are a term");
        assert_eq!(built.match_expression, "\"4012\"");
        assert_eq!(normalize("2027 03").expect("terms").index, FtsIndex::Words);
    }

    #[test]
    fn mixed_alphanumeric_identifiers_keep_their_numeric_part() {
        let terms = terms_of("ERR-4012");
        assert!(terms.contains(&"err".to_string()), "{terms:?}");
        assert!(terms.contains(&"4012".to_string()), "{terms:?}");

        let version = terms_of("v2.3.1");
        assert!(version.contains(&"v2".to_string()), "{version:?}");
    }

    /// The year is kept: it is the only thing telling a superseded policy from
    /// the current one.
    #[test]
    fn a_year_survives_a_sentence_full_of_words() {
        let terms = terms_of(
            "Before the 2026 change, how long were daily workspace recovery points retained?",
        );
        assert!(terms.contains(&"2026".to_string()), "{terms:?}");
    }

    #[test]
    fn japanese_and_chinese_queries_are_routed_to_the_trigram_index() {
        for query in ["日本語サポート時間", "保留政策是什么"] {
            let built = normalize(query).expect("terms");
            assert_eq!(built.index, FtsIndex::Trigram, "{query}");
            assert!(built.match_expression.starts_with('"'));
        }
    }

    /// A trigram term shorter than one trigram cannot use the index, so the
    /// branch is skipped rather than run against something that cannot match.
    #[test]
    fn a_one_or_two_character_cjk_query_skips_the_lexical_branch() {
        for query in ["日", "日本", "設定"] {
            assert_eq!(normalize(query), None, "{query} should skip the branch");
        }
    }

    #[test]
    fn a_mixed_query_keeps_the_ascii_terms_on_the_trigram_index() {
        let built = normalize("日本語サポート hours").expect("terms");
        assert_eq!(built.index, FtsIndex::Trigram);
        assert!(built.match_expression.contains("日本語サポート"));
        assert!(built.match_expression.contains("hours"));
    }

    #[test]
    fn explicit_phrase_syntax_is_preserved() {
        let built = normalize("\"blueberry anthocyanin\"").expect("terms");
        assert_eq!(built.match_expression, "\"blueberry anthocyanin\"");
        assert_eq!(built.index, FtsIndex::Words);
    }

    /// A quoted CJK phrase still has to reach the index that can match it.
    #[test]
    fn explicit_syntax_does_not_strand_a_cjk_query_on_the_word_index() {
        let built = normalize("\"日本語サポート\"").expect("terms");
        assert_eq!(built.index, FtsIndex::Trigram);
    }

    #[test]
    fn plain_punctuation_is_not_mistaken_for_fts_syntax() {
        let terms = terms_of("Immigration and Customs Enforcement (ICE): Operations expanded.");
        for expected in ["immigration", "customs", "enforcement", "operations"] {
            assert!(terms.contains(&expected.to_string()), "{terms:?}");
        }
    }

    #[test]
    fn english_terms_still_carry_their_stems() {
        let terms = terms_of("retention policies for workspaces");
        assert!(terms.contains(&"policies".to_string()), "{terms:?}");
        assert!(terms.contains(&"polici".to_string()), "{terms:?}");
    }

    /// The minimum-length rule is unchanged for space-separated scripts: this
    /// path has no stoplist, so a three-letter word still competes on salience,
    /// but a shorter one never enters the query at all.
    #[test]
    fn a_word_below_the_minimum_length_is_still_dropped() {
        let terms = terms_of("the cat sat on retention policies");
        assert!(!terms.contains(&"on".to_string()), "{terms:?}");
        assert!(terms.contains(&"retention".to_string()), "{terms:?}");
    }

    /// A single stray digit is not an identifier and still loses the cut.
    #[test]
    fn a_lone_digit_does_not_survive_beside_real_terms() {
        let terms = terms_of("section 7 of the retention policy for workspaces");
        assert!(!terms.contains(&"7".to_string()), "{terms:?}");
    }

    #[test]
    fn syntax_errors_are_recognized_from_the_message() {
        assert!(is_syntax_error_message(
            "error returned from database: (code: 1) fts5: syntax error near \"Operations\""
        ));
        assert!(is_syntax_error_message(
            "error returned from database: (code: 1) unknown special query: rs"
        ));
        assert!(!is_syntax_error_message("database is locked"));
    }

    #[test]
    fn compound_alphanumeric_identifiers_emit_exact_phrases() {
        let terms = terms_of("Which runbook owns TCK-4246, and who gets paged when it fires?");
        assert!(terms.contains(&"tck 4246".to_string()), "{terms:?}");
        assert!(terms.contains(&"4246".to_string()), "{terms:?}");
        assert!(!terms.contains(&"which".to_string()), "{terms:?}");
        assert!(!terms.contains(&"when".to_string()), "{terms:?}");

        let vision = terms_of("ViT-H/14 encoder");
        assert!(vision.contains(&"vit h 14".to_string()), "{vision:?}");
    }

    #[test]
    fn ligature_queries_normalize_to_ascii_terms() {
        let terms = terms_of("ﬂagship safety classiﬁcation");
        assert!(terms.contains(&"flagship".to_string()), "{terms:?}");
        assert!(terms.contains(&"classification".to_string()), "{terms:?}");
    }

    #[test]
    fn stopword_only_query_falls_back_instead_of_returning_none() {
        let terms = terms_of("which where there");
        assert!(!terms.is_empty(), "{terms:?}");
    }
}
