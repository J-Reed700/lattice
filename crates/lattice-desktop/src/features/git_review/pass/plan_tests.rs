//! What fits one turn, which files a pass covers, and how a file's changes
//! are cut and grouped into calls.

use super::*;
use lattice_core::domain::git_review::viewed::Viewed;
use lattice_core::domain::git_review::{
    BlobId, BlobRef, ChangeStatus, FileChange, FileMode, GeneratedReason, LineStats, RepoPath,
};

fn version(seed: char) -> Option<BlobRef> {
    Some(BlobRef {
        id: BlobId::parse(&seed.to_string().repeat(40)).unwrap(),
        mode: FileMode::Regular,
        size: Some(10),
    })
}

fn change(path: &str, stats: Option<(u32, u32)>) -> FileChange {
    FileChange {
        path: RepoPath::parse(path).unwrap(),
        old_path: None,
        status: ChangeStatus::Modified,
        old: version('a'),
        new: version('b'),
        stats: stats.map(|(added, removed)| LineStats { added, removed }),
        whitespace_only: None,
        binary: false,
        generated: None,
        language: None,
    }
}

fn dto(file: &FileChange) -> FileChangeDto {
    FileChangeDto::new(file, Viewed::No, 0)
}

fn small(count: usize) -> Vec<FileChangeDto> {
    (0..count)
        .map(|index| dto(&change(&format!("src/f{index}.rs"), Some((3, 1)))))
        .collect()
}

#[test]
fn a_change_of_a_few_small_files_fits_one_turn() {
    assert!(fits_one_turn(&small(ONE_TURN_MAX_FILES)));
    assert!(fits_one_turn(&small(1)));
}

#[test]
fn a_turn_reads_a_file_in_a_round_and_keeps_the_other_half_for_drafting() {
    assert_eq!(
        ONE_TURN_MAX_FILES * 2,
        crate::features::git_review::prompt::REVIEW_POLICY.tool_rounds
    );
}

#[test]
fn one_file_past_the_files_a_turn_can_read_does_not_fit() {
    assert!(!fits_one_turn(&small(ONE_TURN_MAX_FILES + 1)));
}

#[test]
fn a_few_big_files_do_not_fit_either() {
    let files = vec![
        dto(&change("a.rs", Some((500, 100)))),
        dto(&change("b.rs", Some((100, 101)))),
    ];

    assert!(!fits_one_turn(&files));
    assert!(fits_one_turn(&files[..1]));
}

#[test]
fn a_file_whose_stats_are_not_known_counts_for_a_page_of_changes() {
    let unknown = dto(&change("a.rs", None));
    assert_eq!(changed_lines(&unknown), UNKNOWN_CHANGED_LINES);
    let many_unknown: Vec<FileChangeDto> = (0..ONE_TURN_MAX_FILES)
        .map(|index| dto(&change(&format!("f{index}.rs"), None)))
        .collect();

    // Eight files of an unknown size are 800 lines: on the bound.
    assert_eq!(
        u32::try_from(ONE_TURN_MAX_FILES).unwrap() * UNKNOWN_CHANGED_LINES,
        ONE_TURN_MAX_CHANGED_LINES
    );
    assert!(fits_one_turn(&many_unknown));
    let mut more = many_unknown;
    more[0] = dto(&change("f0.rs", Some((800, 1))));
    assert!(!fits_one_turn(&more));
}

#[test]
fn a_pass_reads_text_a_person_wrote() {
    let mut binary = change("logo.png", None);
    binary.binary = true;
    let mut lock = change("Cargo.lock", None);
    lock.generated = Some(GeneratedReason::Lockfile);
    let mut module = change("vendor/lib", None);
    module.status = ChangeStatus::Submodule;
    let files = vec![
        dto(&change("a.rs", None)),
        dto(&binary),
        dto(&lock),
        dto(&module),
        dto(&change("b.rs", None)),
    ];

    let covered = coverage(&files);

    assert_eq!(covered.paths, ["a.rs", "b.rs"]);
    assert_eq!(covered.not_text, 3);
    assert_eq!(covered.past_the_cap, 0);
    assert_eq!(covered.left_out(), 3);
}

#[test]
fn a_pass_reads_at_most_its_cap_and_counts_the_rest() {
    let files = small(PASS_MAX_FILES + 3);

    let covered = coverage(&files);

    assert_eq!(covered.paths.len(), PASS_MAX_FILES);
    assert_eq!(covered.paths[0], "src/f0.rs");
    assert_eq!(covered.past_the_cap, 3);
    assert_eq!(covered.left_out(), 3);
}

#[test]
fn a_call_is_given_half_the_window_within_what_reads_well() {
    // 4,096 tokens: half is 2,048 tokens, three quarters of 4 chars each.
    assert_eq!(unit_chars(4_096, 4.0), 6_144);
    assert_eq!(unit_chars(1_000_000, 4.0), UNIT_TARGET_CHARS);
    assert_eq!(unit_chars(500, 4.0), UNIT_MIN_CHARS);
}

fn blocks(sizes: &[usize]) -> Vec<String> {
    sizes
        .iter()
        .enumerate()
        .map(|(index, size)| format!("{index}{}", "x".repeat(size - 1)))
        .collect()
}

