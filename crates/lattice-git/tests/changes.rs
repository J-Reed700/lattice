//! The change sets between commits, the index and the worktree.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]

mod common;

use common::{commit, find, no_renames, options, renames_only, summary, Repo};
use lattice_core::application::ports::git_repository::{ChangeOptions, ChangeSet, TreeSource};
use lattice_core::domain::git_review::{ChangeStatus, FileMode};

fn changes(repo: &Repo, from: TreeSource, to: TreeSource, options: ChangeOptions) -> ChangeSet {
    repo.open().changes(&from, &to, &options).unwrap()
}

fn worktree(untracked: bool) -> TreeSource {
    TreeSource::Worktree { untracked }
}

fn names(set: &ChangeSet) -> Vec<(&str, ChangeStatus)> {
    set.files
        .iter()
        .map(|file| (file.path.as_str(), file.status))
        .collect()
}

fn body() -> String {
    (0..10).map(|n| format!("line number {n}\n")).collect()
}

fn edited_body() -> String {
    let mut text: String = (0..9).map(|n| format!("line number {n}\n")).collect();
    text.push_str("a different last line\n");
    text
}

#[test]
fn two_commits_list_added_modified_and_deleted_files_in_tree_order() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("b.txt", "bee\n");
    repo.write("a/x.txt", "ex\n");
    repo.write("z.txt", "zed\n");
    repo.write("keep.txt", "keep\n");
    let first = repo.commit_all("one");
    repo.write("b.txt", "bee\nmore\n");
    repo.remove("z.txt");
    repo.write("a/new.txt", "new\n");
    repo.write("c.txt", "see\n");
    let second = repo.commit_all("two");

    let set = changes(&repo, commit(&first), commit(&second), options());
    assert_eq!(
        names(&set),
        vec![
            ("a/new.txt", ChangeStatus::Added),
            ("b.txt", ChangeStatus::Modified),
            ("c.txt", ChangeStatus::Added),
            ("z.txt", ChangeStatus::Deleted),
        ]
    );
    assert!(!set.truncated && !set.untracked_truncated);

    let added = find(&set, "a/new.txt");
    assert!(added.old.is_none() && added.old_path.is_none());
    let new = added.new.as_ref().unwrap();
    assert_eq!(
        new.id.as_str(),
        repo.git(&["rev-parse", &format!("{second}:a/new.txt")])
    );
    assert_eq!((new.mode, new.size), (FileMode::Regular, Some(4)));

    let modified = find(&set, "b.txt");
    let (old, new) = (
        modified.old.as_ref().unwrap(),
        modified.new.as_ref().unwrap(),
    );
    assert_eq!(
        old.id.as_str(),
        repo.git(&["rev-parse", &format!("{first}:b.txt")])
    );
    assert_eq!(
        new.id.as_str(),
        repo.git(&["rev-parse", &format!("{second}:b.txt")])
    );
    assert_eq!((old.size, new.size), (Some(4), Some(9)));

    let deleted = find(&set, "z.txt");
    assert!(deleted.new.is_none());
    assert_eq!(
        deleted.old.as_ref().unwrap().id.as_str(),
        repo.git(&["rev-parse", &format!("{first}:z.txt")])
    );
}

#[test]
fn the_empty_tree_is_the_other_side_of_a_root_commit() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.write("dir/b.txt", "b\n");
    let first = repo.commit_all("one");
    let added = changes(&repo, TreeSource::Empty, commit(&first), options());
    assert_eq!(
        names(&added),
        vec![
            ("a.txt", ChangeStatus::Added),
            ("dir/b.txt", ChangeStatus::Added)
        ]
    );
    let deleted = changes(&repo, commit(&first), TreeSource::Empty, options());
    assert_eq!(
        names(&deleted),
        vec![
            ("a.txt", ChangeStatus::Deleted),
            ("dir/b.txt", ChangeStatus::Deleted)
        ]
    );
    assert!(
        changes(&repo, TreeSource::Empty, TreeSource::Empty, options())
            .files
            .is_empty()
    );
    assert!(changes(&repo, commit(&first), commit(&first), options())
        .files
        .is_empty());
}

