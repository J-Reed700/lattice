use lattice_core::application::ports::forge::TimelineItem;
use lattice_core::domain::git_review::forge::{ChangeRequestState, ReviewerVerdict};
use lattice_core::domain::git_review::forge_position::{LinePoint, PositionTarget};
use lattice_core::domain::git_review::Side;
use serde_json::{json, Value};

use super::*;

const MR_URL: &str = "https://gitlab.example.com/group/sub/project/-/merge_requests/12";
const HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const T1: &str = "2026-12-01T10:00:00.000Z";
const T2: &str = "2026-12-01T11:00:00.000Z";

fn user(name: &str) -> Value {
    json!({
        "id": 7,
        "username": name,
        "name": format!("{name} Person"),
        "avatar_url": format!("https://gitlab.example.com/uploads/{name}.png"),
        "web_url": format!("https://gitlab.example.com/{name}"),
    })
}

fn text_position(old_line: Value, new_line: Value) -> Value {
    json!({
        "base_sha": "a".repeat(40),
        "start_sha": "b".repeat(40),
        "head_sha": HEAD,
        "old_path": "src/a.rs",
        "new_path": "src/a.rs",
        "position_type": "text",
        "old_line": old_line,
        "new_line": new_line,
    })
}

fn plain_note(id: u64, body: &str) -> Value {
    json!({
        "id": id,
        "type": null,
        "body": body,
        "author": user("alice"),
        "created_at": T1,
        "updated_at": T2,
        "system": false,
        "position": null,
        "resolvable": false,
        "resolved": false,
    })
}

fn code_note(id: u64, body: &str, position: Value, resolved: bool) -> Value {
    json!({
        "id": id,
        "type": "DiffNote",
        "body": body,
        "author": user("alice"),
        "created_at": T1,
        "updated_at": T2,
        "system": false,
        "position": position,
        "resolvable": true,
        "resolved": resolved,
    })
}

fn system_note(id: u64, body: &str) -> Value {
    json!({
        "id": id,
        "type": null,
        "body": body,
        "author": user("dave"),
        "created_at": T2,
        "updated_at": T2,
        "system": true,
        "position": null,
        "resolvable": false,
        "resolved": false,
    })
}

fn discussion(id: &str, individual: bool, notes: Vec<Value>) -> Discussion {
    serde_json::from_value(json!({ "id": id, "individual_note": individual, "notes": notes }))
        .unwrap()
}

fn thread(discussion: &Discussion) -> ForgeThread {
    thread_from(discussion, MR_URL).unwrap()
}

fn added(line: u32) -> LinePoint {
    LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    }
}

fn removed(line: u32) -> LinePoint {
    LinePoint {
        side: Side::Base,
        old_line: Some(line),
        new_line: None,
    }
}

fn context(old: u32, new: u32) -> LinePoint {
    LinePoint {
        side: Side::Head,
        old_line: Some(old),
        new_line: Some(new),
    }
}

// --- Code threads --------------------------------------------------------------

#[test]
fn a_discussion_whose_first_note_is_on_code_is_a_thread_with_its_people_and_times() {
    let found = thread(&discussion(
        "d1",
        false,
        vec![
            code_note(10, "Why this?", text_position(Value::Null, json!(5)), false),
            code_note(11, "Because.", text_position(Value::Null, json!(5)), false),
        ],
    ));
    assert_eq!(found.id.as_str(), "d1");
    assert_eq!(
        found.url.as_deref(),
        Some(format!("{MR_URL}#note_10").as_str())
    );
    assert_eq!(found.commit.as_ref().map(CommitId::as_str), Some(HEAD));
    assert!(!found.outdated, "GitLab states no outdated flag");
    assert_eq!(found.comments.len(), 2);
    let first = &found.comments[0];
    assert_eq!(first.id, "10");
    assert_eq!(first.body, "Why this?");
    assert_eq!(first.author.login, "alice");
    assert_eq!(first.author.name.as_deref(), Some("alice Person"));
    assert_eq!(first.created_at, millis(Some(T1)));
    assert_eq!(first.updated_at, millis(Some(T2)));
    assert_eq!(
        first.url.as_deref(),
        Some(format!("{MR_URL}#note_10").as_str())
    );
    assert_eq!(found.comments[1].id, "11");
}

