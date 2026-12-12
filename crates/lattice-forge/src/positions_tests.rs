use lattice_core::application::ports::forge::CrRevisions;
use lattice_core::domain::git_review::forge_position::{DiffPosition, LinePoint, PositionTarget};
use lattice_core::domain::git_review::{CommitId, LineSpan, RepoPath, Side};
use proptest::prelude::*;
use serde_json::json;

use super::*;

fn path(value: &str) -> RepoPath {
    RepoPath::parse(value).unwrap()
}

fn commit(digit: char) -> CommitId {
    CommitId::parse(&digit.to_string().repeat(40)).unwrap()
}

fn refs() -> CrRevisions {
    CrRevisions {
        base: commit('a'),
        start: commit('b'),
        head: commit('c'),
    }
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

fn unchanged(old: u32, new: u32, side: Side) -> LinePoint {
    LinePoint {
        side,
        old_line: Some(old),
        new_line: Some(new),
    }
}

fn lines(path_text: &str, start: LinePoint, end: LinePoint) -> DiffPosition {
    DiffPosition {
        path: path(path_text),
        old_path: None,
        target: PositionTarget::Lines { start, end },
    }
}

fn on_github(position: &DiffPosition) -> serde_json::Value {
    serde_json::to_value(github_location(position).unwrap()).unwrap()
}

fn on_gitlab(position: &DiffPosition) -> serde_json::Value {
    gitlab_position(position, &refs()).unwrap()
}

// --- GitHub ------------------------------------------------------------

#[test]
fn github_takes_an_added_line_as_its_new_number_on_the_right() {
    let position = lines("src/a.rs", added(5), added(5));
    assert_eq!(
        on_github(&position),
        json!({ "path": "src/a.rs", "line": 5, "side": "RIGHT" })
    );
}

#[test]
fn github_takes_a_removed_line_as_its_old_number_on_the_left() {
    let position = lines("src/a.rs", removed(9), removed(9));
    assert_eq!(
        on_github(&position),
        json!({ "path": "src/a.rs", "line": 9, "side": "LEFT" })
    );
}

#[test]
fn github_takes_an_unchanged_line_as_its_head_number_on_the_right() {
    // Whichever side it was anchored on.
    for side in [Side::Head, Side::Base] {
        let point = unchanged(6, 8, side);
        assert_eq!(
            on_github(&lines("src/a.rs", point, point)),
            json!({ "path": "src/a.rs", "line": 8, "side": "RIGHT" })
        );
    }
}

#[test]
fn github_names_the_first_line_of_a_range_apart() {
    assert_eq!(
        on_github(&lines("src/a.rs", added(5), added(7))),
        json!({
            "path": "src/a.rs",
            "line": 7, "side": "RIGHT",
            "start_line": 5, "start_side": "RIGHT",
        })
    );
    // A range can start on a removed line and end on an added one.
    assert_eq!(
        on_github(&lines("src/a.rs", removed(4), added(6))),
        json!({
            "path": "src/a.rs",
            "line": 6, "side": "RIGHT",
            "start_line": 4, "start_side": "LEFT",
        })
    );
}

#[test]
fn github_takes_a_whole_file_as_a_file_comment() {
    let position = DiffPosition::file(path("src/a.rs"), None);
    assert_eq!(
        on_github(&position),
        json!({ "path": "src/a.rs", "subject_type": "file" })
    );
}

#[test]
fn a_line_with_no_number_is_refused_not_guessed() {
    let nothing = LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: None,
    };
    let position = lines("src/a.rs", nothing, nothing);
    assert!(github_location(&position).is_err());
    assert!(gitlab_position(&position, &refs()).is_err());
}

// --- GitLab ------------------------------------------------------------

#[test]
fn gitlab_names_the_three_commits_and_both_paths() {
    let position = lines("src/a.rs", added(5), added(5));
    assert_eq!(
        on_gitlab(&position),
        json!({
            "base_sha": "a".repeat(40),
            "start_sha": "b".repeat(40),
            "head_sha": "c".repeat(40),
            "old_path": "src/a.rs",
            "new_path": "src/a.rs",
            "position_type": "text",
            "new_line": 5,
        })
    );
    let renamed = DiffPosition {
        old_path: Some(path("src/old.rs")),
        ..position
    };
    let renamed = on_gitlab(&renamed);
    assert_eq!(renamed["old_path"], "src/old.rs");
    assert_eq!(renamed["new_path"], "src/a.rs");
}

