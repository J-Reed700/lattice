use super::dto::ExplorerEntryKind;
use super::fs::{self, SearchRequest, WalkBounds};
use super::scope::Scope;
use lattice_core::shared::testing::links::{self, LinkKind};
use lattice_core::shared::AppError;
use std::path::Path;
use std::time::Duration;

fn write(root: &Path, relative: &str, contents: &[u8]) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// A small project: a source tree, a `.gitignore` that hides `target/` and
/// `*.log`, a binary file, and a `.git` directory that must never show.
fn fixture() -> (tempfile::TempDir, Scope) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, ".gitignore", b"target/\n*.log\n");
    write(root, "README.md", b"# Demo\nfn main lives in src\n");
    write(
        root,
        "src/main.rs",
        b"fn main() {\n    println!(\"hello\");\n}\n",
    );
    write(
        root,
        "src/lib/util.rs",
        b"pub fn helper() {}\n// fn main is elsewhere\n",
    );
    write(root, "target/debug/out.rs", b"fn main() {}\n");
    write(root, "build.log", b"fn main failed\n");
    write(root, "logo.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR fn main");
    write(root, ".git/HEAD", b"ref: refs/heads/main\n");
    let scope = Scope::open(root.to_str().unwrap()).unwrap();
    (dir, scope)
}

fn search_paths(scope: &Scope, query: &str) -> Vec<String> {
    let result = fs::search(
        scope,
        &SearchRequest {
            query,
            regex: false,
            path_prefix: None,
            max_results: 100,
        },
    )
    .unwrap();
    let mut paths: Vec<String> = result.matches.into_iter().map(|m| m.path).collect();
    paths.sort();
    paths
}

#[test]
fn a_parent_dir_component_is_refused() {
    let (_dir, scope) = fixture();
    let error = scope.resolve("src/../../etc/passwd").unwrap_err();
    assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
    assert!(scope.resolve("..").is_err());
}

#[test]
fn a_nul_byte_in_a_path_is_refused_not_reported_missing() {
    let (_dir, scope) = fixture();
    let error = scope.resolve("src/main\0.rs").unwrap_err();
    assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
}

#[test]
fn a_backslash_separated_parent_is_refused_on_every_platform() {
    let (_dir, scope) = fixture();
    let error = scope.resolve("src\\..\\..\\etc").unwrap_err();
    assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
}

#[cfg(windows)]
#[test]
fn a_dots_only_segment_is_refused_not_reported_missing_on_windows() {
    let (_dir, scope) = fixture();
    let error = scope.resolve("src/.../x").unwrap_err();
    assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
}

#[test]
fn an_absolute_path_is_refused_even_inside_the_root() {
    let (_dir, scope) = fixture();
    let inside = scope.root().join("src/main.rs");
    let error = scope.resolve(inside.to_str().unwrap()).unwrap_err();
    assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
}

fn links_pointing_out_of_the_root_are_refused_and_not_listed(kind: LinkKind) {
    let (_dir, scope) = fixture();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "secret.txt", b"do not read");
    if !links::link_dir(kind, outside.path(), &scope.root().join("escape")).unwrap() {
        return;
    }
    // A junction cannot point at a file.
    let file_link = kind == LinkKind::Symlink;
    if file_link
        && !links::link_file(
            &outside.path().join("secret.txt"),
            &scope.root().join("secret-link.txt"),
        )
        .unwrap()
    {
        return;
    }

    assert!(
        matches!(
            scope.resolve("escape/secret.txt").unwrap_err(),
            AppError::PermissionDenied(_)
        ),
        "a {kind} out of the root must be refused"
    );
    if file_link {
        assert!(fs::read_file(&scope, "secret-link.txt").is_err());
    }
    let listing = fs::list_dir(&scope, "").unwrap();
    assert!(
        listing
            .entries
            .iter()
            .all(|entry| entry.name != "escape" && entry.name != "secret-link.txt"),
        "a {kind} out of the root must not be listed"
    );
    assert!(
        search_paths(&scope, "do not read").is_empty(),
        "a search must not follow a {kind} out of the root"
    );
}

#[test]
fn a_symlink_pointing_out_of_the_root_is_refused_and_not_listed() {
    links_pointing_out_of_the_root_are_refused_and_not_listed(LinkKind::Symlink);
}

#[cfg(windows)]
#[test]
fn a_junction_pointing_out_of_the_root_is_refused_and_not_listed() {
    links_pointing_out_of_the_root_are_refused_and_not_listed(LinkKind::Junction);
}

