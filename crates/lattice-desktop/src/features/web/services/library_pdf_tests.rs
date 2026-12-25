//! The library's extractor behind the web feature's PDF port, on a real PDF.
//! `lattice-web` tests the fetch chain around the port with a stub.

use super::*;

/// A one-page PDF holding `lines`, built as the indexing PDF tests build theirs.
fn one_page_pdf(lines: &[&str]) -> Vec<u8> {
    use lopdf::content::{Content, Operation};
    use lopdf::{dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let operations: Vec<Operation> = lines
        .iter()
        .enumerate()
        .flat_map(|(index, text)| {
            vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 11.into()]),
                Operation::new("Td", vec![72.into(), (720 - 16 * index as i64).into()]),
                Operation::new("Tj", vec![Object::string_literal(*text)]),
                Operation::new("ET", vec![]),
            ]
        })
        .collect();
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        Content { operations }.encode().expect("content encodes"),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => content_id,
        "Resources" => resources_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page_id)],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("fixture saves");
    bytes
}

#[tokio::test]
async fn a_pdf_from_the_web_is_read_as_its_text() {
    let text = LibraryPdf
        .extract_pdf_text(one_page_pdf(&[
            "The archived report says the bridge opened in 2014.",
            "It carried two lanes of traffic in each direction.",
        ]))
        .await
        .unwrap();

    assert!(text.contains("bridge opened in 2014"), "{text}");
    assert!(text.contains("two lanes of traffic"), "{text}");
    assert!(!text.contains("%PDF"), "the raw bytes were kept: {text}");
}

#[tokio::test]
async fn bytes_that_are_not_a_pdf_are_an_error() {
    assert!(LibraryPdf
        .extract_pdf_text(b"%PDF-1.5\nnot one".to_vec())
        .await
        .is_err());
}
