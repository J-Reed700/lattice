//! Deterministic wording guards for option-position references and
//! non-choice distractor leaks in quiz items and lesson questions.
use lattice_core::shared::text::{contains_word, WordCase};

/// Which of an item's options a phrase would name: a zero-based slot, or the
/// final one.
#[derive(Clone, Copy)]
enum Slot {
    At(usize),
    Last,
}

/// Phrases that name an option by letter, number, or position, matched
/// case-sensitively (the capitalised letter form is almost never ordinary prose).
const CASE_SENSITIVE_PHRASES: &[(&str, Slot)] = &[
    ("option A", Slot::At(0)),
    ("Option A", Slot::At(0)),
    ("choice A", Slot::At(0)),
    ("Choice A", Slot::At(0)),
];

/// Phrases matched case-insensitively.
const LOWERCASE_PHRASES: &[(&str, Slot)] = &[
    ("option b", Slot::At(1)),
    ("option c", Slot::At(2)),
    ("option d", Slot::At(3)),
    ("option e", Slot::At(4)),
    ("choice b", Slot::At(1)),
    ("choice c", Slot::At(2)),
    ("choice d", Slot::At(3)),
    ("choice e", Slot::At(4)),
    ("option 1", Slot::At(0)),
    ("option 2", Slot::At(1)),
    ("option 3", Slot::At(2)),
    ("option 4", Slot::At(3)),
    ("choice 1", Slot::At(0)),
    ("choice 2", Slot::At(1)),
    ("choice 3", Slot::At(2)),
    ("choice 4", Slot::At(3)),
    ("matches option a", Slot::At(0)),
    ("is option a", Slot::At(0)),
    ("see option a", Slot::At(0)),
    ("select option a", Slot::At(0)),
    ("matches choice a", Slot::At(0)),
    ("is choice a", Slot::At(0)),
    ("see choice a", Slot::At(0)),
    ("select choice a", Slot::At(0)),
    ("first option", Slot::At(0)),
    ("second option", Slot::At(1)),
    ("third option", Slot::At(2)),
    ("fourth option", Slot::At(3)),
    ("last option", Slot::Last),
    ("first choice", Slot::At(0)),
    ("second choice", Slot::At(1)),
    ("third choice", Slot::At(2)),
    ("fourth choice", Slot::At(3)),
    ("last choice", Slot::Last),
];

/// Whether `text` names one of an item's `option_count` options by letter,
/// number, or position. A phrase that could not name one of this item's
/// options (its letter or number is past the option count) or that also
/// appears in `subject_text` (the item's own prompt, options or grounding
/// quote, so it is the subject's vocabulary, e.g. a command's "first option"
/// or a trading "option 2") is not a reference.
pub(crate) fn option_position_reference_in(
    text: &str,
    option_count: usize,
    subject_text: &[&str],
) -> bool {
    let normalized = text.replace('\u{2019}', "'");
    let subject: Vec<String> = subject_text
        .iter()
        .map(|part| part.replace('\u{2019}', "'"))
        .collect();
    let names_an_option = |slot: Slot| match slot {
        Slot::At(index) => index < option_count,
        Slot::Last => option_count >= 2,
    };
    CASE_SENSITIVE_PHRASES.iter().any(|(phrase, slot)| {
        names_an_option(*slot)
            && contains_word(&normalized, phrase, WordCase::Sensitive)
            && !subject
                .iter()
                .any(|s| contains_word(s, phrase, WordCase::Sensitive))
    }) || LOWERCASE_PHRASES.iter().any(|(phrase, slot)| {
        names_an_option(*slot)
            && contains_word(&normalized, phrase, WordCase::IgnoreCase)
            && !subject
                .iter()
                .any(|s| contains_word(s, phrase, WordCase::IgnoreCase))
    })
}

/// Whether `text` refers to answer choices ("distractors", "wrong options")
/// where the item has none. A phrase the item's grounding `quote` also uses
/// is the subject's own vocabulary (test design, attention research), not a
/// reference to this item's choices.
pub(super) fn contains_non_choice_distractor_reference(text: &str, quote: &str) -> bool {
    const PHRASES: &[&str] = &[
        "distractor",
        "distractors",
        "incorrect option",
        "incorrect options",
        "wrong option",
        "wrong options",
    ];
    let normalized = text.replace('\u{2019}', "'");
    let quote = quote.replace('\u{2019}', "'").to_lowercase();
    PHRASES.iter().any(|phrase| {
        contains_word(&normalized, phrase, WordCase::IgnoreCase)
            && !quote.contains(phrase.trim_end_matches('s'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_an_option_by_letter_number_or_position() {
        for text in [
            "Option A is right.",
            "This matches option C.",
            "choice 2 fails",
            "The first option is wrong.",
            "The last choice is right.",
        ] {
            assert!(option_position_reference_in(text, 4, &[]), "{text}");
        }
        assert!(!option_position_reference_in(
            "It states what it says.",
            4,
            &[]
        ));
    }

    #[test]
    fn ignores_phrases_that_are_subject_vocabulary() {
        // Finance, game theory, CLI tools and menus all use these words.
        assert!(!option_position_reference_in(
            "Exercising option 2 limits the loss.",
            4,
            &["The desk holds option 2 on the index."]
        ));
        assert!(!option_position_reference_in(
            "The first option of `ls` lists hidden files.",
            4,
            &["Which flag is the first option of `ls`?"]
        ));
        assert!(!option_position_reference_in(
            "Choice 1 is the dominant strategy.",
            3,
            &["Choice 1", "Choice 2", "Choice 3"]
        ));
    }

    #[test]
    fn distractor_wording_is_subject_vocabulary_when_the_quote_uses_it() {
        let text = "The distractors are wrong.";
        assert!(contains_non_choice_distractor_reference(text, ""));
        assert!(contains_non_choice_distractor_reference(
            text,
            "Zinc reacts with acid to release hydrogen gas."
        ));
        assert!(!contains_non_choice_distractor_reference(
            text,
            "Distractors slow visual search because they compete for attention."
        ));
        assert!(!contains_non_choice_distractor_reference(
            "How does a distractor change search time?",
            "Distractors slow visual search."
        ));
    }

    #[test]
    fn ignores_slots_the_item_does_not_have() {
        assert!(!option_position_reference_in("Option D is wrong.", 3, &[]));
        assert!(!option_position_reference_in("The fourth option.", 3, &[]));
        assert!(!option_position_reference_in("Option A.", 0, &[]));
        assert!(option_position_reference_in("Option C is wrong.", 3, &[]));
    }
}
