//! Detects course, lesson and passage meta-talk in authored quiz text.
//!
//! A reference is meta-talk only when nothing the learner sees gives it
//! something to refer to. The learner sees the prompt, the options and the
//! left-hand items, so the check reads those once into a [`Visible`] context:
//! whether they embed material (a code fence, block quote, table or long
//! quoted span) that a "passage" or "provided text" could mean, and whether
//! they use "lesson" or "course" as something with a referent of its own
//! (see [`gives_referent`]) outside a meta-talk phrase.

use crate::assessment_engine::LearningAssessmentCandidate;

/// What the learner can see of an item, reduced to the facts the check needs.
pub(super) struct Visible {
    embeds_material: bool,
    names_lesson: bool,
    names_course: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Course,
    Lesson,
    Source,
}

/// Phrases and the kind of referent each one needs the learner to be able to see.
const PHRASES: &[(&str, Kind)] = &[
    ("of this course", Kind::Course),
    ("in this course", Kind::Course),
    ("for this course", Kind::Course),
    ("rules of this course", Kind::Course),
    ("rules of the course", Kind::Course),
    ("this lesson's", Kind::Lesson),
    ("in this lesson", Kind::Lesson),
    ("of this lesson", Kind::Lesson),
    ("for this lesson", Kind::Lesson),
    ("from this lesson", Kind::Lesson),
    ("fits this lesson", Kind::Lesson),
    ("nothing in this lesson", Kind::Lesson),
    ("taught in this lesson", Kind::Lesson),
    ("based on the provided", Kind::Source),
    ("the provided passage", Kind::Source),
    ("the provided excerpt", Kind::Source),
    ("the provided text", Kind::Source),
    ("the provided principles", Kind::Source),
    ("the passage's", Kind::Source),
    ("this passage's", Kind::Source),
    ("the passage", Kind::Source),
    ("this passage", Kind::Source),
    ("that passage", Kind::Source),
    ("the excerpt's", Kind::Source),
    ("the excerpt", Kind::Source),
    ("this excerpt", Kind::Source),
    ("that excerpt", Kind::Source),
];

impl Visible {
    pub(super) fn of(candidate: &LearningAssessmentCandidate) -> Self {
        let parts: Vec<&str> = std::iter::once(candidate.prompt.as_str())
            .chain(candidate.options.iter().map(String::as_str))
            .chain(candidate.left.iter().map(String::as_str))
            .collect();
        let embeds_material = parts.iter().any(|part| embeds_material(part));
        let mut names_lesson = false;
        let mut names_course = false;
        for part in &parts {
            let masked = mask_meta_phrases(part);
            names_lesson |= gives_referent(&masked, "lesson");
            names_course |= gives_referent(&masked, "course");
        }
        Self {
            embeds_material,
            names_lesson,
            names_course,
        }
    }
}

pub(super) fn contains_course_meta_talk(text: &str, visible: &Visible) -> bool {
    let normalized = normalize(text);
    phrase_spans(&normalized)
        .into_iter()
        .any(|(_, _, kind)| !match kind {
            Kind::Course => visible.names_course,
            Kind::Lesson => visible.names_lesson,
            Kind::Source => visible.embeds_material,
        })
}

fn normalize(text: &str) -> String {
    text.replace('\u{2019}', "'").to_ascii_lowercase()
}

fn is_boundary(c: Option<char>) -> bool {
    c.is_none_or(|c| !c.is_ascii_alphanumeric())
}

/// Every word-bounded phrase match as `(start, end, kind)`, leaving out a
/// passage, lesson or course noun directly followed by " of " (the passage of
/// time, a course of antibiotics, the lesson of history), which is subject
/// language rather than a reference to the material.
fn phrase_spans(normalized: &str) -> Vec<(usize, usize, Kind)> {
    let mut spans = Vec::new();
    for (phrase, kind) in PHRASES {
        for (pos, _) in normalized.match_indices(phrase) {
            let end = pos + phrase.len();
            let before = normalized.get(..pos).unwrap_or_default();
            let after = normalized.get(end..).unwrap_or_default();
            if !is_boundary(before.chars().next_back()) || !is_boundary(after.chars().next()) {
                continue;
            }
            let ends_in_noun = ["passage", "lesson", "course"]
                .iter()
                .any(|noun| phrase.ends_with(noun));
            if ends_in_noun && after.starts_with(" of ") {
                continue;
            }
            spans.push((pos, end, *kind));
        }
    }
    spans
}