#[test]
fn a_renamed_and_edited_file_is_one_change_with_both_paths() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("docs/guide.md", body());
    let first = repo.commit_all("one");
    repo.git(&["mv", "docs/guide.md", "docs/manual.md"]);
    repo.write("docs/manual.md", edited_body());
    let second = repo.commit_all("rename and edit");

    let set = changes(&repo, commit(&first), commit(&second), options());
    assert_eq!(set.files.len(), 1, "{:?}", summary(&set));
    let file = &set.files[0];
    assert_eq!(file.path.as_str(), "docs/manual.md");
    assert_eq!(
        file.old_path.as_ref().map(|path| path.as_str()),
        Some("docs/guide.md")
    );
    let ChangeStatus::Renamed { similarity } = file.status else {
        panic!("expected a rename, got {:?}", file.status);
    };
    assert!((50..100).contains(&similarity), "{similarity}");
    assert_eq!(
        file.old.as_ref().unwrap().id.as_str(),
        repo.git(&["rev-parse", &format!("{first}:docs/guide.md")])
    );
    assert_eq!(
        file.new.as_ref().unwrap().id.as_str(),
        repo.git(&["rev-parse", &format!("{second}:docs/manual.md")])
    );

    let off = changes(&repo, commit(&first), commit(&second), no_renames());
    assert_eq!(
        names(&off),
        vec![
            ("docs/guide.md", ChangeStatus::Deleted),
            ("docs/manual.md", ChangeStatus::Added)
        ]
    );
}

#[test]
fn a_file_moved_without_edits_is_a_hundred_percent_rename() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("old.txt", body());
    let first = repo.commit_all("one");
    repo.git(&["mv", "old.txt", "new.txt"]);
    let second = repo.commit_all("move");
    let set = changes(&repo, commit(&first), commit(&second), options());
    assert_eq!(
        names(&set),
        vec![("new.txt", ChangeStatus::Renamed { similarity: 100 })]
    );
}

#[test]
fn a_new_file_that_copies_a_changed_one_is_a_copy() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("lib.rs", body());
    let first = repo.commit_all("one");
    repo.write("lib.rs", format!("{}extra\n", body()));
    repo.write("lib_copy.rs", body());
    let second = repo.commit_all("copy");

    let set = changes(&repo, commit(&first), commit(&second), options());
    assert_eq!(
        names(&set),
        vec![
            ("lib.rs", ChangeStatus::Modified),
            ("lib_copy.rs", ChangeStatus::Copied { similarity: 100 })
        ]
    );
    assert_eq!(
        find(&set, "lib_copy.rs")
            .old_path
            .as_ref()
            .unwrap()
            .as_str(),
        "lib.rs"
    );

    let without_copies = changes(&repo, commit(&first), commit(&second), renames_only());
    assert_eq!(
        names(&without_copies),
        vec![
            ("lib.rs", ChangeStatus::Modified),
            ("lib_copy.rs", ChangeStatus::Added)
        ]
    );
}

#[test]
fn a_mode_change_alone_is_a_modification_with_the_same_blob() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("run.sh", "echo hi\n");
    let first = repo.commit_all("one");
    repo.git(&["update-index", "--chmod=+x", "run.sh"]);
    repo.git(&["commit", "-q", "-m", "make it executable"]);
    let second = repo.head();
    let set = changes(&repo, commit(&first), commit(&second), options());
    assert_eq!(names(&set), vec![("run.sh", ChangeStatus::Modified)]);
    let file = &set.files[0];
    let (old, new) = (file.old.as_ref().unwrap(), file.new.as_ref().unwrap());
    assert_eq!(
        (old.mode, new.mode),
        (FileMode::Regular, FileMode::Executable)
    );
    assert_eq!(old.id, new.id);
}

