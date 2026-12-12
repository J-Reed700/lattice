use super::*;
use crate::view::Origin;
use lattice_core::domain::git_review::RepoPath;

/// Entries and their contents, keyed by path.
#[derive(Default)]
struct Files {
    contents: HashMap<String, Vec<u8>>,
}

impl Files {
    fn entry(&mut self, path: &str, id: u8, mode: FileMode, text: &str) -> Entry {
        self.contents
            .insert(path.to_string(), text.as_bytes().to_vec());
        Entry {
            path: RepoPath::parse(path).unwrap(),
            mode,
            id: ObjectId::from([id; 20]),
            size: Some(text.len() as u64),
            origin: Origin::Odb,
        }
    }

    fn file(&mut self, path: &str, id: u8, text: &str) -> Entry {
        self.entry(path, id, FileMode::Regular, text)
    }
}

impl Contents for Files {
    fn size(&mut self, entry: &Entry) -> Option<u64> {
        entry.size
    }

    fn bytes(&mut self, entry: &Entry) -> Option<Vec<u8>> {
        self.contents.get(entry.path.as_str()).cloned()
    }
}

fn settings(similarity: u8, limit: usize, copies: bool) -> Settings {
    Settings {
        similarity,
        limit,
        copies,
    }
}

fn run(
    files: &mut Files,
    added: &[Entry],
    deleted: &[Entry],
    modified: &[Entry],
    settings: Settings,
) -> Vec<Pair> {
    let added: Vec<&Entry> = added.iter().collect();
    let deleted: Vec<&Entry> = deleted.iter().collect();
    let modified: Vec<&Entry> = modified.iter().collect();
    detect(&added, &deleted, &modified, settings, files)
}

fn lines(range: std::ops::Range<u32>) -> String {
    range.map(|n| format!("line number {n}\n")).collect()
}

#[test]
fn the_same_blob_under_a_new_name_is_an_exact_rename() {
    let mut files = Files::default();
    let old = files.file("old.txt", 1, "hello\n");
    let new = files.file("new.txt", 1, "hello\n");
    let pairs = run(&mut files, &[new], &[old], &[], settings(50, 1000, true));
    assert_eq!(
        pairs,
        vec![Pair {
            added: 0,
            source: Source::Deleted(0),
            similarity: 100,
            copy: false
        }]
    );
}

#[test]
fn an_exact_rename_prefers_the_source_with_the_same_file_name() {
    let mut files = Files::default();
    let one = files.file("a/x.txt", 1, "same\n");
    let two = files.file("b/y.txt", 1, "same\n");
    let new = files.file("c/y.txt", 1, "same\n");
    let pairs = run(
        &mut files,
        &[new],
        &[one, two],
        &[],
        settings(50, 1000, false),
    );
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].source, Source::Deleted(1));
}

#[test]
fn a_new_name_cannot_take_the_source_another_file_kept_its_name_with() {
    let mut files = Files::default();
    let kept = files.file("a/foo.rs", 1, "same\n");
    let other = files.file("b/bar.rs", 1, "same\n");
    // Listed in path order, `c/baz.rs` is looked at before `d/foo.rs`.
    let new_name = files.file("c/baz.rs", 1, "same\n");
    let same_name = files.file("d/foo.rs", 1, "same\n");
    let pairs = run(
        &mut files,
        &[new_name, same_name],
        &[kept, other],
        &[],
        settings(50, 1000, false),
    );
    let source_of = |added: usize| {
        pairs
            .iter()
            .find(|pair| pair.added == added)
            .map(|pair| pair.source)
    };
    assert_eq!(pairs.len(), 2);
    assert_eq!(source_of(1), Some(Source::Deleted(0)), "foo.rs from foo.rs");
    assert_eq!(
        source_of(0),
        Some(Source::Deleted(1)),
        "baz.rs from what is left"
    );
}

