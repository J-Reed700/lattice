//! The filter (design §7.3): patterns, each rule, the order the reasons come
//! in, and the guarantee that every file is shown or counted once.

use super::change::{ChangeKind, ChangeStatus, FileChange};
use super::error::GitReviewError;
use super::filter::{
    apply, FileFacts, Filter, Filtered, GlobMatcher, GlobPattern, HiddenReason, NoGlobs,
};
use super::generated::GeneratedReason;
use super::path::RepoPath;
use super::viewed::Viewed;
use proptest::prelude::*;
use std::cell::Cell;
use std::collections::BTreeSet;

fn change(path: &str) -> FileChange {
    FileChange {
        path: RepoPath::parse(path).unwrap(),
        old_path: None,
        status: ChangeStatus::Modified,
        old: None,
        new: None,
        stats: None,
        whitespace_only: None,
        binary: false,
        generated: None,
        language: None,
    }
}

fn glob(pattern: &str) -> GlobPattern {
    GlobPattern::parse(pattern).unwrap()
}

fn no_facts(_: &FileChange) -> FileFacts {
    FileFacts::default()
}

/// A matcher that answers `answer` and counts how often it was asked.
struct Counting {
    answer: bool,
    asked: Cell<u32>,
}

impl Counting {
    fn new(answer: bool) -> Self {
        Self {
            answer,
            asked: Cell::new(0),
        }
    }
}

impl GlobMatcher for Counting {
    fn is_match(&self, _path: &RepoPath) -> bool {
        self.asked.set(self.asked.get() + 1);
        self.answer
    }
}

fn paths<'f>(filtered: &Filtered<'f>) -> Vec<&'f str> {
    filtered
        .shown
        .iter()
        .map(|file| file.path.as_str())
        .collect()
}

fn run<'f>(filter: &Filter, files: &'f [FileChange]) -> Filtered<'f> {
    apply(filter, &NoGlobs, &NoGlobs, files, no_facts)
}

// ---- GlobPattern ----------------------------------------------------------------

#[test]
fn a_pattern_is_trimmed_and_kept() {
    assert_eq!(glob("  src/**/*.rs \n").as_str(), "src/**/*.rs");
    assert_eq!(glob("!keep.txt").to_string(), "!keep.txt");
}

#[test]
fn a_pattern_cannot_be_empty_or_hold_a_nul() {
    for bad in ["", "   ", "\n\t"] {
        assert!(
            matches!(
                GlobPattern::parse(bad),
                Err(GitReviewError::InvalidGlob { .. })
            ),
            "{bad:?}"
        );
    }
    assert!(GlobPattern::parse("a\0b").is_err());
    let message = GlobPattern::parse("").unwrap_err().to_string();
    assert!(message.contains("empty"), "{message}");
}

#[test]
fn a_pattern_may_be_512_characters_and_no_more() {
    assert!(GlobPattern::parse(&"a".repeat(512)).is_ok());
    let long = "a".repeat(513);
    let err = GlobPattern::parse(&long).unwrap_err();
    assert!(err.to_string().contains("512"), "{err}");
    // The error does not echo the whole thing back.
    assert!(err.to_string().len() < 200, "{}", err.to_string().len());
    // Characters, not bytes: 512 two-byte characters are fine.
    assert!(GlobPattern::parse(&"é".repeat(512)).is_ok());
    assert!(GlobPattern::parse(&"é".repeat(513)).is_err());
}

#[test]
fn a_pattern_cannot_start_with_a_hash_which_gitignore_reads_as_a_comment() {
    for comment in ["#x", "#", "# note", "  #x  ", "#!x"] {
        let err = GlobPattern::parse(comment).unwrap_err();
        assert!(
            matches!(err, GitReviewError::InvalidGlob { .. }),
            "{comment:?}"
        );
        // The message says what to write instead.
        assert!(err.to_string().contains("\\#"), "{err}");
        assert!(err.to_string().contains("comment"), "{err}");
    }
    // Escaped, or with the hash anywhere but first, it is a pattern.
    assert_eq!(glob("\\#x").as_str(), "\\#x");
    assert_eq!(glob("a#b").as_str(), "a#b");
    assert_eq!(glob("src/#tmp#").as_str(), "src/#tmp#");
    assert_eq!(glob("!#x").as_str(), "!#x");
}

