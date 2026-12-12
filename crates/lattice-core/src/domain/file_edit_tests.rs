#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use proptest::prelude::*;

const HEX_64: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn fingerprint(digit: char) -> Fingerprint {
    Fingerprint::parse(&digit.to_string().repeat(64)).unwrap()
}

#[test]
fn a_fingerprint_is_64_lowercase_hex_characters() {
    let parsed = Fingerprint::parse(HEX_64).unwrap();
    assert_eq!(parsed.as_str(), HEX_64);
    assert_eq!(parsed.to_string(), HEX_64);

    let refused: Vec<String> = vec![
        String::new(),
        "abc".to_owned(),
        HEX_64[..63].to_owned(),
        format!("{HEX_64}0"),
        HEX_64.to_uppercase(),
        format!("{}g", &HEX_64[..63]),
        format!(" {}", &HEX_64[..63]),
    ];
    for value in &refused {
        assert_eq!(
            Fingerprint::parse(value),
            Err(FileEditError::NotAFingerprint),
            "{value:?}"
        );
    }
}

#[test]
fn a_digest_is_spelled_as_the_fingerprint_that_parses_back() {
    let mut digest = [0u8; 32];
    assert_eq!(Fingerprint::from_digest(digest).as_str(), "0".repeat(64));
    digest = [0xab; 32];
    let spelled = Fingerprint::from_digest(digest);
    assert_eq!(spelled.as_str(), "ab".repeat(32));
    assert_eq!(Fingerprint::parse(spelled.as_str()), Ok(spelled));

    let mut counting = [0u8; 32];
    for (index, byte) in counting.iter_mut().enumerate() {
        *byte = u8::try_from(index).unwrap() * 8;
    }
    assert!(Fingerprint::parse(Fingerprint::from_digest(counting).as_str()).is_ok());
}

#[test]
fn a_file_has_the_line_ending_of_its_first_break() {
    assert_eq!(LineEnding::detect("a\r\nb\r\n"), LineEnding::CrLf);
    assert_eq!(LineEnding::detect("a\nb\n"), LineEnding::Lf);
    // The first break decides, not the majority or the last.
    assert_eq!(LineEnding::detect("a\r\nb\nc\n"), LineEnding::CrLf);
    assert_eq!(LineEnding::detect("a\nb\r\nc\r\n"), LineEnding::Lf);
    // A lone carriage return is not CRLF, and no break at all is LF.
    assert_eq!(LineEnding::detect("a\rb\r\n"), LineEnding::Lf);
    assert_eq!(LineEnding::detect("a\r"), LineEnding::Lf);
    assert_eq!(LineEnding::detect("one line"), LineEnding::Lf);
    assert_eq!(LineEnding::detect(""), LineEnding::Lf);
}

#[test]
fn crlf_is_put_back_without_doubling_a_break_that_already_is_one() {
    assert_eq!(LineEnding::CrLf.apply("a\nb\n"), "a\r\nb\r\n");
    assert_eq!(LineEnding::CrLf.apply("a\r\nb\n"), "a\r\nb\r\n");
    assert_eq!(LineEnding::CrLf.apply("a\r\n\r\nb"), "a\r\n\r\nb");
    assert_eq!(LineEnding::CrLf.apply("\n\n"), "\r\n\r\n");
    assert_eq!(LineEnding::CrLf.apply("no break"), "no break");
    assert_eq!(LineEnding::CrLf.apply(""), "");
    // Text with characters beyond ASCII keeps them.
    assert_eq!(LineEnding::CrLf.apply("é\n日本\n"), "é\r\n日本\r\n");
}

#[test]
fn lf_is_the_editors_own_form_and_leaves_one_break_one_break() {
    assert_eq!(LineEnding::Lf.apply("a\nb\n"), "a\nb\n");
    assert_eq!(LineEnding::Lf.apply(""), "");
    // A `\r\n` that got into the text is a break, not two; a lone `\r` is left.
    assert_eq!(LineEnding::Lf.apply("a\r\nb\nc\rd"), "a\nb\nc\rd");
}

#[test]
fn a_leading_byte_order_mark_is_split_off() {
    assert_eq!(split_bom(b"\xEF\xBB\xBFhello"), (true, &b"hello"[..]));
    assert_eq!(split_bom(b"hello"), (false, &b"hello"[..]));
    assert_eq!(split_bom(b""), (false, &b""[..]));
    // Part of the mark is not the mark.
    assert_eq!(split_bom(b"\xEF\xBB"), (false, &b"\xEF\xBB"[..]));
    // Only the first one: a second is text.
    assert_eq!(
        split_bom(b"\xEF\xBB\xBF\xEF\xBB\xBFx"),
        (true, &b"\xEF\xBB\xBFx"[..])
    );
}

