//! Reading what the model answered: tolerantly where a model is loose about
//! form, and never guessing where it is silent.

use super::*;

const ONE: &str = r#"{"path": "src/a.rs", "side": "head", "start_line": 12, "end_line": 14, "kind": "must_fix", "comment": "It overflows.", "suggestion": "let a = 1;"}"#;

fn only(reply: &str) -> Result<Finding, String> {
    let mut found = findings(reply).unwrap();
    assert_eq!(found.len(), 1, "{reply}");
    found.remove(0)
}

#[test]
fn a_json_list_is_read_into_its_comments() {
    let found = only(&format!("[{ONE}]")).unwrap();

    assert_eq!(
        found,
        Finding {
            path: Some("src/a.rs".to_owned()),
            side: Side::Head,
            first: 12,
            last: 14,
            kind: CommentKind::MustFix,
            body: "It overflows.".to_owned(),
            suggestion: Some("let a = 1;".to_owned()),
        }
    );
}

#[test]
fn a_list_in_a_code_fence_or_after_a_sentence_is_still_read() {
    let fenced = format!("```json\n[{ONE}]\n```");
    let chatty = format!("Here is what I found:\n[{ONE}]\nHope that helps.");

    assert_eq!(only(&fenced).unwrap().first, 12);
    assert_eq!(only(&chatty).unwrap().first, 12);
}

#[test]
fn an_object_that_holds_the_list_or_is_one_comment_is_read() {
    let wrapped = format!("{{\"comments\": [{ONE}]}}");

    assert_eq!(only(&wrapped).unwrap().first, 12);
    assert_eq!(only(ONE).unwrap().first, 12);
}

#[test]
fn brackets_in_the_prose_around_the_list_do_not_hide_it() {
    let two = r#"[{"start_line": 1, "comment": "a"}, {"start_line": 2, "comment": "b"}]"#;
    let named =
        format!("I read [src/a.rs] and [2] things stand out:\n```json\n{two}\n```\nThat is all.");

    let found = findings(&named).unwrap();

    assert_eq!(found.len(), 2);
    assert_eq!(found[1].clone().unwrap().first, 2);
    let quoted = format!("`[]` would mean nothing to say, but there is:\n[{ONE}]");
    assert_eq!(
        only(&quoted).unwrap().first,
        12,
        "a quoted `[]` does not hide the list"
    );
    let verdicts = verdicts(
        r#"Comment [1] is real, [2] is not: [{"n": 1, "keep": true}, {"n": 2, "keep": false}]"#,
        2,
    )
    .unwrap();
    assert_eq!(verdicts.len(), 2);
}

#[test]
fn an_empty_list_says_there_is_nothing_to_comment_on() {
    assert!(findings("[]").unwrap().is_empty());
    assert!(findings("```json\n[]\n```").unwrap().is_empty());
}

#[test]
fn an_answer_with_no_list_in_it_is_unreadable() {
    assert_eq!(findings("There is nothing wrong here."), Err(Unreadable));
    assert_eq!(findings("[this is not json"), Err(Unreadable));
    assert_eq!(findings(""), Err(Unreadable));
}

#[test]
fn a_field_may_go_by_another_name_and_a_number_may_be_text() {
    let found = only(
        r#"[{"file": "a.rs", "line": "7", "body": "Why?", "kind": "Must-Fix", "side": "BASE"}]"#,
    )
    .unwrap();

    assert_eq!(found.path.as_deref(), Some("a.rs"));
    assert_eq!((found.first, found.last), (7, 7));
    assert_eq!(found.kind, CommentKind::MustFix);
    assert_eq!(found.side, Side::Base);
    assert_eq!(found.suggestion, None);
}

#[test]
fn lines_may_be_given_as_a_range() {
    let found = only(r#"[{"lines": "3-5", "comment": "Look."}]"#).unwrap();

    assert_eq!((found.first, found.last), (3, 5));
    assert_eq!(found.path, None);
    assert_eq!(
        found.kind,
        CommentKind::Comment,
        "a comment with no kind is a comment"
    );
    assert_eq!(found.side, Side::Head, "and on the head with no side");
}

#[test]
fn a_comment_that_cannot_be_read_says_why_and_the_rest_are_still_read() {
    let found = findings(
        r#"[
            {"start_line": 1},
            {"comment": "Where?"},
            {"start_line": 2, "comment": "ok", "kind": "bug"},
            {"start_line": 3, "comment": "ok", "side": "middle"},
            "just a sentence",
            {"start_line": 4, "comment": "fine"}
        ]"#,
    )
    .unwrap();

    let reasons: Vec<String> = found
        .iter()
        .map(|item| item.clone().err().unwrap_or_default())
        .collect();
    assert_eq!(reasons[0], "it says nothing");
    assert_eq!(reasons[1], "it names no lines");
    assert!(
        reasons[2].contains("`bug` is not a kind of comment"),
        "{}",
        reasons[2]
    );
    assert!(
        reasons[3].contains("`middle` is not a side"),
        "{}",
        reasons[3]
    );
    assert_eq!(reasons[4], "it is not a comment");
    assert_eq!(reasons[5], "");
    assert_eq!(found[5].clone().unwrap().first, 4);
}

#[test]
fn an_empty_suggestion_is_no_suggestion() {
    let found = only(r#"[{"start_line": 1, "comment": "x", "suggestion": "  "}]"#).unwrap();

    assert_eq!(found.suggestion, None);
}

#[test]
fn verdicts_name_the_comment_they_are_about() {
    let found = verdicts(
        r#"```json
        [{"n": 1, "keep": true, "why": "real"}, {"n": 2, "keep": false}, {"n": "3", "keep": "yes"}, {"n": 9, "keep": true}, {"n": 0, "keep": true}, {"keep": true}]
        ```"#,
        3,
    )
    .unwrap();

    assert_eq!(
        found,
        [
            Verdict { n: 1, keep: true },
            Verdict { n: 2, keep: false },
            Verdict { n: 3, keep: true },
        ],
        "a verdict about a comment that was not asked about is dropped"
    );
}

#[test]
fn a_word_that_is_neither_yes_nor_no_decides_nothing() {
    let found = verdicts(
        r#"[{"n": 1, "keep": "no"}, {"n": 2, "keep": "maybe"}, {"n": 3, "keep": "Drop"}]"#,
        3,
    )
    .unwrap();

    assert_eq!(
        found,
        [Verdict { n: 1, keep: false }, Verdict { n: 3, keep: false }],
        "`maybe` is a draft nobody decided, which the pass counts as unchecked"
    );
}

#[test]
fn a_verdict_answer_with_no_list_is_unreadable() {
    assert_eq!(verdicts("Keep them all.", 2), Err(Unreadable));
}
