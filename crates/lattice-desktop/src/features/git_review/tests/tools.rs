//! The model's review tools: what each reads, what each refuses and says, the
//! bounds it reports, and that the two that write land as drafts.

use super::support::{ids, Harness};
use super::turn::{bound_chat, feature_review, names, open_turn, refused, run, said, CHAT};
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::tools::DRAFTS_PER_TURN;
use crate::features::git_review::turn::ReviewTurn;
use lattice_core::application::contracts::git_review::{
    AnchorDto, AuthorDto, CommentKindDto, CommentStatusDto, DiscussionDto, DiscussionStateDto,
    GitReviewDto, SideDto,
};
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::git_repository::GitHistoryPort;
use lattice_core::application::ports::turn_source::TurnSourcePort;
use lattice_core::application::services::tool_handles::{
    Discussion as DiscussionHandle, Resume, RevisionFileRef, SourceResult,
};
use lattice_core::domain::git_review::{
    CommentBody, CommentKind, ComparisonSpec, DiscussionId, DiscussionState, RevSpec,
};
use serde_json::{json, Value};
use std::sync::Arc;

/// The call a result that stopped says reads on.
fn resume_of(result: &FunctionResult) -> Option<Resume> {
    SourceResult::from_data(result.data.as_ref().expect("a result has data"))
        .unwrap()
        .read_on
}

async fn run_in(turn: &ReviewTurn, tool: &str, arguments: Value, room: usize) -> FunctionResult {
    turn.execute_tool(FunctionCall::new("call", tool, arguments), room)
        .await
        .unwrap()
}

/// A review of the files on disk: `files` over a `main` that holds only `keep.txt`.
async fn files_on_disk(files: &[(&str, &str)]) -> (Harness, GitReviewDto) {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("keep.txt", "x\n")]);
    h.repo.set_branch("main", &c1);
    let mut on_disk = vec![("keep.txt", "x\n")];
    on_disk.extend_from_slice(files);
    h.repo.set_worktree(&on_disk);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    bound_chat(&h, &review).await;
    (h, review)
}

fn anchor(review: &GitReviewDto, path: &str, line: u32, count: u32) -> AnchorDto {
    AnchorDto {
        snapshot_id: review.snapshot.id.clone(),
        side: SideDto::Head,
        path: path.to_owned(),
        start_line: line,
        line_count: count,
    }
}

// review_files

#[tokio::test]
async fn review_files_lists_the_round_the_way_the_block_does() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let all = said(&run(&turn, "review_files", json!({})).await);
    assert_eq!(
        all,
        "2 changed files in round 1:\nM a.rs +2 −1\nA c.md +1 −0\n[End of the list.]"
    );

    let added = said(&run(&turn, "review_files", json!({"status": "added"})).await);
    assert_eq!(
        added,
        "1 of 2 changed files match in round 1:\nA c.md +1 −0\n[End of the list.]"
    );

    let by_text = said(&run(&turn, "review_files", json!({"path": "A."})).await);
    assert!(
        by_text.contains("M a.rs") && !by_text.contains("c.md"),
        "{by_text}"
    );

    let by_glob = said(&run(&turn, "review_files", json!({"path": "*.md"})).await);
    assert!(
        by_glob.contains("A c.md") && !by_glob.contains("a.rs"),
        "{by_glob}"
    );

    let none = said(&run(&turn, "review_files", json!({"path": "zzz"})).await);
    assert_eq!(
        none,
        "No changed file matches. The round changed 2 files; review_files with no arguments lists them."
    );
}

#[tokio::test]
async fn review_files_refuses_a_kind_of_change_that_is_not_one() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let refusal = refused(&run(&turn, "review_files", json!({"status": "changed"})).await);

    assert!(
        refusal.contains("`status` must be one of: added, modified, deleted, renamed, copied, type_changed, submodule"),
        "{refusal}"
    );
}

#[tokio::test]
async fn a_list_too_long_for_the_room_stops_and_reads_on_where_it_stopped() {
    let named: Vec<(String, String)> = (0..60)
        .map(|n| (format!("f{n:02}.txt"), "one\n".to_owned()))
        .collect();
    let refs: Vec<(&str, &str)> = named
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let (h, _review) = files_on_disk(&refs).await;
    let turn = open_turn(&h, None, None).await;

    let first = run_in(&turn, "review_files", json!({}), 900).await;
    let text = said(&first);
    let shown = text.matches("\nA f").count();
    assert!(shown > 0 && shown < 60, "{shown}: {text}");
    assert!(
        text.ends_with(&format!("[{} more not shown.]", 60 - shown)),
        "{text}"
    );

    let resume = resume_of(&first).expect("a cut list says where to read on");
    assert_eq!(resume.tool, "review_files");
    assert_eq!(resume.arguments["offset"], shown);
    let next = said(&run_in(&turn, &resume.tool, resume.arguments, 20_000).await);
    assert!(
        next.contains(&format!("\nA f{shown:02}.txt")),
        "it carries on from the next file: {next}"
    );
    assert!(next.ends_with("[End of the list.]"));
}

// review_diff