#[test]
fn a_pattern_is_a_negation_when_it_starts_with_a_bang() {
    assert!(glob("!keep.rs").is_negation());
    assert!(!glob("keep.rs").is_negation());
    assert!(!glob("\\!keep.rs").is_negation());
}

#[test]
fn a_list_of_only_negations_matches_nothing_and_is_refused() {
    for only_negations in [vec!["!a"], vec!["!a", "!b/**"], vec!["!*.rs"]] {
        let patterns: Vec<GlobPattern> = only_negations.iter().map(|p| glob(p)).collect();
        let err = GlobPattern::check_list(&patterns).unwrap_err();
        assert!(
            matches!(err, GitReviewError::Refused(_)),
            "{only_negations:?}"
        );
        assert!(err.to_string().contains("doesn't start with !"), "{err}");
    }
}

#[test]
fn a_list_with_one_positive_pattern_or_none_at_all_is_fine() {
    for fine in [
        vec![],
        vec!["a"],
        vec!["a", "!b"],
        vec!["!b", "a"],
        vec!["!a", "!b", "c/**"],
        vec!["\\!literal"],
    ] {
        let patterns: Vec<GlobPattern> = fine.iter().map(|p| glob(p)).collect();
        assert_eq!(GlobPattern::check_list(&patterns), Ok(()), "{fine:?}");
    }
}

#[test]
fn a_filter_is_valid_when_both_its_lists_are() {
    assert_eq!(Filter::default().validate(), Ok(()));
    let fine = Filter {
        include: vec![glob("src/**"), glob("!src/gen/**")],
        exclude: vec![glob("*.snap")],
        ..Filter::default()
    };
    assert_eq!(fine.validate(), Ok(()));
    // Include of only negations would hide every file.
    let hides_everything = Filter {
        include: vec![glob("!src/gen/**")],
        ..Filter::default()
    };
    assert!(hides_everything.validate().is_err());
    // Exclude of only negations would exclude nothing, which is not what
    // whoever wrote it meant.
    let excludes_nothing = Filter {
        exclude: vec![glob("!keep.rs")],
        ..Filter::default()
    };
    assert!(excludes_nothing.validate().is_err());
}

#[test]
fn a_closure_is_a_matcher_and_no_globs_match_nothing() {
    let rust = |path: &RepoPath| path.as_str().ends_with(".rs");
    let file = RepoPath::parse("a.rs").unwrap();
    assert!(GlobMatcher::is_match(&rust, &file));
    assert!(!NoGlobs.is_match(&file));
}

// ---- the empty filter -------------------------------------------------------------

#[test]
fn the_default_filter_has_no_rules_and_shows_every_file() {
    let filter = Filter::default();
    assert!(filter.is_empty());
    assert_eq!(filter.rule_count(), 0);
    let mut odd = change("x/odd.bin");
    odd.binary = true;
    odd.generated = Some(GeneratedReason::Lockfile);
    odd.whitespace_only = Some(true);
    let files = vec![change("a.rs"), odd, change("z.md")];
    let filtered = run(&filter, &files);
    assert_eq!(paths(&filtered), ["a.rs", "x/odd.bin", "z.md"]);
    assert!(filtered.hidden_by.is_empty());
    assert_eq!(filtered.hidden(), 0);
}

#[test]
fn no_files_is_nothing_shown_and_nothing_hidden() {
    let filter = Filter {
        hide_generated: true,
        ..Filter::default()
    };
    let filtered = run(&filter, &[]);
    assert!(filtered.shown.is_empty() && filtered.hidden_by.is_empty());
}

// ---- each rule ----------------------------------------------------------------------

#[test]
fn statuses_keep_only_the_kinds_asked_for() {
    let mut added = change("new.rs");
    added.status = ChangeStatus::Added;
    let mut renamed = change("moved.rs");
    renamed.status = ChangeStatus::Renamed { similarity: 90 };
    let files = vec![added, change("edited.rs"), renamed];
    let filter = Filter {
        statuses: Some(BTreeSet::from([ChangeKind::Added, ChangeKind::Renamed])),
        ..Filter::default()
    };
    let filtered = run(&filter, &files);
    assert_eq!(paths(&filtered), ["new.rs", "moved.rs"]);
    assert_eq!(filtered.hidden_by.get(&HiddenReason::Status), Some(&1));
}

