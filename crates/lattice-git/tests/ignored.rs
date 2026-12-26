//! Which paths the repository's ignore rules leave out, against real
//! repositories, and against `git check-ignore` as the oracle where the two
//! mean the same thing.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]

mod common;

use common::{path, Repo};
use lattice_core::application::ports::git_repository::GitRepositoryPort;
use lattice_core::domain::git_review::RepoPath;

/// The port's answer for each name, in order.
fn ask(port: &dyn GitRepositoryPort, names: &[&str]) -> Vec<bool> {
    let paths: Vec<RepoPath> = names.iter().map(|name| path(name)).collect();
    let answered = port.ignored(&paths).unwrap();
    assert_eq!(answered.len(), paths.len(), "one answer per path");
    answered
}

/// Whether `git check-ignore` says the path is ignored. It treats a tracked
/// file as not ignored and a path that isn't there as a file, as the port does.
fn git_says(repo: &Repo, name: &str) -> bool {
    repo.run(&["check-ignore", "-q", "--", name])
        .status
        .success()
}

/// Fails with the paths the port got wrong, against what is expected.
fn assert_answers(port: &dyn GitRepositoryPort, expected: &[(&str, bool)]) {
    let names: Vec<&str> = expected.iter().map(|(name, _)| *name).collect();
    let answered = ask(port, &names);
    let wrong: Vec<(&str, bool)> = expected
        .iter()
        .zip(&answered)
        .filter(|(want, got)| want.1 != **got)
        .map(|(want, _)| *want)
        .collect();
    assert!(
        wrong.is_empty(),
        "these paths should have been answered as given, and weren't: {wrong:?}"
    );
}

#[test]
fn patterns_in_the_ignore_files_at_every_level_decide() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    // Committed before any rule names it.
    repo.write("tracked.log", "committed\n");
    repo.write("src/main.rs", "fn main() {}\n");
    repo.commit_all("one");
    repo.write(".gitignore", "*.log\n!keep.log\nbuild/\n");
    repo.write("sub/.gitignore", "local.tmp\n!own.log\n");
    for name in [
        "noise.log",
        "keep.log",
        "build/out.o",
        "build/deep/x/y.o",
        "sub/local.tmp",
        "local.tmp",
        "sub/deep/local.tmp",
        "sub/own.log",
        "sub/deep/x.log",
        "new.txt",
    ] {
        repo.write(name, "x\n");
    }
    repo.write("staged.log", "staged\n");
    repo.git(&["add", "-f", "staged.log"]);
    let port = repo.open();

    let expected = [
        // A pattern.
        ("noise.log", true),
        // A negated pattern.
        ("keep.log", false),
        // Tracked wins over a pattern that matches, staged or committed.
        ("tracked.log", false),
        ("staged.log", false),
        // A file in an ignored folder, however deep, and the folder itself.
        ("build/out.o", true),
        ("build/deep/x/y.o", true),
        ("build", true),
        // A nested `.gitignore` applies below its folder only.
        ("sub/local.tmp", true),
        ("sub/deep/local.tmp", true),
        ("local.tmp", false),
        // A nested negation beats the parent's pattern.
        ("sub/own.log", false),
        ("sub/deep/x.log", true),
        // Nothing matches.
        ("new.txt", false),
        ("src/main.rs", false),
        ("src", false),
        // A path that isn't there is judged by its name.
        ("never/been/here.log", true),
        ("never/been/here.txt", false),
    ];
    assert_answers(port.as_ref(), &expected);
    for (name, _) in expected {
        assert_eq!(
            ask(port.as_ref(), &[name]),
            vec![git_says(&repo, name)],
            "{name}: the port and `git check-ignore` disagree"
        );
    }
}

#[test]
fn nothing_inside_an_ignored_folder_comes_back_by_a_negation_in_it() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    repo.write(".gitignore", "vendor/\n");
    repo.write("vendor/.gitignore", "!keep.txt\n");
    repo.write("vendor/keep.txt", "k\n");
    repo.write("vendor/other.txt", "o\n");
    let port = repo.open();

    let expected = [("vendor/keep.txt", true), ("vendor/other.txt", true)];
    assert_answers(port.as_ref(), &expected);
    for (name, _) in expected {
        assert!(git_says(&repo, name), "{name}");
    }
}

#[test]
fn a_tracked_file_in_an_ignored_folder_is_tracked_and_its_neighbours_are_not() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write(".gitignore", "build/\n");
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    repo.write("build/kept.txt", "forced in\n");
    repo.git(&["add", "-f", "build/kept.txt"]);
    repo.write("build/new.txt", "new\n");
    let port = repo.open();

    assert_answers(
        port.as_ref(),
        &[
            ("build/kept.txt", false),
            ("build/new.txt", true),
            // A folder that holds tracked files is not ignored: a change in
            // it may be one a review shows.
            ("build", false),
        ],
    );
}

#[test]
fn the_exclude_file_and_the_persons_global_ignore_file_apply_too() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    repo.write(".git/info/exclude", "from-exclude.txt\n");
    let elsewhere = tempfile::tempdir().unwrap();
    let global = elsewhere.path().join("global-ignore");
    std::fs::write(&global, "*.global\n").unwrap();
    repo.git(&["config", "core.excludesFile", global.to_str().unwrap()]);
    repo.write("from-exclude.txt", "x\n");
    repo.write("notes.global", "x\n");
    repo.write("notes.txt", "x\n");
    let port = repo.open();

    let expected = [
        ("from-exclude.txt", true),
        ("notes.global", true),
        ("notes.txt", false),
    ];
    assert_answers(port.as_ref(), &expected);
    for (name, want) in expected {
        assert_eq!(git_says(&repo, name), want, "{name}");
    }
}

#[test]
fn answers_come_one_per_path_in_the_order_asked() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write(".gitignore", "*.log\n");
    repo.commit_all("one");
    let port = repo.open();

    assert!(port.ignored(&[]).unwrap().is_empty());
    assert_eq!(
        ask(port.as_ref(), &["a.log", "a.txt", "a.log", "dir/b.txt"]),
        vec![true, false, true, false]
    );
}

#[test]
fn the_ignore_file_follows_the_files_as_they_change_under_one_open_repository() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    let port = repo.open();
    assert_eq!(ask(port.as_ref(), &["debug.out"]), vec![false]);

    repo.write(".gitignore", "*.out\n");

    assert_eq!(
        ask(port.as_ref(), &["debug.out"]),
        vec![true],
        "a rule written after the repository was opened applies"
    );
}

#[cfg(unix)]
#[test]
fn a_folder_that_leads_out_of_the_worktree_is_not_looked_into() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "a\n");
    repo.commit_all("one");
    // What the link leads to would ignore everything, if it were read.
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join(".gitignore"), "*\n").unwrap();
    std::fs::write(outside.path().join("secret.txt"), "s\n").unwrap();
    repo.symlink("linked", outside.path().to_str().unwrap());
    let port = repo.open();

    // A bounce-back symlink (`linked/back -> repo/real`) must still be rejected
    // because traversing `linked/` would visit the external `.gitignore`.
    repo.write("real/inside.txt", "i\n");
    std::os::unix::fs::symlink(repo.canonical().join("real"), outside.path().join("back")).unwrap();

    assert_answers(
        port.as_ref(),
        &[
            ("linked/secret.txt", false),
            ("linked/nonexistent/deep/secret.txt", false),
            ("linked/back/inside.txt", false),
            ("linked", false),
        ],
    );
}