#[test]
fn blocks_that_fit_share_a_piece() {
    let found = chunks(&blocks(&[10, 10, 10]), 40);

    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].text,
        format!("{}\n{}\n{}", "0xxxxxxxxx", "1xxxxxxxxx", "2xxxxxxxxx")
    );
    assert_eq!(found[0].clipped_lines, 0);
}

#[test]
fn a_block_is_never_split_between_pieces() {
    let found = chunks(&blocks(&[30, 30, 30]), 70);

    let sizes: Vec<usize> = found.iter().map(|chunk| chunk.text.len()).collect();
    assert_eq!(sizes, [61, 30]);
    assert!(found.iter().all(|chunk| chunk.clipped_lines == 0));
}

#[test]
fn a_block_larger_than_a_piece_is_clipped_at_a_line_and_says_how_much_it_lost() {
    let big = (0..10)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");

    let found = chunks(&[big], 22);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].text, "line 0\nline 1\nline 2");
    assert_eq!(found[0].clipped_lines, 7);
}

#[test]
fn a_clipped_block_fills_a_piece_by_itself() {
    let big = (0..10)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");

    let found = chunks(&["small".to_owned(), big, "after".to_owned()], 22);

    let texts: Vec<&str> = found.iter().map(|chunk| chunk.text.as_str()).collect();
    assert_eq!(texts, ["small", "line 0\nline 1\nline 2", "after"]);
    assert_eq!(found[1].clipped_lines, 7);
}

#[test]
fn one_line_longer_than_the_piece_is_cut_short_and_counts_as_lost() {
    let minified = "m".repeat(100);

    let found = chunks(&[minified], 20);

    assert_eq!(found.len(), 1);
    assert!(found[0].text.len() <= 20 && !found[0].text.is_empty());
    assert_eq!(found[0].clipped_lines, 1);
}

#[test]
fn a_file_with_no_blocks_has_no_pieces() {
    assert!(chunks(&[], 100).is_empty());
}

fn piece(path: &str, size: usize) -> Piece {
    Piece {
        path: path.to_owned(),
        label: String::new(),
        language: None,
        text: "x".repeat(size - path.len()),
        clipped_lines: 0,
        last: true,
    }
}

#[test]
fn small_files_share_a_call_until_it_is_full() {
    let mut grouper = Grouper::new(100);

    assert!(grouper.add(piece("a", 40)).is_none());
    assert!(grouper.add(piece("b", 40)).is_none());
    let full = grouper
        .add(piece("c", 40))
        .expect("the third piece does not fit");

    assert_eq!(
        full.iter()
            .map(|piece| piece.path.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    let rest = grouper.finish().unwrap();
    assert_eq!(
        rest.iter()
            .map(|piece| piece.path.as_str())
            .collect::<Vec<_>>(),
        ["c"]
    );
    assert!(grouper.finish().is_none());
}

#[test]
fn a_piece_larger_than_the_budget_has_a_call_of_its_own() {
    let mut grouper = Grouper::new(100);

    assert!(grouper.add(piece("a", 40)).is_none());
    let first = grouper.add(piece("big", 500)).unwrap();
    let second = grouper.add(piece("b", 10)).unwrap();

    assert_eq!(first.len(), 1);
    assert_eq!(first[0].path, "a");
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].path, "big");
}

#[test]
fn a_call_reads_at_most_so_many_pieces() {
    let mut grouper = Grouper::new(1_000_000);
    for index in 0..UNIT_MAX_PIECES {
        assert!(grouper.add(piece(&format!("f{index}"), 10)).is_none());
    }

    let full = grouper.add(piece("one-more", 10)).unwrap();

    assert_eq!(full.len(), UNIT_MAX_PIECES);
}

#[test]
fn drafts_are_checked_in_runs_that_fit_the_budget_and_the_count() {
    assert_eq!(verify_batches(&[], 100), Vec::<usize>::new());
    assert_eq!(verify_batches(&[40, 40, 40], 100), [2, 1]);
    // A draft past the budget is checked alone, and the ones around it are not held up.
    assert_eq!(verify_batches(&[10, 500, 10], 100), [1, 1, 1]);
    let many = vec![1; VERIFY_MAX_DRAFTS * 2 + 1];
    assert_eq!(
        verify_batches(&many, 10_000),
        [VERIFY_MAX_DRAFTS, VERIFY_MAX_DRAFTS, 1]
    );
}

#[test]
fn system_budget_scales_with_context_window_without_arbitrary_ceiling() {
    let small = system_budget_chars(4_096, 4.0);
    let medium = system_budget_chars(8_192, 4.0);
    let large = system_budget_chars(32_768, 4.0);
    let huge = system_budget_chars(131_072, 4.0);

    // Every size reserves room for unit_chars (diff) plus a quarter-window reply.
    for (window, budget) in [
        (4_096, small),
        (8_192, medium),
        (32_768, large),
        (131_072, huge),
    ] {
        let total =
            lattice_core::application::ports::llm_port::chars_within_tokens(window, 4.0);
        assert!(
            budget + unit_chars(window, 4.0) + total / 4 <= total,
            "window {window}: system ({budget}) + diff + reply must fit inside total ({total})"
        );
    }

    assert!(small < medium);
    assert!(medium < large);
    assert!(
        large > 40_000,
        "32K context models must get proportionally large instruction budgets, not an 8k cap (got {large})"
    );
    assert!(huge > 250_000);
}