#[tokio::test]
async fn review_diff_gives_the_hunks_with_both_numberings_and_the_names_of_the_versions() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(&run(&turn, "review_diff", json!({"path": "a.rs"})).await);

    assert_eq!(
        text,
        [
            "a.rs: base [r1] head [r2] · +2 −1",
            "@@ base 1–4 · head 1–5 @@",
            "   1   1 │ fn x() {",
            "   2     │-    let a = 1;",
            "       2 │+    let a = 2;",
            "       3 │+    log(a);",
            "   3   4 │     use_it(a);",
            "   4   5 │ }",
            "[End of the diff.]",
        ]
        .join("\n")
    );
}

#[tokio::test]
async fn a_file_that_was_added_has_a_head_and_no_base() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(&run(&turn, "review_diff", json!({"path": "c.md"})).await);

    assert_eq!(
        text,
        [
            "c.md: head [r1] (added: it has no base) · +1 −0",
            "@@ base none · head 1 @@",
            "       1 │+# Title",
            "[End of the diff.]",
        ]
        .join("\n")
    );
}

#[tokio::test]
async fn a_range_of_lines_with_no_change_says_where_the_changes_are() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let beyond = said(
        &run(
            &turn,
            "review_diff",
            json!({"path": "a.rs", "start_line": 4}),
        )
        .await,
    );
    assert!(
        beyond.ends_with(
            "No change touches line 4 on of the head version; the file's changes are at lines 2–3."
        ),
        "{beyond}"
    );
    let within = said(
        &run(
            &turn,
            "review_diff",
            json!({"path": "a.rs", "start_line": 3, "end_line": 9}),
        )
        .await,
    );
    assert!(within.contains("│+    log(a);"), "{within}");
}

#[tokio::test]
async fn review_diff_refuses_what_is_not_in_the_round_and_what_is_not_a_path() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    assert_eq!(
        refused(&run(&turn, "review_diff", json!({"path": "b.rs"})).await),
        "b.rs isn't one of this round's changed files."
    );
    assert!(
        refused(&run(&turn, "review_diff", json!({"path": "../x"})).await)
            .contains("Not a path in the repository")
    );
    assert!(refused(&run(&turn, "review_diff", json!({})).await).contains("`path`"));
    assert!(refused(
        &run(
            &turn,
            "review_diff",
            json!({"path": "a.rs", "whitespace": "tidy"})
        )
        .await
    )
    .contains("`whitespace` must be exactly one of: exact, ignore_trailing, ignore_all"));
}

#[tokio::test]
async fn a_binary_file_has_no_text_diff_and_says_so() {
    let (h, _review) = files_on_disk(&[("logo.bin", "GIF\0data\n")]).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(&run(&turn, "review_diff", json!({"path": "logo.bin"})).await);

    assert!(
        text.ends_with("logo.bin: it is binary (9 B), so there is no text diff."),
        "{text}"
    );
}

#[tokio::test]
async fn a_diff_with_more_blocks_than_the_room_holds_reads_on_from_the_next_block() {
    let before: String = (1..=100).map(|n| format!("line {n}\n")).collect();
    let mut after = before.clone();
    for n in (5..=95).step_by(10) {
        after = after.replace(&format!("line {n}\n"), &format!("changed {n}\n"));
    }
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("big.txt", &before)]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("big.txt", &after)]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let mut blocks = 0;
    let mut calls = 0;
    let mut arguments = json!({"path": "big.txt"});
    loop {
        calls += 1;
        let result = run_in(&turn, "review_diff", arguments.clone(), 700).await;
        blocks += said(&result).matches("@@ base").count();
        match resume_of(&result) {
            Some(resume) => {
                assert_eq!(resume.tool, "review_diff");
                assert!(resume.arguments["start_line"].as_u64().unwrap() > 1);
                arguments = resume.arguments;
            }
            None => break,
        }
        assert!(calls < 20, "reading on gets nowhere");
    }

    assert_eq!(blocks, 10, "every block is read, once");
    assert!(calls > 1);
}

// read_version

#[tokio::test]
async fn read_version_numbers_the_lines_of_a_side_and_names_it() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let head = said(
        &run(
            &turn,
            "read_version",
            json!({"path": "a.rs", "side": "head"}),
        )
        .await,
    );
    assert_eq!(
        head,
        [
            "[r1] a.rs (head) · lines 1–5 of 5",
            "   1│ fn x() {",
            "   2│     let a = 2;",
            "   3│     log(a);",
            "   4│     use_it(a);",
            "   5│ }",
            "[End of file.]",
        ]
        .join("\n")
    );

    let some = said(
        &run(
            &turn,
            "read_version",
            json!({"path": "a.rs", "side": "base", "start_line": 2, "end_line": 3}),
        )
        .await,
    );
    assert_eq!(
        some,
        [
            "[r2] a.rs (base) · lines 2–3 of 4",
            "   2│     let a = 1;",
            "   3│     use_it(a);",
            "[End of the lines asked for.]",
        ]
        .join("\n")
    );
}

#[tokio::test]
async fn read_version_refuses_a_side_the_file_has_not_and_lines_that_are_not_there() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    assert_eq!(
        refused(
            &run(
                &turn,
                "read_version",
                json!({"path": "c.md", "side": "base"})
            )
            .await
        ),
        "c.md has no base version in this review: it was added."
    );
    assert_eq!(
        refused(
            &run(
                &turn,
                "read_version",
                json!({"path": "a.rs", "side": "head", "start_line": 99})
            )
            .await
        ),
        "a.rs has 5 lines; start_line 99 is past the end."
    );
    assert_eq!(
        refused(
            &run(
                &turn,
                "read_version",
                json!({"path": "a.rs", "side": "head", "start_line": 4, "end_line": 2})
            )
            .await
        ),
        "end_line 2 comes before start_line 4."
    );
    assert!(refused(&run(&turn, "read_version", json!({"path": "a.rs"})).await).contains("`side`"));
}