#[test]
fn a_file_is_read_as_text_with_its_details() {
    let plain = DiskText::read(b"a\nb\n").unwrap();
    assert_eq!(plain.text(), "a\nb\n");
    assert_eq!(plain.line_ending(), LineEnding::Lf);
    assert!(!plain.has_bom());

    let windows = DiskText::read(b"\xEF\xBB\xBFa\r\nb\r\n").unwrap();
    assert_eq!(windows.text(), "a\r\nb\r\n");
    assert_eq!(windows.line_ending(), LineEnding::CrLf);
    assert!(windows.has_bom());
    assert_eq!(windows.into_text(), "a\r\nb\r\n");

    let empty = DiskText::read(b"").unwrap();
    assert_eq!(empty.text(), "");
    assert!(!empty.has_bom());
}

#[test]
fn a_file_that_is_not_plain_utf8_text_is_not_read() {
    assert_eq!(
        DiskText::read(b"ab\0cd"),
        Err(FileEditError::NotText(NotText::HasNul))
    );
    // A NUL anywhere counts, not only near the start.
    let mut late = vec![b'a'; 20_000];
    late.push(0);
    assert_eq!(
        DiskText::read(&late),
        Err(FileEditError::NotText(NotText::HasNul))
    );
    // Latin-1 `é` is a lone 0xE9: valid text elsewhere, not UTF-8.
    assert_eq!(
        DiskText::read(b"caf\xE9\n"),
        Err(FileEditError::NotText(NotText::NotUtf8))
    );
}

#[test]
fn edited_text_takes_the_disk_files_line_ending() {
    let lf = EditedText::new("a\nb\n", LineEnding::Lf, false).unwrap();
    assert_eq!(lf.as_str(), "a\nb\n");
    let crlf = EditedText::new("a\nb\n", LineEnding::CrLf, false).unwrap();
    assert_eq!(crlf.as_str(), "a\r\nb\r\n");
}

#[test]
fn edited_text_may_be_empty() {
    assert_eq!(
        EditedText::new("", LineEnding::Lf, false).unwrap().as_str(),
        ""
    );
    assert!(EditedText::new("", LineEnding::CrLf, false)
        .unwrap()
        .into_bytes()
        .is_empty());
}

#[test]
fn edited_text_with_a_nul_is_refused() {
    assert_eq!(
        EditedText::new("a\0b", LineEnding::Lf, false),
        Err(FileEditError::TextHasNul)
    );
    assert_eq!(
        EditedText::new("\0", LineEnding::CrLf, true),
        Err(FileEditError::TextHasNul)
    );
}

#[test]
fn edited_text_is_limited_after_its_line_endings_and_mark_are_put_back() {
    let at_limit = "a".repeat(MAX_TEXT_BYTES);
    assert!(EditedText::new(&at_limit, LineEnding::Lf, false).is_ok());
    assert!(EditedText::new(&at_limit, LineEnding::CrLf, false).is_ok());

    let over = "a".repeat(MAX_TEXT_BYTES + 1);
    assert_eq!(
        EditedText::new(&over, LineEnding::Lf, false),
        Err(FileEditError::TextTooLarge {
            bytes: MAX_TEXT_BYTES + 1
        })
    );

    // A file Lattice saved must be one it can open again, mark included.
    assert_eq!(
        EditedText::new(&at_limit, LineEnding::Lf, true),
        Err(FileEditError::TextTooLarge {
            bytes: MAX_TEXT_BYTES + 3
        })
    );
    let with_mark = "a".repeat(MAX_TEXT_BYTES - 3);
    let saved = EditedText::new(&with_mark, LineEnding::Lf, true).unwrap();
    assert_eq!(saved.into_bytes().len(), MAX_TEXT_BYTES);

    // A million and a half bytes of breaks is under the limit as the editor
    // holds it and over it as the file would be.
    let breaks = "\n".repeat(MAX_TEXT_BYTES * 3 / 4);
    assert!(EditedText::new(&breaks, LineEnding::Lf, false).is_ok());
    assert_eq!(
        EditedText::new(&breaks, LineEnding::CrLf, false),
        Err(FileEditError::TextTooLarge {
            bytes: MAX_TEXT_BYTES * 3 / 2
        })
    );
}

#[test]
fn the_byte_order_mark_goes_first_when_the_disk_file_had_one() {
    let plain = EditedText::new("hi\n", LineEnding::Lf, false).unwrap();
    assert_eq!(plain.into_bytes(), b"hi\n");
    let marked = EditedText::new("hi\n", LineEnding::Lf, true).unwrap();
    assert_eq!(marked.into_bytes(), b"\xEF\xBB\xBFhi\n");
}