#[test]
fn an_edited_file_is_a_rename_with_its_similarity() {
    let mut files = Files::default();
    let old = files.file("old.txt", 1, &lines(0..10));
    let mut edited = lines(0..9);
    edited.push_str("a different last line\n");
    let new = files.file("new.txt", 2, &edited);
    let pairs = run(&mut files, &[new], &[old], &[], settings(50, 1000, false));
    assert_eq!(pairs.len(), 1);
    assert!(!pairs[0].copy);
    assert!(
        (50..100).contains(&pairs[0].similarity),
        "nine of ten lines are shared, got {}",
        pairs[0].similarity
    );
}

#[test]
fn files_below_the_threshold_are_not_renames() {
    let mut files = Files::default();
    let old = files.file("old.txt", 1, &lines(0..10));
    let new = files.file("new.txt", 2, &lines(100..110));
    assert!(run(&mut files, &[new], &[old], &[], settings(50, 1000, true)).is_empty());
}

#[test]
fn the_threshold_is_the_callers() {
    let mut files = Files::default();
    let old = files.file("old.txt", 1, &lines(0..10));
    let mut edited = lines(0..6);
    edited.push_str(&lines(500..504));
    let new = files.file("new.txt", 2, &edited);
    assert_eq!(
        run(
            &mut files,
            std::slice::from_ref(&new),
            std::slice::from_ref(&old),
            &[],
            settings(40, 1000, false)
        )
        .len(),
        1
    );
    assert!(run(&mut files, &[new], &[old], &[], settings(90, 1000, false)).is_empty());
}

#[test]
fn past_the_limit_only_exact_renames_are_found() {
    let mut files = Files::default();
    let exact_old = files.file("exact-old.txt", 1, "exact\n");
    let exact_new = files.file("exact-new.txt", 1, "exact\n");
    let mut added = vec![exact_new];
    let mut deleted = vec![exact_old];
    for (number, id) in [(1u8, 10u8), (2, 20)] {
        deleted.push(files.file(&format!("near-old-{number}.txt"), id, &lines(0..10)));
        let mut edited = lines(0..9);
        edited.push_str(&format!("changed {number}\n"));
        added.push(files.file(&format!("near-new-{number}.txt"), id + 1, &edited));
    }
    // Two near renames are left after the exact one: more than a limit of one.
    let pairs = run(&mut files, &added, &deleted, &[], settings(50, 1, false));
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].similarity, 100);
    let with_room = run(&mut files, &added, &deleted, &[], settings(50, 2, false));
    assert_eq!(with_room.len(), 3);
}

#[test]
fn empty_files_never_pair() {
    let mut files = Files::default();
    let empty = ObjectId::empty_blob(gix::hash::Kind::Sha1);
    let mut old = files.file("old.txt", 1, "");
    let mut new = files.file("new.txt", 1, "");
    old.id = empty;
    new.id = empty;
    assert!(run(&mut files, &[new], &[old], &[], settings(50, 1000, true)).is_empty());
}

#[test]
fn only_like_pairs_with_like() {
    let mut files = Files::default();
    let old = files.entry("old", 1, FileMode::Symlink, "target");
    let new = files.file("new", 1, "target");
    assert!(run(&mut files, &[new], &[old], &[], settings(50, 1000, true)).is_empty());
    let sub_old = files.entry("sub-old", 7, FileMode::Submodule, "x");
    let sub_new = files.entry("sub-new", 7, FileMode::Submodule, "x");
    assert!(run(
        &mut files,
        &[sub_new],
        &[sub_old],
        &[],
        settings(50, 1000, true)
    )
    .is_empty());
}

#[test]
fn a_changed_mode_does_not_stop_a_rename() {
    let mut files = Files::default();
    let old = files.entry("old.sh", 1, FileMode::Regular, "echo\n");
    let new = files.entry("new.sh", 1, FileMode::Executable, "echo\n");
    assert_eq!(
        run(&mut files, &[new], &[old], &[], settings(50, 1000, false)).len(),
        1
    );
}