#[tokio::test]
async fn a_long_file_is_read_in_stretches_that_carry_on() {
    let long: String = (1..=1_000).map(|n| format!("line {n}\n")).collect();
    let (h, _review) = files_on_disk(&[("long.txt", &long)]).await;
    let turn = open_turn(&h, None, None).await;

    let first = run(
        &turn,
        "read_version",
        json!({"path": "long.txt", "side": "head"}),
    )
    .await;
    let text = said(&first);
    assert!(
        text.starts_with("[r1] long.txt (head) · lines 1–400 of 1000\n"),
        "{text}"
    );
    assert!(text.ends_with("[Lines 401–1000 not shown.]"), "{text}");

    let resume = resume_of(&first).unwrap();
    assert_eq!(resume.tool, "read_version");
    assert_eq!(resume.arguments["start_line"], 401);
    let second = said(&run_in(&turn, &resume.tool, resume.arguments, 20_000).await);
    assert!(
        second.starts_with("[r1] long.txt (head) · lines 401–800 of 1000\n"),
        "{second}"
    );
}

#[tokio::test]
async fn a_binary_version_cannot_be_read_as_text() {
    let (h, _review) = files_on_disk(&[("logo.bin", "GIF\0data\n")]).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(
        &run(
            &turn,
            "read_version",
            json!({"path": "logo.bin", "side": "head"}),
        )
        .await,
    );

    assert_eq!(
        text,
        "[r1] logo.bin (head) has no text to read: it is binary (9 B)."
    );
}

// review_history, show_commit and blame_lines

#[tokio::test]
async fn review_history_lists_the_commits_in_the_range_or_the_ones_that_touched_a_file() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let range = said(&run(&turn, "review_history", json!({})).await);
    assert_eq!(
        range,
        "Commits in the reviewed range, newest first:\n0000000 Ada 2023-11-14 Commit 2\n[End of the history.]"
    );

    let file = said(&run(&turn, "review_history", json!({"path": "a.rs"})).await);
    assert_eq!(
        file,
        "Commits that touched a.rs, newest first:\n0000000 Ada 2023-11-14 Commit 2\n0000000 Ada 2023-11-14 Commit 1\n[End of the history.]"
    );

    let first = run(&turn, "review_history", json!({"path": "a.rs", "limit": 1})).await;
    assert!(said(&first).ends_with("Commit 2\n[More commits may follow.]"));
    let resume = resume_of(&first).unwrap();
    let next = said(&run_in(&turn, &resume.tool, resume.arguments, 20_000).await);
    assert!(
        next.contains("Commit 1") && !next.contains("Commit 2"),
        "{next}"
    );
}

#[tokio::test]
async fn a_review_of_uncommitted_files_has_no_commits_between_its_sides() {
    let (h, _review) = files_on_disk(&[("new.txt", "fresh\n")]).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(&run(&turn, "review_history", json!({})).await);

    assert!(
        text.starts_with("No commits lie between the base and the head"),
        "{text}"
    );
}

#[tokio::test]
async fn show_commit_gives_the_message_the_files_and_one_files_diff() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;
    let commit = format!("{:040x}", 2);

    let summary = said(&run(&turn, "show_commit", json!({"commit": commit})).await);
    assert_eq!(
        summary,
        [
            "Commit 0000000 · Ada · 2023-11-14",
            "Commit 2",
            "",
            "2 files changed:",
            "M a.rs +2 −1",
            "A c.md +1 −0",
        ]
        .join("\n")
    );

    let diff = said(
        &run(
            &turn,
            "show_commit",
            json!({"commit": commit, "path": "a.rs"}),
        )
        .await,
    );
    assert!(
        diff.contains(
            "a.rs in this commit: before [r2] · after [r1]\n@@ base 1–4 · head 1–5 @@\n   1   1 │ fn x() {"
        ),
        "{diff}"
    );
}

#[tokio::test]
async fn show_commit_refuses_a_commit_that_is_not_there_and_a_file_it_did_not_touch() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let missing = refused(&run(&turn, "show_commit", json!({"commit": "f".repeat(40)})).await);
    assert!(missing.contains("isn't a branch or revision"), "{missing}");
    let untouched = refused(
        &run(
            &turn,
            "show_commit",
            json!({"commit": format!("{:040x}", 2), "path": "b.rs"}),
        )
        .await,
    );
    assert_eq!(untouched, "b.rs wasn't changed in that commit.");
}

/// `old.rs` renamed to `new.rs`, `gone.rs` deleted and `fresh.rs` added by commit 2.
async fn a_commit_that_renames_deletes_and_adds() -> (Harness, String, String) {
    let h = Harness::new().await;
    let c1 = h
        .repo
        .add_commit(None, &[("old.rs", "fn a() {}\n"), ("gone.rs", "bye\n")]);
    h.repo.set_branch("main", &c1);
    let c2 = h.repo.add_commit(
        Some(&c1),
        &[("new.rs", "fn a() {}\n"), ("fresh.rs", "hi\n")],
    );
    h.repo.set_branch("feat", &c2);
    h.repo.check_out("feat");
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: RevSpec::parse("feat").unwrap(),
                base: None,
            },
            None,
        )
        .await
        .unwrap();
    bound_chat(&h, &review).await;
    (h, c1.as_str().to_owned(), c2.as_str().to_owned())
}