#[test]
fn an_empty_set_of_statuses_or_languages_shows_nothing() {
    let files = vec![change("a.rs"), change("b.rs")];
    let none_of_the_statuses = Filter {
        statuses: Some(BTreeSet::new()),
        ..Filter::default()
    };
    let filtered = run(&none_of_the_statuses, &files);
    assert!(filtered.shown.is_empty());
    assert_eq!(filtered.hidden_by.get(&HiddenReason::Status), Some(&2));
    let none_of_the_languages = Filter {
        languages: Some(BTreeSet::new()),
        ..Filter::default()
    };
    let filtered = run(&none_of_the_languages, &files);
    assert_eq!(filtered.hidden_by.get(&HiddenReason::Language), Some(&2));
    // Each counts as a rule: they are not "no filter".
    assert!(!none_of_the_statuses.is_empty() && !none_of_the_languages.is_empty());
}

#[test]
fn include_globs_keep_only_matching_paths_and_empty_means_everything() {
    let files = vec![change("src/a.rs"), change("docs/a.md")];
    let rust = |path: &RepoPath| path.as_str().ends_with(".rs");
    let filter = Filter {
        include: vec![glob("*.rs")],
        ..Filter::default()
    };
    let filtered = apply(&filter, &rust, &NoGlobs, &files, no_facts);
    assert_eq!(paths(&filtered), ["src/a.rs"]);
    assert_eq!(filtered.hidden_by.get(&HiddenReason::Path), Some(&1));

    // With no include patterns the matcher is never consulted, whatever it
    // would answer: an empty include means every path.
    let nothing = Counting::new(false);
    let filtered = apply(&Filter::default(), &nothing, &NoGlobs, &files, no_facts);
    assert_eq!(filtered.shown.len(), 2);
    assert_eq!(nothing.asked.get(), 0);
}

#[test]
fn exclude_globs_hide_matching_paths_even_when_included() {
    let files = vec![
        change("src/a.rs"),
        change("src/gen/b.rs"),
        change("docs/c.md"),
    ];
    let rust = |path: &RepoPath| path.as_str().ends_with(".rs");
    let generated = |path: &RepoPath| path.as_str().contains("/gen/");
    let filter = Filter {
        include: vec![glob("*.rs")],
        exclude: vec![glob("**/gen/**")],
        ..Filter::default()
    };
    let filtered = apply(&filter, &rust, &generated, &files, no_facts);
    assert_eq!(paths(&filtered), ["src/a.rs"]);
    // The excluded and the not-included are both "path".
    assert_eq!(filtered.hidden_by.get(&HiddenReason::Path), Some(&2));

    // Exclude alone.
    let only_exclude = Filter {
        exclude: vec![glob("docs/**")],
        ..Filter::default()
    };
    let docs = |path: &RepoPath| path.as_str().starts_with("docs/");
    let filtered = apply(&only_exclude, &NoGlobs, &docs, &files, no_facts);
    assert_eq!(paths(&filtered), ["src/a.rs", "src/gen/b.rs"]);

    // With no exclude patterns, the exclude matcher is never consulted.
    let always = Counting::new(true);
    let filtered = apply(&Filter::default(), &NoGlobs, &always, &files, no_facts);
    assert_eq!(filtered.shown.len(), 3);
    assert_eq!(always.asked.get(), 0);
}

#[test]
fn globs_match_the_current_path_not_the_old_one() {
    let mut renamed = change("src/new.rs");
    renamed.old_path = Some(RepoPath::parse("lib/old.rs").unwrap());
    let files = vec![renamed];
    let in_lib = |path: &RepoPath| path.as_str().starts_with("lib/");
    let filter = Filter {
        include: vec![glob("lib/**")],
        ..Filter::default()
    };
    assert!(apply(&filter, &in_lib, &NoGlobs, &files, no_facts)
        .shown
        .is_empty());
}