#[test]
fn gitlab_gives_an_unchanged_line_both_numbers_and_a_removed_one_its_old() {
    let point = unchanged(6, 8, Side::Head);
    let both = on_gitlab(&lines("src/a.rs", point, point));
    assert_eq!(
        (both["old_line"].as_u64(), both["new_line"].as_u64()),
        (Some(6), Some(8))
    );
    assert!(both.get("line_range").is_none(), "one line is no range");

    let gone = on_gitlab(&lines("src/a.rs", removed(9), removed(9)));
    assert_eq!(gone["old_line"], 9);
    assert!(gone.get("new_line").is_none());
}

#[test]
fn gitlab_describes_a_range_by_its_two_ends() {
    let position = lines("abc", unchanged(3, 5, Side::Head), added(7));
    let value = on_gitlab(&position);
    // The note sits on the last line.
    assert_eq!(value["new_line"], 7);
    assert!(value.get("old_line").is_none());
    let sha = "a9993e364706816aba3e25717850c26c9cd0d89d";
    assert_eq!(
        value["line_range"],
        json!({
            "start": { "line_code": format!("{sha}_3_5"), "type": "old", "old_line": 3, "new_line": 5 },
            "end": { "line_code": format!("{sha}_0_7"), "type": "new", "new_line": 7 },
        })
    );
}

#[test]
fn gitlab_takes_a_whole_file_as_a_file_comment() {
    let value = on_gitlab(&DiffPosition::file(path("src/a.rs"), None));
    assert_eq!(value["position_type"], "file");
    assert_eq!(value["new_path"], "src/a.rs");
    assert!(value.get("new_line").is_none() && value.get("old_line").is_none());
    assert!(value.get("line_range").is_none());
}

#[test]
fn a_line_code_is_the_sha1_of_the_path_and_the_old_and_new_numbers() {
    // sha1("abc") is a well-known vector.
    let sha = "a9993e364706816aba3e25717850c26c9cd0d89d";
    assert_eq!(line_code("abc", Some(3), Some(5)), format!("{sha}_3_5"));
    assert_eq!(line_code("abc", None, Some(5)), format!("{sha}_0_5"));
    assert_eq!(line_code("abc", Some(3), None), format!("{sha}_3_0"));
}

#[test]
fn a_range_gitlab_wouldnt_take_degrades_to_its_last_line_with_the_span_said() {
    let range = lines("src/a.rs", added(5), added(7));
    assert_eq!(quoted_span(&range).as_deref(), Some("On lines 5 to 7:\n\n"));
    assert_eq!(quoted_span(&lines("src/a.rs", added(5), added(5))), None);
    assert_eq!(
        quoted_span(&DiffPosition::file(path("src/a.rs"), None)),
        None
    );
    assert_eq!(
        last_line_only(&range).target,
        PositionTarget::Lines {
            start: added(7),
            end: added(7)
        }
    );
}

// --- Suggestions -------------------------------------------------------

fn span(first: u32, last: u32) -> LineSpan {
    LineSpan::lines(first, last).unwrap()
}

#[test]
fn a_suggestion_needs_lines_that_exist_in_the_new_version() {
    assert_eq!(
        suggestible_lines(&lines("a", added(5), added(7))).unwrap(),
        span(5, 7)
    );
    assert_eq!(
        suggestible_lines(&lines(
            "a",
            unchanged(3, 5, Side::Base),
            unchanged(4, 6, Side::Base)
        ))
        .unwrap(),
        span(5, 6)
    );
    assert!(suggestible_lines(&lines("a", removed(3), removed(3))).is_err());
    assert!(suggestible_lines(&lines("a", removed(3), added(4))).is_err());
    assert!(suggestible_lines(&DiffPosition::file(path("a"), None)).is_err());
}

#[test]
fn github_writes_a_suggestion_as_a_suggestion_fence() {
    assert_eq!(
        github_suggestion("let a = 2;\n"),
        "```suggestion\nlet a = 2;\n```"
    );
    assert_eq!(
        github_suggestion("one\ntwo"),
        "```suggestion\none\ntwo\n```"
    );
    // No lines: delete what was commented.
    assert_eq!(github_suggestion(""), "```suggestion\n```");
    // A blank line is one line.
    assert_eq!(github_suggestion("\n"), "```suggestion\n\n```");
}

#[test]
fn gitlab_counts_the_lines_above_the_last_one_in_its_fence() {
    assert_eq!(
        gitlab_suggestion("x\n", span(5, 5)),
        "```suggestion\nx\n```"
    );
    assert_eq!(
        gitlab_suggestion("x\ny\nz\n", span(5, 7)),
        "```suggestion:-2+0\nx\ny\nz\n```"
    );
}

#[test]
fn a_fence_is_longer_than_any_run_of_backticks_inside_it() {
    let block = github_suggestion("a\n```\nb\n");
    assert_eq!(block, "````suggestion\na\n```\nb\n````");
    let (body, suggestion) = split_suggestion(&block);
    assert_eq!(body, "");
    assert_eq!(suggestion.as_deref(), Some("a\n```\nb\n"));
}

