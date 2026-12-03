//! Pure structural heuristics for classifying gaps that lack a trust
//! profile and extracting public search subjects without leaking scenario or
//! company names.

use super::Finding;
use lattice_core::domain::provenance::ClaimKind;
use lattice_core::shared::text::{contains_word, quotation_inner, quotation_spans, WordCase};

/// Returns true when a `no_source` finding (`trust: None`) only expresses an
/// invented scenario narrative or proprietary claim about an ungrounded external
/// company without making a structurally checkable assertion (code span, URL,
/// dotted/underscored identifier, or path).
pub(super) fn is_scenario_local_gap(finding: &Finding, companies: &[String]) -> bool {
    if finding.trust.is_some() {
        return false;
    }
    let statement = finding.statement.trim();
    if has_checkable_spec_or_code(statement) {
        return false;
    }
    if !crate::lessons::company_framing::company_framing_faults(statement, companies).is_empty() {
        return true;
    }
    let lower = statement.replace('\u{2019}', "'").to_ascii_lowercase();
    const SCENARIO_CUES: &[&str] = &[
        "for this example",
        "in this scenario",
        "fictionalized",
        "fictional",
        "suppose ",
    ];
    SCENARIO_CUES.iter().any(|cue| lower.contains(cue))
}

/// True when `statement` carries a subject-neutral structural sign that it
/// states something exactly checkable against a primary text: a code span, a
/// URL, an identifier containing `_` or `.`, a path, or an explicit version.
fn has_checkable_spec_or_code(statement: &str) -> bool {
    if statement.contains('`') || statement.contains("://") {
        return true;
    }
    statement.split_whitespace().any(|raw| {
        let token = raw.trim_matches(|ch: char| {
            !ch.is_ascii_alphanumeric() && !matches!(ch, '_' | '.' | '/' | '-')
        });
        (token.contains('_') && token.chars().any(|ch| ch.is_ascii_alphabetic()))
            || (token.contains('.')
                && !token.ends_with('.')
                && token.chars().any(|ch| ch.is_ascii_alphabetic())
                && token.split('.').all(|part| {
                    !part.is_empty()
                        && part
                            .chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
                }))
            || (token.starts_with('/') && token.len() > 1)
    })
}

/// Picks the claim kind recorded on a gap that has no trust profile. It is a
/// hint for the research planner, so only structural signals decide it; every
/// other statement is `General` and the planner chooses sources from the topic.
pub(super) fn infer_gap_metadata(
    statement: &str,
    topic: &str,
    companies: &[String],
) -> (ClaimKind, Option<String>) {
    let lower = statement.to_ascii_lowercase();
    let kind = if contains_version_signal(&lower) {
        ClaimKind::VersionBound
    } else if has_checkable_spec_or_code(statement) {
        ClaimKind::Specification
    } else if contains_measurement_signal(&lower) {
        ClaimKind::Measurement
    } else if [" is defined as ", " means ", " refers to "]
        .iter()
        .any(|cue| lower.contains(cue))
    {
        ClaimKind::Definition
    } else {
        ClaimKind::General
    };
    let subject = extract_public_subject(statement, companies)
        .or_else(|| extract_public_subject(topic, companies));
    (kind, subject)
}

/// True when a token is an explicit version: `1.2.3` (two or more dots) or
/// `v2` / `v1.4`.
fn contains_version_signal(lower: &str) -> bool {
    lower.split_whitespace().any(|word| {
        let token = word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.');
        let digits_and_dots = |body: &str| body.chars().all(|ch| ch.is_ascii_digit() || ch == '.');
        let well_formed = |body: &str| {
            body.chars().next().is_some_and(|ch| ch.is_ascii_digit())
                && body.chars().last().is_some_and(|ch| ch.is_ascii_digit())
                && !body.contains("..")
        };
        match token.strip_prefix('v') {
            Some(body) => digits_and_dots(body) && well_formed(body),
            None => digits_and_dots(token) && well_formed(token) && token.matches('.').count() >= 2,
        }
    })
}

