//! Reading one version of one file, and what `.gitattributes` says about it.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]
#![allow(clippy::indexing_slicing)]

mod common;

use common::{path, Repo};
use lattice_core::application::ports::git_repository::{
    BlobSource, FileText, LineEnding, ReadLimits,
};
use lattice_core::domain::git_review::BlobId;
use lattice_core::shared::error::AppError;

fn blob(repo: &Repo, revision_path: &str) -> BlobSource {
    BlobSource::Blob(BlobId::parse(&repo.git(&["rev-parse", revision_path])).unwrap())
}

fn read(repo: &Repo, source: &BlobSource) -> FileText {
    repo.open().read(source, &ReadLimits::DEFAULT).unwrap()
}

fn staged(name: &str) -> BlobSource {
    BlobSource::IndexEntry(path(name))
}

#[test]
fn text_is_read_with_its_line_endings_and_line_count() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("lf.txt", "one\ntwo\n");
    repo.write("crlf.txt", "one\r\ntwo\r\n");
    repo.write("mixed.txt", "one\r\ntwo\n");
    repo.write("empty.txt", "");
    repo.write("no-newline.txt", "alone");
    repo.commit_all("one");

    let lf = read(&repo, &blob(&repo, "HEAD:lf.txt"));
    assert_eq!(lf.text.as_deref(), Some("one\ntwo\n"));
    assert_eq!(
        (lf.line_count, lf.line_ending, lf.size),
        (2, LineEnding::Lf, 8)
    );
    assert!(!lf.binary && !lf.too_large && !lf.lossy);

    let crlf = read(&repo, &blob(&repo, "HEAD:crlf.txt"));
    assert_eq!((crlf.line_count, crlf.line_ending), (2, LineEnding::CrLf));
    assert_eq!(
        crlf.text.as_deref(),
        Some("one\r\ntwo\r\n"),
        "line endings are kept verbatim"
    );

    let mixed = read(&repo, &blob(&repo, "HEAD:mixed.txt"));
    assert_eq!(mixed.line_ending, LineEnding::Mixed);

    let empty = read(&repo, &blob(&repo, "HEAD:empty.txt"));
    assert_eq!(
        (empty.text.as_deref(), empty.line_count, empty.size),
        (Some(""), 0, 0)
    );

    let alone = read(&repo, &blob(&repo, "HEAD:no-newline.txt"));
    assert_eq!((alone.line_count, alone.line_ending), (1, LineEnding::Lf));
}

#[test]
fn a_byte_order_mark_is_stripped_and_other_encodings_are_decoded_lossily() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("bom.txt", b"\xEF\xBB\xBFhello\n");
    repo.write("latin1.txt", b"caf\xE9\n");
    repo.commit_all("one");
    let bom = read(&repo, &blob(&repo, "HEAD:bom.txt"));
    assert_eq!(bom.text.as_deref(), Some("hello\n"));
    assert!(!bom.lossy);
    assert_eq!(bom.size, 9);
    let latin1 = read(&repo, &blob(&repo, "HEAD:latin1.txt"));
    assert_eq!(latin1.text.as_deref(), Some("caf\u{FFFD}\n"));
    assert!(latin1.lossy);
}

#[test]
fn a_file_with_a_nul_byte_is_binary_and_has_no_text() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("image.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    repo.commit_all("one");
    let image = read(&repo, &blob(&repo, "HEAD:image.png"));
    assert!(image.binary);
    assert_eq!(image.text, None);
    assert_eq!(image.size, 16);
}

#[test]
fn a_file_over_the_limit_is_reported_and_not_read() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "twelve bytes");
    repo.commit_all("one");
    let port = repo.open();
    let source = blob(&repo, "HEAD:a.txt");
    let small = ReadLimits { max_bytes: 5 };
    let cut = port.read(&source, &small).unwrap();
    assert!(cut.too_large && !cut.binary);
    assert_eq!((cut.text, cut.size), (None, 12));
    let exact = port.read(&source, &ReadLimits { max_bytes: 12 }).unwrap();
    assert_eq!(exact.text.as_deref(), Some("twelve bytes"));
    // The same bound applies to a file on disk and a staged one.
    assert!(
        port.read(&BlobSource::WorktreeFile(path("a.txt")), &small)
            .unwrap()
            .too_large
    );
    assert!(port.read(&staged("a.txt"), &small).unwrap().too_large);
}

#[test]
fn a_large_binary_file_on_disk_is_binary_not_merely_too_large() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    let mut bytes = vec![b'x'; 100];
    bytes[10] = 0;
    repo.write("big.bin", &bytes);
    repo.commit_all("one");
    let file = repo
        .open()
        .read(
            &BlobSource::WorktreeFile(path("big.bin")),
            &ReadLimits { max_bytes: 10 },
        )
        .unwrap();
    assert!(file.binary && !file.too_large);
    assert_eq!(file.size, 100);
}

#[test]
fn the_staged_and_on_disk_versions_are_read_apart_from_what_was_committed() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("a.txt", "committed\n");
    repo.commit_all("one");
    repo.write("a.txt", "staged\n");
    repo.git(&["add", "a.txt"]);
    repo.write("a.txt", "on disk\n");
    assert_eq!(
        read(&repo, &blob(&repo, "HEAD:a.txt")).text.as_deref(),
        Some("committed\n")
    );
    assert_eq!(
        read(&repo, &staged("a.txt")).text.as_deref(),
        Some("staged\n")
    );
    assert_eq!(
        read(&repo, &BlobSource::WorktreeFile(path("a.txt")))
            .text
            .as_deref(),
        Some("on disk\n")
    );
}

