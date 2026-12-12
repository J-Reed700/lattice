use super::*;
use crate::features::explorer::fs as explorer_fs;
use lattice_core::shared::testing::links;
use sha2::{Digest, Sha256};

/// What the editor was given for a file whose bytes were `bytes`.
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A folder holding `files`, opened as a scope.
fn folder(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Scope) {
    let dir = tempfile::tempdir().unwrap();
    for (path, contents) in files {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, contents).unwrap();
    }
    let scope = Scope::open(dir.path().to_str().unwrap()).unwrap();
    (dir, scope)
}

/// A save of `text` over a file the editor read as `started_from`, in a
/// folder that is in the list.
fn save(scope: &Scope, path: &str, started_from: &[u8], text: &str) -> Result<SaveOutcomeDto> {
    save_file(scope, true, path, &hash(started_from), text)
}

fn on_disk(scope: &Scope, path: &str) -> Vec<u8> {
    std::fs::read(scope.root().join(path)).unwrap()
}

fn saved(outcome: Result<SaveOutcomeDto>) -> String {
    match outcome.unwrap() {
        SaveOutcomeDto::Saved { fingerprint } => fingerprint,
        other => panic!("expected a save, got {other:?}"),
    }
}

/// The text of a refusal; any other outcome fails the test.
fn refusal(outcome: Result<SaveOutcomeDto>) -> String {
    match outcome.unwrap_err() {
        AppError::InvalidInput(message) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The names in `dir` that are a save's temporary file.
fn temp_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".lattice-") && name.ends_with(".tmp"))
        .collect()
}

#[test]
fn a_save_writes_the_text_and_names_the_new_version() {
    let (dir, scope) = folder(&[("notes/a.txt", b"one\ntwo\n")]);

    let fingerprint = saved(save(
        &scope,
        "notes/a.txt",
        b"one\ntwo\n",
        "one\n2\nthree\n",
    ));

    assert_eq!(on_disk(&scope, "notes/a.txt"), b"one\n2\nthree\n");
    assert_eq!(fingerprint, hash(b"one\n2\nthree\n"));
    // The read path names the same version, so the next save can start from it.
    let read = explorer_fs::read_file(&scope, "notes/a.txt").unwrap();
    assert_eq!(read.fingerprint.as_deref(), Some(fingerprint.as_str()));
    assert!(temp_files(&dir.path().join("notes")).is_empty());
}

#[test]
fn a_save_in_a_row_starts_from_the_one_before() {
    let (_dir, scope) = folder(&[("a.txt", b"v1\n")]);

    let first = saved(save(&scope, "a.txt", b"v1\n", "v2\n"));
    let second = saved(save_file(&scope, true, "a.txt", &first, "v3\n"));
    assert_eq!(second, hash(b"v3\n"));

    // The first version is long gone: a save from it is a conflict, with v3.
    let stale = save(&scope, "a.txt", b"v1\n", "mine\n").unwrap();
    assert_eq!(
        stale,
        SaveOutcomeDto::Conflict {
            fingerprint: second,
            text: "v3\n".to_string()
        }
    );
    assert_eq!(on_disk(&scope, "a.txt"), b"v3\n");
}