#[test]
fn path_text_is_a_case_insensitive_substring_of_the_path_or_the_old_path() {
    let mut renamed = change("src/Widget.tsx");
    renamed.old_path = Some(RepoPath::parse("src/Gadget.tsx").unwrap());
    let files = vec![change("src/main.rs"), renamed, change("README.md")];
    let find = |text: &str| Filter {
        path_text: Some(text.to_owned()),
        ..Filter::default()
    };
    assert_eq!(paths(&run(&find("MAIN"), &files)), ["src/main.rs"]);
    assert_eq!(paths(&run(&find("widget"), &files)), ["src/Widget.tsx"]);
    // The old name finds the renamed file too.
    assert_eq!(paths(&run(&find("gadget"), &files)), ["src/Widget.tsx"]);
    assert_eq!(
        paths(&run(&find("src/"), &files)),
        ["src/main.rs", "src/Widget.tsx"]
    );
    let missed = run(&find("zzz"), &files);
    assert!(missed.shown.is_empty());
    assert_eq!(missed.hidden_by.get(&HiddenReason::PathText), Some(&3));
}

#[test]
fn blank_path_text_is_no_rule_and_surrounding_spaces_are_ignored() {
    let files = vec![change("a b.rs"), change("c.rs")];
    for blank in ["", "   "] {
        let filter = Filter {
            path_text: Some(blank.to_owned()),
            ..Filter::default()
        };
        assert!(filter.is_empty(), "{blank:?}");
        assert_eq!(run(&filter, &files).shown.len(), 2);
    }
    let padded = Filter {
        path_text: Some("  a b ".to_owned()),
        ..Filter::default()
    };
    assert_eq!(paths(&run(&padded, &files)), ["a b.rs"]);
}

#[test]
fn languages_keep_only_the_named_ones_and_never_a_file_with_none() {
    let mut rust = change("a.rs");
    rust.language = Some("Rust".to_owned());
    let mut ts = change("b.ts");
    ts.language = Some("TypeScript".to_owned());
    let unknown = change("c.xyz");
    let files = vec![rust, ts, unknown];
    let filter = Filter {
        languages: Some(BTreeSet::from(["Rust".to_owned()])),
        ..Filter::default()
    };
    let filtered = run(&filter, &files);
    assert_eq!(paths(&filtered), ["a.rs"]);
    assert_eq!(filtered.hidden_by.get(&HiddenReason::Language), Some(&2));
    // Names are matched as given.
    let lower = Filter {
        languages: Some(BTreeSet::from(["rust".to_owned()])),
        ..Filter::default()
    };
    assert!(run(&lower, &files).shown.is_empty());
}

#[test]
fn hide_generated_hides_files_with_a_generated_reason() {
    let mut lock = change("Cargo.lock");
    lock.generated = Some(GeneratedReason::Lockfile);
    let files = vec![lock, change("src/lib.rs")];
    let filter = Filter {
        hide_generated: true,
        ..Filter::default()
    };
    let filtered = run(&filter, &files);
    assert_eq!(paths(&filtered), ["src/lib.rs"]);
    assert_eq!(filtered.hidden_by.get(&HiddenReason::Generated), Some(&1));
}

#[test]
fn hide_whitespace_only_hides_only_files_known_to_be() {
    let mut known = change("a.rs");
    known.whitespace_only = Some(true);
    let mut not = change("b.rs");
    not.whitespace_only = Some(false);
    let unknown = change("c.rs");
    let files = vec![known, not, unknown];
    let filter = Filter {
        hide_whitespace_only: true,
        ..Filter::default()
    };
    let filtered = run(&filter, &files);
    assert_eq!(paths(&filtered), ["b.rs", "c.rs"]);
    assert_eq!(
        filtered.hidden_by.get(&HiddenReason::WhitespaceOnly),
        Some(&1)
    );
}

fn facts_by_name(file: &FileChange) -> FileFacts {
    match file.path.as_str() {
        "viewed.rs" => FileFacts {
            viewed: Viewed::Yes,
            ..FileFacts::default()
        },
        "changed.rs" => FileFacts {
            viewed: Viewed::ChangedSince,
            ..FileFacts::default()
        },
        "talked.rs" => FileFacts {
            discussions: 2,
            unresolved: 1,
            ..FileFacts::default()
        },
        "settled.rs" => FileFacts {
            discussions: 3,
            unresolved: 0,
            ..FileFacts::default()
        },
        _ => FileFacts::default(),
    }
}

fn named_files() -> Vec<FileChange> {
    [
        "viewed.rs",
        "changed.rs",
        "talked.rs",
        "settled.rs",
        "plain.rs",
    ]
    .into_iter()
    .map(change)
    .collect()
}