#[test]
fn a_thread_is_resolved_only_when_every_resolvable_note_is() {
    let position = || text_position(Value::Null, json!(5));
    let resolved = thread(&discussion(
        "d",
        false,
        vec![
            code_note(1, "a", position(), true),
            code_note(2, "b", position(), true),
        ],
    ));
    assert!(resolved.resolved);

    let open = thread(&discussion(
        "d",
        false,
        vec![
            code_note(1, "a", position(), true),
            code_note(2, "b", position(), false),
        ],
    ));
    assert!(!open.resolved);

    let untouched = thread(&discussion(
        "d",
        false,
        vec![code_note(1, "a", position(), false)],
    ));
    assert!(!untouched.resolved);
}

#[test]
fn a_thread_nobody_can_resolve_is_not_resolved() {
    let mut note = code_note(1, "a", text_position(Value::Null, json!(5)), true);
    note["resolvable"] = json!(false);
    assert!(!thread(&discussion("d", false, vec![note])).resolved);
}

#[test]
fn an_added_line_is_on_the_head_with_only_its_new_number() {
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(
            1,
            "a",
            text_position(Value::Null, json!(5)),
            false,
        )],
    ));
    assert_eq!(
        found.position.target,
        PositionTarget::Lines {
            start: added(5),
            end: added(5)
        }
    );
    assert_eq!(found.position.path.as_str(), "src/a.rs");
    assert_eq!(found.position.old_path, None);
}

#[test]
fn a_line_with_only_an_old_number_is_a_removed_line_on_the_base_side() {
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(
            1,
            "a",
            text_position(json!(9), Value::Null),
            false,
        )],
    ));
    assert_eq!(
        found.position.target,
        PositionTarget::Lines {
            start: removed(9),
            end: removed(9)
        }
    );
}

#[test]
fn an_unchanged_line_keeps_both_numbers_and_is_on_the_head() {
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(1, "a", text_position(json!(6), json!(8)), false)],
    ));
    assert_eq!(
        found.position.target,
        PositionTarget::Lines {
            start: context(6, 8),
            end: context(6, 8)
        }
    );
}

#[test]
fn a_line_range_is_the_threads_start_and_end_as_sent() {
    let mut position = text_position(Value::Null, json!(12));
    position["line_range"] = json!({
        "start": { "line_code": "x_0_10", "type": "new", "old_line": null, "new_line": 10 },
        "end": { "line_code": "x_0_12", "type": "new", "old_line": null, "new_line": 12 },
    });
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(1, "a", position, false)],
    ));
    assert_eq!(
        found.position.target,
        PositionTarget::Lines {
            start: added(10),
            end: added(12)
        }
    );
}

#[test]
fn a_range_may_start_on_an_unchanged_line_and_end_on_a_removed_one() {
    let mut position = text_position(json!(8), Value::Null);
    position["line_range"] = json!({
        "start": { "line_code": "x_6_6", "type": null, "old_line": 6, "new_line": 6 },
        "end": { "line_code": "x_8_0", "type": "old", "old_line": 8, "new_line": null },
    });
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(1, "a", position, false)],
    ));
    assert_eq!(
        found.position.target,
        PositionTarget::Lines {
            start: context(6, 6),
            end: removed(8)
        }
    );
}

#[test]
fn a_range_missing_an_end_falls_back_to_the_single_line() {
    let mut position = text_position(Value::Null, json!(12));
    position["line_range"] = json!({ "start": null, "end": { "old_line": null, "new_line": 12 } });
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(1, "a", position, false)],
    ));
    assert_eq!(
        found.position.target,
        PositionTarget::Lines {
            start: added(12),
            end: added(12)
        }
    );
}

#[test]
fn a_file_level_thread_is_on_the_file_as_a_whole() {
    for kind in ["file", "image"] {
        let mut position = text_position(Value::Null, Value::Null);
        position["position_type"] = json!(kind);
        let found = thread(&discussion(
            "d",
            false,
            vec![code_note(1, "a", position, false)],
        ));
        assert_eq!(found.position.target, PositionTarget::File, "{kind}");
        assert_eq!(found.position.path.as_str(), "src/a.rs");
    }
}