#[test]
fn a_conflict_writes_nothing_and_carries_the_disks_version() {
    let (dir, scope) = folder(&[("a.txt", b"changed elsewhere\n")]);
    let before = std::fs::metadata(scope.root().join("a.txt"))
        .unwrap()
        .modified()
        .unwrap();

    let outcome = save(&scope, "a.txt", b"what the editor opened\n", "my edit\n").unwrap();

    assert_eq!(
        outcome,
        SaveOutcomeDto::Conflict {
            fingerprint: hash(b"changed elsewhere\n"),
            text: "changed elsewhere\n".to_string(),
        }
    );
    assert_eq!(on_disk(&scope, "a.txt"), b"changed elsewhere\n");
    let after = std::fs::metadata(scope.root().join("a.txt"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(before, after);
    assert!(temp_files(dir.path()).is_empty());
}

#[test]
fn a_conflict_shows_the_text_as_the_read_path_does_and_names_the_whole_file() {
    let disk: &[u8] = b"\xEF\xBB\xBFa\r\nb\r\n";
    let (_dir, scope) = folder(&[("a.txt", disk)]);

    let outcome = save(&scope, "a.txt", b"old", "mine").unwrap();

    // No mark in the text, the file's own line endings, and the fingerprint
    // of the bytes with the mark: what `read_file` reports too.
    assert_eq!(
        outcome,
        SaveOutcomeDto::Conflict {
            fingerprint: hash(disk),
            text: "a\r\nb\r\n".to_string()
        }
    );
    let read = explorer_fs::read_file(&scope, "a.txt").unwrap();
    assert_eq!(read.text.as_deref(), Some("a\r\nb\r\n"));
    assert_eq!(read.fingerprint, Some(hash(disk)));
}

#[test]
fn crlf_and_the_byte_order_mark_are_put_back() {
    let original: &[u8] = b"\xEF\xBB\xBFa\r\nb\r\n";
    let (_dir, scope) = folder(&[("win.txt", original)]);

    // The editor holds `\n` text without the mark.
    saved(save(&scope, "win.txt", original, "a\nB\nc\n"));

    assert_eq!(on_disk(&scope, "win.txt"), b"\xEF\xBB\xBFa\r\nB\r\nc\r\n");
}

#[test]
fn a_file_with_lf_endings_and_no_mark_stays_that_way() {
    let (_dir, scope) = folder(&[("unix.txt", b"a\nb\n")]);

    saved(save(&scope, "unix.txt", b"a\nb\n", "a\nb\nc"));

    assert_eq!(on_disk(&scope, "unix.txt"), b"a\nb\nc");
}

#[test]
fn text_that_was_not_changed_leaves_the_file_as_it_was() {
    let original: &[u8] = b"a\r\nb\r\n";
    let (dir, scope) = folder(&[("a.txt", original)]);
    let before = std::fs::metadata(scope.root().join("a.txt"))
        .unwrap()
        .modified()
        .unwrap();

    let fingerprint = saved(save(&scope, "a.txt", original, "a\nb\n"));

    assert_eq!(fingerprint, hash(original));
    assert_eq!(on_disk(&scope, "a.txt"), original);
    let after = std::fs::metadata(scope.root().join("a.txt"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(before, after);
    assert!(temp_files(dir.path()).is_empty());
}

#[test]
fn emptying_a_file_is_a_save() {
    let (_dir, scope) = folder(&[("a.txt", b"something\n")]);

    saved(save(&scope, "a.txt", b"something\n", ""));

    assert_eq!(on_disk(&scope, "a.txt"), b"");
}

#[test]
fn a_symlinked_file_is_written_through_and_stays_a_link() {
    let (_dir, scope) = folder(&[("real/a.txt", b"old\n")]);
    let link = scope.root().join("link.txt");
    if !links::link_file(&scope.root().join("real/a.txt"), &link).unwrap() {
        return;
    }

    let fingerprint = saved(save(&scope, "link.txt", b"old\n", "new\n"));

    assert!(std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(on_disk(&scope, "real/a.txt"), b"new\n");
    assert_eq!(std::fs::read(&link).unwrap(), b"new\n");
    assert_eq!(fingerprint, hash(b"new\n"));
}

#[test]
fn a_folder_that_was_not_opened_in_explorer_is_refused() {
    let (_dir, scope) = folder(&[("a.txt", b"old\n")]);

    let message = refusal(save_file(&scope, false, "a.txt", &hash(b"old\n"), "new\n"));

    assert_eq!(
        message,
        "Lattice only saves files in folders you've opened in Explorer."
    );
    assert_eq!(on_disk(&scope, "a.txt"), b"old\n");
}

#[test]
fn a_path_that_leaves_the_folder_is_refused() {
    let (_dir, scope) = folder(&[("a.txt", b"inside\n")]);
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, b"outside\n").unwrap();
    let hash_of_secret = hash(b"outside\n");

    for path in [
        "../secret.txt",
        "src/../../secret.txt",
        secret.to_str().unwrap(),
    ] {
        let error = save_file(&scope, true, path, &hash_of_secret, "x").unwrap_err();
        assert!(
            matches!(error, AppError::PermissionDenied(_)),
            "{path}: {error:?}"
        );
    }

    // A link out of the folder is as far as a path.
    if links::link_file(&secret, &scope.root().join("escape.txt")).unwrap() {
        let error = save_file(&scope, true, "escape.txt", &hash_of_secret, "x").unwrap_err();
        assert!(matches!(error, AppError::PermissionDenied(_)), "{error:?}");
    }
    assert_eq!(std::fs::read(&secret).unwrap(), b"outside\n");
    assert_eq!(on_disk(&scope, "a.txt"), b"inside\n");
}

#[test]
fn a_file_inside_a_git_folder_is_refused() {
    let (_dir, scope) = folder(&[
        (".git/config", b"[core]\n"),
        (".git/hooks/pre-commit", b"#!/bin/sh\n"),
        ("a.txt", b"ok\n"),
    ]);

    for path in [".git/config", ".git/hooks/pre-commit"] {
        let message = refusal(save(&scope, path, b"[core]\n", "x"));
        assert_eq!(message, "Lattice doesn't edit files inside a .git folder.");
    }
    assert_eq!(on_disk(&scope, ".git/config"), b"[core]\n");

    // A link to one is the same file.
    if links::link_file(
        &scope.root().join(".git/config"),
        &scope.root().join("innocent.txt"),
    )
    .unwrap()
    {
        let message = refusal(save(&scope, "innocent.txt", b"[core]\n", "x"));
        assert!(message.contains(".git"), "{message}");
        assert_eq!(on_disk(&scope, ".git/config"), b"[core]\n");
    }
}

#[test]
fn a_folder_opened_from_inside_a_git_folder_is_refused_whatever_its_files_are_called() {
    let (_dir, scope) = folder(&[
        (".git/config", b"[core]\n"),
        (".git/hooks/pre-commit", b"#!/bin/sh\n"),
    ]);

    for (opened, path, contents) in [
        (".git", "config", b"[core]\n".as_slice()),
        (".git/hooks", "pre-commit", b"#!/bin/sh\n".as_slice()),
    ] {
        let inside = Scope::open(scope.root().join(opened).to_str().unwrap()).unwrap();
        let message = refusal(save(&inside, path, contents, "x"));
        assert_eq!(message, "Lattice doesn't edit files inside a .git folder.");
    }
    assert_eq!(on_disk(&scope, ".git/config"), b"[core]\n");
    assert_eq!(on_disk(&scope, ".git/hooks/pre-commit"), b"#!/bin/sh\n");
}

#[test]
fn a_file_that_is_not_there_or_is_a_folder_is_refused() {
    let (_dir, scope) = folder(&[("src/a.rs", b"x\n")]);

    let missing = save_file(&scope, true, "src/gone.rs", &hash(b""), "x").unwrap_err();
    assert!(matches!(missing, AppError::NotFound(_)), "{missing:?}");

    let message = refusal(save(&scope, "src", b"", "x"));
    assert_eq!(message, "Not a file: src");
}

#[test]
fn a_fingerprint_that_is_not_one_is_refused() {
    let (_dir, scope) = folder(&[("a.txt", b"old\n")]);

    let upper = hash(b"old\n").to_uppercase();
    for bad in ["", "nope", upper.as_str()] {
        let message = refusal(save_file(&scope, true, "a.txt", bad, "new\n"));
        assert!(message.contains("fingerprint"), "{message}");
    }
    assert_eq!(on_disk(&scope, "a.txt"), b"old\n");
}

#[test]
fn only_a_file_read_whole_as_text_has_a_fingerprint() {
    let mut late_nul = vec![b'a'; 9_000];
    late_nul.push(0);
    let (_dir, scope) = folder(&[
        ("text.rs", b"fn main() {}\n"),
        ("logo.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
        ("latin1.txt", b"caf\xE9\n"),
        ("late_nul.dat", &late_nul),
    ]);

    let text = explorer_fs::read_file(&scope, "text.rs").unwrap();
    assert_eq!(text.fingerprint, Some(hash(b"fn main() {}\n")));

    let png = explorer_fs::read_file(&scope, "logo.png").unwrap();
    assert!(png.binary);
    assert_eq!(png.fingerprint, None);

    // Bytes that are not UTF-8 are shown with replacements, as ever, and
    // cannot be saved back as they were.
    let latin1 = explorer_fs::read_file(&scope, "latin1.txt").unwrap();
    assert_eq!(latin1.text.as_deref(), Some("caf\u{fffd}\n"));
    assert_eq!(latin1.fingerprint, None);

    // A NUL past what the viewer sniffs is still a NUL.
    let late = explorer_fs::read_file(&scope, "late_nul.dat").unwrap();
    assert!(!late.binary);
    assert_eq!(late.fingerprint, None);

    let big = vec![b'a'; explorer_fs::MAX_TEXT_BYTES as usize + 1];
    std::fs::write(scope.root().join("big.txt"), big).unwrap();
    let large = explorer_fs::read_file(&scope, "big.txt").unwrap();
    assert!(large.too_large);
    assert_eq!(large.fingerprint, None);
}

#[test]
fn the_read_path_leaves_the_byte_order_mark_off_the_text() {
    let (_dir, scope) = folder(&[
        ("utf8.txt", b"\xEF\xBB\xBFhi\n"),
        ("latin1.txt", b"\xEF\xBB\xBFcaf\xE9\n"),
    ]);

    let utf8 = explorer_fs::read_file(&scope, "utf8.txt").unwrap();
    assert_eq!(utf8.text.as_deref(), Some("hi\n"));
    assert_eq!(utf8.fingerprint, Some(hash(b"\xEF\xBB\xBFhi\n")));
    assert_eq!(utf8.line_count, 1);

    let latin1 = explorer_fs::read_file(&scope, "latin1.txt").unwrap();
    assert_eq!(latin1.text.as_deref(), Some("caf\u{fffd}\n"));
}

#[test]
fn a_file_that_is_not_text_is_not_saved_over() {
    let binary: &[u8] = b"\x89PNG\0\0data";
    let latin1: &[u8] = b"caf\xE9\n";
    let (_dir, scope) = folder(&[("logo.png", binary), ("latin1.txt", latin1)]);

    let message = refusal(save(&scope, "logo.png", binary, "text"));
    assert!(message.contains("NUL"), "{message}");
    let message = refusal(save(&scope, "latin1.txt", latin1, "text"));
    assert!(message.contains("UTF-8"), "{message}");

    assert_eq!(on_disk(&scope, "logo.png"), binary);
    assert_eq!(on_disk(&scope, "latin1.txt"), latin1);
}

#[test]
fn a_file_that_stopped_being_text_since_the_editor_began_is_reported_not_overwritten() {
    let (_dir, scope) = folder(&[("a.txt", b"\0\0\0binary now")]);

    let message = refusal(save(&scope, "a.txt", b"it was text\n", "mine\n"));

    assert!(message.starts_with("a.txt changed on disk"), "{message}");
    assert_eq!(on_disk(&scope, "a.txt"), b"\0\0\0binary now");
}

#[test]
fn a_file_that_grew_past_what_the_viewer_opens_is_reported_not_overwritten() {
    let big = vec![b'a'; explorer_fs::MAX_TEXT_BYTES as usize + 1];
    let (_dir, scope) = folder(&[("a.txt", &big)]);

    let message = refusal(save(&scope, "a.txt", b"small\n", "mine\n"));

    assert!(message.contains("too large"), "{message}");
    assert_eq!(on_disk(&scope, "a.txt").len(), big.len());
}

#[test]
fn text_with_a_nul_character_is_refused() {
    let (_dir, scope) = folder(&[("a.txt", b"old\n")]);

    let message = refusal(save(&scope, "a.txt", b"old\n", "a\0b"));

    assert!(message.contains("NUL"), "{message}");
    assert_eq!(on_disk(&scope, "a.txt"), b"old\n");
}

/// The most a file may be to open: the one limit for reading, saving and
/// the saves that follow.
fn limit() -> usize {
    explorer_fs::MAX_TEXT_BYTES as usize
}

#[test]
fn text_over_the_limit_is_refused_and_text_at_it_is_saved() {
    let (_dir, scope) = folder(&[("a.txt", b"old\n")]);

    let message = refusal(save(&scope, "a.txt", b"old\n", &"a".repeat(limit() + 1)));
    assert!(message.contains("MiB"), "{message}");
    assert_eq!(on_disk(&scope, "a.txt"), b"old\n");

    saved(save(&scope, "a.txt", b"old\n", &"a".repeat(limit())));
    assert_eq!(on_disk(&scope, "a.txt").len(), limit());
}

#[test]
fn the_limit_counts_the_line_endings_a_save_puts_back() {
    let (_dir, scope) = folder(&[("win.txt", b"a\r\nb\r\n")]);

    // Three quarters of the limit in line breaks is one and a half times it
    // as a CRLF file.
    let message = refusal(save(
        &scope,
        "win.txt",
        b"a\r\nb\r\n",
        &"\n".repeat(limit() * 3 / 4),
    ));

    assert!(message.contains("MiB"), "{message}");
    assert_eq!(on_disk(&scope, "win.txt"), b"a\r\nb\r\n");
}

#[test]
fn a_file_a_save_writes_is_one_the_read_path_opens_again() {
    let disk: &[u8] = b"\xEF\xBB\xBFold\r\n";
    let (_dir, scope) = folder(&[("a.txt", disk)]);

    // The byte-order mark counts: two bytes more than fit leave the file
    // over what the viewer opens.
    let message = refusal(save(&scope, "a.txt", disk, &"a".repeat(limit() - 2)));
    assert!(message.contains("MiB"), "{message}");
    assert_eq!(on_disk(&scope, "a.txt"), disk);

    let fingerprint = saved(save(&scope, "a.txt", disk, &"a".repeat(limit() - 3)));
    assert_eq!(on_disk(&scope, "a.txt").len(), limit());
    let read = explorer_fs::read_file(&scope, "a.txt").unwrap();
    assert!(!read.too_large);
    assert_eq!(read.fingerprint.as_deref(), Some(fingerprint.as_str()));
    // So the next save starts from it, and is not told the file is too large.
    saved(save_file(&scope, true, "a.txt", &fingerprint, "short\n"));
}

#[cfg(unix)]
#[test]
fn the_read_path_names_the_file_the_save_writes() {
    let (_dir, scope) = folder(&[("notes.txt", b"plain\n"), ("notes.txt ", b"padded\n")]);

    let read = explorer_fs::read_file(&scope, "notes.txt ").unwrap();

    assert_eq!(read.path, "notes.txt ");
    assert_eq!(read.text.as_deref(), Some("padded\n"));
    let fingerprint = read.fingerprint.unwrap();
    saved(save_file(&scope, true, "notes.txt ", &fingerprint, "new\n"));
    assert_eq!(on_disk(&scope, "notes.txt "), b"new\n");
    assert_eq!(on_disk(&scope, "notes.txt"), b"plain\n");
}

#[test]
fn a_read_only_file_is_refused() {
    let (_dir, scope) = folder(&[("a.txt", b"old\n")]);
    let path = scope.root().join("a.txt");
    let writable = std::fs::metadata(&path).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&path, read_only).unwrap();

    let outcome = save(&scope, "a.txt", b"old\n", "new\n");

    std::fs::set_permissions(&path, writable).unwrap();
    let message = refusal(outcome);
    assert_eq!(
        message,
        "a.txt is read-only. Change its permissions to save it."
    );
    assert_eq!(on_disk(&scope, "a.txt"), b"old\n");
}

#[cfg(unix)]
#[test]
fn the_files_permissions_are_kept() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, scope) = folder(&[("run.sh", b"#!/bin/sh\necho old\n"), (".env", b"KEY=old\n")]);

    // A script others may run, and a secret only its owner may read.
    for (name, mode, old, new) in [
        (
            "run.sh",
            0o750,
            &b"#!/bin/sh\necho old\n"[..],
            "#!/bin/sh\necho new\n",
        ),
        (".env", 0o600, &b"KEY=old\n"[..], "KEY=new\n"),
    ] {
        let path = scope.root().join(name);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();

        saved(save(&scope, name, old, new));

        let kept = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(kept & 0o777, mode, "{name}");
        assert_eq!(on_disk(&scope, name), new.as_bytes(), "{name}");
    }
}

#[test]
fn a_failed_rename_leaves_no_temporary_file_and_the_target_alone() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("directory");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("kept.txt"), b"kept").unwrap();
    let permissions = std::fs::metadata(&target).unwrap().permissions();

    // A file cannot be renamed over a folder: the last step fails.
    let result = write_atomically(&target, b"new text", permissions);

    assert!(result.is_err());
    assert!(target.is_dir());
    assert_eq!(std::fs::read(target.join("kept.txt")).unwrap(), b"kept");
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["directory".to_string()],
        "left behind: {names:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_in_fails_cleanly() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, scope) = folder(&[("sub/a.txt", b"old\n")]);
    let sub = dir.path().join("sub");
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
    // Root can write anywhere, so the refusal this checks never comes.
    let can_still_write = std::fs::File::create(sub.join("probe")).is_ok();

    let outcome = save(&scope, "sub/a.txt", b"old\n", "new\n");

    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    if can_still_write {
        return;
    }
    let message = refusal(outcome);
    assert!(
        message.starts_with("Couldn't save sub/a.txt:")
            && message.ends_with("The file was not changed."),
        "{message}"
    );
    assert_eq!(on_disk(&scope, "sub/a.txt"), b"old\n");
    assert!(temp_files(&sub).is_empty());
}

#[test]
fn the_temporary_file_sits_beside_the_file_with_a_name_of_its_own() {
    let one = temp_path(Path::new("/work/src/notes.txt"));
    let two = temp_path(Path::new("/work/src/notes.txt"));

    assert_eq!(one.parent(), Some(Path::new("/work/src")));
    let name = one.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with(".notes.txt.lattice-"), "{name}");
    assert!(name.ends_with(".tmp"), "{name}");
    assert_ne!(one, two);
}

#[test]
fn a_long_name_is_cut_so_the_temporary_name_still_fits() {
    let long = format!("/work/{}.txt", "a".repeat(250));
    let name = temp_path(Path::new(&long))
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(name.len() < 200, "{} bytes", name.len());
    assert!(name.starts_with(&format!(".{}.lattice-", "a".repeat(TEMP_NAME_KEPT_BYTES))));

    // Cut between characters, never inside one.
    let wide = format!("/work/{}.txt", "é".repeat(120));
    let name = temp_path(Path::new(&wide))
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(name.starts_with(&format!(
        ".{}.lattice-",
        "é".repeat(TEMP_NAME_KEPT_BYTES / 2)
    )));
}
