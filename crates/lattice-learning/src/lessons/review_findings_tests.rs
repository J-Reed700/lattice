#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use super::*;
use serde_json::json;
use Remedy::{Edits, Whole};

#[test]
fn sites_come_from_the_application_s_own_indices() {
    assert_eq!(
        FindingSite::of_pointer("/blocks/3/title"),
        FindingSite::Section(3)
    );
    assert_eq!(
        FindingSite::of_pointer("/questions/1"),
        FindingSite::Question(1)
    );
    assert_eq!(FindingSite::of_pointer("/blocks"), FindingSite::Lesson);
    assert_eq!(FindingSite::of_pointer(""), FindingSite::Lesson);
    assert_eq!(
        FindingSite::of_part("blocks-10"),
        Some(FindingSite::Section(10))
    );
    assert_eq!(
        FindingSite::of_part("questions[2]"),
        Some(FindingSite::Question(2))
    );
    assert_eq!(FindingSite::of_part("reference-0"), None);
    assert_eq!(FindingSite::of_part("requirements"), None);
}

#[test]
fn a_site_is_a_pointer_to_its_block_or_question() {
    assert_eq!(
        FindingSite::Section(3).pointer().as_deref(),
        Some("/blocks/3")
    );
    assert_eq!(
        FindingSite::Question(1).pointer().as_deref(),
        Some("/questions/1")
    );
    assert_eq!(FindingSite::Lesson.pointer(), None);
}

#[test]
fn a_finding_is_also_about_a_second_part_only_when_it_is_another_one() {
    let finding = ReviewFinding::reviewer(1, Some(FindingSite::Section(1)), "x");
    assert_eq!(finding.also, None);
    assert_eq!(
        finding.clone().with_also(FindingSite::Section(1)).also,
        None
    );
    assert_eq!(
        finding.with_also(FindingSite::Section(2)).also,
        Some(FindingSite::Section(2))
    );
}

#[test]
fn a_finding_stored_without_a_second_part_is_read_back() {
    let finding = ReviewFinding::reviewer(1, Some(FindingSite::Section(1)), "x");
    let mut stored = serde_json::to_value(&finding).unwrap();
    stored.as_object_mut().unwrap().remove("also");
    let read: ReviewFinding = serde_json::from_value(stored).unwrap();
    assert_eq!(read, finding);
}

#[test]
fn a_finding_has_its_own_id_and_keeps_it_whatever_its_note_says() {
    let part = FindingSite::Section(2);
    let first = ReviewFinding::reviewer(1, Some(part), "The example returns the string \"4\".");
    let reworded = ReviewFinding::reviewer(
        1,
        Some(part),
        "Section 3 shows a string result where the code returns a number.",
    );
    assert_eq!(first.id(), reworded.id());
    assert_eq!(first.id().as_str(), "reviewer/1");
    assert_eq!(first.id().reviewer(), Some((Shortcoming::Flaw, 1)));
    assert_ne!(first.id(), ReviewFinding::reviewer(2, Some(part), "x").id());
    assert_eq!(first.place().id(), "teaching:section-2");
    assert_ne!(
        ReviewFinding::of_kind(FindingKind::Teaching, part, "x").id(),
        ReviewFinding::of_kind(FindingKind::Quotation, part, "x").id()
    );
    assert_eq!(
        ReviewFinding::reviewer(7, None, "lesson-wide")
            .id()
            .as_str(),
        "reviewer/7"
    );
    assert_eq!(
        ReviewFinding::answer_key(2, "x").id().as_str(),
        "key/question-2"
    );

    let broken = |rule: Rule| ReviewFinding::rule(rule, FindingKind::Structure, part, "x");
    assert_eq!(
        broken(Rule::TitleMissing).id().as_str(),
        "rule/title-missing/section-2"
    );
    assert_ne!(
        broken(Rule::TitleMissing).id(),
        broken(Rule::TitleRepeated).id()
    );

    let about = |text: &str, note: &str| {
        ReviewFinding::rule_about(Rule::Uncited, FindingKind::Quotation, part, text, note)
    };
    assert_ne!(
        about("A first sentence.", "x").id(),
        about("A second sentence.", "x").id()
    );
    assert_eq!(
        about("A first sentence.", "x").id(),
        about("A first sentence.", "said differently").id()
    );
    assert_eq!(
        about("A first sentence.", "x").id().as_str(),
        format!("rule/uncited/section-2/{}", subject_of("A first sentence."))
    );
    assert_eq!(about("  ", "x").id().as_str(), "rule/uncited/section-2");

    let planned = ReviewFinding::plan(PlanCheck::Planned, "idea-1", part, "x");
    assert_eq!(planned.id().as_str(), "plan/planned/idea-1");
    let used = ReviewFinding::plan(PlanCheck::Used, "0123456789abcdef", part, "x");
    assert_eq!(used.id().as_str(), "plan/used/section-2/0123456789abcdef");
}