#[test]
fn a_text_position_with_no_line_at_all_is_the_file_as_a_whole() {
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(
            1,
            "a",
            text_position(Value::Null, Value::Null),
            false,
        )],
    ));
    assert_eq!(found.position.target, PositionTarget::File);
}

#[test]
fn the_old_path_is_kept_only_when_the_file_was_renamed() {
    let mut position = text_position(Value::Null, json!(5));
    position["old_path"] = json!("src/old.rs");
    position["new_path"] = json!("lib/new.rs");
    let renamed = thread(&discussion(
        "d",
        false,
        vec![code_note(1, "a", position, false)],
    ));
    assert_eq!(renamed.position.path.as_str(), "lib/new.rs");
    assert_eq!(
        renamed.position.old_path.as_ref().map(RepoPath::as_str),
        Some("src/old.rs")
    );

    let same = thread(&discussion(
        "d",
        false,
        vec![code_note(
            1,
            "a",
            text_position(Value::Null, json!(5)),
            false,
        )],
    ));
    assert_eq!(same.position.old_path, None);
}

#[test]
fn a_position_names_the_commit_it_was_made_on() {
    let mut position = text_position(Value::Null, json!(5));
    position["head_sha"] = json!("d".repeat(40));
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(1, "a", position, false)],
    ));
    assert_eq!(
        found.commit.as_ref().map(CommitId::as_str),
        Some("d".repeat(40).as_str())
    );

    let mut none = text_position(Value::Null, json!(5));
    none["head_sha"] = Value::Null;
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(1, "a", none, false)],
    ));
    assert_eq!(found.commit, None);
}

#[test]
fn a_suggestion_is_taken_out_of_the_body_in_either_fence() {
    for fence in ["suggestion", "suggestion:-0+0", "suggestion:-2+0"] {
        let body = format!("Prefer this.\n\n```{fence}\nlet a = 2;\n```");
        let found = thread(&discussion(
            "d",
            false,
            vec![code_note(
                1,
                &body,
                text_position(Value::Null, json!(5)),
                false,
            )],
        ));
        assert_eq!(found.comments[0].body, "Prefer this.", "{fence}");
        assert_eq!(
            found.comments[0].suggestion.as_deref(),
            Some("let a = 2;\n"),
            "{fence}"
        );
    }
}

#[test]
fn a_suggestion_reaching_above_the_comment_names_the_lines_it_replaces() {
    // A comment on line 5 with `-2+1` replaces lines 3 to 6 of the new
    // version, though the thread sits on line 5 alone.
    let suggest = |fence: &str, new_line: Value| {
        let body = format!("Try.\n\n```{fence}\nx\n```");
        let found = thread(&discussion(
            "d",
            false,
            vec![code_note(
                1,
                &body,
                text_position(Value::Null, new_line),
                false,
            )],
        ));
        found.comments.into_iter().next().unwrap().suggestion_span
    };
    assert_eq!(
        suggest("suggestion:-2+1", json!(5)),
        Some(LineSpan::lines(3, 6).unwrap())
    );
    assert_eq!(
        suggest("suggestion:-2+0", json!(5)),
        Some(LineSpan::lines(3, 5).unwrap())
    );
    // The plain fence is the commented line, which the position already says.
    assert_eq!(suggest("suggestion", json!(5)), None);
    assert_eq!(suggest("suggestion:-0+0", json!(5)), None);
    // A fence that reaches above line 1 names lines that don't exist.
    assert_eq!(suggest("suggestion:-5+0", json!(3)), None);
}

#[test]
fn a_suggestion_on_a_multi_line_comment_counts_from_its_last_line() {
    let mut position = text_position(Value::Null, json!(8));
    position["line_range"] = json!({
        "start": { "type": "new", "old_line": null, "new_line": 6 },
        "end": { "type": "new", "old_line": null, "new_line": 8 },
    });
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(
            1,
            "Try.\n\n```suggestion:-3+0\nx\n```",
            position,
            false,
        )],
    ));
    // The comment is on 6..=8; the suggestion replaces 5..=8, so it reaches
    // one line above the thread.
    assert_eq!(
        found.comments[0].suggestion_span,
        Some(LineSpan::lines(5, 8).unwrap())
    );
}