#[test]
fn hide_viewed_hides_only_what_is_viewed_at_its_current_version() {
    let files = named_files();
    let filter = Filter {
        hide_viewed: true,
        ..Filter::default()
    };
    let filtered = apply(&filter, &NoGlobs, &NoGlobs, &files, facts_by_name);
    // A file changed since it was viewed is still to be reviewed.
    assert_eq!(
        paths(&filtered),
        ["changed.rs", "talked.rs", "settled.rs", "plain.rs"]
    );
    assert_eq!(filtered.hidden_by.get(&HiddenReason::Viewed), Some(&1));
}

#[test]
fn with_discussions_only_and_with_unresolved_only_use_the_counts() {
    let files = named_files();
    let discussed = Filter {
        with_discussions_only: true,
        ..Filter::default()
    };
    let filtered = apply(&discussed, &NoGlobs, &NoGlobs, &files, facts_by_name);
    assert_eq!(paths(&filtered), ["talked.rs", "settled.rs"]);
    assert_eq!(
        filtered.hidden_by.get(&HiddenReason::NoDiscussions),
        Some(&3)
    );

    let open = Filter {
        with_unresolved_only: true,
        ..Filter::default()
    };
    let filtered = apply(&open, &NoGlobs, &NoGlobs, &files, facts_by_name);
    assert_eq!(paths(&filtered), ["talked.rs"]);
    assert_eq!(
        filtered.hidden_by.get(&HiddenReason::NoUnresolved),
        Some(&4)
    );
}

// ---- order and counting ----------------------------------------------------------------

/// Turns off the rule `reason` names.
fn disable(filter: &mut Filter, reason: HiddenReason) {
    match reason {
        HiddenReason::Status => filter.statuses = None,
        HiddenReason::Path => filter.include.clear(),
        HiddenReason::PathText => filter.path_text = None,
        HiddenReason::Language => filter.languages = None,
        HiddenReason::Generated => filter.hide_generated = false,
        HiddenReason::WhitespaceOnly => filter.hide_whitespace_only = false,
        HiddenReason::Viewed => filter.hide_viewed = false,
        HiddenReason::NoDiscussions => filter.with_discussions_only = false,
        HiddenReason::NoUnresolved => filter.with_unresolved_only = false,
    }
}

#[test]
fn a_file_several_rules_hide_is_counted_under_the_first_reason_only() {
    // One file that every rule hides.
    let mut file = change("viewed.rs");
    file.status = ChangeStatus::Added;
    file.generated = Some(GeneratedReason::Minified);
    file.whitespace_only = Some(true);
    file.language = Some("Rust".to_owned());
    let files = vec![file];
    let mut filter = Filter {
        statuses: Some(BTreeSet::from([ChangeKind::Deleted])),
        include: vec![glob("*.md")],
        path_text: Some("no-such-text".to_owned()),
        languages: Some(BTreeSet::from(["Go".to_owned()])),
        hide_generated: true,
        hide_whitespace_only: true,
        hide_viewed: true,
        with_discussions_only: true,
        with_unresolved_only: true,
        ..Filter::default()
    };
    assert_eq!(filter.rule_count(), 9);
    let nothing_matches = |_: &RepoPath| false;
    for reason in HiddenReason::ALL {
        let filtered = apply(&filter, &nothing_matches, &NoGlobs, &files, facts_by_name);
        assert!(filtered.shown.is_empty(), "{reason:?}");
        assert_eq!(
            filtered.hidden_by.into_iter().collect::<Vec<_>>(),
            [(reason, 1)],
            "the first rule left on is {reason:?}"
        );
        disable(&mut filter, reason);
    }
    assert!(filter.is_empty());
}

#[test]
fn reasons_are_ordered_as_they_are_tried_and_spelled_for_the_wire() {
    let spelled: Vec<&str> = HiddenReason::ALL.iter().map(|r| r.as_str()).collect();
    assert_eq!(
        spelled,
        [
            "status",
            "path",
            "pathText",
            "language",
            "generated",
            "whitespaceOnly",
            "viewed",
            "noDiscussions",
            "noUnresolved"
        ]
    );
    let mut sorted = HiddenReason::ALL;
    sorted.sort();
    assert_eq!(sorted, HiddenReason::ALL);
    for reason in HiddenReason::ALL {
        assert_eq!(HiddenReason::parse(reason.as_str()).unwrap(), reason);
    }
    assert!(HiddenReason::parse("hidden").is_err());
}

