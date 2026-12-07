use super::*;
use crate::application::services::model_contract::test_support::samples::{Slot, Tool};

fn tools(keys: &[&str]) -> Vec<Tool> {
    keys.iter()
        .map(|key| Tool {
            key: (*key).to_owned(),
            name: Told(format!("Tool {key}")),
            slots: Vec::new(),
        })
        .collect()
}

fn slots(keys: &[&str]) -> Vec<Slot> {
    keys.iter()
        .map(|key| Slot {
            key: (*key).to_owned(),
            label: Told(format!("Slot {key}")),
        })
        .collect()
}

#[test]
fn a_name_the_request_showed_is_found_in_the_text_that_writes_it() {
    let mut scope = Scope::for_question();
    let mut showing = scope.request();
    showing.show(&tools(&["a", "b", "c"])).unwrap();

    assert_eq!(
        showing.named_in("According to [t1], the gate opens."),
        Some("[t1]".to_owned())
    );
    assert_eq!(
        showing.named_in("Both [t1, t3] agree."),
        Some("[t1, t3]".to_owned())
    );
    assert_eq!(
        showing.named_in("Over [t1-t3] the tide turns."),
        Some("[t1-t3]".to_owned())
    );
    assert_eq!(
        showing.named_in("Over [t1\u{2013}t2] and [t2\u{2014}t3] the tide turns."),
        Some("[t1\u{2013}t2]".to_owned())
    );
    assert_eq!(
        showing.named_in("Over [t1; t2] the tide turns."),
        Some("[t1; t2]".to_owned())
    );
}

#[test]
fn text_that_only_looks_like_a_name_is_not_one() {
    let mut scope = Scope::for_question();
    let mut showing = scope.request();
    showing.show(&tools(&["a", "b"])).unwrap();

    // Statistics, heart sounds, a fiscal quarter, cooking, history and indexing.
    for text in [
        "The interquartile range spans [Q1, Q3] of the sample.",
        "Listen for the first and second heart sounds [S1, S2] at the apex.",
        "Revenue for [Q1 2024] fell.",
        "Fold in the egg whites in [t1 batch] only after the roux cools.",
        "The Battle of Hastings [1066] ended Saxon rule.",
        "Index the array with [0] or [query].",
        "A mixed bracket [t1, 2024] is not a group of names.",
        "An empty bracket [] and a lone dash [-] are not names.",
        "An unclosed bracket [t1 is not a group.",
    ] {
        assert_eq!(showing.named_in(text), None, "{text}");
    }
}

#[test]
fn a_name_the_request_did_not_show_is_not_one() {
    let mut scope = Scope::for_question();
    let mut showing = scope.request();
    showing.show(&tools(&["a", "b"])).unwrap();

    assert_eq!(showing.named_in("Not shown: [t3] or [c1] or [t99]."), None);
    assert_eq!(
        showing.named_in("A group with one unshown, [t1, t3]."),
        None
    );
}

#[test]
fn a_request_that_shows_nothing_has_no_name_to_repeat() {
    let mut scope = Scope::for_question();
    let showing = scope.request();

    assert_eq!(showing.named_in("See [t1] and [o1]."), None);
}

#[test]
fn a_name_in_code_is_not_repeated() {
    let mut scope = Scope::for_question();
    let mut showing = scope.request();
    showing.show(&tools(&["a", "b"])).unwrap();

    for text in [
        "Read it with `arr[t1]` before the loop.",
        "Read it with ``state[t2]`` before the loop.",
        "```python\nvalue = arr[t1]\nother = grid[t2]\n```\nThen continue.",
        "~~~\nx = [t1, t2]\n~~~",
    ] {
        assert_eq!(showing.named_in(text), None, "{text}");
    }
    assert_eq!(
        showing.named_in("`arr[t1]` is fine but [t1] outside it is not."),
        Some("[t1]".to_owned())
    );
    assert_eq!(
        showing.named_in("```\ncode [t1]\n```\nafter the fence [t2] repeats"),
        Some("[t2]".to_owned())
    );
}

/// A backtick typed for an apostrophe opens no code span that runs on to the
/// next line, so it hides no name written between two of them.
#[test]
fn a_stray_backtick_hides_no_name_on_a_later_line() {
    let mut scope = Scope::for_question();
    let mut showing = scope.request();
    showing.show(&tools(&["a", "b"])).unwrap();

    for text in [
        "The baker`s loaf rose.\n\nProof the dough as [t1] says.\n\nThe cook`s timer rang.",
        "- The baker`s loaf rose.\n- Proof the dough as [t1] says.\n- The cook`s timer rang.",
    ] {
        assert_eq!(showing.named_in(text), Some("[t1]".to_owned()), "{text}");
    }
    assert_eq!(
        showing.named_in("The baker`s loaf rose.\n\nKeep `tray[t1]` warm."),
        None
    );
}

#[test]
fn names_that_start_later_in_a_scope_are_the_names_the_request_showed() {
    let mut scope = Scope::for_question();
    scope.request().show(&tools(&["a", "b"])).unwrap();
    let mut showing = scope.request();
    let later = tools(&["c", "d"]);
    let shown = showing.show(&later).unwrap();
    let written: Vec<String> = shown.iter().map(|(handle, _)| handle.written()).collect();
    assert_eq!(written, ["t3", "t4"]);

    assert_eq!(
        showing.named_in("The kiln [t3] and the quay [t4]."),
        Some("[t3]".to_owned())
    );
    assert_eq!(
        showing.named_in("Both [t3, t4] agree."),
        Some("[t3, t4]".to_owned())
    );
    // [t1] was shown to an earlier request of the scope, not to this one.
    assert_eq!(showing.named_in("Earlier, [t1] and [t2]."), None);
}

#[test]
fn a_name_shown_within_an_item_is_a_name_the_request_showed() {
    let mut scope = Scope::for_question();
    let mut showing = scope.request();
    let shelf = tools(&["a"]);
    let shown = showing.show(&shelf).unwrap();
    let first = shown.handles()[0].clone();
    showing.under(&first, &slots(&["x", "y"])).unwrap();

    assert_eq!(
        showing.named_in("Take the second, [o2]."),
        Some("[o2]".to_owned())
    );
    assert_eq!(showing.named_in("Take the third, [o3]."), None);
}