fn a_link_staying_inside_the_root_resolves(kind: LinkKind) {
    let (_dir, scope) = fixture();
    if !links::link_dir(kind, &scope.root().join("src"), &scope.root().join("alias")).unwrap() {
        return;
    }
    let resolved = scope.resolve("alias/main.rs").unwrap();
    assert_eq!(resolved.relative, "alias/main.rs", "{kind}");
    assert!(resolved.canonical.starts_with(scope.root()), "{kind}");
}

#[test]
fn a_symlink_staying_inside_the_root_resolves() {
    a_link_staying_inside_the_root_resolves(LinkKind::Symlink);
}

#[cfg(windows)]
#[test]
fn a_junction_staying_inside_the_root_resolves() {
    a_link_staying_inside_the_root_resolves(LinkKind::Junction);
}

#[test]
fn the_root_must_be_an_existing_absolute_directory() {
    let (_dir, scope) = fixture();
    assert!(Scope::open("relative/path").is_err());
    assert!(Scope::open(scope.root().join("README.md").to_str().unwrap()).is_err());
    assert!(Scope::open(scope.root().join("missing").to_str().unwrap()).is_err());
}

#[test]
fn listing_flags_ignored_entries_sorts_dirs_first_and_hides_git() {
    let (_dir, scope) = fixture();
    let listing = fs::list_dir(&scope, "").unwrap();
    assert_eq!(listing.path, "");
    let names: Vec<(&str, bool)> = listing
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.ignored))
        .collect();
    assert_eq!(
        names,
        vec![
            ("src", false),
            ("target", true),
            (".gitignore", false),
            ("build.log", true),
            ("logo.png", false),
            ("README.md", false),
        ]
    );
    assert_eq!(listing.entries[0].kind, ExplorerEntryKind::Directory);
    assert_eq!(listing.entries[0].size, None);
    assert!(listing.entries[2].size.is_some());
}

#[test]
fn children_of_an_ignored_directory_are_ignored() {
    let (_dir, scope) = fixture();
    let listing = fs::list_dir(&scope, "target/debug").unwrap();
    assert_eq!(listing.path, "target/debug");
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].path, "target/debug/out.rs");
    assert!(listing.entries[0].ignored);

    let clean = fs::list_dir(&scope, "./src/").unwrap();
    assert_eq!(clean.path, "src");
    assert!(clean.entries.iter().all(|entry| !entry.ignored));
}

#[test]
fn search_skips_ignored_and_binary_files() {
    let (_dir, scope) = fixture();
    assert_eq!(
        search_paths(&scope, "fn main"),
        vec!["README.md", "src/lib/util.rs", "src/main.rs"]
    );
}

#[test]
fn search_reports_line_column_and_respects_the_prefix() {
    let (_dir, scope) = fixture();
    let result = fs::search(
        &scope,
        &SearchRequest {
            query: r"println!\(",
            regex: true,
            path_prefix: Some("src"),
            max_results: 10,
        },
    )
    .unwrap();
    assert_eq!(result.matches.len(), 1);
    let found = &result.matches[0];
    assert_eq!(
        (found.path.as_str(), found.line, found.column),
        ("src/main.rs", 2, 5)
    );
    assert_eq!(found.preview, "println!(\"hello\");");
    assert!(!result.truncated);

    let outside = fs::search(
        &scope,
        &SearchRequest {
            query: "x",
            regex: false,
            path_prefix: Some("../"),
            max_results: 10,
        },
    );
    assert!(outside.is_err());
}

/// Search read each file only to its first megabyte, so a match further in
/// was never found. Files are streamed to their last line.
#[test]
fn search_reads_a_large_file_to_its_last_line() {
    let dir = tempfile::tempdir().unwrap();
    let mut big = "filler line\n".repeat(200_000).into_bytes();
    big.extend_from_slice(b"the needle is here\n");
    write(dir.path(), "big.txt", &big);
    let scope = Scope::open(dir.path().to_str().unwrap()).unwrap();
    let result = fs::search(
        &scope,
        &SearchRequest {
            query: "needle",
            regex: false,
            path_prefix: None,
            max_results: 10,
        },
    )
    .unwrap();
    assert_eq!(result.matches.len(), 1);
    assert_eq!(result.matches[0].line, 200_001);
}