#[test]
fn submodule_entries_are_listed_by_commit_id_and_not_entered() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    let (older, newer) = ("1".repeat(40), "2".repeat(40));
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{older},vendor/lib"),
    ]);
    repo.git(&["commit", "-q", "-m", "add the submodule"]);
    let second = repo.head();
    repo.git(&[
        "update-index",
        "--cacheinfo",
        &format!("160000,{newer},vendor/lib"),
    ]);
    repo.git(&["commit", "-q", "-m", "move the submodule"]);
    let third = repo.head();

    let added = changes(&repo, commit(&first), commit(&second), options());
    assert_eq!(names(&added), vec![("vendor/lib", ChangeStatus::Submodule)]);
    let entry = &added.files[0];
    assert!(entry.old.is_none());
    let new = entry.new.as_ref().unwrap();
    assert_eq!(
        (new.id.as_str(), new.mode, new.size),
        (older.as_str(), FileMode::Submodule, None)
    );

    let moved = changes(&repo, commit(&second), commit(&third), options());
    assert_eq!(names(&moved), vec![("vendor/lib", ChangeStatus::Submodule)]);
    let (old, new) = (
        moved.files[0].old.as_ref().unwrap(),
        moved.files[0].new.as_ref().unwrap(),
    );
    assert_eq!(
        (old.id.as_str(), new.id.as_str()),
        (older.as_str(), newer.as_str())
    );
}

#[cfg(unix)]
#[test]
fn a_file_that_becomes_a_symlink_is_a_type_change() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("thing", "contents\n");
    let first = repo.commit_all("one");
    repo.remove("thing");
    repo.symlink("thing", "elsewhere");
    let second = repo.commit_all("link it");
    let set = changes(&repo, commit(&first), commit(&second), options());
    assert_eq!(names(&set), vec![("thing", ChangeStatus::TypeChanged)]);
    let file = &set.files[0];
    assert_eq!(file.old.as_ref().unwrap().mode, FileMode::Regular);
    assert_eq!(file.new.as_ref().unwrap().mode, FileMode::Symlink);
}

#[test]
fn files_past_the_bound_are_cut_and_the_cut_is_reported() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("seed.txt", "seed\n");
    let first = repo.commit_all("one");
    for n in 0..7 {
        repo.write(&format!("f{n}.txt"), format!("file {n}\n"));
    }
    let second = repo.commit_all("seven files");
    let bounded = |max_files| ChangeOptions {
        max_files,
        ..options()
    };
    let cut = changes(&repo, commit(&first), commit(&second), bounded(3));
    assert!(cut.truncated);
    assert_eq!(
        cut.files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        vec!["f0.txt", "f1.txt", "f2.txt"]
    );
    let exact = changes(&repo, commit(&first), commit(&second), bounded(7));
    assert!(!exact.truncated);
    assert_eq!(exact.files.len(), 7);
}

#[test]
fn a_clean_repository_has_no_changes_anywhere() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.write("dir/b.txt", "b\n");
    let first = repo.commit_all("one");
    for (from, to) in [
        (commit(&first), TreeSource::Index),
        (commit(&first), worktree(true)),
        (TreeSource::Index, worktree(true)),
    ] {
        let set = changes(&repo, from.clone(), to.clone(), options());
        assert!(
            set.files.is_empty(),
            "{from:?} to {to:?}: {:?}",
            summary(&set)
        );
    }
}

#[test]
fn staged_changes_are_head_against_the_index() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.write("b.txt", "b\n");
    let first = repo.commit_all("one");
    repo.write("a.txt", "a staged\n");
    repo.write("n.txt", "new\n");
    repo.git(&["add", "a.txt", "n.txt"]);
    repo.git(&["rm", "-q", "b.txt"]);
    // Edited again after staging: not part of the staged change.
    repo.write("a.txt", "a edited after staging\n");

    let set = changes(&repo, commit(&first), TreeSource::Index, options());
    assert_eq!(
        names(&set),
        vec![
            ("a.txt", ChangeStatus::Modified),
            ("b.txt", ChangeStatus::Deleted),
            ("n.txt", ChangeStatus::Added)
        ]
    );
    assert_eq!(
        find(&set, "a.txt").new.as_ref().unwrap().id.as_str(),
        repo.git(&["rev-parse", ":a.txt"])
    );
}

