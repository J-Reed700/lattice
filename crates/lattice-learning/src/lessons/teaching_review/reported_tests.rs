use super::Reported;
use crate::review_findings::{FindingSite, ReviewFinding, Shortcoming};

fn reported(shortcoming: Shortcoming, continues: Option<&ReviewFinding>) -> Reported {
    Reported {
        site: Some(FindingSite::Section(0)),
        note: "Section 1 skips why the roux must cook before the milk goes in.".to_owned(),
        summary: "The step is stated, not explained.".to_owned(),
        passage: None,
        passage_id: None,
        continues: continues.map(ReviewFinding::id),
        shortcoming,
    }
}

#[test]
fn a_new_report_is_raised_as_the_kind_it_was_judged_to_be() {
    assert_eq!(
        reported(Shortcoming::Flaw, None).finding(3).id().as_str(),
        "reviewer/3"
    );
    let gap = reported(Shortcoming::Gap, None).finding(3);
    assert_eq!(gap.id().as_str(), "reviewer/gap/3");
    assert!(gap.adds());
}

#[test]
fn a_report_that_continues_a_gap_stays_a_gap_when_its_concerns_change() {
    let open = ReviewFinding::reviewer_of(
        2,
        Shortcoming::Gap,
        Some(FindingSite::Section(0)),
        "Section 1 skips why the roux must cook first.",
    );
    let again = reported(Shortcoming::Flaw, Some(&open)).finding(5);
    assert_eq!(again.id().as_str(), "reviewer/gap/5");
    assert!(again.adds());
}

#[test]
fn a_report_that_continues_an_ordinary_finding_stays_ordinary_when_its_concerns_change() {
    let open = ReviewFinding::reviewer(
        2,
        Some(FindingSite::Section(1)),
        "Section 2 gives the wrong dose interval for the drug.",
    );
    let again = reported(Shortcoming::Gap, Some(&open)).finding(5);
    assert_eq!(again.id().as_str(), "reviewer/5");
    assert!(!again.adds());
}

#[test]
fn a_report_that_continues_a_finding_of_another_origin_takes_its_own_judgement() {
    let rule = ReviewFinding::rule(
        crate::review_findings::Rule::Schema,
        crate::review_findings::FindingKind::Structure,
        FindingSite::Section(0),
        "Missing title.",
    );
    assert!(reported(Shortcoming::Gap, Some(&rule)).finding(1).adds());
    assert!(!reported(Shortcoming::Flaw, Some(&rule)).finding(1).adds());
}