/// Matches past the ones a result can show are counted, so the tool says
/// how many more there are instead of "there may be more".
#[test]
fn search_counts_the_matches_past_those_kept() {
    let (_dir, scope) = fixture();
    let (result, more) = fs::search_counting(
        &scope,
        &SearchRequest {
            query: "fn",
            regex: false,
            path_prefix: None,
            max_results: 1,
        },
        WalkBounds::default(),
    )
    .unwrap();
    assert_eq!(result.matches.len(), 1);
    assert_eq!(more, 3, "README, main.rs and util.rs's two lines hold four");
    assert!(!result.truncated);
}

#[test]
fn search_bounds_set_truncated() {
    let (_dir, scope) = fixture();
    let capped = fs::search(
        &scope,
        &SearchRequest {
            query: "fn",
            regex: false,
            path_prefix: None,
            max_results: 1,
        },
    )
    .unwrap();
    assert_eq!(capped.matches.len(), 1);
    assert!(capped.truncated);

    let few_files = fs::search_with_bounds(
        &scope,
        &SearchRequest {
            query: "zzz-not-there",
            regex: false,
            path_prefix: None,
            max_results: 10,
        },
        WalkBounds {
            max_files: 1,
            time_budget: Duration::from_secs(2),
        },
    )
    .unwrap();
    assert!(few_files.truncated);
    assert_eq!(few_files.files_scanned, 1);
}

#[test]
fn search_rejects_an_empty_query_and_a_bad_regex() {
    let (_dir, scope) = fixture();
    let request = |query, regex| SearchRequest {
        query,
        regex,
        path_prefix: None,
        max_results: 10,
    };
    assert!(fs::search(&scope, &request("  ", false)).is_err());
    assert!(fs::search(&scope, &request("(unclosed", true)).is_err());
    // The same text as a literal is fine.
    assert!(fs::search(&scope, &request("(unclosed", false)).is_ok());
}

#[test]
fn binary_and_oversized_files_carry_no_text() {
    let (_dir, scope) = fixture();
    let png = fs::read_file(&scope, "logo.png").unwrap();
    assert!(png.binary);
    assert!(png.text.is_none());

    let big = vec![b'a'; fs::MAX_TEXT_BYTES as usize + 1];
    write(scope.root(), "big.txt", &big);
    let large = fs::read_file(&scope, "big.txt").unwrap();
    assert!(large.too_large);
    assert!(!large.binary);
    assert!(large.text.is_none());
    assert_eq!(large.size_bytes, fs::MAX_TEXT_BYTES + 1);
}

#[test]
fn reading_a_text_file_counts_lines_and_names_the_language() {
    let (_dir, scope) = fixture();
    let file = fs::read_file(&scope, "src/main.rs").unwrap();
    assert_eq!(file.path, "src/main.rs");
    assert_eq!(file.line_count, 3);
    assert_eq!(file.language.as_deref(), Some("rust"));
    assert!(file.text.unwrap().starts_with("fn main()"));
    assert!(fs::read_file(&scope, "src").is_err());
}

#[test]
fn find_files_matches_substrings_and_globs_and_skips_ignored() {
    let (_dir, scope) = fixture();
    let mut by_glob = fs::find_files(&scope, "*.rs", 50).unwrap().paths;
    by_glob.sort();
    assert_eq!(by_glob, vec!["src/lib/util.rs", "src/main.rs"]);
    assert_eq!(
        fs::find_files(&scope, "UTIL", 50).unwrap().paths,
        vec!["src/lib/util.rs"]
    );
    assert_eq!(
        fs::find_files(&scope, "src/**/*.rs", 50)
            .unwrap()
            .paths
            .len(),
        2
    );
    assert!(fs::find_files(&scope, "out.rs", 50)
        .unwrap()
        .paths
        .is_empty());
}

mod model_tools {
    use super::*;
    use crate::features::explorer::file_refs::FileNames;
    use crate::features::explorer::{prompt, tools};
    use lattice_core::application::contracts::explorer::{ExplorerFocusDto, ExplorerLineRangeDto};
    use lattice_core::application::contracts::tools::explorer as explorer_tools;
    use lattice_core::application::contracts::tools::FunctionCall;
    use lattice_core::application::ports::conversation_names::ConversationNames;
    use lattice_core::application::services::model_contract::kept::{KeptNames, TurnNames};
    use lattice_core::application::services::model_contract::shown::Record;
    use serde_json::json;
    use std::sync::Arc;

    fn names() -> FileNames {
        FileNames::new(Arc::new(TurnNames::unstored()))
    }

    /// A conversation's names that hold nothing yet and refuse to keep more.
    struct Refusing;