#[test]
fn an_unborn_branch_compares_from_the_empty_tree() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.write("b.txt", "b\n");
    repo.git(&["add", "a.txt"]);
    let staged = changes(&repo, TreeSource::Empty, TreeSource::Index, options());
    assert_eq!(names(&staged), vec![("a.txt", ChangeStatus::Added)]);
    let all = changes(&repo, TreeSource::Empty, worktree(true), options());
    assert_eq!(
        names(&all),
        vec![
            ("a.txt", ChangeStatus::Added),
            ("b.txt", ChangeStatus::Added)
        ]
    );
    let tracked = changes(&repo, TreeSource::Empty, worktree(false), options());
    assert_eq!(names(&tracked), vec![("a.txt", ChangeStatus::Added)]);
}

/// A repository with a tracked, a staged-only, a deleted, an untracked and an
/// ignored file around its first commit.
fn busy() -> Option<(Repo, String)> {
    let repo = Repo::init(false)?;
    repo.write(".gitignore", "ignored.log\nbuild/\n");
    repo.write("a.txt", "a\n");
    repo.write("gone.txt", "gone\n");
    repo.write("keep.txt", "keep\n");
    let first = repo.commit_all("one");
    repo.write("a.txt", "a changed on disk\n");
    repo.write("staged.txt", "staged\n");
    repo.git(&["add", "staged.txt"]);
    repo.remove("gone.txt");
    repo.write("new.txt", "untracked\n");
    repo.write("src/deep/file.rs", "fn main() {}\n");
    repo.write("ignored.log", "noise\n");
    repo.write("build/out.o", "object\n");
    Some((repo, first))
}

#[test]
fn unstaged_changes_are_the_index_against_the_files_on_disk() {
    let Some((repo, _)) = busy() else { return };
    let set = changes(&repo, TreeSource::Index, worktree(true), options());
    assert_eq!(
        names(&set),
        vec![
            ("a.txt", ChangeStatus::Modified),
            ("gone.txt", ChangeStatus::Deleted),
            ("new.txt", ChangeStatus::Added),
            ("src/deep/file.rs", ChangeStatus::Added),
        ],
        "staged.txt is the same on disk as in the index; the ignored files aren't listed"
    );
    // The id of a file on disk is the hash git gives its bytes, never stored.
    assert_eq!(
        find(&set, "a.txt").new.as_ref().unwrap().id.as_str(),
        repo.hash_object("a.txt")
    );
    assert_eq!(
        find(&set, "a.txt").old.as_ref().unwrap().id.as_str(),
        repo.git(&["rev-parse", ":a.txt"])
    );
    assert_eq!(
        find(&set, "new.txt").new.as_ref().unwrap().id.as_str(),
        repo.hash_object("new.txt")
    );
    assert_eq!(find(&set, "new.txt").new.as_ref().unwrap().size, Some(10));

    let without_untracked = changes(&repo, TreeSource::Index, worktree(false), options());
    assert_eq!(
        names(&without_untracked),
        vec![
            ("a.txt", ChangeStatus::Modified),
            ("gone.txt", ChangeStatus::Deleted)
        ]
    );
}

#[test]
fn uncommitted_changes_are_head_against_the_files_on_disk() {
    let Some((repo, first)) = busy() else { return };
    let set = changes(&repo, commit(&first), worktree(true), options());
    assert_eq!(
        names(&set),
        vec![
            ("a.txt", ChangeStatus::Modified),
            ("gone.txt", ChangeStatus::Deleted),
            ("new.txt", ChangeStatus::Added),
            ("src/deep/file.rs", ChangeStatus::Added),
            ("staged.txt", ChangeStatus::Added),
        ]
    );
    assert!(!set.untracked_truncated);
}