/// The text with every meta-talk phrase blanked out.
fn mask_meta_phrases(text: &str) -> String {
    let normalized = normalize(text);
    let mut masked = normalized.clone();
    for (start, end, _) in phrase_spans(&normalized) {
        masked.replace_range(start..end, &" ".repeat(end - start));
    }
    masked
}

/// Whether `masked` (the visible text with meta-talk phrases blanked) uses
/// `noun` (or its plural) as something that has a referent of its own: "a
/// 45-minute lesson", "Ms. Lee's lesson", "the lesson plan", "five courses".
/// A mention that itself needs a referent does not count: a deictic one
/// ("this lesson"), a bare definite one that ends its phrase ("according to
/// the lesson,", "the lesson's"), and the idiom "of course".
fn gives_referent(masked: &str, noun: &str) -> bool {
    masked.match_indices(noun).any(|(pos, _)| {
        let before = masked.get(..pos).unwrap_or_default();
        let mut end = pos + noun.len();
        let plural = masked.get(end..).is_some_and(|rest| rest.starts_with('s'));
        if plural {
            end += 1;
        }
        if !is_boundary(before.chars().next_back()) {
            return false;
        }
        let next = masked.get(end..).and_then(|rest| rest.chars().next());
        if next.is_some_and(|c| c.is_ascii_alphanumeric()) {
            return false;
        }
        let prev = before
            .split_whitespace()
            .next_back()
            .unwrap_or_default()
            .trim_matches(|c: char| !c.is_ascii_alphanumeric());
        match prev {
            "this" | "that" | "these" | "those" => false,
            "the" => next.is_some_and(char::is_whitespace),
            "of" => noun != "course" || plural,
            _ => true,
        }
    })
}

fn embeds_material(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.starts_with("```")
            || line.starts_with("~~~")
            || line.starts_with('>')
            || (line.len() >= 2 && line.starts_with('|') && line.ends_with('|'))
    }) || has_long_quoted_span(text)
}