#[test]
fn counts_come_out_in_the_fixed_order_and_add_up() {
    let mut generated = change("Cargo.lock");
    generated.generated = Some(GeneratedReason::Lockfile);
    let mut renamed = change("moved.rs");
    renamed.status = ChangeStatus::Renamed { similarity: 80 };
    let files = vec![generated, renamed, change("keep.rs"), change("viewed.rs")];
    let filter = Filter {
        statuses: Some(BTreeSet::from([ChangeKind::Modified])),
        hide_generated: true,
        hide_viewed: true,
        ..Filter::default()
    };
    let filtered = apply(&filter, &NoGlobs, &NoGlobs, &files, facts_by_name);
    assert_eq!(paths(&filtered), ["keep.rs"]);
    assert_eq!(
        filtered.hidden_by.into_iter().collect::<Vec<_>>(),
        [
            (HiddenReason::Status, 1),
            (HiddenReason::Generated, 1),
            (HiddenReason::Viewed, 1)
        ]
    );
}

#[test]
fn shown_files_are_the_given_ones_in_the_given_order() {
    let files = vec![change("c"), change("a"), change("b")];
    let filtered = run(&Filter::default(), &files);
    for (shown, given) in filtered.shown.iter().zip(&files) {
        assert!(std::ptr::eq(*shown, given));
    }
}

#[test]
fn facts_are_asked_only_when_a_rule_needs_them() {
    let asked = Cell::new(0u32);
    let counting = |file: &FileChange| {
        asked.set(asked.get() + 1);
        facts_by_name(file)
    };
    let files = named_files();

    // No rule about viewing or discussions: never asked.
    let plain = Filter {
        hide_generated: true,
        ..Filter::default()
    };
    apply(&plain, &NoGlobs, &NoGlobs, &files, counting);
    assert_eq!(asked.get(), 0);

    // A rule that needs them: once per file that gets that far.
    let viewing = Filter {
        hide_viewed: true,
        ..Filter::default()
    };
    apply(&viewing, &NoGlobs, &NoGlobs, &files, counting);
    assert_eq!(asked.get(), 5);

    // A file hidden by an earlier rule is not asked about.
    asked.set(0);
    let narrowed = Filter {
        path_text: Some("plain".to_owned()),
        hide_viewed: true,
        ..Filter::default()
    };
    apply(&narrowed, &NoGlobs, &NoGlobs, &files, counting);
    assert_eq!(asked.get(), 1);
}

// ---- rule_count ----------------------------------------------------------------------------

#[test]
fn rule_count_counts_each_set_rule_and_each_glob() {
    assert_eq!(
        Filter {
            statuses: Some(BTreeSet::from([ChangeKind::Added])),
            ..Filter::default()
        }
        .rule_count(),
        1
    );
    assert_eq!(
        Filter {
            include: vec![glob("a"), glob("b")],
            exclude: vec![glob("c")],
            ..Filter::default()
        }
        .rule_count(),
        3
    );
    let three = Filter {
        path_text: Some("x".to_owned()),
        hide_generated: true,
        with_unresolved_only: true,
        ..Filter::default()
    };
    assert_eq!(three.rule_count(), 3);
    assert!(!three.is_empty());
    // Text that is only spaces is not a rule.
    assert_eq!(
        Filter {
            path_text: Some("  ".to_owned()),
            ..Filter::default()
        }
        .rule_count(),
        0
    );
}

// ---- properties --------------------------------------------------------------------------------------

fn facts_by_length(file: &FileChange) -> FileFacts {
    let n = file.path.as_str().len();
    FileFacts {
        viewed: [Viewed::No, Viewed::Yes, Viewed::ChangedSince][n % 3],
        discussions: u32::try_from(n % 4).unwrap(),
        unresolved: u32::try_from(n % 2).unwrap(),
    }
}