#[test]
fn a_file_staged_and_edited_again_is_one_change_from_head_to_the_disk() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "v1\n");
    let first = repo.commit_all("one");
    repo.write("a.txt", "v2 staged\n");
    repo.git(&["add", "a.txt"]);
    repo.write("a.txt", "v3 on disk\n");
    let set = changes(&repo, commit(&first), worktree(true), options());
    assert_eq!(names(&set), vec![("a.txt", ChangeStatus::Modified)]);
    let file = &set.files[0];
    assert_eq!(
        file.old.as_ref().unwrap().id.as_str(),
        repo.git(&["rev-parse", &format!("{first}:a.txt")])
    );
    assert_eq!(
        file.new.as_ref().unwrap().id.as_str(),
        repo.hash_object("a.txt")
    );
}

#[test]
fn a_file_added_to_the_index_and_then_deleted_is_no_change_from_head() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    repo.write("n.txt", "new\n");
    repo.git(&["add", "n.txt"]);
    repo.remove("n.txt");
    assert!(changes(&repo, commit(&first), worktree(true), options())
        .files
        .is_empty());
    assert_eq!(
        names(&changes(
            &repo,
            commit(&first),
            TreeSource::Index,
            options()
        )),
        vec![("n.txt", ChangeStatus::Added)]
    );
    assert_eq!(
        names(&changes(
            &repo,
            TreeSource::Index,
            worktree(true),
            options()
        )),
        vec![("n.txt", ChangeStatus::Deleted)]
    );
}

#[test]
fn a_file_moved_on_disk_without_git_is_a_rename_when_untracked_files_count() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("old.txt", body());
    let first = repo.commit_all("one");
    repo.remove("old.txt");
    repo.write("new.txt", body());
    let exact = changes(&repo, commit(&first), worktree(true), options());
    assert_eq!(
        names(&exact),
        vec![("new.txt", ChangeStatus::Renamed { similarity: 100 })]
    );
    assert_eq!(
        find(&exact, "new.txt").old_path.as_ref().unwrap().as_str(),
        "old.txt"
    );

    repo.write("new.txt", edited_body());
    let edited = changes(&repo, commit(&first), worktree(true), options());
    assert_eq!(edited.files.len(), 1);
    let ChangeStatus::Renamed { similarity } = edited.files[0].status else {
        panic!("expected a rename: {:?}", summary(&edited));
    };
    assert!((50..100).contains(&similarity));
    assert_eq!(
        edited.files[0].new.as_ref().unwrap().id.as_str(),
        repo.hash_object("new.txt")
    );

    // Without untracked files the new file doesn't exist for the comparison.
    let tracked = changes(&repo, commit(&first), worktree(false), options());
    assert_eq!(names(&tracked), vec![("old.txt", ChangeStatus::Deleted)]);
}

#[cfg(unix)]
#[test]
fn a_chmod_on_disk_is_a_modification_with_the_same_blob() {
    use std::os::unix::fs::PermissionsExt;
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    let path = repo.path().join("a.txt");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let set = changes(&repo, commit(&first), worktree(true), options());
    assert_eq!(names(&set), vec![("a.txt", ChangeStatus::Modified)]);
    let (old, new) = (
        set.files[0].old.as_ref().unwrap(),
        set.files[0].new.as_ref().unwrap(),
    );
    assert_eq!(
        (old.mode, new.mode),
        (FileMode::Regular, FileMode::Executable)
    );
    assert_eq!(old.id, new.id);
}

#[cfg(unix)]
#[test]
fn an_untracked_symlink_is_its_target_text() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    repo.symlink("link", "a.txt");
    let set = changes(&repo, commit(&first), worktree(true), options());
    assert_eq!(names(&set), vec![("link", ChangeStatus::Added)]);
    let new = set.files[0].new.as_ref().unwrap();
    assert_eq!(new.mode, FileMode::Symlink);
    assert_eq!(new.size, Some(5));
    assert_eq!(new.id.as_str(), repo.hash_bytes(b"a.txt"));
}