/// Units of measure from many fields, lowercase and matched as whole tokens.
/// Calendar spans (day, week, month, year) are left out on purpose: they
/// describe history and schedules more often than measurements. Ambiguous
/// words that are usually not units (`a`, `in`, `t`, `b`, `k`) are left out.
const UNITS: &[&str] = &[
    // time
    "s",
    "sec",
    "secs",
    "second",
    "seconds",
    "ms",
    "millisecond",
    "milliseconds",
    "\u{b5}s",
    "ns",
    "min",
    "mins",
    "minute",
    "minutes",
    "h",
    "hr",
    "hrs",
    "hour",
    "hours",
    // length
    "nm",
    "\u{b5}m",
    "um",
    "mm",
    "cm",
    "m",
    "km",
    "ft",
    "foot",
    "feet",
    "inch",
    "inches",
    "yd",
    "yard",
    "yards",
    "mi",
    "mile",
    "miles",
    // mass
    "\u{b5}g",
    "ug",
    "mcg",
    "mg",
    "g",
    "kg",
    "oz",
    "ounce",
    "ounces",
    "lb",
    "lbs",
    "pound",
    "pounds",
    "ton",
    "tons",
    "tonne",
    "tonnes",
    // volume
    "\u{b5}l",
    "ul",
    "ml",
    "cl",
    "dl",
    "l",
    "liter",
    "liters",
    "litre",
    "litres",
    "cc",
    "cup",
    "cups",
    "tsp",
    "tbsp",
    "teaspoon",
    "teaspoons",
    "tablespoon",
    "tablespoons",
    "pint",
    "pints",
    "quart",
    "quarts",
    "gal",
    "gallon",
    "gallons",
    // force, energy, power, electric
    "n",
    "kn",
    "j",
    "kj",
    "mj",
    "cal",
    "kcal",
    "calorie",
    "calories",
    "w",
    "kw",
    "mw",
    "gw",
    "kwh",
    "v",
    "mv",
    "kv",
    "ma",
    "ohm",
    "ohms",
    // pressure
    "pa",
    "hpa",
    "kpa",
    "mpa",
    "bar",
    "atm",
    "psi",
    "mmhg",
    // frequency and speed
    "hz",
    "khz",
    "mhz",
    "ghz",
    "bpm",
    "rpm",
    "fps",
    "mph",
    "kph",
    "km/h",
    "m/s",
    // amount and concentration
    "mol",
    "mmol",
    "\u{b5}mol",
    "umol",
    "meq",
    "iu",
    "ppm",
    "ppb",
    // data
    "bit",
    "bits",
    "byte",
    "bytes",
    "kb",
    "mb",
    "gb",
    "tb",
    "kib",
    "mib",
    "gib",
    "bps",
    "kbps",
    "mbps",
    "gbps",
    // sound
    "db",
    "decibel",
    "decibels",
];

/// Symbols that make a number a measurement by themselves.
const MEASURE_SYMBOLS: &[char] = &['%', '\u{2030}', '\u{b0}'];
const CURRENCY_SIGNS: &[char] = &['$', '\u{20ac}', '\u{a3}', '\u{a5}', '\u{20b9}'];

fn is_unit(token: &str) -> bool {
    UNITS.contains(&token)
        || (token.contains('/') && token.split('/').all(|part| UNITS.contains(&part)))
}

/// True when `lower` holds a number with a unit of measure from any field:
/// a percent, degree or currency sign, a unit attached to or following a
/// number (`5mg`, `40 ms`), or a rate (`60 beats per minute`, `5 mg/kg`).
fn contains_measurement_signal(lower: &str) -> bool {
    let tokens: Vec<&str> = lower
        .split_whitespace()
        .map(|raw| {
            raw.trim_matches(|ch: char| {
                !ch.is_alphanumeric()
                    && !MEASURE_SYMBOLS.contains(&ch)
                    && !CURRENCY_SIGNS.contains(&ch)
                    && ch != '/'
            })
        })
        .collect();
    let has_digit = |token: &str| token.chars().any(|ch| ch.is_ascii_digit());
    let is_number = |token: &str| {
        token.chars().next().is_some_and(|ch| ch.is_ascii_digit())
            && token
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == ',')
    };
    for (index, token) in tokens.iter().enumerate() {
        if token.is_empty() {
            continue;
        }
        if has_digit(token)
            && token
                .chars()
                .any(|ch| MEASURE_SYMBOLS.contains(&ch) || CURRENCY_SIGNS.contains(&ch))
        {
            return true;
        }
        if is_number(token) {
            let next = tokens.get(index + 1).copied().unwrap_or_default();
            if next.starts_with(MEASURE_SYMBOLS) || is_unit(next) {
                return true;
            }
            if tokens
                .iter()
                .skip(index + 1)
                .take(2)
                .any(|word| *word == "per" || word.contains('/'))
            {
                return true;
            }
        } else if token.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            let suffix = token.trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == '.');
            // `1980s` is a decade, not seconds.
            if suffix != "s" && is_unit(suffix) {
                return true;
            }
        }
    }
    false
}