    #[async_trait::async_trait]
    impl ConversationNames for Refusing {
        async fn names(&self, _: &str) -> lattice_core::shared::Result<Vec<Record>> {
            Ok(Vec::new())
        }

        async fn keep(&self, _: &str, _: usize, _: &[Record]) -> lattice_core::shared::Result<()> {
            Err(AppError::InternalError(
                "the names were not kept".to_owned(),
            ))
        }
    }

    /// The block names the open file; a name that cannot be kept fails the
    /// turn rather than leaving a reply that points at a name no later turn
    /// can read back.
    #[tokio::test]
    async fn a_block_whose_names_cannot_be_kept_fails_the_turn() {
        let (_dir, scope) = fixture();
        numbered_file(&scope, "src/long.txt", 5);
        let focus = ExplorerFocusDto {
            open_path: Some("src/long.txt".to_owned()),
            selection: None,
        };
        let names = KeptNames::new(Arc::new(Refusing))
            .open("conversation")
            .await
            .unwrap();
        let turn = prompt::ExplorerTurn::with_index(scope, Some(focus), None, names);
        let error = turn.context_block(20_000, true, None).await.unwrap_err();
        assert!(
            error.to_string().contains("the names were not kept"),
            "{error}"
        );
    }

    fn numbered_file(scope: &Scope, relative: &str, lines: u32) {
        let text: String = (1..=lines).map(|n| format!("line {n}\n")).collect();
        write(scope.root(), relative, text.as_bytes());
    }

    #[test]
    fn read_file_returns_numbered_lines_and_says_how_to_read_on() {
        let (_dir, scope) = fixture();
        numbered_file(&scope, "src/long.txt", 1000);
        let first = tools::run(
            &scope,
            &names(),
            "read_file",
            &json!({"path": "src/long.txt"}),
            1_000_000,
        )
        .unwrap();
        // A room that holds the whole file gets the whole file.
        assert!(
            first.starts_with("[f1] src/long.txt · lines 1–1000 of 1000\n"),
            "{first:.200}"
        );
        assert!(first.contains("   1│ line 1\n"));
        assert!(first.contains("1000│ line 1000\n"));
        assert!(first.ends_with("[End of file.]"));

        // Numbers as strings, as small local models often write them.
        let tail = tools::run(
            &scope,
            &names(),
            "read_file",
            &json!({"path": "src/long.txt", "start_line": "995", "end_line": 2000}),
            1_000_000,
        )
        .unwrap();
        assert!(tail.contains("lines 995–1000 of 1000"), "{tail}");
        assert!(tail.ends_with("[End of file.]"));
    }

    /// A file over the viewer's 2 MiB is read as a stream, a window at a time.
    #[test]
    fn read_file_streams_a_file_too_large_to_load() {
        let (_dir, scope) = fixture();
        let line = "x".repeat(99);
        let lines = (fs::MAX_TEXT_BYTES as usize / 100) + 500;
        let text: String = (1..=lines).map(|n| format!("{line}{}\n", n % 10)).collect();
        write(scope.root(), "huge.log", text.as_bytes());
        let window = tools::run(
            &scope,
            &names(),
            "read_file",
            &json!({"path": "huge.log", "start_line": lines - 1}),
            10_000,
        )
        .unwrap();
        assert!(
            window.starts_with(&format!(
                "[f1] huge.log · lines {}–{lines} of {lines}\n",
                lines - 1
            )),
            "{window:.200}"
        );
        assert!(window.ends_with("[End of file.]"));
    }

    #[test]
    fn read_file_cuts_at_a_line_when_the_allowance_is_small() {
        let (_dir, scope) = fixture();
        numbered_file(&scope, "notes.txt", 300);
        let cut = tools::run(
            &scope,
            &names(),
            "read_file",
            &json!({"path": "notes.txt"}),
            900,
        )
        .unwrap();
        assert!(cut.chars().count() <= 900, "{}", cut.chars().count());
        let shown = cut.lines().filter(|line| line.contains('│')).count() as u32;
        assert!(shown > 0 && shown < 300);
        assert!(
            cut.contains(&format!("[Lines {}–300 not shown.]", shown + 1)),
            "{cut}"
        );
        assert!(!cut.contains("start_line"), "{cut}");
    }

