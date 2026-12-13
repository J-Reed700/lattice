use super::*;
use lattice_core::application::ports::git_repository::LineEnding;

/// Some id; these tests verify that `lattice-git` shares `FileText`'s decoding
/// rules and sniff window.
fn any_id() -> BlobId {
    BlobId::parse("e69de29bb2d1d6434b8b29ae775ad8c2e48c5391").unwrap()
}

fn other_id() -> BlobId {
    BlobId::parse("4b825dc642cb6eb9a060e54bf8d69288fbee4904").unwrap()
}

#[test]
fn sniff_window_matches_canonical_file_text_constant() {
    assert_eq!(BINARY_SNIFF_BYTES, FileText::BINARY_SNIFF_BYTES);
}

#[test]
fn text_is_decoded_and_described() {
    let text = FileText::decode_owned(b"one\ntwo\n".to_vec(), any_id());
    assert_eq!(text.text.as_deref(), Some("one\ntwo\n"));
    assert_eq!(text.line_count, 2);
    assert_eq!(text.line_ending, LineEnding::Lf);
    assert_eq!(text.size, 8);
    assert!(!text.binary && !text.too_large && !text.lossy);
}

#[test]
fn every_kind_of_result_carries_the_id_it_was_given() {
    assert_eq!(
        FileText::decode_owned(b"text\n".to_vec(), other_id()).id,
        other_id()
    );
    assert_eq!(
        FileText::decode_owned(b"a\0b".to_vec(), other_id()).id,
        other_id()
    );
    assert_eq!(FileText::binary(other_id(), 1).id, other_id());
    assert_eq!(FileText::too_large(other_id(), 1).id, other_id());
}