/// Extracts a public subject from structural signals only: a backticked code
/// span, a short quoted name, two or more consecutive capitalised words not at
/// sentence start, or a dotted identifier (`pkg.member`). Falls back to `None`
/// (which lets callers use the topic) rather than guessing from sentence-initial
/// capitals or a subject-specific word list.
fn extract_public_subject(text: &str, companies: &[String]) -> Option<String> {
    let is_company = |phrase: &str| {
        companies
            .iter()
            .any(|company| contains_word(phrase, company.trim(), WordCase::IgnoreCase))
    };

    if let Some(code) = first_code_span(text, &is_company) {
        return Some(code);
    }
    if let Some(quoted) = first_quoted_subject(text, &is_company) {
        return Some(quoted);
    }

    let tokens: Vec<&str> = text.split_whitespace().collect();
    if let Some(proper) = multi_word_proper_noun(&tokens, &is_company) {
        return Some(proper);
    }

    for raw in tokens {
        let trimmed = raw
            .trim_matches(|ch: char| ch == '`' || ch == '(' || ch == ')' || ch == ',' || ch == ';');
        if trimmed.ends_with('.') {
            continue;
        }
        if let Some(pkg) = dotted_pkg(trimmed, &is_company) {
            return Some(pkg.to_owned());
        }
    }
    None
}

fn dotted_pkg<'a>(token: &'a str, is_company: &dyn Fn(&str) -> bool) -> Option<&'a str> {
    let (pkg, member) = token.split_once('.')?;
    let valid_pkg = pkg.len() >= 2
        && pkg
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic())
        && pkg
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    let valid_member = member
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic());
    (valid_pkg && valid_member && !is_company(pkg)).then_some(pkg)
}

fn first_code_span(text: &str, is_company: &dyn Fn(&str) -> bool) -> Option<String> {
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = rest.get(start + 1..)?;
        let Some(end) = after.find('`') else {
            break;
        };
        let span = after.get(..end)?.trim();
        if let Some(pkg) = dotted_pkg(span, is_company) {
            return Some(pkg.to_owned());
        }
        if span.len() >= 2 && !is_company(span) {
            return Some(span.to_owned());
        }
        rest = after.get(end + 1..).unwrap_or_default();
    }
    None
}