#[test]
fn files_that_are_not_there_are_not_found() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write("dir/a.txt", "a\n");
    repo.commit_all("one");
    let port = repo.open();
    for source in [
        staged("nope.txt"),
        BlobSource::WorktreeFile(path("nope.txt")),
        BlobSource::Blob(BlobId::parse(&"ab".repeat(20)).unwrap()),
    ] {
        let error = port.read(&source, &ReadLimits::DEFAULT).unwrap_err();
        assert!(
            matches!(error, AppError::NotFound(_)),
            "{source:?}: {error:?}"
        );
    }
    // A folder isn't a file to read.
    let folder = port.read(&BlobSource::WorktreeFile(path("dir")), &ReadLimits::DEFAULT);
    assert!(matches!(folder, Err(AppError::NotFound(_))), "{folder:?}");
    // A tree is not a file version.
    let tree = BlobSource::Blob(BlobId::parse(&repo.git(&["rev-parse", "HEAD:dir"])).unwrap());
    assert!(port.read(&tree, &ReadLimits::DEFAULT).is_err());
}

#[cfg(unix)]
#[test]
fn a_symlink_is_read_as_its_target_wherever_it_points_and_a_path_through_one_is_refused() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "do not read\n").unwrap();
    repo.write("a.txt", "a\n");
    repo.symlink("inside", "a.txt");
    repo.symlink("dangling", "missing.txt");
    let secret = outside.path().join("secret.txt");
    repo.symlink("leaves", secret.to_str().unwrap());
    repo.symlink("folder", outside.path().to_str().unwrap());
    let port = repo.open();

    let text = |name: &str| {
        port.read(&BlobSource::WorktreeFile(path(name)), &ReadLimits::DEFAULT)
            .unwrap()
    };
    let inside = text("inside");
    assert_eq!(
        inside.text.as_deref(),
        Some("a.txt"),
        "git stores a link as its target path"
    );
    assert_eq!(text("dangling").text.as_deref(), Some("missing.txt"));
    // A link that points out of the folder is still just its target text:
    // the file it points at is never opened.
    let leaves = text("leaves");
    assert_eq!(leaves.text.as_deref(), secret.to_str());
    assert_eq!(
        leaves.id.as_str(),
        repo.hash_bytes(secret.to_str().unwrap().as_bytes())
    );
    assert!(!leaves.text.unwrap().contains("do not read"));

    // A file reached through a folder that is a link out is another matter.
    let error = port
        .read(
            &BlobSource::WorktreeFile(path("folder/secret.txt")),
            &ReadLimits::DEFAULT,
        )
        .unwrap_err();
    assert!(
        matches!(&error, AppError::PermissionDenied(message) if message.contains("outside")),
        "{error:?}"
    );
}

#[test]
fn an_lfs_pointer_is_read_as_its_text_and_flagged_by_its_attributes() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393\nsize 12\n";
    repo.write(
        ".gitattributes",
        "*.bin filter=lfs diff=lfs merge=lfs -text\n",
    );
    repo.write("model.bin", pointer);
    repo.commit_all("one");
    let port = repo.open();
    let text = port
        .read(
            &BlobSource::WorktreeFile(path("model.bin")),
            &ReadLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(text.text.as_deref(), Some(pointer));
    let attributes = port.attributes(&path("model.bin")).unwrap();
    assert!(attributes.lfs);
    assert!(
        attributes.diff,
        "`diff=lfs` names a driver; the pointer's text is still diffed"
    );
    assert!(!port.attributes(&path("other.txt")).unwrap().lfs);
}

#[test]
fn gitattributes_mark_generated_and_binary_files() {
    let Some(repo) = Repo::init(false) else {
        return;
    };
    repo.write(
        ".gitattributes",
        "gen/** linguist-generated\nkeep.js -linguist-generated\nexplicit.js linguist-generated=false\n\
         raw.dat -diff\nblob.bin binary\ntext.txt diff=custom\n",
    );
    repo.write("gen/a.js", "a\n");
    repo.write("raw.dat", "looks like text\n");
    repo.commit_all("one");
    let port = repo.open();
    let attrs = |name: &str| port.attributes(&path(name)).unwrap();

    assert_eq!(attrs("gen/a.js").generated, Some(true));
    assert_eq!(attrs("keep.js").generated, Some(false));
    assert_eq!(attrs("explicit.js").generated, Some(false));
    assert_eq!(attrs("plain.txt").generated, None);
    assert!(!attrs("raw.dat").diff);
    assert!(!attrs("blob.bin").diff, "`binary` is `-diff -merge -text`");
    assert!(
        attrs("text.txt").diff,
        "a diff driver is a program; the file is still text"
    );
    let plain = attrs("plain.txt");
    assert!(plain.diff && !plain.lfs);

    // Several paths looked up together are answered as each is alone.
    let names = ["gen/a.js", "keep.js", "raw.dat", "blob.bin", "plain.txt"];
    let together = port.attributes_for(&names.map(path));
    assert_eq!(together.len(), names.len());
    for (name, found) in names.iter().zip(together) {
        assert_eq!(found.unwrap(), attrs(name), "{name}");
    }

    // `-diff` makes a file binary where the source has a path to look it up by.
    assert!(read(&repo, &BlobSource::WorktreeFile(path("raw.dat"))).binary);
    assert!(read(&repo, &staged("raw.dat")).binary);
    assert!(
        !read(&repo, &blob(&repo, "HEAD:raw.dat")).binary,
        "a blob read by id alone is judged by its bytes"
    );
}
