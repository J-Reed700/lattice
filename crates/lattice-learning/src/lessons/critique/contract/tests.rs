//! What a critique's contract says of what the model wrote.

use super::*;

#[test]
fn everything_a_learner_reads_of_a_critique_is_declared_as_prose() {
    let said = CritiqueSays {
        verdict: LessonCritiqueVerdict::Partial,
        summary: "You named the cause.".into(),
        strengths: vec![Note("Named the Moon's pull".into())],
        gaps: vec![
            Note("Say why the bulge follows".into()),
            Note("Name the sun".into()),
        ],
        follow_up_question: "What does the sun add?".into(),
    };

    assert_eq!(
        LessonResponseCritique::prose(&said),
        [
            "You named the cause.",
            "Named the Moon's pull",
            "Say why the bulge follows",
            "Name the sun",
            "What does the sun add?",
        ]
    );
}

#[test]
fn a_solid_answer_is_shown_no_follow_up_question() {
    let said = |verdict| CritiqueSays {
        verdict,
        summary: "You explained why the kiln cools slowly.".into(),
        strengths: vec![Note("Named the crazing risk".into())],
        gaps: Vec::new(),
        follow_up_question: "What would a fast cool do to the glaze?".into(),
    };

    assert_eq!(
        said(LessonCritiqueVerdict::Solid)
            .critique()
            .follow_up_question,
        None
    );
    assert_eq!(
        said(LessonCritiqueVerdict::Partial)
            .critique()
            .follow_up_question
            .as_deref(),
        Some("What would a fast cool do to the glaze?")
    );
}

/// The exercise `input` shows the judge.
fn exercise_shown(input: &CritiqueInput) -> Value {
    use lattice_core::application::services::model_contract::shown::Scope;
    let mut scope = Scope::for_question();
    let says = LessonResponseCritique::says(input, &mut scope.request()).unwrap();
    serde_json::from_str::<Value>(&says.task).unwrap()["exercise"].clone()
}

#[test]
fn a_recall_cut_to_the_window_tells_the_judge_how_many_sections_it_does_not_see() {
    let section = |title: &str| {
        Told(json!({"kind": "explanation", "title": title, "body": "The kiln cools slowly."}))
    };
    let sections = vec![section("Loading"), section("Firing"), section("Cooling")];
    let input = CritiqueInput {
        lesson: Told(json!({"title": "Firing a kiln", "objective": "Explain a glaze firing"})),
        exercise: Exercise::FromMemory {
            key_takeaways: None,
            explaining_sections: sections.len(),
            key_sections: Packed::new(sections, |_| 10),
        },
        learner_response: Told("The kiln is loaded, fired, held and cooled slowly.".into()),
    };

    let whole = exercise_shown(&input);
    assert_eq!(whole["keySections"].as_array().map(Vec::len), Some(3));
    assert!(whole.get("keySectionsNote").is_none(), "{whole}");

    let cut = exercise_shown(&LessonResponseCritique::within(&input, 15).unwrap());
    assert_eq!(cut["keySections"].as_array().map(Vec::len), Some(1));
    let note = cut["keySectionsNote"].as_str().unwrap_or_default();
    assert!(
        note.contains('1') && note.contains('3'),
        "the judge is not told what the window left out: {cut}"
    );
}
