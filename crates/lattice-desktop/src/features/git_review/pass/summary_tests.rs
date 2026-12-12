//! What a pass says when it ends, and how the counts of its calls add up.

use super::*;

fn summary() -> PassSummary {
    PassSummary {
        reviewed: 12,
        calls: 9,
        drafted: 5,
        ..PassSummary::default()
    }
}

#[test]
fn a_clean_pass_says_what_it_read_and_wrote() {
    assert_eq!(
        message(&summary(), 0, None),
        "Read 12 files in 9 model calls. Wrote 5 drafts for you to accept or dismiss."
    );
}

#[test]
fn a_pass_that_wrote_nothing_says_so_in_the_singular_where_it_is_one() {
    let one = PassSummary {
        reviewed: 1,
        calls: 1,
        ..PassSummary::default()
    };

    assert_eq!(
        message(&one, 0, None),
        "Read 1 file in 1 model call. Wrote no drafts."
    );
}

#[test]
fn every_bound_a_pass_hit_is_said() {
    let hit = PassSummary {
        dropped: 2,
        unverified: 1,
        refused: 3,
        refusals: vec![
            "src/a.rs has 4 lines".to_owned(),
            "a comment did not say which file it is about".to_owned(),
        ],
        duplicates: 1,
        unreadable_files: 2,
        unanswered_files: 1,
        clipped: 1,
        ..summary()
    };

    let text = message(&hit, 4, Some(Stop::CallLimit));

    assert!(text.contains("The second look dropped 2 drafts."), "{text}");
    assert!(
        text.contains("1 draft could not be checked, so none of them was written."),
        "{text}"
    );
    assert!(text.contains("3 comments were refused (src/a.rs has 4 lines; a comment did not say which file it is about)."), "{text}");
    assert!(text.contains("1 draft already drafted."), "{text}");
    assert!(text.contains("2 files could not be read."), "{text}");
    assert!(
        text.contains("The model's answer for 1 file could not be read."),
        "{text}"
    );
    assert!(
        text.contains("1 change was too large for one call and was cut."),
        "{text}"
    );
    assert!(text.contains("4 files not read: binary, generated or submodule files, and any past the limit of 200 files for one pass."), "{text}");
    assert!(
        text.contains("Stopped early at the limit of 400 model calls for one pass."),
        "{text}"
    );
}

#[test]
fn a_pass_the_review_outran_says_which_round_it_is_at() {
    let text = message(&summary(), 0, Some(Stop::RoundReplaced(4)));

    assert!(
        text.ends_with(
            "Stopped early: the review moved on to round 4, which these drafts can't be placed on."
        ),
        "{text}"
    );
    assert!(message(&summary(), 0, Some(Stop::ReviewGone)).ends_with("the review was deleted."));
}

#[test]
fn counts_add_up_and_reasons_stay_few_and_distinct() {
    let mut total = summary();
    let mut one = PassSummary::default();
    one.refuse("a");
    one.refuse("b");
    one.refuse("a");
    let mut two = PassSummary::default();
    two.refuse("c");
    two.refuse("d");
    two.calls = 4;

    total.absorb(&one);
    total.absorb(&two);

    assert_eq!(total.refused, 5);
    assert_eq!(total.calls, 13);
    assert_eq!(
        total.refusals,
        ["a", "b", "c"],
        "the first three distinct reasons"
    );
}

#[test]
fn a_summary_survives_being_saved_with_a_checkpoint() {
    let saved = serde_json::to_value(summary()).unwrap();

    assert_eq!(saved["drafted"], 5);
    assert_eq!(
        serde_json::from_value::<PassSummary>(saved).unwrap(),
        summary()
    );
    // A checkpoint written before a count existed still reads.
    assert_eq!(
        serde_json::from_value::<PassSummary>(serde_json::json!({"reviewed": 2}))
            .unwrap()
            .reviewed,
        2
    );
}