#[test]
fn the_best_pair_wins_and_each_source_is_used_once() {
    let mut files = Files::default();
    let one = files.file("one.txt", 1, &lines(0..10));
    let two = files.file("two.txt", 2, &lines(100..110));
    // `closer` shares nine lines with `one`; `far` shares six with `one` and
    // nothing with `two`, so `one` goes to `closer` and `far` has no source.
    let mut closer_text = lines(0..9);
    closer_text.push_str("x\n");
    let closer = files.file("closer.txt", 3, &closer_text);
    let mut far_text = lines(0..6);
    far_text.push_str(&lines(900..904));
    let far = files.file("far.txt", 4, &far_text);
    let pairs = run(
        &mut files,
        &[closer, far],
        &[one, two],
        &[],
        settings(50, 1000, false),
    );
    assert_eq!(pairs.len(), 1);
    assert_eq!((pairs[0].added, pairs[0].source), (0, Source::Deleted(0)));
}

#[test]
fn a_new_file_that_copies_a_modified_one_is_a_copy() {
    let mut files = Files::default();
    let before = files.file("lib.rs", 1, &lines(0..10));
    let copy = files.file("lib_copy.rs", 1, &lines(0..10));
    let pairs = run(
        &mut files,
        std::slice::from_ref(&copy),
        &[],
        std::slice::from_ref(&before),
        settings(50, 1000, true),
    );
    assert_eq!(
        pairs,
        vec![Pair {
            added: 0,
            source: Source::Modified(0),
            similarity: 100,
            copy: true
        }]
    );
    assert!(run(
        &mut files,
        &[copy],
        &[],
        &[before],
        settings(50, 1000, false)
    )
    .is_empty());
}

#[test]
fn a_copy_may_share_its_source_and_a_deleted_file_stays_a_rename_source() {
    let mut files = Files::default();
    let source = files.file("src.txt", 1, &lines(0..10));
    let mut text = lines(0..9);
    text.push_str("one\n");
    let first = files.file("first.txt", 2, &text);
    let mut other = lines(0..9);
    other.push_str("two\n");
    let second = files.file("second.txt", 3, &other);
    let pairs = run(
        &mut files,
        &[first, second],
        &[source],
        &[],
        settings(50, 1000, true),
    );
    let copies = pairs.iter().filter(|pair| pair.copy).count();
    let renames = pairs.iter().filter(|pair| !pair.copy).count();
    assert_eq!(
        (renames, copies),
        (1, 1),
        "one takes the deleted file, the other copies it"
    );
}

#[test]
fn signatures_do_not_depend_on_the_order_of_lines() {
    let one = Signature::new(b"alpha\nbeta\ntail");
    let other = Signature::new(b"beta\nalpha\ntail");
    assert_eq!(one.similarity(&other), MAX_SCORE);
}

#[test]
fn repeated_lines_count_only_the_bytes_both_files_have() {
    let one = Signature::new(b"same\nsame\nother\n");
    let other = Signature::new(b"same\nother\nother\n");
    // Eleven shared bytes of seventeen.
    assert_eq!(one.similarity(&other), 38_823);
    assert_eq!(other.similarity(&one), 38_823);
}

#[test]
fn a_carriage_return_before_a_line_feed_is_skipped_in_text() {
    let crlf = Signature::new(b"abc\r\n");
    let lf = Signature::new(b"abc\n");
    // Four shared bytes against the larger raw size of five.
    assert_eq!(crlf.similarity(&lf), 48_000);
}

#[test]
fn long_lines_are_cut_at_64_bytes() {
    let mut one = vec![b'x'; 64];
    let mut other = one.clone();
    one.extend_from_slice(b"old");
    other.extend_from_slice(b"new");
    assert_eq!(
        Signature::new(&one).similarity(&Signature::new(&other)),
        57_313
    );
}

#[test]
fn an_empty_file_has_no_similarity() {
    let empty = Signature::new(b"");
    assert_eq!(empty.similarity(&Signature::new(b"")), 0);
    assert_eq!(empty.similarity(&Signature::new(b"a\n")), 0);
}

#[test]
fn files_of_very_different_sizes_cannot_reach_the_threshold() {
    let threshold = threshold(50);
    assert!(could_reach(Some(100), Some(60), threshold));
    assert!(!could_reach(Some(100), Some(40), threshold));
    assert!(!could_reach(None, Some(40), threshold));
}