#[test]
fn a_sentence_is_named_by_sixteen_hex_characters_of_its_folded_text() {
    let name = subject_of("A first sentence.");
    assert_eq!(name.len(), 16);
    assert!(name.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(name, subject_of("a   FIRST sentence."));
    assert_ne!(name, subject_of("A second sentence."));
}

#[test]
fn a_finding_s_words_are_the_whole_sentences_its_passage_lies_in() {
    let candidate = json!({"blocks":[
        {"title":"Sums","body":"Add two numbers. Then check the second tool carefully. Done."},
        {"title":"Other","body":"Then check the second tool carefully."}
    ],"questions":[]});
    let finding = ReviewFinding::reviewer(1, Some(FindingSite::Section(0)), "x")
        .with_passage("the second tool");
    assert_eq!(
        sentences_of(&candidate, &finding),
        ["Then check the second tool carefully."]
    );
    let absent = ReviewFinding::reviewer(1, Some(FindingSite::Section(0)), "x")
        .with_passage("words that are not there");
    assert!(sentences_of(&candidate, &absent).is_empty());
    let wide = ReviewFinding::reviewer(1, None, "x").with_passage("the second tool");
    assert_eq!(sentences_of(&candidate, &wide).len(), 1);
}

#[test]
fn a_sentence_the_lesson_already_had_elsewhere_is_not_new() {
    let lesson = |first: &str| json!({"title":"A lesson","blocks":[{"body":first},{"body":"Check the sum."}],"questions":[]});
    let previous = lesson("Add two numbers.");
    let moved = lesson("Add two numbers. Check the sum.");
    assert!(new_sentences(&previous, &moved).is_empty());
    let written = lesson("Add two numbers. Say what a sum is.");
    assert_eq!(
        new_sentences(&previous, &written),
        vec![(
            FindingSite::Section(0),
            vec!["Say what a sum is.".to_owned()]
        )]
    );
}

#[test]
fn a_part_is_named_by_its_place_in_the_lesson_counted_from_one() {
    assert_eq!(FindingSite::Section(2).plain(), "section 3");
    assert_eq!(FindingSite::Question(1).plain(), "question 2");
    assert_eq!(FindingSite::Lesson.plain(), "the lesson");
}

#[test]
fn a_summary_is_set_apart_from_the_note_written_for_the_model() {
    let finding =
        ReviewFinding::reviewer(1, None, "Fix blocks[2].").with_summary("The example is wrong.");
    assert_eq!(finding.note, "Fix blocks[2].");
    assert_eq!(finding.summary, "The example is wrong.");
    assert_eq!(ReviewFinding::reviewer(1, None, "x").summary, "");
}

#[test]
fn a_quotation_finding_is_not_handed_the_part_s_quote_as_its_passage() {
    let candidate = json!({"blocks":[{"title":"Sums","body":"Add.","quote":"The excerpt this whole section cites."}],"questions":[{"prompt":"What is 2+2?","quote":"The excerpt this question cites."}]});
    for site in [FindingSite::Section(0), FindingSite::Question(0)] {
        let finding = ReviewFinding::rule(Rule::Quotation, FindingKind::Quotation, site, "x");
        assert_eq!(unit(&candidate, &finding).passage, None, "{site:?}");
    }
}

#[test]
fn a_unit_s_hash_changes_with_its_text_only() {
    let candidate = json!({"blocks":[{"title":"Sums","body":"Add."},{"title":"Other","body":"B"}],"questions":[{"prompt":"What is 2+2?"}]});
    let finding = ReviewFinding::reviewer(1, Some(FindingSite::Section(0)), "x");
    let before = unit(&candidate, &finding);
    assert_eq!(before.title, "Section 1 \u{b7} Sums");
    let mut other_changed = candidate.clone();
    other_changed["blocks"][1]["body"] = json!("C");
    assert_eq!(unit(&other_changed, &finding).sha256, before.sha256);
    let mut changed = candidate.clone();
    changed["blocks"][0]["body"] = json!("Add twice.");
    assert_ne!(unit(&changed, &finding).sha256, before.sha256);
    let question = ReviewFinding::answer_key(0, "x");
    assert_eq!(
        unit(&candidate, &question).passage.as_deref(),
        Some("What is 2+2?")
    );
}

/// Every rule with the remedy its fix needs.
const REMEDIES: [(Rule, Remedy); 30] = [
    (Rule::Unreadable, Whole),
    (Rule::Schema, Whole),
    (Rule::BlockBody, Whole),
    (Rule::PracticeRubric, Whole),
    (Rule::Quotation, Edits),
    (Rule::TitleMissing, Whole),
    (Rule::TitleRepeated, Edits),
    (Rule::CheckHoldback, Edits),
    (Rule::FenceUnclosed, Edits),
    (Rule::PromptMissing, Whole),
    (Rule::PromptRepeated, Edits),
    (Rule::ExplanationMissing, Whole),
    (Rule::Choices, Whole),
    (Rule::KeyLongest, Edits),
    (Rule::AnswerInPrompt, Edits),
    (Rule::ChoiceByPosition, Edits),
    (Rule::RationaleCount, Whole),
    (Rule::RationaleMissing, Whole),
    (Rule::Uncited, Edits),
    (Rule::CitationLabel, Edits),
    (Rule::SourceNumber, Edits),
    (Rule::SentenceRepeated, Edits),
    (Rule::UnshownCheck, Whole),
    (Rule::RecapFirst, Whole),
    (Rule::SectionMix, Whole),
    (Rule::QuestionCount, Whole),
    (Rule::NoExplanation, Whole),
    (Rule::QuestionKinds, Whole),
    (Rule::CopiedWording, Edits),
    (Rule::CompanyFraming, Edits),
];

#[test]
fn each_rule_has_the_remedy_its_fix_needs() {
    for (rule, remedy) in REMEDIES {
        assert_eq!(rule.remedy(), remedy, "{rule:?}");
        let finding = ReviewFinding::rule(rule, FindingKind::Structure, FindingSite::Lesson, "n");
        assert_eq!(finding.remedy(), remedy, "{rule:?}");
    }
}

#[test]
fn a_finding_that_is_not_a_broken_rule_is_corrected_by_edits() {
    let reviewer = ReviewFinding::reviewer(1, Some(FindingSite::Section(0)), "n");
    let key = ReviewFinding::answer_key(0, "n");
    let plan = ReviewFinding::plan(PlanCheck::Used, "an idea", FindingSite::Section(0), "n");
    for finding in [reviewer, key, plan] {
        assert_eq!(finding.remedy(), Remedy::Edits);
    }
}

#[test]
fn a_non_canonical_index_names_no_section() {
    assert_eq!(
        FindingSite::of_pointer("/blocks/+0/body"),
        FindingSite::Lesson
    );
    assert_eq!(FindingSite::of_pointer("/blocks/00"), FindingSite::Lesson);
    assert_eq!(FindingSite::of_part("blocks-03"), None);
}

#[test]
fn a_site_is_written_the_way_each_reader_needs_it() {
    let section = FindingSite::Section(3);
    assert_eq!(section.array(), Some(("blocks", 3)));
    assert_eq!(
        section.field_pointer("body").as_deref(),
        Some("/blocks/3/body")
    );
    assert_eq!(section.part_id().as_deref(), Some("blocks-3"));
    assert_eq!(section.path().as_deref(), Some("blocks[3]"));
    assert_eq!(section.id_text(), "section-3");
    assert_eq!(section.label(), "Section 4");
    assert_eq!(section.note_label(), "Section 4 (candidate blocks-3)");
    let question = FindingSite::Question(1);
    assert_eq!(question.id_text(), "question-1");
    assert_eq!(question.note_label(), "Question 2 (candidate questions-1)");
    let lesson = FindingSite::Lesson;
    assert_eq!(lesson.array(), None);
    assert_eq!(lesson.field_pointer("body"), None);
    assert_eq!(lesson.id_text(), "lesson");
    assert_eq!(lesson.note_label(), "The whole lesson");
}

#[test]
fn a_flat_unit_index_is_a_section_first_and_then_a_question() {
    assert_eq!(FindingSite::of_unit(1, 3), FindingSite::Section(1));
    assert_eq!(FindingSite::of_unit(3, 3), FindingSite::Question(0));
    let candidate = json!({"blocks":[{},{}],"questions":[{}]});
    assert_eq!(
        FindingSite::in_candidate(&candidate, 2),
        FindingSite::Question(0)
    );
    assert_eq!(FindingSite::Question(1).unit(2), Some(3));
    assert_eq!(FindingSite::Section(1).unit(2), Some(1));
    assert_eq!(FindingSite::Lesson.unit(2), None);
}

#[test]
fn a_title_is_shown_numbered_and_plain() {
    let section = FindingSite::Section(0);
    assert_eq!(
        section.titled("**Ownership**"),
        "Section 1 \u{b7} Ownership"
    );
    assert_eq!(section.titled("  "), "Section 1");
    assert_eq!(FindingSite::Question(0).titled("Ignored"), "Question 1");
}

#[test]
fn an_array_index_is_zero_or_a_nonzero_digit_then_digits() {
    for (segment, index) in [("0", Some(0)), ("7", Some(7)), ("10", Some(10))] {
        assert_eq!(index_segment(segment), index, "{segment}");
    }
    for segment in ["", "00", "01", "+0", "-1", "1a", " 1"] {
        assert_eq!(index_segment(segment), None, "{segment:?}");
    }
}

#[test]
fn every_string_of_a_value_is_listed_with_its_path() {
    let value = json!({"body":"a","rubric":[{"description":"b"}],"n":1});
    let mut found = leaves(&value);
    found.sort();
    assert_eq!(
        found,
        [
            ("body".to_owned(), "a"),
            ("rubric/0/description".to_owned(), "b")
        ]
    );
    assert_eq!(leaves(&json!("x")), [(String::new(), "x")]);
}

#[test]
fn a_verdict_quote_is_located_as_the_lesson_bytes() {
    let candidate =
        json!({"blocks":[{"body":"The borrow checker\u{2019}s rule holds."}],"questions":[]});
    assert_eq!(
        part_quote(
            &candidate,
            FindingSite::Section(0),
            "the borrow checker's rule"
        ),
        Some("The borrow checker\u{2019}s rule")
    );
    assert_eq!(
        part_quote(&candidate, FindingSite::Question(0), "rule"),
        None
    );
}

const SHORTCOMINGS: [Shortcoming; 2] = [Shortcoming::Flaw, Shortcoming::Gap];

const PLAN_CHECKS: [PlanCheck; 4] = [
    PlanCheck::Planned,
    PlanCheck::Used,
    PlanCheck::Contradiction,
    PlanCheck::Unseen,
];

/// A finding of every origin there is: each rule with and without a subject,
/// each plan check, the answer key, and the reviewer of each shortcoming.
fn every_origin() -> Vec<ReviewFinding> {
    let part = FindingSite::Section(1);
    let mut findings: Vec<ReviewFinding> = Vec::new();
    for (rule, _) in REMEDIES {
        findings.push(ReviewFinding::rule(rule, FindingKind::Structure, part, "x"));
        findings.push(ReviewFinding::rule_about(
            rule,
            FindingKind::Quotation,
            part,
            "A sentence.",
            "x",
        ));
    }
    for check in PLAN_CHECKS {
        findings.push(ReviewFinding::plan(check, "idea-1", part, "x"));
    }
    findings.push(ReviewFinding::answer_key(2, "x"));
    for shortcoming in SHORTCOMINGS {
        findings.push(ReviewFinding::reviewer_of(4, shortcoming, Some(part), "x"));
    }
    findings
}

#[test]
fn every_id_reads_back_to_the_kind_of_the_origin_that_wrote_it() {
    for finding in every_origin() {
        let id = finding.id();
        assert_eq!(id.kind(), Some(finding.origin.kind()), "{}", id.as_str());
        assert!(
            id.as_str().starts_with(&finding.origin.kind().to_string()),
            "{}",
            id.as_str()
        );
    }
}

#[test]
fn an_id_adds_teaching_exactly_when_its_finding_does() {
    let findings = every_origin();
    for finding in &findings {
        let id = finding.id();
        assert_eq!(id.adds(), finding.adds(), "{}", id.as_str());
        assert_eq!(id.adds(), finding.origin.adds(), "{}", id.as_str());
        let part = FindingSite::Section(1);
        assert_eq!(
            id.ends_with_its_part(part),
            !finding.adds(),
            "{}",
            id.as_str()
        );
        assert!(
            !id.ends_with_its_part(FindingSite::Lesson),
            "{}",
            id.as_str()
        );
    }
    assert!(findings.iter().any(ReviewFinding::adds));
    assert!(findings.iter().any(|finding| !finding.adds()));
}

#[test]
fn a_finding_adds_teaching_when_a_reviewer_names_a_gap_or_the_plan_names_what_the_lesson_lacks() {
    let adding: Vec<OriginKind> = every_origin()
        .iter()
        .filter(|finding| finding.adds())
        .map(|finding| finding.origin.kind())
        .collect();
    assert_eq!(
        adding,
        [
            OriginKind::Plan(PlanCheck::Planned),
            OriginKind::Plan(PlanCheck::Used),
            OriginKind::Reviewer(Shortcoming::Gap),
        ]
    );
    let section = FindingSite::Section(0);
    let gap = ReviewFinding::reviewer_of(
        1,
        Shortcoming::Gap,
        Some(section),
        "Section 1 states the rest time but never says what resting does to the meat.",
    );
    let flaw = ReviewFinding::reviewer(1, Some(section), "Section 1 names the wrong resting time.");
    assert!(gap.adds() && !flaw.adds());
    assert!(!gap.id().ends_with_its_part(section));
    assert!(flaw.id().ends_with_its_part(section));
}

#[test]
fn a_reviewer_id_names_its_number_and_a_gap_names_itself() {
    let part = Some(FindingSite::Section(1));
    for shortcoming in SHORTCOMINGS {
        let finding = ReviewFinding::reviewer_of(4, shortcoming, part, "x");
        assert_eq!(finding.id().reviewer(), Some((shortcoming, 4)));
    }
    // What main stored for every reviewer finding reads as a flaw.
    assert_eq!(
        FindingId::stored("reviewer/4".into()).reviewer(),
        Some((Shortcoming::Flaw, 4))
    );
    assert_eq!(
        ReviewFinding::reviewer_of(4, Shortcoming::Gap, part, "x")
            .id()
            .as_str(),
        "reviewer/gap/4"
    );
    for other in [
        "reviewer/x",
        "reviewer/gap",
        "reviewer/gap/",
        "reviewer/flaw/4",
        "reviewer_depth/4",
        "key/question-1",
        "rule/schema/lesson",
    ] {
        assert_eq!(FindingId::stored(other.into()).reviewer(), None, "{other}");
    }
}

#[test]
fn an_id_that_no_finding_has_is_of_no_kind() {
    for id in [
        "",
        "reviewer_depth/4",
        "rule/no-such-rule/lesson",
        "plan/maybe/x",
    ] {
        assert_eq!(FindingId::stored(id.into()).kind(), None, "{id:?}");
    }
    assert_eq!(
        FindingId::stored("key/question-1".into()).kind(),
        Some(OriginKind::AnswerKey)
    );
}

#[test]
fn a_reviewer_finding_stored_without_a_shortcoming_is_a_flaw() {
    let stored: Origin = serde_json::from_value(json!({"by":"reviewer","number":4})).unwrap();
    assert_eq!(
        stored,
        Origin::Reviewer {
            number: 4,
            shortcoming: Shortcoming::Flaw
        }
    );
    for shortcoming in SHORTCOMINGS {
        let origin = Origin::Reviewer {
            number: 4,
            shortcoming,
        };
        let written = serde_json::to_value(&origin).unwrap();
        assert_eq!(serde_json::from_value::<Origin>(written).unwrap(), origin);
    }
}

#[test]
fn a_kind_of_finding_is_kept_as_its_one_text() {
    for finding in every_origin() {
        let kind = finding.origin.kind();
        let written = serde_json::to_value(kind).unwrap();
        assert_eq!(written, json!(kind.to_string()));
        assert_eq!(serde_json::from_value::<OriginKind>(written).unwrap(), kind);
    }
    for text in [
        "reviewer/4",
        "reviewer_depth",
        "rule",
        "rule/no-such-rule",
        "",
    ] {
        assert!(
            serde_json::from_value::<OriginKind>(json!(text)).is_err(),
            "{text:?}"
        );
    }
}

#[test]
fn only_a_reviewer_finding_is_the_reviewers() {
    for shortcoming in SHORTCOMINGS {
        let origin = Origin::Reviewer {
            number: 3,
            shortcoming,
        };
        assert!(origin.is_reviewer());
        assert_eq!(origin.reviewer_number(), Some(3));
    }
    assert!(!Origin::AnswerKey.is_reviewer());
    assert_eq!(Origin::AnswerKey.reviewer_number(), None);
}