#[test]
fn untracked_files_past_the_bound_are_cut_and_the_cut_is_reported() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    for n in 0..5 {
        repo.write(&format!("u{n}.txt"), format!("{n}\n"));
    }
    let bounded = |max_untracked| ChangeOptions {
        max_untracked,
        ..options()
    };
    let cut = changes(&repo, commit(&first), worktree(true), bounded(3));
    assert_eq!(
        cut.files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        vec!["u0.txt", "u1.txt", "u2.txt"]
    );
    assert!(cut.untracked_truncated && !cut.truncated);
    let whole = changes(&repo, commit(&first), worktree(true), bounded(5));
    assert_eq!(whole.files.len(), 5);
    assert!(!whole.untracked_truncated);
}

#[test]
fn only_a_few_git_settings_change_what_a_review_shows() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("old.txt", body());
    let first = repo.commit_all("one");
    repo.git(&["mv", "old.txt", "new.txt"]);
    let second = repo.commit_all("move");
    repo.write("later.txt", "later\n");

    assert_eq!(
        names(&changes(&repo, commit(&first), commit(&second), options())),
        vec![("new.txt", ChangeStatus::Renamed { similarity: 100 })]
    );
    repo.git(&["config", "diff.renames", "false"]);
    assert_eq!(
        names(&changes(&repo, commit(&first), commit(&second), options())),
        vec![
            ("new.txt", ChangeStatus::Added),
            ("old.txt", ChangeStatus::Deleted)
        ]
    );

    assert_eq!(
        names(&changes(&repo, commit(&second), worktree(true), options())),
        vec![("later.txt", ChangeStatus::Added)]
    );
    repo.git(&["config", "status.showUntrackedFiles", "no"]);
    assert!(changes(&repo, commit(&second), worktree(true), options())
        .files
        .is_empty());
}

#[test]
fn line_ending_conversion_in_the_config_decides_whether_a_file_changed() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.git(&["config", "core.autocrlf", "true"]);
    repo.write("a.txt", "x\r\ny\r\n");
    let first = repo.commit_all("one");
    // The same bytes written again later: the stat data differs, so the
    // contents are compared, through the conversion the config asks for.
    std::thread::sleep(std::time::Duration::from_millis(50));
    repo.write("a.txt", "x\r\ny\r\n");
    assert!(
        changes(&repo, commit(&first), worktree(true), options())
            .files
            .is_empty(),
        "with core.autocrlf the file is the same as the one committed"
    );
    repo.git(&["config", "core.autocrlf", "false"]);
    assert_eq!(
        names(&changes(&repo, commit(&first), worktree(true), options())),
        vec![("a.txt", ChangeStatus::Modified)],
        "with no conversion the carriage returns are not what was committed"
    );
}

#[test]
fn a_sha256_repository_gives_sha256_ids_for_every_side() {
    let Some(repo) = Repo::init(true) else { return };
    repo.write("a.txt", "a\n");
    let first = repo.commit_all("one");
    repo.write("a.txt", "a changed\n");
    repo.write("new.txt", "new\n");
    let set = changes(&repo, commit(&first), worktree(true), options());
    assert_eq!(
        names(&set),
        vec![
            ("a.txt", ChangeStatus::Modified),
            ("new.txt", ChangeStatus::Added)
        ]
    );
    let new = find(&set, "a.txt").new.as_ref().unwrap();
    assert_eq!(new.id.as_str().len(), 64);
    assert_eq!(new.id.as_str(), repo.hash_object("a.txt"));
    assert_eq!(
        find(&set, "a.txt").old.as_ref().unwrap().id.as_str(),
        repo.git(&["rev-parse", &format!("{first}:a.txt")])
    );
}