/// A quoted span of at least six words, or at least twelve characters when it
/// has no whitespace (unspaced scripts).
fn has_long_quoted_span(text: &str) -> bool {
    const PAIRS: &[(char, char)] = &[
        ('"', '"'),
        ('\u{201C}', '\u{201D}'),
        ('\u{00AB}', '\u{00BB}'),
        ('\u{201E}', '\u{201C}'),
        ('\u{300C}', '\u{300D}'),
        ('\u{300E}', '\u{300F}'),
        ('\u{2018}', '\u{2019}'),
    ];
    let chars: Vec<char> = text.chars().collect();
    for (opener, closer) in PAIRS {
        // Scan left to right and resume after each closer, so a closer
        // (or the text between two spans) never opens a span.
        let mut rest: &[char] = &chars;
        while let Some(open_at) = rest.iter().position(|c| c == opener) {
            let after_open = rest.get(open_at + 1..).unwrap_or_default();
            let close_at = (0..after_open.len()).find(|&i| {
                after_open.get(i) == Some(closer)
                    && (*closer != '\u{2019}'
                        || !after_open
                            .get(i + 1)
                            .is_some_and(|next| next.is_alphabetic()))
            });
            let Some(close_at) = close_at else {
                break;
            };
            let inner: String = after_open
                .get(..close_at)
                .unwrap_or_default()
                .iter()
                .collect();
            let inner = inner.trim();
            let long = if inner.chars().any(char::is_whitespace) {
                inner.split_whitespace().count() >= 6
            } else {
                inner.chars().count() >= 12
            };
            if long {
                return true;
            }
            rest = after_open.get(close_at + 1..).unwrap_or_default();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assessment_engine::{LearningAssessmentKey, LearningItemFormat};

    fn item(prompt: &str, options: &[&str], explanation: &str) -> LearningAssessmentCandidate {
        LearningAssessmentCandidate {
            id: "q".into(),
            outcome_ids: vec![],
            format: LearningItemFormat::SingleChoice,
            difficulty: 2,
            prompt: prompt.into(),
            options: options.iter().map(|o| (*o).to_string()).collect(),
            left: vec![],
            source_version_ids: vec![],
            rubric: vec![],
            key: LearningAssessmentKey::Choice(0),
            explanation: explanation.into(),
            distractor_rationales: vec![],
        }
    }

    /// Whether any text of the item is flagged.
    fn flagged(prompt: &str, explanation: &str) -> bool {
        let candidate = item(prompt, &["Alpha", "Beta"], explanation);
        let visible = Visible::of(&candidate);
        [prompt, explanation]
            .iter()
            .any(|text| contains_course_meta_talk(text, &visible))
    }

    #[test]
    fn subject_language_is_not_meta_talk() {
        for prompt in [
            "What was required for the passage of the Civil Rights Act?",
            "Which describes the passage of ions through the membrane?",
            "What monitoring is needed for this course of antibiotics?",
            "A teacher plans a 45-minute lesson on fractions. In this lesson, which activity checks prior knowledge?",
            "Consider these lines: \"Because I could not stop for Death, He kindly stopped for me.\" What does this passage personify?",
        ] {
            assert!(!flagged(prompt, "Because it is so."), "{prompt}");
        }
        assert!(!flagged(
            "Based on the provided table, what is the median?\n| x | f |\n| 1 | 3 |",
            "The median is 1."
        ));
        assert!(!flagged(
            "```\nls -a\n```\nWhat does this excerpt print?",
            "It lists."
        ));
        assert!(!flagged(
            "> We hold these truths to be self-evident.\nWhat does the excerpt assert?",
            "Equality."
        ));
    }

    #[test]
    fn a_bare_or_deictic_reference_does_not_ground_meta_talk() {
        let explanation = "As covered in this lesson, plants absorb carbon dioxide.";
        assert!(flagged(
            "According to the lesson, which gas do plants absorb?",
            explanation
        ));
        assert!(flagged(
            "What does this lesson say plants absorb?",
            explanation
        ));
        assert!(flagged(
            "Of course, which planet is largest?",
            "As explained in this course, Jupiter is the largest planet."
        ));
    }

    #[test]
    fn a_lesson_or_course_with_its_own_referent_grounds_the_phrase() {
        for prompt in [
            "Ms. Lee's lesson opens with a warm-up. What should come next in this lesson?",
            "The lesson plan lists three goals. Which goal fits this lesson's warm-up?",
            "A chef serves five courses. Which dish belongs in this course?",
            "The order of courses in a formal dinner puts soup first. Which dish is served in this course?",
        ] {
            assert!(!flagged(prompt, "Because it is so."), "{prompt}");
        }
    }

    #[test]
    fn real_meta_talk_is_still_flagged() {
        assert!(flagged("According to the passage, what is true?", "x"));
        assert!(flagged(
            "Which is a \"safe harbor\" according to the passage?",
            "x"
        ));
        assert!(flagged(
            "According to the passage, the term \"ACID\" is contrasted with which property the text calls \"BASE\"?",
            "x"
        ));
        assert!(flagged("In this lesson's terms, which applies?", "x"));
        assert!(flagged(
            "Under the rules of this course, which applies?",
            "x"
        ));
        assert!(flagged("Based on the provided text, which is true?", "x"));
        assert!(flagged(
            "Which gas is produced when zinc reacts with acid?",
            "Nothing in this lesson shows another gas."
        ));
        assert!(flagged("Which is true?", "Taught in this lesson."));
    }

    #[test]
    fn quoted_span_detection_ignores_apostrophes_and_short_terms() {
        assert!(has_long_quoted_span(
            "\u{201C}one two three four five six\u{201D}"
        ));
        assert!(has_long_quoted_span("\u{300C}abcdefghijkl\u{300D}"));
        assert!(!has_long_quoted_span("\u{201C}two words\u{201D}"));
        assert!(!has_long_quoted_span(
            "don\u{2019}t and can\u{2019}t say one two three four five six"
        ));
        assert!(has_long_quoted_span(
            "\u{2018}one two three four five six\u{2019}."
        ));
        assert!(has_long_quoted_span(
            "\u{201E}ein zwei drei\u{201C} und \u{201E}vier f\u{fc}nf sechs sieben acht neun\u{201C}"
        ));
        assert!(!has_long_quoted_span(
            "\u{201E}eins\u{201C} und \u{201E}zwei\u{201C} dann viele Worte hier dazwischen stehen"
        ));
        assert!(!has_long_quoted_span(
            "the term \"ACID\" is contrasted with which property the text calls \"BASE\""
        ));
    }

    #[test]
    fn meta_talk_rule_examples_are_all_caught_by_phrases() {
        let rule = crate::assessment::item_review::meta_talk_rule!();
        for example in [
            "under the rules of this course",
            "in this lesson's terms",
            "this lesson's principles",
            "fits this lesson",
            "nothing in this lesson shows",
        ] {
            assert!(
                rule.contains(example),
                "meta_talk_rule!() missing example {example:?}"
            );
            assert!(
                flagged(example, "x"),
                "meta_talk_rule!() example {example:?} is not matched by PHRASES"
            );
        }
    }
}
