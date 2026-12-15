use super::*;

const LIMITS: ReadLimits = ReadLimits { max_bytes: 64 };

fn any_id() -> BlobId {
    BlobId::parse("e69de29bb2d1d6434b8b29ae775ad8c2e48c5391").unwrap()
}

fn other_id() -> BlobId {
    BlobId::parse("4b825dc642cb6eb9a060e54bf8d69288fbee4904").unwrap()
}

#[test]
fn line_ending_detect_classifies_lf_crlf_and_mixed() {
    assert_eq!(LineEnding::detect(""), LineEnding::Lf);
    assert_eq!(LineEnding::detect("no break"), LineEnding::Lf);
    assert_eq!(LineEnding::detect("a\nb\n"), LineEnding::Lf);
    assert_eq!(LineEnding::detect("a\r\nb\r\n"), LineEnding::CrLf);
    assert_eq!(LineEnding::detect("a\r\nb\n"), LineEnding::Mixed);
    assert_eq!(LineEnding::detect("a\nb\r\n"), LineEnding::Mixed);
    // A lone carriage return is text, not a line break.
    assert_eq!(LineEnding::detect("a\rb\n"), LineEnding::Lf);
}

#[test]
fn decode_and_decode_owned_preserve_text_and_metadata() {
    for text in [
        FileText::decode(b"one\ntwo\n", None, &LIMITS, any_id()),
        FileText::decode_owned(b"one\ntwo\n".to_vec(), any_id()),
    ] {
        assert_eq!(text.text.as_deref(), Some("one\ntwo\n"));
        assert_eq!(text.line_count, 2);
        assert_eq!(text.line_ending, LineEnding::Lf);
        assert_eq!(text.size, 8);
        assert!(!text.binary && !text.too_large && !text.lossy);
    }

    let crlf = FileText::decode(b"a\r\nb\r\n", None, &LIMITS, any_id());
    assert_eq!(crlf.text.as_deref(), Some("a\r\nb\r\n"));
    assert_eq!(crlf.line_ending, LineEnding::CrLf);
    assert_eq!(crlf.line_count, 2);
}

#[test]
fn empty_file_decodes_as_empty_text() {
    for text in [
        FileText::decode(b"", None, &LIMITS, any_id()),
        FileText::decode_owned(Vec::new(), any_id()),
    ] {
        assert_eq!(text.text.as_deref(), Some(""));
        assert_eq!((text.line_count, text.size), (0, 0));
        assert_eq!(text.line_ending, LineEnding::Lf);
    }
}

#[test]
fn utf8_bom_is_stripped_from_text_but_counted_in_size() {
    for text in [
        FileText::decode(b"\xEF\xBB\xBFhi\n", None, &LIMITS, any_id()),
        FileText::decode_owned(b"\xEF\xBB\xBFhi\n".to_vec(), any_id()),
    ] {
        assert_eq!(text.text.as_deref(), Some("hi\n"));
        assert_eq!(text.size, 6);
        assert!(!text.lossy);
    }
}

#[test]
fn invalid_utf8_is_decoded_lossily_and_flagged() {
    for text in [
        FileText::decode(b"caf\xE9\n", None, &LIMITS, any_id()),
        FileText::decode_owned(b"caf\xE9\n".to_vec(), any_id()),
    ] {
        assert_eq!(text.text.as_deref(), Some("caf\u{FFFD}\n"));
        assert!(text.lossy);
        assert!(!text.binary);
    }
}

#[test]
fn nul_in_first_8_kib_marks_binary_and_late_nul_does_not() {
    for binary in [
        FileText::decode(b"a\0b", None, &LIMITS, any_id()),
        FileText::decode_owned(b"a\0b".to_vec(), any_id()),
    ] {
        assert!(binary.binary);
        assert_eq!(binary.text, None);
        assert_eq!(binary.size, 3);
    }

    let mut late = vec![b'a'; FileText::BINARY_SNIFF_BYTES];
    late.push(0);
    let roomy = ReadLimits { max_bytes: 1 << 20 };
    assert!(!FileText::decode(&late, None, &roomy, any_id()).binary);
    let owned = FileText::decode_owned(late, any_id());
    assert!(!owned.binary);
    assert!(owned.text.is_some());
}

#[test]
fn decode_respects_read_limits_and_declared_total_size() {
    let big = vec![b'a'; 65];
    let cut = FileText::decode(&big, None, &LIMITS, any_id());
    assert!(cut.too_large && !cut.binary && cut.text.is_none());
    assert_eq!(cut.size, 65);

    let known = FileText::decode(&big, Some(9_000), &LIMITS, any_id());
    assert!(known.too_large && !known.binary && known.text.is_none());
    assert_eq!(known.size, 9_000);

    // Declared total smaller than bytes actually read keeps the larger value.
    let understated = FileText::decode(&big, Some(10), &LIMITS, any_id());
    assert!(understated.too_large);
    assert_eq!(understated.size, 65);

    // Exactly at the limit still decodes.
    let exact = FileText::decode(&[b'a'; 64], None, &LIMITS, any_id());
    assert!(!exact.too_large && exact.text.is_some());
}

#[test]
fn large_binary_file_sets_both_binary_and_too_large() {
    let mut big = vec![b'a'; 65];
    big[3] = 0;
    let text = FileText::decode(&big, None, &LIMITS, any_id());
    assert!(text.binary && text.too_large && text.text.is_none());
}

#[test]
fn binary_and_too_large_constructors_preserve_id_and_size() {
    let bin = FileText::binary(other_id(), 10);
    assert_eq!(bin.id, other_id());
    assert_eq!(bin.size, 10);
    assert!(bin.binary && !bin.too_large && bin.text.is_none());

    let large = FileText::too_large(other_id(), 9_000_000);
    assert_eq!(large.id, other_id());
    assert_eq!(large.size, 9_000_000);
    assert!(large.too_large && !large.binary && large.text.is_none());
}

#[test]
fn default_change_options_keep_their_documented_guards_and_extended_read_limit_is_32_mib() {
    // The defaults bound one snapshot's hashing, write transaction and IPC
    // payload (see `ChangeOptions::default`); past them the set is marked
    // truncated rather than silently cut.
    let options = ChangeOptions::default();
    assert_eq!(options.max_files, 5_000);
    assert_eq!(options.max_untracked, 2_000);
    assert_eq!(ReadLimits::EXTENDED.max_bytes, 32 * 1024 * 1024);
}