#[test]
fn a_file_read_and_written_back_unchanged_is_the_same_bytes() {
    for original in [
        &b"plain\nlines\n"[..],
        b"\xEF\xBB\xBFwith mark\r\nand crlf\r\n",
        b"crlf no final break\r\nlast",
        b"",
        b"\n",
        "caf\u{e9}\n".as_bytes(),
    ] {
        let disk = DiskText::read(original).unwrap();
        // What the editor shows: the text with `\n` breaks.
        let shown = disk.text().replace("\r\n", "\n");
        let written = EditedText::new(&shown, disk.line_ending(), disk.has_bom())
            .unwrap()
            .into_bytes();
        assert_eq!(written, original, "{original:?}");
    }
}

#[test]
fn a_save_writes_when_the_file_is_as_the_editor_found_it() {
    assert_eq!(
        decide(&fingerprint('a'), &fingerprint('a')),
        SaveDecision::Write
    );
    assert_eq!(
        decide(&fingerprint('a'), &fingerprint('b')),
        SaveDecision::Conflict
    );
    // One character is enough.
    let mut other = "a".repeat(64);
    other.replace_range(63.., "b");
    assert_eq!(
        decide(&fingerprint('a'), &Fingerprint::parse(&other).unwrap()),
        SaveDecision::Conflict
    );
}

#[test]
fn a_path_inside_a_git_folder_is_refused() {
    for refused in [
        ".git/config",
        ".git/hooks/pre-commit",
        "sub/.git/HEAD",
        "sub\\.git\\config",
        ".GIT/config",
        // A worktree or submodule's `.git` is a file; still the repository's own.
        ".git",
        // The whole location of a file in a folder that was opened from
        // inside `.git`, which has only harmless relative paths.
        "/work/repo/.git/config",
        "/work/repo/.git/hooks/pre-commit",
        "/work/repo/.GIT/hooks",
        "\\\\?\\C:\\work\\repo\\.git\\config",
    ] {
        assert_eq!(
            check_path(refused),
            Err(FileEditError::InsideGitFolder),
            "{refused}"
        );
    }
    for fine in [
        "src/main.rs",
        ".gitignore",
        ".github/workflows/ci.yml",
        "docs/.gitkeep",
        "git/config",
        "a.git/config",
        "/work/repo/src/main.rs",
        "",
    ] {
        assert_eq!(check_path(fine), Ok(()), "{fine}");
    }
}

#[test]
fn the_refusals_are_written_for_a_person() {
    assert_eq!(
        FileEditError::TextTooLarge {
            bytes: 9 * 1024 * 1024 + 1
        }
        .to_string(),
        "The file would be 10 MiB once saved; Lattice saves files of up to 2 MiB."
    );
    for error in [
        FileEditError::NotAFingerprint,
        FileEditError::NotText(NotText::HasNul),
        FileEditError::NotText(NotText::NotUtf8),
        FileEditError::TextHasNul,
        FileEditError::InsideGitFolder,
    ] {
        let words = error.to_string();
        assert!(words.ends_with('.'), "{words}");
        assert!(!words.contains("FileEditError"), "{words}");
    }
}

proptest! {
    /// Whatever the editor holds, putting CRLF back and taking it out again
    /// gives the text the editor held.
    #[test]
    fn crlf_round_trips_the_editors_text(text in r"[^\r\x00]{0,300}") {
        let written = LineEnding::CrLf.apply(&text);
        prop_assert_eq!(written.replace("\r\n", "\n"), text);
    }

    /// A file is saved back to the bytes it was read from, for any text with
    /// one consistent ending and either BOM state.
    #[test]
    fn a_file_with_one_ending_survives_a_round_trip(
        lines in proptest::collection::vec(r"[^\r\n\x00]{0,40}", 0..12),
        crlf in any::<bool>(),
        bom in any::<bool>(),
    ) {
        let ending = if crlf { "\r\n" } else { "\n" };
        let mut original = Vec::new();
        if bom {
            original.extend_from_slice(b"\xEF\xBB\xBF");
        }
        original.extend_from_slice(lines.join(ending).as_bytes());

        let disk = DiskText::read(&original).unwrap();
        let shown = disk.text().replace("\r\n", "\n");
        let written = EditedText::new(&shown, disk.line_ending(), disk.has_bom())
            .unwrap()
            .into_bytes();
        prop_assert_eq!(written, original);
    }
}