fn first_quoted_subject(text: &str, is_company: &dyn Fn(&str) -> bool) -> Option<String> {
    const MAX_QUOTED_SUBJECT_CHARS: usize = 60;
    const MAX_QUOTED_SUBJECT_WORDS: usize = 6;
    for span in quotation_spans(text) {
        let Some(inner) = quotation_inner(text, span) else {
            continue;
        };
        let trimmed = inner.trim();
        if trimmed.chars().count() >= 2
            && trimmed.chars().count() <= MAX_QUOTED_SUBJECT_CHARS
            && trimmed.split_whitespace().count() <= MAX_QUOTED_SUBJECT_WORDS
            && trimmed.chars().any(char::is_alphanumeric)
            && !is_company(trimmed)
        {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn multi_word_proper_noun(tokens: &[&str], is_company: &dyn Fn(&str) -> bool) -> Option<String> {
    fn clean_cap_token(raw: &str) -> &str {
        raw.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '.')
    }
    let is_capitalized = |word: &str| {
        word.chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_uppercase())
            && !is_company(word)
    };
    let ends_sentence = |raw: &str| {
        let trimmed = raw.trim_end_matches(|ch: char| {
            matches!(ch, '"' | '\'' | ')' | ']' | '\u{201d}' | '\u{2019}')
        });
        trimmed.ends_with(['.', '!', '?'])
    };

    for (index, raw_token) in tokens.iter().enumerate() {
        let at_sentence_start = index == 0
            || tokens
                .get(index - 1)
                .is_some_and(|prev| ends_sentence(prev));
        if at_sentence_start {
            continue;
        }
        let word = clean_cap_token(raw_token);
        if !is_capitalized(word) {
            continue;
        }
        let mut span = vec![word];
        for next_raw in tokens.iter().skip(index + 1).take(3) {
            let next = clean_cap_token(next_raw);
            if is_capitalized(next) {
                span.push(next);
            } else {
                break;
            }
        }
        if span.len() >= 2 {
            let joined = span.join(" ");
            if !is_company(&joined) {
                return Some(joined);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(statement: &str) -> ClaimKind {
        infer_gap_metadata(statement, "", &[]).0
    }

    #[test]
    fn kinds_follow_structural_signals_in_any_subject() {
        for measured in [
            "Use 2.5 cups of flour.",
            "Adults need 1000 mg of calcium per day.",
            "GDP grew 2.5% in 2023.",
            "Bake at 220 \u{b0}C.",
            "A dose of 5mg/kg.",
            "Median latency is 40 ms.",
            "Median latency is 40 \u{b5}s.",
            "The force is 9.8 N.",
            "Blood pressure of 120 mmHg.",
            "The ticket cost $5.",
            "Her resting rate is 60 beats per minute.",
        ] {
            assert_eq!(kind(measured), ClaimKind::Measurement, "{measured}");
        }
        for general in [
            "The treaty was signed 3 years later.",
            "There are 3 branches of government.",
            "Blood pH is 7.4.",
            "There are 50 US states.",
            "The 1929 US stock market crash wiped out savings.",
            "The 1980s saw rapid change.",
            "The enzyme releases the key protein.",
            "The treaty method was a function of power.",
        ] {
            assert_eq!(kind(general), ClaimKind::General, "{general}");
        }
        assert_eq!(
            kind("See config.yaml for the keys."),
            ClaimKind::Specification
        );
        assert_eq!(kind("Call `parse_input` first."), ClaimKind::Specification);
        assert_eq!(
            kind("See /etc/hosts for the mapping."),
            ClaimKind::Specification
        );
        assert_eq!(
            kind("A tonic refers to the first scale degree."),
            ClaimKind::Definition
        );
        assert_eq!(
            kind("Released as version v2 of the score."),
            ClaimKind::VersionBound
        );
    }

    #[test]
    fn checkable_signal_ignores_vocabulary() {
        assert!(!has_checkable_spec_or_code(
            "The standard protocol for the key signature is a specification."
        ));
        assert!(has_checkable_spec_or_code("Read https://example.org/page."));
        assert!(has_checkable_spec_or_code(
            "Import os.path and www.example.org."
        ));
        assert!(!has_checkable_spec_or_code(
            "Blood pH is 7.4 and grew 2.5%."
        ));
    }

    #[test]
    fn public_subject_uses_structural_signals_without_false_positives() {
        assert_eq!(
            extract_public_subject("Call `parse_input` first.", &[]),
            Some("parse_input".into())
        );
        assert_eq!(
            extract_public_subject("Follow the \"Sourdough Starter\" rules.", &[]),
            Some("Sourdough Starter".into())
        );
        assert_eq!(
            extract_public_subject("According to World Health Organization guidance.", &[]),
            Some("World Health Organization".into())
        );
        assert_eq!(
            extract_public_subject("Import os.path for file joins.", &[]),
            Some("os".into())
        );
        // Sentence-initial words, abbreviations, numbers, and version tokens must not become subjects.
        for plain in [
            "Most bakers proof dough twice.",
            "Preparing engineers should read carefully.",
            "Use common grains, e.g. wheat or rye.",
            "The threshold is 3.5 or higher.",
            "Release v1.2 added a field.",
        ] {
            assert_eq!(extract_public_subject(plain, &[]), None, "{plain}");
        }
    }
}