#[test]
fn a_suggestion_on_a_removed_line_has_no_lines_to_replace() {
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(
            1,
            "Try.\n\n```suggestion:-1+0\nx\n```",
            text_position(json!(4), Value::Null),
            false,
        )],
    ));
    assert_eq!(found.comments[0].suggestion_span, None);
}

#[test]
fn a_comment_without_a_suggestion_keeps_its_text_whole() {
    let found = thread(&discussion(
        "d",
        false,
        vec![code_note(
            1,
            "Just words.\n\n```rust\nfn x() {}\n```",
            text_position(Value::Null, json!(5)),
            false,
        )],
    ));
    assert_eq!(
        found.comments[0].body,
        "Just words.\n\n```rust\nfn x() {}\n```"
    );
    assert_eq!(found.comments[0].suggestion, None);
}

#[test]
fn a_note_standing_alone_is_not_a_thread_even_with_a_position() {
    let alone = discussion(
        "d",
        true,
        vec![code_note(
            1,
            "a",
            text_position(Value::Null, json!(5)),
            false,
        )],
    );
    assert!(thread_from(&alone, MR_URL).is_none());
}

#[test]
fn a_conversation_with_no_position_is_not_a_code_thread() {
    let talk = discussion(
        "d",
        false,
        vec![plain_note(1, "Thoughts?"), plain_note(2, "Fine.")],
    );
    assert!(thread_from(&talk, MR_URL).is_none());
}

#[test]
fn a_system_note_is_never_a_thread_and_never_a_remark_in_one() {
    let mut system = system_note(1, "changed this line");
    system["position"] = text_position(Value::Null, json!(5));
    assert!(thread_from(&discussion("d", false, vec![system]), MR_URL).is_none());

    let found = thread(&discussion(
        "d",
        false,
        vec![
            code_note(1, "a", text_position(Value::Null, json!(5)), false),
            system_note(2, "resolved all threads"),
            code_note(3, "b", text_position(Value::Null, json!(5)), false),
        ],
    ));
    assert_eq!(
        found
            .comments
            .iter()
            .map(|comment| comment.id.as_str())
            .collect::<Vec<_>>(),
        ["1", "3"]
    );
}

#[test]
fn a_thread_whose_path_cant_be_used_is_left_out_not_failed() {
    for path in ["../escape", "/absolute", "a//b"] {
        let mut position = text_position(Value::Null, json!(5));
        position["new_path"] = json!(path);
        position["old_path"] = json!(path);
        let found = discussion("d", false, vec![code_note(1, "a", position, false)]);
        assert!(thread_from(&found, MR_URL).is_none(), "{path}");
    }
    let mut empty = text_position(Value::Null, json!(5));
    empty["new_path"] = Value::Null;
    empty["old_path"] = Value::Null;
    assert!(thread_from(
        &discussion("d", false, vec![code_note(1, "a", empty, false)]),
        MR_URL
    )
    .is_none());
}