    /// A read that stopped carries the call that reads on as data, and its
    /// text asks the model for no line number.
    #[tokio::test]
    async fn a_cut_read_carries_the_call_that_reads_on() {
        let (_dir, scope) = fixture();
        numbered_file(&scope, "notes.txt", 300);
        let call = FunctionCall::new(
            "c1".to_string(),
            "read_file",
            json!({"path": "notes.txt", "end_line": 250}),
        );
        let result = tools::execute(&scope, &names(), call, 900).await.unwrap();
        let data = result.data.unwrap();
        let text = data["text"].as_str().unwrap();
        let shown = text.lines().filter(|line| line.contains('│')).count() as u64;
        assert_eq!(data["read_on"]["tool"], "read_file");
        assert_eq!(
            data["read_on"]["arguments"],
            json!({"path": "notes.txt", "start_line": shown + 1, "end_line": 250})
        );
        assert!(!text.contains("start_line"), "{text}");

        let whole = FunctionCall::new("c2".to_string(), "read_file", json!({"path": "notes.txt"}));
        let rest = tools::execute(&scope, &names(), whole, 1_000_000)
            .await
            .unwrap();
        assert!(rest.data.unwrap().is_string());
    }

    #[test]
    fn folder_tools_refuse_escapes_and_report_binary_files() {
        let (_dir, scope) = fixture();
        assert!(tools::run(
            &scope,
            &names(),
            "read_file",
            &json!({"path": "../etc/passwd"}),
            10_000
        )
        .is_err());
        assert!(tools::run(
            &scope,
            &names(),
            "read_file",
            &json!({"path": "/etc/passwd"}),
            10_000
        )
        .is_err());
        assert!(tools::run(
            &scope,
            &names(),
            "read_file",
            &json!({"path": "logo.png"}),
            10_000
        )
        .unwrap_err()
        .to_string()
        .contains("binary"));
    }

    #[test]
    fn list_directory_leaves_ignored_entries_out_and_reads_slash_as_the_root() {
        let (_dir, scope) = fixture();
        let listing = tools::run(
            &scope,
            &names(),
            "list_directory",
            &json!({"path": "/"}),
            10_000,
        )
        .unwrap();
        assert!(listing.contains("src/\n"), "{listing}");
        assert!(listing.contains("README.md  ("));
        assert!(!listing.contains("target"));
        assert!(!listing.contains("build.log"));
        assert!(listing.contains("2 entries ignored by .gitignore left out"));
    }

    #[test]
    fn search_and_find_name_paths_and_lines() {
        let (_dir, scope) = fixture();
        let names = names();
        let found = tools::run(
            &scope,
            &names,
            "search_files",
            &json!({"query": "println"}),
            10_000,
        )
        .unwrap();
        assert!(
            found.contains("[f1] src/main.rs:2: println!(\"hello\");"),
            "{found}"
        );
        let files = tools::run(
            &scope,
            &names,
            "find_files",
            &json!({"pattern": "*.rs"}),
            10_000,
        )
        .unwrap();
        assert!(
            files.contains("[f1] src/main.rs") && files.contains("src/lib/util.rs"),
            "{files}"
        );
    }

    #[test]
    fn each_tool_result_names_its_file_and_the_same_file_keeps_its_name() {
        let (_dir, scope) = fixture();
        let names = names();
        let run = |tool: &str, arguments: serde_json::Value| {
            tools::run(&scope, &names, tool, &arguments, 10_000).unwrap()
        };
        let found = run("find_files", json!({"pattern": "util"}));
        assert!(found.contains("[f1] src/lib/util.rs"), "{found}");
        let read = run("read_file", json!({"path": "src/main.rs"}));
        assert!(read.starts_with("[f2] src/main.rs · lines 1–"), "{read}");
        let again = run("read_file", json!({"path": "src/lib/util.rs"}));
        assert!(again.starts_with("[f1] src/lib/util.rs · lines"), "{again}");
        let searched = run("search_files", json!({"query": "println"}));
        assert!(searched.contains("[f2] src/main.rs:2:"), "{searched}");
        let listing = run("list_directory", json!({"path": "/"}));
        assert!(!listing.contains("[f"), "{listing}");
    }

    #[test]
    fn a_name_given_in_one_turn_is_in_the_next_turns_legend() {
        let (_dir, scope) = fixture();
        let names = Arc::new(TurnNames::unstored());
        let first = FileNames::new(Arc::clone(&names));
        tools::run(
            &scope,
            &first,
            "read_file",
            &json!({"path": "src/main.rs"}),
            10_000,
        )
        .unwrap();
        let next = FileNames::new(names);
        let block = prompt::render_context(
            &scope,
            &next,
            None,
            20_000,
            true,
            false,
            &prompt::FolderPassages::default(),
        )
        .unwrap();
        assert!(
            block.contains("Files named so far in this conversation:\n[f1] src/main.rs\n"),
            "{block}"
        );
    }