fn at_commit(commit: &str, path: &str) -> RevisionFileRef {
    RevisionFileRef::AtCommit {
        commit: commit.to_owned(),
        path: path.to_owned(),
    }
}

#[tokio::test]
async fn show_commit_names_each_side_of_a_file_at_the_path_it_has_in_that_commit() {
    let (h, before, after) = a_commit_that_renames_deletes_and_adds().await;
    let turn = open_turn(&h, None, None).await;

    let renamed = said(
        &run(
            &turn,
            "show_commit",
            json!({"commit": after, "path": "new.rs"}),
        )
        .await,
    );
    assert!(
        renamed.contains("new.rs in this commit: before [r2] · after [r1]\n"),
        "{renamed}"
    );
    // The old path asks for the same file, and the same names.
    let by_old_path = said(
        &run(
            &turn,
            "show_commit",
            json!({"commit": after, "path": "old.rs"}),
        )
        .await,
    );
    assert!(
        by_old_path.contains("new.rs in this commit: before [r2] · after [r1]\n"),
        "{by_old_path}"
    );
    let deleted = said(
        &run(
            &turn,
            "show_commit",
            json!({"commit": after, "path": "gone.rs"}),
        )
        .await,
    );
    assert!(
        deleted.contains("gone.rs in this commit: before [r3] (deleted: it has no after)\n"),
        "{deleted}"
    );
    let added = said(
        &run(
            &turn,
            "show_commit",
            json!({"commit": after, "path": "fresh.rs"}),
        )
        .await,
    );
    assert!(
        added.contains("fresh.rs in this commit: after [r4] (added: it has no before)\n"),
        "{added}"
    );

    // Every name is a file that exists where it says: the page opens them as such.
    let held: Vec<RevisionFileRef> = turn
        .names
        .held_versions()
        .into_iter()
        .map(|(_, version)| version)
        .collect();
    assert_eq!(
        held,
        [
            at_commit(&after, "new.rs"),
            at_commit(&before, "old.rs"),
            at_commit(&before, "gone.rs"),
            at_commit(&after, "fresh.rs"),
        ]
    );
}

#[tokio::test]
async fn a_commit_with_more_files_than_the_room_holds_lists_them_in_pages_that_carry_on() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("keep.txt", "x\n")]);
    h.repo.set_branch("main", &c1);
    let named: Vec<(String, String)> = (0..60)
        .map(|n| (format!("f{n:02}.txt"), "one\n".to_owned()))
        .chain([("keep.txt".to_owned(), "x\n".to_owned())])
        .collect();
    let refs: Vec<(&str, &str)> = named
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let c2 = h.repo.add_commit(Some(&c1), &refs);
    h.repo.set_branch("feat", &c2);
    h.repo.check_out("feat");
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: RevSpec::parse("feat").unwrap(),
                base: None,
            },
            None,
        )
        .await
        .unwrap();
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let first = run_in(&turn, "show_commit", json!({"commit": c2.as_str()}), 900).await;
    let text = said(&first);
    let shown = text.matches("\nA f").count();
    assert!(shown > 0 && shown < 60, "{shown}: {text}");
    assert!(
        text.ends_with(&format!("[{} more files not shown.]", 60 - shown)),
        "{text}"
    );
    let resume = resume_of(&first).expect("a cut list says where to read on");
    assert_eq!(
        (resume.tool.as_str(), &resume.arguments["offset"]),
        ("show_commit", &json!(shown))
    );

    let next = said(&run_in(&turn, &resume.tool, resume.arguments, 20_000).await);
    assert!(
        next.contains(&format!("\nA f{shown:02}.txt")) && next.contains("60 files changed:"),
        "{next}"
    );
    assert!(
        !next.contains("\nA f00.txt") && !next.contains("more files not shown"),
        "{next}"
    );
}

#[tokio::test]
async fn one_changed_block_longer_than_the_room_is_read_in_pieces_that_carry_on() {
    let added: String = (1..=300).map(|n| format!("row {n}\n")).collect();
    let (h, _review) = files_on_disk(&[("big.txt", &added)]).await;
    let turn = open_turn(&h, None, None).await;

    let mut seen: Vec<String> = Vec::new();
    let mut arguments = json!({"path": "big.txt"});
    let mut calls = 0;
    loop {
        calls += 1;
        let result = run_in(&turn, "review_diff", arguments.clone(), 700).await;
        let text = said(&result);
        seen.extend(
            text.lines()
                .filter(|line| line.contains("│+row "))
                .map(str::to_owned),
        );
        match resume_of(&result) {
            Some(resume) => {
                assert!(
                    text.contains("more rows of this changed block not shown"),
                    "{text}"
                );
                assert_eq!(resume.tool, "review_diff");
                arguments = resume.arguments;
            }
            None => break,
        }
        assert!(calls < 100, "reading on gets nowhere");
    }

    assert_eq!(seen.len(), 300, "every row is read");
    let distinct: std::collections::HashSet<&String> = seen.iter().collect();
    assert_eq!(distinct.len(), 300, "and none twice");
    assert!(calls > 1);
}

