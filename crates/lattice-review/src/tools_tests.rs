use super::*;

#[test]
fn every_tool_is_offered_once_and_only_two_of_them_write() {
    let definitions = definitions(true);
    let names: Vec<&str> = definitions.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, NAMES);
    let writers: Vec<&str> = NAMES
        .iter()
        .copied()
        .filter(|name| !only_reads(name))
        .collect();
    assert_eq!(writers, [PROPOSE_COMMENT, REPLY_TO_DISCUSSION]);
    assert!(!is_review_tool("read_file") && !only_reads("read_file"));
}

#[test]
fn a_review_with_no_repository_is_not_offered_the_tools_that_read_history() {
    let offered: Vec<String> = definitions(false)
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    assert_eq!(offered.len(), NAMES.len() - HISTORY.len());
    for name in HISTORY {
        assert!(!offered.iter().any(|offered| offered == name), "{name}");
    }
    assert!(offered.iter().any(|offered| offered == READ_VERSION));
}

#[test]
fn the_schemas_ask_for_what_a_call_cannot_do_without() {
    let required = |parameters: Parameters| -> Vec<String> {
        parameters.schema().as_json()["required"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    assert_eq!(required(diff_parameters()), ["path"]);
    assert_eq!(required(version_parameters()), ["path", "side"]);
    assert_eq!(required(commit_parameters()), ["commit"]);
    assert_eq!(required(propose_parameters()), ["kind", "body"]);
    assert_eq!(required(reply_parameters()), ["discussion", "body"]);
    assert!(required(files_parameters()).is_empty());
}

#[test]
fn a_step_says_what_was_read() {
    assert_eq!(
        activity_label(REVIEW_DIFF, &json!({"path": "src/a.rs"})),
        "Read the diff of src/a.rs"
    );
    assert_eq!(
        activity_label(
            BLAME_LINES,
            &json!({"path": "src/a.rs", "start_line": 10, "end_line": 24})
        ),
        "Blamed src/a.rs 10–24"
    );
    assert_eq!(
        activity_label(
            READ_VERSION,
            &json!({"path": "src/a.rs", "side": "base", "start_line": 3})
        ),
        "Read src/a.rs (base) 3"
    );
    assert_eq!(
        activity_label(
            SHOW_COMMIT,
            &json!({"commit": "abcdef0123", "path": "a.rs"})
        ),
        "Looked at a.rs in commit abcdef0"
    );
    assert_eq!(
        activity_label(PROPOSE_COMMENT, &json!({"at": "[r2:11-12]"})),
        "Drafted a comment at [r2:11-12]"
    );
    assert_eq!(
        activity_label(REVIEW_FILES, &json!({})),
        "Listed the changed files"
    );
    assert_eq!(
        activity_label(LIST_DISCUSSIONS, &json!({"path": "src/a.rs"})),
        "Listed the discussions in src/a.rs"
    );
}

#[test]
fn a_result_that_stops_carries_the_call_that_reads_on() {
    let arguments = json!({"path": "src/a.rs", "side": "head"});
    let reply = Reply::cut("rows", READ_VERSION, carry_offset(&arguments, 400));
    let resume = reply.read_on.unwrap();
    assert_eq!(resume.tool, READ_VERSION);
    assert_eq!(resume.arguments["offset"], 400);
    assert_eq!(resume.arguments["path"], "src/a.rs");
    assert_eq!(offset_of(&resume.arguments), 400);
    assert_eq!(offset_of(&arguments), 0);
}

#[test]
fn rows_stop_where_the_room_ends_but_one_row_is_always_shown() {
    let rows: Vec<String> = (1..=5).map(|n| format!("row {n}")).collect();
    assert_eq!(
        rows_within(&rows, 100),
        ("row 1\nrow 2\nrow 3\nrow 4\nrow 5\n".to_owned(), 5)
    );
    assert_eq!(rows_within(&rows, 14), ("row 1\nrow 2\n".to_owned(), 2));
    assert_eq!(rows_within(&rows, 1), ("row 1\n".to_owned(), 1));
}

#[test]
fn a_row_that_alone_is_more_than_the_room_is_cut_and_says_so() {
    let rows = vec!["x".repeat(5_000), "next".to_owned()];
    let (text, shown) = rows_within(&rows, 600);
    assert_eq!(shown, 1);
    assert!(text.len() <= 601, "{}", text.len());
    assert!(
        text.ends_with("[…the rest of this row is not shown]\n"),
        "{text}"
    );
}