#[test]
fn a_suggestion_is_appended_after_the_comment_with_a_blank_line() {
    assert_eq!(
        append_suggestion("Use two.\n", "```suggestion\n2\n```"),
        "Use two.\n\n```suggestion\n2\n```"
    );
    assert_eq!(
        append_suggestion("", "```suggestion\n2\n```"),
        "```suggestion\n2\n```"
    );
    assert_eq!(
        append_suggestion("  \n", "```suggestion\n2\n```"),
        "```suggestion\n2\n```"
    );
}

#[test]
fn both_forges_fences_are_read_and_taken_out_of_the_body() {
    for fence in [
        "suggestion",
        "suggestion:-0+2",
        "suggestion:-3+0",
        "suggestion:-10+12",
    ] {
        let body = format!("Please simplify.\n\n```{fence}\nfoo()\nbar()\n```\n\nThanks!");
        let (text, suggestion) = split_suggestion(&body);
        assert_eq!(text, "Please simplify.\n\nThanks!", "{fence}");
        assert_eq!(suggestion.as_deref(), Some("foo()\nbar()\n"), "{fence}");
    }
}

#[test]
fn a_suggestion_that_deletes_has_no_lines() {
    let (text, suggestion) = split_suggestion("Drop this.\n```suggestion\n```");
    assert_eq!(text, "Drop this.");
    assert_eq!(suggestion.as_deref(), Some(""));
    // A blank line is not nothing.
    let (_, blank) = split_suggestion("```suggestion\n\n```");
    assert_eq!(blank.as_deref(), Some("\n"));
}

#[test]
fn windows_line_endings_read_the_same() {
    let (text, suggestion) = split_suggestion("Fix it.\r\n\r\n```suggestion\r\nx = 1\r\n```\r\n");
    assert_eq!(text, "Fix it.");
    assert_eq!(suggestion.as_deref(), Some("x = 1\n"));
}

#[test]
fn only_the_first_suggestion_is_taken() {
    let body = "A\n```suggestion\none\n```\nB\n```suggestion\ntwo\n```\n";
    let (text, suggestion) = split_suggestion(body);
    assert_eq!(suggestion.as_deref(), Some("one\n"));
    assert!(text.contains("```suggestion\ntwo\n```"), "{text:?}");
}

#[test]
fn text_with_no_suggestion_comes_back_untouched() {
    for body in [
        "",
        "  plain text  \n",
        "```rust\nfn main() {}\n```",
        "```suggestions\nx\n```",
        "```suggestion extra\nx\n```",
        "```suggestion:-1\nx\n```",
        "```suggestion:-a+b\nx\n```",
        "    ```suggestion\nx\n```",
        "``suggestion\nx\n``",
    ] {
        assert_eq!(split_suggestion(body), (body.to_owned(), None), "{body:?}");
    }
}

#[test]
fn a_suggestion_block_inside_another_code_block_is_part_of_that_code() {
    let body = "Write it like this:\n````markdown\n```suggestion\nx\n```\n````\nAnd then:\n```suggestion\ny\n```";
    let (text, suggestion) = split_suggestion(body);
    assert_eq!(suggestion.as_deref(), Some("y\n"));
    assert!(text.contains("```suggestion\nx\n```"), "{text:?}");
}

#[test]
fn tilde_fences_and_an_unclosed_fence_work_as_markdown_says() {
    let (text, suggestion) = split_suggestion("Hi\n~~~suggestion\nx\n~~~\nBye");
    assert_eq!(
        (text.as_str(), suggestion.as_deref()),
        ("Hi\n\nBye", Some("x\n"))
    );
    // An unclosed fence runs to the end of the comment.
    let (text, suggestion) = split_suggestion("Hi\n```suggestion\nx\ny");
    assert_eq!(
        (text.as_str(), suggestion.as_deref()),
        ("Hi", Some("x\ny\n"))
    );
}

#[test]
fn a_suggestion_names_the_lines_it_reaches_above_and_below() {
    for (info, above, below) in [
        ("suggestion", 0, 0),
        ("suggestion:-0+0", 0, 0),
        ("suggestion:-2+0", 2, 0),
        ("suggestion:-0+3", 0, 3),
        ("suggestion:-10+12", 10, 12),
    ] {
        let body = format!("x\n```{info}\nnew\n```");
        let (text, found) = split_suggestion_spanned(&body);
        assert_eq!(text, "x", "{info}");
        assert_eq!(
            found,
            Some(ParsedSuggestion {
                lines: "new\n".into(),
                above,
                below
            }),
            "{info}"
        );
    }
    // A range too big for a line number is no suggestion at all.
    let huge = "```suggestion:-99999999999+0\nx\n```";
    assert_eq!(split_suggestion_spanned(huge), (huge.to_owned(), None));
    // The plain reader gives just the lines.
    assert_eq!(
        split_suggestion("```suggestion:-2+0\nnew\n```")
            .1
            .as_deref(),
        Some("new\n")
    );
}