#[tokio::test]
async fn a_minified_line_is_clipped_in_a_diff_and_says_so() {
    let minified = "x".repeat(10_000);
    let (h, _review) = files_on_disk(&[("min.js", &minified)]).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(&run_in(&turn, "review_diff", json!({"path": "min.js"}), 3_000).await);

    assert!(
        text.contains(&format!("│+{}…", "x".repeat(600))),
        "{}",
        text.len()
    );
    assert!(text.len() < 1_500, "{}", text.len());
    assert!(text.ends_with("[End of the diff.]"));
}

#[tokio::test]
async fn blame_says_which_lines_are_not_committed_yet() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "one\ntwo\nthree\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_worktree(&[("a.rs", "one\nTWO\nthree\nfour\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(
        &run(
            &turn,
            "blame_lines",
            json!({"path": "a.rs", "start_line": 1, "end_line": 4}),
        )
        .await,
    );

    assert_eq!(
        text,
        "Blame of a.rs lines 1–4 (head version):\n[r1:2] uncommitted\n[r1:4] uncommitted"
    );
}

#[tokio::test]
async fn blame_of_a_committed_head_follows_the_commit_and_reports_when_there_is_none() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(
        &run(
            &turn,
            "blame_lines",
            json!({"path": "a.rs", "start_line": 1, "end_line": 3}),
        )
        .await,
    );

    assert_eq!(
        text,
        "No blame information for a.rs lines 1–3 (head version)."
    );
    assert!(refused(
        &run(
            &turn,
            "blame_lines",
            json!({"path": "a.rs", "start_line": 5, "end_line": 2})
        )
        .await
    )
    .contains("end_line 2 comes before start_line 5"));
}

#[tokio::test]
async fn blame_cannot_start_from_the_staged_files() {
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("a.rs", "one\n")]);
    h.repo.set_branch("main", &c1);
    h.repo.set_index(&[("a.rs", "one\ntwo\n")]);
    h.repo.set_worktree(&[("a.rs", "one\ntwo\nthree\n")]);
    let review = h
        .service
        .create(&h.root, ComparisonSpec::Unstaged { untracked: true }, None)
        .await
        .unwrap();
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let refusal = refused(
        &run(
            &turn,
            "blame_lines",
            json!({"path": "a.rs", "start_line": 1, "end_line": 3}),
        )
        .await,
    );

    assert!(
        refusal.contains("starts from the staged files"),
        "{refusal}"
    );
    assert!(
        !refusal.contains("Blame the head version"),
        "it does not send the model to the side it asked for: {refusal}"
    );
    assert!(refusal.contains("review_history"), "{refusal}");
    let base = refused(
        &run(
            &turn,
            "blame_lines",
            json!({"path": "a.rs", "start_line": 1, "side": "base"}),
        )
        .await,
    );
    assert!(base.contains("starts from the staged files"), "{base}");
}

#[tokio::test]
async fn blame_of_a_new_file_stops_at_its_last_line_whatever_the_default_stretch() {
    let (h, _review) = files_on_disk(&[("new.txt", "one\ntwo\nthree\n")]).await;
    let turn = open_turn(&h, None, None).await;

    let text = said(&run(&turn, "blame_lines", json!({"path": "new.txt"})).await);

    assert_eq!(
        text,
        "Blame of new.txt lines 1–3 (head version):\n[r1:1-3] uncommitted"
    );
    let past = refused(
        &run(
            &turn,
            "blame_lines",
            json!({"path": "new.txt", "start_line": 9}),
        )
        .await,
    );
    assert_eq!(past, "new.txt has 3 lines; start_line 9 is past the end.");
}

#[tokio::test]
async fn blame_refuses_a_side_the_file_does_not_have() {
    let h = Harness::new().await;
    let c1 = h
        .repo
        .add_commit(None, &[("keep.txt", "x\n"), ("gone.txt", "bye\n")]);
    h.repo.set_branch("main", &c1);
    h.repo
        .set_worktree(&[("keep.txt", "x\n"), ("new.txt", "hello\n")]);
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Uncommitted { untracked: true },
            None,
        )
        .await
        .unwrap();
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    assert_eq!(
        refused(&run(&turn, "blame_lines", json!({"path": "gone.txt"})).await),
        "gone.txt has no head version in this review: it was deleted. Blame the base version instead."
    );
    assert_eq!(
        refused(
            &run(
                &turn,
                "blame_lines",
                json!({"path": "new.txt", "side": "base"})
            )
            .await
        ),
        "new.txt has no base version in this review: it was added. Blame the head version instead."
    );
    assert_eq!(
        said(
            &run(
                &turn,
                "blame_lines",
                json!({"path": "gone.txt", "side": "base"})
            )
            .await
        ),
        "No blame information for gone.txt lines 1–200 (base version)."
    );
}

// discussions