    #[test]
    fn step_labels_are_plain() {
        assert_eq!(
            explorer_tools::activity_label("read_file", &json!({"path": "src/foo.rs"})),
            "Read src/foo.rs from line 1"
        );
        assert_eq!(
            explorer_tools::activity_label(
                "read_file",
                &json!({"path": "src/foo.rs", "start_line": 10, "end_line": 24})
            ),
            "Read src/foo.rs 10–24"
        );
        assert_eq!(
            explorer_tools::activity_label("search_files", &json!({"query": "fn main"})),
            "Searched for \"fn main\""
        );
        assert_eq!(
            explorer_tools::activity_label("list_directory", &json!({})),
            "Listed the folder"
        );
    }

    #[test]
    fn the_prompt_block_carries_the_selection_with_line_numbers_and_the_rule() {
        let (_dir, scope) = fixture();
        numbered_file(&scope, "src/long.txt", 50);
        let focus = ExplorerFocusDto {
            open_path: Some("src/long.txt".to_string()),
            selection: Some(ExplorerLineRangeDto {
                start_line: 10,
                end_line: 12,
            }),
        };
        let block = prompt::render_context(
            &scope,
            &names(),
            Some(&focus),
            20_000,
            true,
            false,
            &prompt::FolderPassages::default(),
        )
        .unwrap();
        assert!(
            block.contains("Top level: src/, .gitignore, logo.png, README.md"),
            "{block}"
        );
        assert!(block.contains("selected lines 10–12"), "{block}");
        assert!(
            block.contains("  10│ line 10\n  11│ line 11\n  12│ line 12\n"),
            "{block}"
        );
        assert!(!block.contains("line 13"));
        assert!(block.contains("[f2:10-24]"));
        assert!(
            block.contains("Open file: [f1] src/long.txt (50 lines). The user selected lines"),
            "{block}"
        );
        assert!(
            block.contains("Files named so far in this conversation:\n[f1] src/long.txt\n"),
            "{block}"
        );
        assert!(block.contains("read_file"));
    }

    #[test]
    fn a_focus_outside_the_folder_is_dropped_without_a_word() {
        let (_dir, scope) = fixture();
        for open_path in ["../outside.txt", "missing.rs", "/etc/hosts"] {
            let focus = ExplorerFocusDto {
                open_path: Some(open_path.to_string()),
                selection: None,
            };
            let block = prompt::render_context(
                &scope,
                &names(),
                Some(&focus),
                20_000,
                false,
                false,
                &prompt::FolderPassages::default(),
            )
            .unwrap();
            assert!(!block.contains("Open file"), "{open_path}: {block}");
            assert!(block.contains("You cannot open other files this turn"));
        }
    }

    #[test]
    fn the_open_file_is_cut_to_the_budget_and_says_so() {
        let (_dir, scope) = fixture();
        numbered_file(&scope, "big.txt", 5_000);
        let focus = ExplorerFocusDto {
            open_path: Some("big.txt".to_string()),
            selection: None,
        };
        let block = prompt::render_context(
            &scope,
            &names(),
            Some(&focus),
            3_000,
            true,
            false,
            &prompt::FolderPassages::default(),
        )
        .unwrap();
        assert!(block.len() <= 3_000, "{}", block.len());
        assert!(
            block.contains("not shown for length. read_file reads on from line"),
            "{block}"
        );
    }
}

/// What a line reference in an answer meant, when it is not a path as written.
#[test]
fn a_cited_path_is_located_without_discarding_its_folders() {
    let (dir, scope) = fixture();
    write(dir.path(), "contracts/effect_api.hpp", b"// api\n");
    write(
        dir.path(),
        "modules/engine/include/util.rs",
        b"// another util\n",
    );

    // As written, when it is there.
    assert_eq!(
        fs::locate_file(&scope, "src/main.rs").unwrap(),
        ["src/main.rs"]
    );
    assert_eq!(
        fs::locate_file(&scope, "./src/main.rs").unwrap(),
        ["src/main.rs"]
    );
    let absolute = format!("{}/src/main.rs", scope.root_string());
    assert_eq!(fs::locate_file(&scope, &absolute).unwrap(), ["src/main.rs"]);

    // The name alone, or a path that lost its first folders.
    assert_eq!(
        fs::locate_file(&scope, "effect_api.hpp").unwrap(),
        ["contracts/effect_api.hpp"]
    );
    assert_eq!(
        fs::locate_file(&scope, "lib/util.rs").unwrap(),
        ["src/lib/util.rs"],
        "a path ending excludes unrelated files with the same name"
    );
    assert_eq!(
        fs::locate_file(&scope, "UTIL.RS").unwrap(),
        ["src/lib/util.rs", "modules/engine/include/util.rs"],
        "shortest first, case ignored"
    );

    // Missing intermediate folders are fine; invented folders are not.
    assert_eq!(
        fs::locate_file(&scope, "engine/util.rs").unwrap(),
        ["modules/engine/include/util.rs"]
    );
    assert!(fs::locate_file(&scope, "engine/effect_api.hpp")
        .unwrap()
        .is_empty());
    assert!(fs::locate_file(&scope, "out.rs").unwrap().is_empty());
    assert!(fs::locate_file(&scope, "missing.cpp").unwrap().is_empty());
    assert!(fs::locate_file(&scope, "  ").unwrap().is_empty());
}