#[test]
fn threads_are_picked_out_of_a_whole_conversation_in_order() {
    let discussions = vec![
        discussion("talk", false, vec![plain_note(1, "Overall...")]),
        discussion(
            "one",
            false,
            vec![code_note(
                2,
                "a",
                text_position(Value::Null, json!(5)),
                false,
            )],
        ),
        discussion("alone", true, vec![plain_note(3, "Merged soon?")]),
        discussion(
            "two",
            false,
            vec![code_note(
                4,
                "b",
                text_position(json!(3), Value::Null),
                true,
            )],
        ),
    ];
    let found = threads_of(&discussions, MR_URL);
    assert_eq!(
        found
            .iter()
            .map(|thread| thread.id.as_str())
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
}

// --- Resolved state of a note list ---------------------------------------------

#[test]
fn resolved_state_reads_the_notes_a_reply_to_resolving_answers_with() {
    let notes = |states: &[(bool, bool)]| -> Vec<Note> {
        states
            .iter()
            .map(|(resolvable, resolved)| {
                let mut note = plain_note(1, "x");
                note["resolvable"] = json!(resolvable);
                note["resolved"] = json!(resolved);
                serde_json::from_value(note).unwrap()
            })
            .collect()
    };
    assert!(is_resolved(&notes(&[(true, true)])));
    assert!(is_resolved(&notes(&[(true, true), (false, false)])));
    assert!(!is_resolved(&notes(&[(true, true), (true, false)])));
    assert!(!is_resolved(&notes(&[(false, false)])));
    assert!(!is_resolved(&notes(&[])));
}

// --- System notes ----------------------------------------------------------------

#[test]
fn system_notes_are_classified_by_what_gitlab_wrote() {
    let state = |state| Some(SystemEvent::State(state));
    let table = [
        ("approved this merge request", Some(SystemEvent::Approved)),
        ("closed", state(ChangeRequestState::Closed)),
        ("reopened", state(ChangeRequestState::Open)),
        ("merged", state(ChangeRequestState::Merged)),
        (
            "marked this merge request as **draft**",
            state(ChangeRequestState::Draft),
        ),
        ("marked as draft", state(ChangeRequestState::Draft)),
        (
            "marked this merge request as **ready**",
            state(ChangeRequestState::Open),
        ),
        ("marked as ready", state(ChangeRequestState::Open)),
    ];
    for (body, expected) in table {
        assert_eq!(system_event(body), expected, "{body}");
    }
}

#[test]
fn every_other_system_note_is_not_an_event() {
    for body in [
        "added 2 commits\n\n* abc - Fix\n* def - More",
        "added ~bug label",
        "changed title from **Add strip** to **Add column strip**",
        "changed title from **Save as draft button** to **Save as ready button**",
        "unapproved this merge request",
        "requested review from @bob",
        "assigned to @alice",
        "enabled an automatic merge when the pipeline succeeds",
        "changed the description",
        "",
    ] {
        assert_eq!(system_event(body), None, "{body}");
    }
}

#[test]
fn the_wording_may_differ_in_case_and_trailing_space() {
    assert_eq!(
        system_event("  Approved this merge request \n"),
        Some(SystemEvent::Approved)
    );
    assert_eq!(
        system_event("Closed"),
        Some(SystemEvent::State(ChangeRequestState::Closed))
    );
}

// --- The conversation ------------------------------------------------------------

fn conversation() -> Vec<Discussion> {
    vec![
        discussion("talk", false, vec![plain_note(1, "Overall, nice.")]),
        discussion(
            "code",
            false,
            vec![
                code_note(2, "On a line.", text_position(Value::Null, json!(5)), false),
                // GitLab may leave the position off a reply.
                plain_note(3, "A reply."),
            ],
        ),
        discussion(
            "approval",
            true,
            vec![system_note(4, "approved this merge request")],
        ),
        discussion("closed", true, vec![system_note(5, "closed")]),
        discussion("noise", true, vec![system_note(6, "added ~bug label")]),
        discussion("alone", true, vec![plain_note(7, "Any news?")]),
    ]
}

#[test]
fn comments_on_the_request_and_gitlabs_own_events_make_the_conversation() {
    let items = timeline_of(&conversation(), MR_URL);
    assert_eq!(items.len(), 4, "{items:?}");
    let TimelineItem::Comment {
        id,
        author,
        body_md,
        at,
        url,
    } = &items[0]
    else {
        panic!("{:?}", items[0]);
    };
    assert_eq!(id, "1");
    assert_eq!(author.login, "alice");
    assert_eq!(body_md, "Overall, nice.");
    assert_eq!(*at, millis(Some(T1)));
    assert_eq!(url.as_deref(), Some(format!("{MR_URL}#note_1").as_str()));

    let TimelineItem::Review {
        author,
        verdict,
        body_md,
        at,
    } = &items[1]
    else {
        panic!("{:?}", items[1]);
    };
    assert_eq!(author.login, "dave");
    assert_eq!(*verdict, ReviewerVerdict::Approved);
    assert_eq!(body_md, "");
    assert_eq!(*at, millis(Some(T2)));

    let TimelineItem::State { state, by, at } = &items[2] else {
        panic!("{:?}", items[2]);
    };
    assert_eq!(*state, ChangeRequestState::Closed);
    assert_eq!(by.as_ref().map(|user| user.login.as_str()), Some("dave"));
    assert_eq!(*at, millis(Some(T2)));

    let TimelineItem::Comment { id, .. } = &items[3] else {
        panic!("{:?}", items[3]);
    };
    assert_eq!(id, "7");
}

#[test]
fn the_notes_of_a_code_thread_are_the_threads_not_the_conversations() {
    let items = timeline_of(&conversation(), MR_URL);
    let ids: Vec<&str> = items
        .iter()
        .filter_map(|item| match item {
            TimelineItem::Comment { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["1", "7"], "neither the line comment nor its reply");
}

#[test]
fn a_note_standing_alone_on_code_is_in_neither_view() {
    let alone = vec![discussion(
        "d",
        true,
        vec![code_note(
            1,
            "a",
            text_position(Value::Null, json!(5)),
            false,
        )],
    )];
    assert!(threads_of(&alone, MR_URL).is_empty());
    assert!(timeline_of(&alone, MR_URL).is_empty());
}

#[test]
fn a_note_without_an_author_is_the_ghosts() {
    let mut note = plain_note(1, "From a deleted account.");
    note["author"] = Value::Null;
    let items = timeline_of(&[discussion("d", false, vec![note])], MR_URL);
    let TimelineItem::Comment { author, .. } = &items[0] else {
        panic!("{:?}", items[0]);
    };
    assert_eq!(author.login, "ghost");
}

#[test]
fn a_note_links_to_itself_on_the_merge_requests_page() {
    assert_eq!(note_url(MR_URL, 42), format!("{MR_URL}#note_42"));
}

#[test]
fn a_code_comment_lattice_sent_is_read_back_without_its_marker() {
    let body = "Prefer this.\n\n```suggestion:-0+0\nlet n = 2;\n```\n\n<!-- lattice-comment:c1 -->";
    let found = thread(&discussion(
        "d",
        false,
        vec![
            code_note(1, body, text_position(Value::Null, json!(5)), false),
            code_note(
                2,
                "Reply text.\n\n<!-- lattice-comment:c2 -->",
                text_position(Value::Null, json!(5)),
                false,
            ),
        ],
    ));
    assert_eq!(found.comments[0].body, "Prefer this.");
    assert_eq!(
        found.comments[0].suggestion.as_deref(),
        Some("let n = 2;\n")
    );
    assert_eq!(found.comments[1].body, "Reply text.");
}

#[test]
fn a_timeline_comment_lattice_sent_is_read_back_without_its_marker() {
    let summary = plain_note(1, "Overall: good.\n\n<!-- lattice-review:sub-1 -->");
    let reply = plain_note(2, "Thanks!\n\n<!-- lattice-comment:c3 -->");
    let items = timeline_of(&[discussion("d", false, vec![summary, reply])], MR_URL);
    assert_eq!(items.len(), 2);
    let TimelineItem::Comment { body_md: first, .. } = &items[0] else {
        panic!("{:?}", items[0]);
    };
    let TimelineItem::Comment {
        body_md: second, ..
    } = &items[1]
    else {
        panic!("{:?}", items[1]);
    };
    assert_eq!(first, "Overall: good.");
    assert_eq!(second, "Thanks!");
}

// --- What a read cut short says so ---------------------------------------------

mod cut_short {
    use lattice_core::domain::git_review::{ForgeHost, ProjectPath};
    use serde_json::{json, Value};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::*;
    use crate::test_support::gitlab_for;

    fn cr() -> ChangeRequestRef {
        ChangeRequestRef::new(
            ForgeHost::parse("gitlab.test").unwrap(),
            ProjectPath::parse("acme/widgets").unwrap(),
            12,
        )
        .unwrap()
    }

    /// Discussions that never end, each carrying a 17 MiB body so the client's
    /// 64 MiB paginated-body OOM guard (`PAGES_BODY_LIMIT`) bounds the read.
    async fn endless_discussions(server: &MockServer) {
        let big = "x".repeat(17 * 1024 * 1024);
        Mock::given(method("GET"))
            .and(path(
                "/api/v4/projects/acme%2Fwidgets/merge_requests/12/discussions",
            ))
            .respond_with(move |request: &Request| {
                let page: u32 = request
                    .url
                    .query_pairs()
                    .find(|(name, _)| name == "page")
                    .and_then(|(_, value)| value.parse().ok())
                    .unwrap_or(1);
                let note = plain_note(u64::from(page), &big);
                ResponseTemplate::new(200)
                    .insert_header("x-next-page", (page + 1).to_string().as_str())
                    .set_body_json(json!([
                        { "id": format!("d{page}"), "individual_note": true, "notes": [note] }
                    ]))
            })
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn a_merge_request_with_more_discussions_than_are_read_says_so() {
        let server = MockServer::start().await;
        endless_discussions(&server).await;
        let (forge, _dir) = gitlab_for(&server);
        let Fetched::Fresh(listing, _) =
            forge.read_threads(&cr(), &Validators::new()).await.unwrap()
        else {
            panic!("a first read is fresh");
        };
        assert!(listing.truncated, "the discussions hit the 64 MiB guard");
        assert_eq!(server.received_requests().await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn discussions_across_more_than_fifty_pages_are_all_read() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(
                "/api/v4/projects/acme%2Fwidgets/merge_requests/12/discussions",
            ))
            .respond_with(|request: &Request| {
                let page: u32 = request
                    .url
                    .query_pairs()
                    .find(|(name, _)| name == "page")
                    .and_then(|(_, value)| value.parse().ok())
                    .unwrap_or(1);
                let note = code_note(
                    u64::from(page),
                    "A remark",
                    text_position(Value::Null, json!(7)),
                    false,
                );
                let mut response = ResponseTemplate::new(200).set_body_json(json!([
                    { "id": format!("d{page}"), "individual_note": false, "notes": [note] }
                ]));
                if page < 55 {
                    response =
                        response.insert_header("x-next-page", (page + 1).to_string().as_str());
                }
                response
            })
            .mount(&server)
            .await;
        let (forge, _dir) = gitlab_for(&server);
        let Fetched::Fresh(listing, _) =
            forge.read_threads(&cr(), &Validators::new()).await.unwrap()
        else {
            panic!("a first read is fresh");
        };
        assert!(!listing.truncated);
        assert_eq!(listing.items.len(), 55);
    }

    #[tokio::test]
    async fn a_conversation_cut_short_says_so() {
        let server = MockServer::start().await;
        endless_discussions(&server).await;
        Mock::given(method("GET"))
            .and(path(
                "/api/v4/projects/acme%2Fwidgets/merge_requests/12/commits",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        let (forge, _dir) = gitlab_for(&server);
        let timeline = forge.read_timeline(&cr()).await.unwrap();
        assert!(timeline.truncated);
    }

    #[tokio::test]
    async fn discussions_that_were_all_read_are_not_marked_cut() {
        let server = MockServer::start().await;
        let note: Value = plain_note(1, "A remark");
        Mock::given(method("GET"))
            .and(path(
                "/api/v4/projects/acme%2Fwidgets/merge_requests/12/discussions",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "id": "d1", "individual_note": true, "notes": [note] }
            ])))
            .mount(&server)
            .await;
        let (forge, _dir) = gitlab_for(&server);
        let Fetched::Fresh(listing, _) =
            forge.read_threads(&cr(), &Validators::new()).await.unwrap()
        else {
            panic!("a first read is fresh");
        };
        assert!(!listing.truncated);
    }

    #[tokio::test]
    async fn a_merge_request_with_more_than_three_pages_of_commits_reads_all_of_them() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(
                "/api/v4/projects/acme%2Fwidgets/merge_requests/12/commits",
            ))
            .respond_with(|request: &Request| {
                let page: u32 = request
                    .url
                    .query_pairs()
                    .find(|(name, _)| name == "page")
                    .and_then(|(_, value)| value.parse().ok())
                    .unwrap_or(1);
                let commits: Vec<Value> = (0..100u32)
                    .map(|n| {
                        let number = (page - 1) * 100 + n;
                        json!({
                            "id": format!("{number:040x}"),
                            "title": format!("commit {number}"),
                            "author_name": "Alice",
                            "author_email": "alice@example.test",
                            "authored_date": "2026-12-01T10:00:00.000Z",
                            "parent_ids": [],
                        })
                    })
                    .collect();
                let mut response = ResponseTemplate::new(200)
                    .insert_header("x-total", "500")
                    .set_body_json(commits);
                if page < 5 {
                    response =
                        response.insert_header("x-next-page", (page + 1).to_string().as_str());
                }
                response
            })
            .mount(&server)
            .await;
        let (forge, _dir) = gitlab_for(&server);
        let listing = forge.list_commits(&cr()).await.unwrap();
        assert!(!listing.truncated);
        assert_eq!(listing.items.len(), 500);
    }
}