#[tokio::test]
async fn list_discussions_names_each_with_where_it_is_and_what_was_said() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let (review_id, _) = ids(&review);
    let turn = open_turn(&h, None, None).await;
    assert_eq!(
        said(&run(&turn, "list_discussions", json!({})).await),
        "No discussions match."
    );

    let first = h
        .service
        .add_discussion(
            &review_id,
            anchor(&review, "a.rs", 2, 2),
            CommentKind::MustFix,
            CommentBody::parse("This overflows when `a` is large").unwrap(),
            Some(lattice_core::domain::git_review::Suggestion::parse("let a = 3;").unwrap()),
            Writer::User,
        )
        .await
        .unwrap();
    h.service
        .add_comment(
            &DiscussionId::parse(&first.id).unwrap(),
            CommentKind::Comment,
            CommentBody::parse("Which input?").unwrap(),
            None,
            Writer::Assistant {
                conversation_id: CHAT.to_owned(),
                message_id: None,
            },
        )
        .await
        .unwrap();
    let second = h
        .service
        .add_discussion(
            &review_id,
            anchor(&review, "c.md", 1, 1),
            CommentKind::Nit,
            CommentBody::parse("Retitle").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();
    h.service
        .set_discussion_state(
            &DiscussionId::parse(&second.id).unwrap(),
            DiscussionState::Resolved,
        )
        .await
        .unwrap();

    let all = said(&run(&turn, "list_discussions", json!({})).await);
    assert_eq!(
        all,
        [
            "2 discussions:",
            "[k1] [r1:2-3] · open",
            "  you, must_fix: This overflows when `a` is large",
            "  suggested replacement:",
            "    ```",
            "    let a = 3;",
            "    ```",
            "  an assistant draft, comment: Which input?",
            "[k2] [r2:1] · resolved",
            "  you, nit: Retitle",
            "[End of the list.]",
        ]
        .join("\n")
    );

    let open = said(&run(&turn, "list_discussions", json!({"state": "open"})).await);
    assert!(
        open.starts_with("1 discussion:\n[k1]") && !open.contains("Retitle"),
        "{open}"
    );
    let in_file = said(&run(&turn, "list_discussions", json!({"path": "c.md"})).await);
    assert!(
        in_file.contains("Retitle") && !in_file.contains("overflows"),
        "{in_file}"
    );
}

// propose_comment

async fn drafts_of(h: &Harness, review: &GitReviewDto) -> Vec<DiscussionDto> {
    let (review_id, _) = ids(review);
    h.service.discussions(&review_id, None).await.unwrap()
}

#[tokio::test]
async fn a_proposed_comment_lands_as_a_draft_of_this_chat() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;
    // The model has read the file, so it knows its versions by name.
    said(&run(&turn, "review_diff", json!({"path": "a.rs"})).await);

    let result = run(
        &turn,
        "propose_comment",
        json!({
            "at": "[r2:2-3]",
            "kind": "must_fix",
            "body": "`log(a)` runs before the value is used",
            "suggestion": "    let a = 3;",
        }),
    )
    .await;

    assert_eq!(
        said(&result),
        "Drafted [k1] on [r2:2-3] as must_fix. It is a draft: the user accepts or dismisses it, and nothing is posted."
    );
    let found = drafts_of(&h, &review).await;
    assert_eq!(found.len(), 1);
    let discussion = &found[0];
    assert_eq!(
        (
            discussion.anchor.path.as_str(),
            discussion.anchor.start_line,
            discussion.anchor.line_count
        ),
        ("a.rs", 2, 2)
    );
    assert_eq!(discussion.anchor.side, SideDto::Head);
    assert_eq!(discussion.state, DiscussionStateDto::Open);
    let comment = &discussion.comments[0];
    assert_eq!(comment.author, AuthorDto::Assistant);
    assert_eq!(comment.status, CommentStatusDto::Draft);
    assert_eq!(comment.kind, CommentKindDto::MustFix);
    assert_eq!(comment.conversation_id.as_deref(), Some(CHAT));
    assert_eq!(comment.suggestion.as_deref(), Some("    let a = 3;"));
    assert_eq!(comment.body, "`log(a)` runs before the value is used");
}

#[tokio::test]
async fn a_comment_can_be_placed_by_path_and_lines_instead_of_a_name() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let result = run(
        &turn,
        "propose_comment",
        json!({"path": "c.md", "start_line": 1, "kind": "question", "body": "Why a title?"}),
    )
    .await;

    assert!(said(&result).starts_with("Drafted [k1] on [r1:1] as question."));
    let found = drafts_of(&h, &review).await;
    assert_eq!(found[0].anchor.path, "c.md");
    assert_eq!(found[0].comments[0].status, CommentStatusDto::Draft);
}

#[tokio::test]
async fn a_comment_on_lines_that_are_not_there_is_refused_and_nothing_is_written() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let refusal = refused(
        &run(
            &turn,
            "propose_comment",
            json!({"path": "a.rs", "start_line": 9, "end_line": 10, "kind": "nit", "body": "x"}),
        )
        .await,
    );

    assert_eq!(
        refusal,
        "a.rs has 5 lines, so lines 9-10 can't be anchored."
    );
    assert!(drafts_of(&h, &review).await.is_empty());
}

#[tokio::test]
async fn a_comment_that_quotes_code_the_lines_do_not_hold_is_refused() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    let refusal = refused(
        &run(
            &turn,
            "propose_comment",
            json!({"path": "a.rs", "start_line": 2, "end_line": 3, "kind": "must_fix",
                   "body": "`render_widget()` is slow here"}),
        )
        .await,
    );

    assert!(
        refusal.contains("The comment quotes `render_widget()`"),
        "{refusal}"
    );
    assert!(drafts_of(&h, &review).await.is_empty());

    // The three lines around the anchored ones count: `fn x() {` is line 1.
    let near = run(
        &turn,
        "propose_comment",
        json!({"path": "a.rs", "start_line": 2, "kind": "nit", "body": "`fn x()` could say what it does"}),
    )
    .await;
    assert!(near.success, "{:?}", near.error_message);
}