#[test]
fn locate_file_crash_reference_excludes_other_mod_files() {
    let (_dir, scope) = fixture();
    let crash = "src-tauri/src/infrastructure/crash/mod.rs";
    write(scope.root(), crash, b"// crash handler\n");
    for index in 0..30 {
        write(
            scope.root(),
            &format!("modules/other{index}/mod.rs"),
            b"// unrelated\n",
        );
    }
    // Even plausible but weaker abbreviations cannot dilute an exact ending.
    write(scope.root(), "src/crash/helpers/mod.rs", b"// helpers\n");
    write(
        scope.root(),
        "src/notcrash/mod.rs",
        b"// different folder\n",
    );
    for reference in [
        "crash/mod.rs",
        "CRASH/MOD.RS",
        "./crash//./mod.rs",
        r"crash\mod.rs",
    ] {
        assert_eq!(
            fs::locate_file(&scope, reference).unwrap(),
            [crash],
            "{reference}"
        );
    }
}

#[test]
fn locate_file_offers_only_genuinely_ambiguous_paths() {
    let (_dir, scope) = fixture();
    write(scope.root(), "src/crash/mod.rs", b"// app\n");
    write(scope.root(), "tests/crash/mod.rs", b"// tests\n");
    write(
        scope.root(),
        "src/crash/helpers/mod.rs",
        b"// weaker match\n",
    );
    write(scope.root(), "api/http/mod.rs", b"// unrelated\n");
    assert_eq!(
        fs::locate_file(&scope, "crash/mod.rs").unwrap(),
        ["src/crash/mod.rs", "tests/crash/mod.rs"]
    );
    // A complete path still wins immediately.
    assert_eq!(
        fs::locate_file(&scope, "src/crash/mod.rs").unwrap(),
        ["src/crash/mod.rs"]
    );
}

#[test]
fn locate_file_abbreviations_require_every_component_in_order() {
    let (_dir, scope) = fixture();
    write(
        scope.root(),
        "src-tauri/src/infrastructure/crash/mod.rs",
        b"// app\n",
    );
    write(
        scope.root(),
        "src-tauri/src/features/chat/mod.rs",
        b"// unrelated\n",
    );
    for reference in [
        "src/crash/mod.rs",
        "src-tauri/crash/mod.rs",
        "src-tauri/infrastructure/mod.rs",
    ] {
        assert_eq!(
            fs::locate_file(&scope, reference).unwrap(),
            ["src-tauri/src/infrastructure/crash/mod.rs"],
            "{reference}"
        );
    }
    for reference in [
        "crash/src/mod.rs",
        "infra/crash/mod.rs",
        "src/crash/crash/mod.rs",
        "missing/mod.rs",
    ] {
        assert!(
            fs::locate_file(&scope, reference).unwrap().is_empty(),
            "{reference}"
        );
    }
    write(
        scope.root(),
        "src/lib/crash/mod.rs",
        b"// another matching abbreviation\n",
    );
    assert_eq!(
        fs::locate_file(&scope, "src/crash/mod.rs").unwrap(),
        [
            "src/lib/crash/mod.rs",
            "src-tauri/src/infrastructure/crash/mod.rs"
        ]
    );
}

#[test]
fn locate_file_keeps_dotfiles_and_refuses_parent_components() {
    let (_dir, scope) = fixture();
    write(scope.root(), "config/.env", b"EXAMPLE=1\n");
    write(scope.root(), "config/env", b"not the dotfile\n");
    assert_eq!(fs::locate_file(&scope, ".env").unwrap(), ["config/.env"]);
    for reference in ["../main.rs", "src/../main.rs"] {
        assert!(matches!(
            fs::locate_file(&scope, reference),
            Err(AppError::PermissionDenied(_))
        ));
    }
}

