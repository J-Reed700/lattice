use super::*;

/// Some id; these tests are about the text, not where it came from.
fn any_id() -> BlobId {
    BlobId::parse("e69de29bb2d1d6434b8b29ae775ad8c2e48c5391").unwrap()
}

fn other_id() -> BlobId {
    BlobId::parse("4b825dc642cb6eb9a060e54bf8d69288fbee4904").unwrap()
}

#[test]
fn text_is_decoded_and_described() {
    let text = describe(b"one\ntwo\n".to_vec(), any_id());
    assert_eq!(text.text.as_deref(), Some("one\ntwo\n"));
    assert_eq!(text.line_count, 2);
    assert_eq!(text.line_ending, LineEnding::Lf);
    assert_eq!(text.size, 8);
    assert!(!text.binary && !text.too_large && !text.lossy);
}

#[test]
fn an_empty_file_is_empty_text() {
    let text = describe(Vec::new(), any_id());
    assert_eq!(text.text.as_deref(), Some(""));
    assert_eq!((text.line_count, text.size), (0, 0));
    assert_eq!(text.line_ending, LineEnding::Lf);
}

#[test]
fn a_byte_order_mark_is_stripped_but_counted_in_the_size() {
    let text = describe(b"\xEF\xBB\xBFhi\n".to_vec(), any_id());
    assert_eq!(text.text.as_deref(), Some("hi\n"));
    assert_eq!(text.size, 6);
    assert!(!text.lossy);
}

#[test]
fn text_that_is_not_utf8_is_decoded_lossily_and_flagged() {
    let text = describe(b"caf\xE9\n".to_vec(), any_id());
    assert_eq!(text.text.as_deref(), Some("caf\u{FFFD}\n"));
    assert!(text.lossy);
    assert!(!text.binary);
}

#[test]
fn a_nul_in_the_first_8_kib_makes_a_file_binary() {
    let binary = describe(b"a\0b".to_vec(), any_id());
    assert!(binary.binary);
    assert_eq!(binary.text, None);
    assert_eq!(binary.size, 3);
    let mut late = vec![b'a'; BINARY_SNIFF_BYTES];
    late.push(0);
    let text = describe(late, any_id());
    assert!(!text.binary, "a NUL past the first 8 KiB is not looked for");
    assert!(text.text.is_some());
}

#[test]
fn line_endings_are_lf_crlf_or_mixed() {
    assert_eq!(line_ending(""), LineEnding::Lf);
    assert_eq!(line_ending("no break"), LineEnding::Lf);
    assert_eq!(line_ending("a\nb\n"), LineEnding::Lf);
    assert_eq!(line_ending("a\r\nb\r\n"), LineEnding::CrLf);
    assert_eq!(line_ending("a\r\nb\n"), LineEnding::Mixed);
    assert_eq!(line_ending("a\nb\r\n"), LineEnding::Mixed);
    // A lone carriage return is text, not a line break.
    assert_eq!(line_ending("a\rb\n"), LineEnding::Lf);
}

#[test]
fn a_file_marked_binary_or_too_large_carries_only_its_size() {
    assert_eq!(binary(10, any_id()).size, 10);
    assert!(binary(10, any_id()).binary && binary(10, any_id()).text.is_none());
    let large = too_large(9_000_000, any_id());
    assert!(large.too_large && !large.binary && large.text.is_none());
    assert_eq!(large.size, 9_000_000);
}

#[test]
fn every_kind_of_result_carries_the_id_it_was_given() {
    assert_eq!(describe(b"text\n".to_vec(), other_id()).id, other_id());
    assert_eq!(describe(b"a\0b".to_vec(), other_id()).id, other_id());
    assert_eq!(binary(1, other_id()).id, other_id());
    assert_eq!(too_large(1, other_id()).id, other_id());
}