#[tokio::test]
async fn a_comment_needs_a_place_a_kind_and_text_the_model_can_fix() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;
    let propose = |arguments: Value| {
        let turn = &turn;
        async move { refused(&run(turn, "propose_comment", arguments).await) }
    };

    assert!(propose(json!({"kind": "nit", "body": "x"}))
        .await
        .contains("Say where"));
    assert!(propose(json!({"path": "a.rs", "kind": "nit", "body": "x"}))
        .await
        .contains("Give `start_line`"));
    assert!(
        propose(json!({"path": "a.rs", "start_line": 1, "body": "x"}))
            .await
            .contains("`kind`")
    );
    assert!(
        propose(json!({"path": "a.rs", "start_line": 1, "kind": "nit"}))
            .await
            .contains("`body`")
    );
    assert!(propose(json!({"at": "[r1]", "kind": "nit", "body": "x"}))
        .await
        .contains("give the lines too"));
    assert!(propose(json!({"at": "[r9:1]", "kind": "nit", "body": "x"}))
        .await
        .contains("names nothing shown"));
    assert!(
        propose(json!({"path": "b.rs", "start_line": 1, "kind": "nit", "body": "x"}))
            .await
            .contains("isn't one of this round's changed files")
    );
    assert!(propose(
        json!({"path": "c.md", "side": "base", "start_line": 1, "kind": "nit", "body": "x"})
    )
    .await
    .contains("c.md has no base version in this review: it was added."));
    assert!(propose(
        json!({"path": "a.rs", "start_line": 1, "end_line": 400, "kind": "nit", "body": "x"})
    )
    .await
    .contains("at most 200 lines"));
    assert!(drafts_of(&h, &review).await.is_empty());
}

#[tokio::test]
async fn a_binary_file_cannot_be_commented_on() {
    let (h, review) = files_on_disk(&[("logo.bin", "GIF\0data\n")]).await;
    let turn = open_turn(&h, None, None).await;

    let refusal = refused(
        &run(
            &turn,
            "propose_comment",
            json!({"path": "logo.bin", "start_line": 1, "kind": "nit", "body": "x"}),
        )
        .await,
    );

    assert!(
        refusal.contains("logo.bin has no text to comment on"),
        "{refusal}"
    );
    assert!(drafts_of(&h, &review).await.is_empty());
}

#[tokio::test]
async fn a_comment_goes_only_on_the_current_round_and_on_the_reviews_own_versions() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let (review_id, _) = ids(&review);
    let shared = names();
    let first = ReviewTurn::resolve(&h.service, CHAT, None, Arc::clone(&shared), None)
        .await
        .unwrap()
        .unwrap();
    said(&run(&first, "review_diff", json!({"path": "a.rs"})).await);
    said(
        &run(
            &first,
            "show_commit",
            json!({"commit": format!("{:040x}", 2), "path": "a.rs"}),
        )
        .await,
    );

    // [r1] and [r2] of round 1 are named; a new round is made.
    let before = h.repo.resolve(&RevSpec::parse("feat").unwrap()).unwrap();
    let tip = h.repo.add_commit(
        Some(&before),
        &[
            ("a.rs", "fn x() {\n    let a = 3;\n}\n"),
            ("b.rs", "keep\n"),
            ("c.md", "# Title\n"),
        ],
    );
    h.repo.set_branch("feat", &tip);
    h.service.refresh(&review_id).await.unwrap();
    let later = ReviewTurn::resolve(&h.service, CHAT, None, shared, None)
        .await
        .unwrap()
        .unwrap();

    let old = refused(
        &run(
            &later,
            "propose_comment",
            json!({"at": "[r2:2]", "kind": "nit", "body": "x"}),
        )
        .await,
    );
    assert!(old.contains("names a file of an earlier round"), "{old}");

    // [r3] and [r4] are the file as the commit held it: not the review's own.
    let commit = refused(
        &run(
            &later,
            "propose_comment",
            json!({"at": "[r3:2]", "kind": "nit", "body": "x"}),
        )
        .await,
    );
    assert!(commit.contains("a file as one commit held it"), "{commit}");
}

// reply_to_discussion

#[tokio::test]
async fn a_reply_lands_as_a_draft_in_the_discussion_it_names() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let (review_id, _) = ids(&review);
    let discussion = h
        .service
        .add_discussion(
            &review_id,
            anchor(&review, "a.rs", 2, 2),
            CommentKind::Question,
            CommentBody::parse("Why 2?").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();
    let turn = open_turn(&h, None, None).await;
    said(&run(&turn, "list_discussions", json!({})).await);

    let result = run(
        &turn,
        "reply_to_discussion",
        json!({"discussion": "[k1]", "body": "It is the new default."}),
    )
    .await;

    assert_eq!(
        said(&result),
        "Drafted a reply in [k1]. It is a draft: the user accepts or dismisses it, and nothing is posted."
    );
    let found = drafts_of(&h, &review).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, discussion.id);
    assert_eq!(found[0].comments.len(), 2);
    let reply = &found[0].comments[1];
    assert_eq!(
        (reply.author, reply.status, reply.kind),
        (
            AuthorDto::Assistant,
            CommentStatusDto::Draft,
            CommentKindDto::Comment
        )
    );
    assert_eq!(reply.conversation_id.as_deref(), Some(CHAT));
    assert_eq!(found[0].comments[0].status, CommentStatusDto::Posted);
}