#[test]
fn locate_file_does_not_auto_open_a_match_from_an_incomplete_search() {
    let (_dir, scope) = fixture();
    let result = fs::locate_file_with_bounds(
        &scope,
        "main.rs",
        WalkBounds {
            max_files: 0,
            ..WalkBounds::default()
        },
    );
    assert!(result.unwrap_err().to_string().contains("search limit"));
    // Exact paths do not depend on walking the folder.
    assert_eq!(
        fs::locate_file_with_bounds(
            &scope,
            "src/main.rs",
            WalkBounds {
                max_files: 0,
                ..WalkBounds::default()
            }
        )
        .unwrap(),
        ["src/main.rs"]
    );
}

/// A file with no newline streams in pieces, each part of line 1 and never
/// longer than a piece, and nothing of it is lost.
#[test]
fn a_newline_free_file_streams_in_bounded_pieces() {
    let dir = tempfile::tempdir().unwrap();
    // Two-byte characters, so a piece boundary would fall mid-character.
    let text = "é".repeat(fs::LINE_PIECE_BYTES * 2);
    write(dir.path(), "one-line.txt", text.as_bytes());
    let scope = Scope::open(dir.path().to_str().unwrap()).unwrap();

    let mut pieces: Vec<(u32, String)> = Vec::new();
    let total = fs::scan_lines(&scope, "one-line.txt", &mut |number, piece| {
        pieces.push((number, piece.to_string()));
        true
    })
    .unwrap();
    assert_eq!(total, 1);
    assert!(pieces.len() > 1);
    assert!(pieces
        .iter()
        .all(|(number, piece)| *number == 1 && piece.len() <= fs::LINE_PIECE_BYTES));
    let joined: String = pieces.into_iter().map(|(_, piece)| piece).collect();
    assert_eq!(joined, text, "no character split or replaced");
}

/// A match in a later piece of a very long line reports its true column.
#[test]
fn search_in_a_very_long_line_reports_the_true_column() {
    let dir = tempfile::tempdir().unwrap();
    let before = "x".repeat(fs::LINE_PIECE_BYTES + 10);
    write(
        dir.path(),
        "long.txt",
        format!("{before}needle\n").as_bytes(),
    );
    let scope = Scope::open(dir.path().to_str().unwrap()).unwrap();
    let result = fs::search(
        &scope,
        &SearchRequest {
            query: "needle",
            regex: false,
            path_prefix: None,
            max_results: 10,
        },
    )
    .unwrap();
    assert_eq!(result.matches.len(), 1);
    assert_eq!(result.matches[0].line, 1);
    assert_eq!(result.matches[0].column as usize, before.len() + 1);
}

/// Explaining the folder draws on what no passage holds, so its template does
/// not ask for a citation on every statement; bracketed labels stay for the
/// labelled library and web passages.
#[test]
fn the_folder_template_cites_only_numbered_passages() {
    use super::prompt::{FOLDER_POLICY, FOLDER_TEMPLATE};
    assert_eq!(FOLDER_POLICY.evidence_template, Some(FOLDER_TEMPLATE));
    assert!(!FOLDER_TEMPLATE.contains("Cite every factual statement"));
    assert!(!FOLDER_TEMPLATE.contains("using only the provided context"));
    assert!(FOLDER_TEMPLATE.contains(
        "Bracketed labels like [s1] belong only to the labelled library or web passages"
    ));
    assert!(FOLDER_TEMPLATE.contains("{context}") && FOLDER_TEMPLATE.contains("{question}"));
    use sha2::{Digest, Sha256};
    assert_eq!(
        format!("{:x}", Sha256::digest(FOLDER_TEMPLATE)),
        "47b4ef6f1b2da4f1e209b8dcede0fb8f7efd1154fa70c09e716605cce71f4d01",
        "the folder's template is as it was before the tutor, but for how it names passages and files"
    );
}

#[test]
fn a_cited_path_with_a_nul_byte_is_refused() {
    let (_dir, scope) = fixture();
    assert!(fs::locate_file(&scope, "src/main\0.rs").is_err());
}

#[cfg(windows)]
#[test]
fn a_cited_path_with_a_dots_only_segment_is_refused_on_windows() {
    let (_dir, scope) = fixture();
    assert!(fs::locate_file(&scope, ".../main.rs").is_err());
}