fn file_strategy() -> impl Strategy<Value = FileChange> {
    (
        prop::collection::vec("[a-c]{1,2}", 1..4),
        0usize..ChangeKind::ALL.len(),
        prop::option::of(prop_oneof![Just("Rust"), Just("TypeScript"), Just("Go")]),
        any::<bool>(),
        prop::option::of(any::<bool>()),
        any::<bool>(),
    )
        .prop_map(
            |(segments, kind, language, generated, whitespace_only, renamed)| {
                let mut file = change(&segments.join("/"));
                file.status = ChangeStatus::from_kind(ChangeKind::ALL[kind], Some(75)).unwrap();
                file.language = language.map(str::to_owned);
                file.generated = generated.then_some(GeneratedReason::Minified);
                file.whitespace_only = whitespace_only;
                if renamed {
                    file.old_path =
                        Some(RepoPath::parse(&format!("old/{}", segments.join("/"))).unwrap());
                }
                file
            },
        )
}

fn filter_strategy() -> impl Strategy<Value = Filter> {
    (
        prop::option::of(prop::collection::btree_set(
            0usize..ChangeKind::ALL.len(),
            0..4,
        )),
        0usize..3,
        0usize..3,
        prop::option::of(prop_oneof![Just("a"), Just("B"), Just("ab"), Just("old/")]),
        prop::option::of(prop::collection::btree_set(
            prop_oneof![Just("Rust"), Just("TypeScript"), Just("Go")],
            0..3,
        )),
        prop::collection::vec(any::<bool>(), 5),
    )
        .prop_map(
            |(statuses, includes, excludes, text, languages, switches)| Filter {
                statuses: statuses
                    .map(|kinds| kinds.into_iter().map(|i| ChangeKind::ALL[i]).collect()),
                include: (0..includes).map(|i| glob(&format!("in{i}"))).collect(),
                exclude: (0..excludes).map(|i| glob(&format!("out{i}"))).collect(),
                path_text: text.map(str::to_owned),
                languages: languages.map(|names| names.into_iter().map(str::to_owned).collect()),
                hide_generated: switches[0],
                hide_whitespace_only: switches[1],
                hide_viewed: switches[2],
                with_discussions_only: switches[3],
                with_unresolved_only: switches[4],
            },
        )
}

fn identities(filtered: &Filtered<'_>) -> BTreeSet<usize> {
    filtered
        .shown
        .iter()
        .map(|file| std::ptr::from_ref::<FileChange>(file) as usize)
        .collect()
}

proptest! {
    /// Every file is shown or counted under exactly one reason, so shown plus
    /// hidden is the total, whatever the filter.
    #[test]
    fn shown_plus_hidden_is_every_file(
        files in prop::collection::vec(file_strategy(), 0..30),
        filter in filter_strategy(),
    ) {
        let include = |path: &RepoPath| path.as_str().contains('a');
        let exclude = |path: &RepoPath| path.as_str().ends_with('b');
        let filtered = apply(&filter, &include, &exclude, &files, facts_by_length);
        let hidden: u32 = filtered.hidden_by.values().sum();
        prop_assert_eq!(filtered.shown.len() as u32 + hidden, files.len() as u32);
        prop_assert_eq!(filtered.hidden(), hidden);
        prop_assert!(filtered.hidden_by.values().all(|count| *count > 0));
        // Shown files keep the given order.
        let positions: Vec<usize> = filtered
            .shown
            .iter()
            .map(|shown| files.iter().position(|file| std::ptr::eq(*shown, file)).unwrap())
            .collect();
        prop_assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        if filter.is_empty() {
            prop_assert_eq!(filtered.shown.len(), files.len());
        }
    }

    /// More rules never show more: turning one more switch on leaves a subset.
    #[test]
    fn another_rule_never_shows_more(
        files in prop::collection::vec(file_strategy(), 0..30),
        filter in filter_strategy(),
        which in 0usize..5,
    ) {
        let include = |path: &RepoPath| path.as_str().contains('a');
        let exclude = |path: &RepoPath| path.as_str().ends_with('b');
        let mut stricter = filter.clone();
        match which {
            0 => stricter.hide_generated = true,
            1 => stricter.hide_whitespace_only = true,
            2 => stricter.hide_viewed = true,
            3 => stricter.with_discussions_only = true,
            _ => stricter.with_unresolved_only = true,
        }
        let before = apply(&filter, &include, &exclude, &files, facts_by_length);
        let after = apply(&stricter, &include, &exclude, &files, facts_by_length);
        prop_assert!(identities(&after).is_subset(&identities(&before)));
    }
}
