use super::*;
use crate::view::Origin;
use gix::ObjectId;
use lattice_core::domain::git_review::RepoPath;

fn entry(path: &str, id: u8, mode: FileMode) -> Entry {
    Entry {
        path: RepoPath::parse(path).unwrap(),
        mode,
        id: ObjectId::from([id; 20]),
        size: None,
        origin: Origin::Odb,
    }
}

fn paths(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.path.as_str()).collect()
}

#[test]
fn a_path_only_on_one_side_is_added_or_deleted() {
    let sorted = Sorted::merge(
        vec![
            entry("a", 1, FileMode::Regular),
            entry("c", 3, FileMode::Regular),
        ],
        vec![
            entry("b", 2, FileMode::Regular),
            entry("c", 3, FileMode::Regular),
        ],
    );
    assert_eq!(paths(&sorted.deleted), vec!["a"]);
    assert_eq!(paths(&sorted.added), vec!["b"]);
    assert!(sorted.changed.is_empty(), "c is the same on both sides");
}

#[test]
fn a_new_blob_or_a_new_mode_is_a_change() {
    let sorted = Sorted::merge(
        vec![
            entry("content", 1, FileMode::Regular),
            entry("mode", 2, FileMode::Regular),
            entry("same", 3, FileMode::Executable),
        ],
        vec![
            entry("content", 9, FileMode::Regular),
            entry("mode", 2, FileMode::Executable),
            entry("same", 3, FileMode::Executable),
        ],
    );
    let changed: Vec<&str> = sorted
        .changed
        .iter()
        .map(|(_, after)| after.path.as_str())
        .collect();
    assert_eq!(changed, vec!["content", "mode"]);
}

#[test]
fn merging_with_an_empty_side_is_all_added_or_all_deleted() {
    let files = vec![
        entry("a", 1, FileMode::Regular),
        entry("b", 2, FileMode::Regular),
    ];
    let added = Sorted::merge(Vec::new(), files.clone());
    assert_eq!(paths(&added.added), vec!["a", "b"]);
    let deleted = Sorted::merge(files, Vec::new());
    assert_eq!(paths(&deleted.deleted), vec!["a", "b"]);
}

#[test]
fn files_of_either_mode_are_one_kind_and_symlinks_and_submodules_are_others() {
    assert_eq!(kind(FileMode::Regular), kind(FileMode::Executable));
    assert_ne!(kind(FileMode::Regular), kind(FileMode::Symlink));
    assert_ne!(kind(FileMode::Symlink), kind(FileMode::Submodule));
}