#[tokio::test]
async fn a_reply_needs_a_discussion_the_chat_was_shown_and_the_review_holds() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let shared = names();
    let turn = ReviewTurn::resolve(&h.service, CHAT, None, Arc::clone(&shared), None)
        .await
        .unwrap()
        .unwrap();

    let unknown = refused(
        &run(
            &turn,
            "reply_to_discussion",
            json!({"discussion": "[k9]", "body": "x"}),
        )
        .await,
    );
    assert!(unknown.contains("names nothing shown"), "{unknown}");

    // A discussion of another review, shown to this chat by name, is not
    // this review's to reply in.
    let other = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Commit {
                commit: RevSpec::parse("feat").unwrap(),
            },
            None,
        )
        .await
        .unwrap();
    let (other_id, _) = ids(&other);
    let elsewhere = h
        .service
        .add_discussion(
            &other_id,
            anchor(&other, "a.rs", 2, 1),
            CommentKind::Nit,
            CommentBody::parse("Elsewhere").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();
    shared.name(DiscussionHandle(elsewhere.id.clone())).unwrap();
    let foreign = refused(
        &run(
            &turn,
            "reply_to_discussion",
            json!({"discussion": "[k1]", "body": "x"}),
        )
        .await,
    );
    assert!(foreign.contains("isn't part of this review"), "{foreign}");
    let untouched = h
        .service
        .discussion(&DiscussionId::parse(&elsewhere.id).unwrap())
        .await
        .unwrap();
    assert_eq!(untouched.comments.len(), 1);
}

#[tokio::test]
async fn an_unknown_tool_is_a_refusal_not_an_error() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;

    // The turn's own tool names are the only ones it owns.
    assert!(!turn.owns_tool("review_everything"));
    let result = turn
        .run_tool(
            FunctionCall::new("1", "review_everything", json!({})),
            20_000,
        )
        .await
        .unwrap();
    assert!(refused(&result).contains("There is no review tool named review_everything"));
}

#[tokio::test]
async fn discussions_fit_all_comments_when_room_allows_and_note_omissions_when_room_runs_out() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let (review_id, _) = ids(&review);
    let first = h
        .service
        .add_discussion(
            &review_id,
            anchor(&review, "a.rs", 2, 1),
            CommentKind::Nit,
            CommentBody::parse(&"z".repeat(1_100)).unwrap(),
            Some(lattice_core::domain::git_review::Suggestion::parse(&"y".repeat(5_000)).unwrap()),
            Writer::User,
        )
        .await
        .unwrap();
    for n in 0..14 {
        h.service
            .add_comment(
                &DiscussionId::parse(&first.id).unwrap(),
                CommentKind::Comment,
                CommentBody::parse(&format!("Reply {n}")).unwrap(),
                None,
                Writer::User,
            )
            .await
            .unwrap();
    }
    let turn = open_turn(&h, None, None).await;

    let full = said(&run(&turn, "list_discussions", json!({})).await);
    assert!(
        full.contains(&"z".repeat(1_100)),
        "800-char body cutoff removed"
    );
    assert!(
        full.contains(&"y".repeat(5_000)),
        "1,200-char suggestion cutoff removed"
    );
    assert!(full.contains("Reply 13"), "12-comment cutoff removed");
    assert!(!full.contains("more comments not shown"));

    let tight = said(&run_in(&turn, "list_discussions", json!({}), 900).await);
    assert!(
        tight.contains("[…14 more comments not shown for length]"),
        "{tight}"
    );
}

#[tokio::test]
async fn a_turn_writes_only_so_many_drafts() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, None).await;
    let first = said(
        &run(
            &turn,
            "propose_comment",
            json!({"path": "a.rs", "start_line": 2, "kind": "nit", "body": "Rename"}),
        )
        .await,
    );
    let handle = first.split_whitespace().nth(1).unwrap().to_owned();
    assert!(handle.starts_with("[k"), "{first}");

    for n in 1..DRAFTS_PER_TURN {
        let reply = run(
            &turn,
            "reply_to_discussion",
            json!({"discussion": handle, "body": format!("Reply {n}")}),
        )
        .await;
        assert!(reply.success, "draft {n}: {:?}", reply.error_message);
    }

    let over_reply = refused(
        &run(
            &turn,
            "reply_to_discussion",
            json!({"discussion": handle, "body": "One more"}),
        )
        .await,
    );
    assert!(
        over_reply.contains(&format!(
            "{DRAFTS_PER_TURN} comments, the most one turn writes"
        )),
        "{over_reply}"
    );
    let over_comment = refused(
        &run(
            &turn,
            "propose_comment",
            json!({"path": "a.rs", "start_line": 3, "kind": "nit", "body": "Another"}),
        )
        .await,
    );
    assert!(
        over_comment.contains("the most one turn writes"),
        "{over_comment}"
    );

    // The next turn starts again.
    let next = open_turn(&h, None, None).await;
    let fresh = run(
        &next,
        "propose_comment",
        json!({"path": "a.rs", "start_line": 3, "kind": "nit", "body": "Another"}),
    )
    .await;
    assert!(fresh.success, "{:?}", fresh.error_message);
}