proptest! {
    #[test]
    fn a_suggestion_written_for_either_forge_reads_back_as_written(
        body_lines in prop::collection::vec("[a-z ]{0,12}", 0..4),
        replacement_lines in prop::collection::vec("[ -~]{0,16}", 0..5),
        gitlab in any::<bool>(),
    ) {
        let body = body_lines.join("\n");
        let replacement: String = replacement_lines.iter().map(|line| format!("{line}\n")).collect();
        let block = if gitlab {
            let count = u32::try_from(replacement_lines.len().max(1)).unwrap();
            gitlab_suggestion(&replacement, span(1, count))
        } else {
            github_suggestion(&replacement)
        };
        let (text, suggestion) = split_suggestion(&append_suggestion(&body, &block));
        prop_assert_eq!(text, body.trim().to_owned());
        prop_assert_eq!(suggestion, Some(replacement));
    }
}

// --- Against gitlab.com -------------------------------------------------------

struct EnvToken;

#[async_trait::async_trait]
impl crate::TokenSource for EnvToken {
    async fn token(
        &self,
        _host: &lattice_core::domain::git_review::ForgeHost,
    ) -> lattice_core::shared::error::Result<Option<String>> {
        Ok(std::env::var("LATTICE_GITLAB_TOKEN").ok())
    }
}

/// GitLab's API reference doesn't define `line_code`; its own payloads show
/// `<sha1 of the path>_<old line>_<new line>`. This reads a merge request that
/// has multi-line comments and checks that the code built here is the one
/// GitLab gave each end of each range. Read-only.
///
/// What is not known without GitLab's answer is how it numbers the missing
/// side of a line that exists on one side only: this builds `0` for it. A
/// range that starts or ends on an added line (`type: "new"`, `old_line`
/// null) is exactly where a different convention (a running counter of the
/// other side's line) would show, so the merge request used must have at
/// least one, and the run fails, rather than passing on ranges of context
/// lines alone, when it has none. Unverified: this has not been run against
/// a live merge request.
#[tokio::test]
#[ignore = "network: needs LATTICE_GITLAB_TOKEN and LATTICE_GITLAB_RANGE_MR (group/project!iid of a merge request with a multi-line comment)"]
async fn a_line_code_built_here_is_the_one_gitlab_made() {
    let target = std::env::var("LATTICE_GITLAB_RANGE_MR").unwrap();
    let (project, iid) = target.split_once('!').unwrap();
    let client = crate::client::ApiClient::new(
        lattice_core::domain::git_review::ForgeHost::parse("gitlab.com").unwrap(),
        lattice_core::domain::git_review::ForgeKind::GitLab,
        "https://gitlab.com/api/v4",
        false,
        std::sync::Arc::new(EnvToken),
        crate::Pacing::default(),
    )
    .unwrap();
    let url = client
        .url_with(
            &["projects", project, "merge_requests", iid, "discussions"],
            &[("per_page", "100")],
        )
        .unwrap();
    let discussions = client
        .get_pages::<serde_json::Value>(url, 20)
        .await
        .unwrap()
        .items;

    let mut checked = 0;
    let mut on_added_lines = 0;
    for discussion in &discussions {
        for note in discussion["notes"].as_array().into_iter().flatten() {
            let position = &note["position"];
            let Some(range) = position.get("line_range").filter(|range| range.is_object()) else {
                continue;
            };
            let new_path = position["new_path"].as_str().unwrap();
            for end in [&range["start"], &range["end"]] {
                let number = |name: &str| end[name].as_u64().and_then(|n| u32::try_from(n).ok());
                let built = line_code(new_path, number("old_line"), number("new_line"));
                assert_eq!(
                    Some(built.as_str()),
                    end["line_code"].as_str(),
                    "{new_path}: {end}"
                );
                checked += 1;
                if end["type"].as_str() == Some("new") && end["old_line"].is_null() {
                    on_added_lines += 1;
                }
            }
        }
    }
    assert!(
        checked > 0,
        "{target} has no multi-line comment to check against"
    );
    assert!(
        on_added_lines > 0,
        "{target} has no multi-line comment that starts or ends on an added line, \
         the case where GitLab's numbering of the missing side is in question"
    );
}
