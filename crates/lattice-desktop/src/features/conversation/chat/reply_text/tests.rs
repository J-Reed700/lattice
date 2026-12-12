use super::*;
use crate::features::conversation::chat::retrieval::source_names::name_sources;
use lattice_core::application::services::model_contract::test_support::ClashingWith;
use serde_json::json;
use std::sync::Arc;

fn source(document: &str, old_number: Option<u32>) -> SourceDto {
    SourceDto {
        page_number: None,
        from_ocr: false,
        document_id: document.to_owned(),
        chunk_id: format!("{document}-chunk"),
        content: "Passage".to_owned(),
        score: 0.5,
        path: None,
        position: None,
        file_name: format!("{document}.txt"),
        file_path: format!("/notes/{document}.txt"),
        mime_type: "text/plain".to_owned(),
        category: "Text File".to_owned(),
        file_size_bytes: 10,
        modified_at: "2025-01-01T00:00:00Z".to_owned(),
        excerpt: None,
        highlights: None,
        section: None,
        chunk_index: None,
        chunk_excerpts: None,
        citation_id: old_number,
        web_snapshot: None,
    }
}

/// A conversation that already names one source of its own, so the numbers an
/// old message's sources get are not the numbers they had.
fn names_with_one_source() -> TurnNames {
    let names = TurnNames::unstored();
    let mut earlier = vec![source("doc-earlier", None)];
    name_sources(&names, &mut earlier).unwrap();
    names
}

fn named(names: &TurnNames, documents: &[&str]) -> Vec<SourceDto> {
    let mut sources: Vec<SourceDto> = documents
        .iter()
        .map(|document| source(document, None))
        .collect();
    name_sources(names, &mut sources).unwrap();
    sources
}

#[test]
fn an_old_marker_becomes_a_reference_to_its_own_source() {
    let names = names_with_one_source();
    let sources = vec![
        source("doc-a", Some(1)),
        source("doc-b", Some(2)),
        source("doc-c", Some(3)),
    ];
    let reply =
        ReplyText::legacy(&names, None, "Start [2] and [1, 3]. Not [9].", &sources).unwrap();
    assert_eq!(reply.text, "Start [s3] and [s2][s4]. Not [9].");
    assert_eq!(reply.cited(), vec![3, 2, 4]);
    assert_eq!(reply.references.len(), 3);
}

#[test]
fn an_old_marker_in_code_or_a_link_or_a_formula_is_left_alone() {
    let names = names_with_one_source();
    let sources = vec![source("doc-a", Some(1))];
    let content = "Use `v[1]` here, see [1](https://example.com), $a[1]$.\n```\nv[1]\n```\n";
    let reply = ReplyText::legacy(&names, None, content, &sources).unwrap();
    assert_eq!(reply.text, content);
    assert!(reply.references.is_empty());
}

#[test]
fn an_old_number_two_sources_share_names_nothing() {
    let names = names_with_one_source();
    let sources = vec![source("doc-a", Some(1)), source("doc-b", Some(1))];
    let reply = ReplyText::legacy(&names, None, "Both [1].", &sources).unwrap();
    assert_eq!(reply.text, "Both [1].");
    assert!(reply.references.is_empty());
}

#[test]
fn a_new_reply_keeps_resolved_markers_and_leaves_the_rest_as_text() {
    let names = TurnNames::unstored();
    named(&names, &["doc-a", "doc-b"]);
    let reply = ReplyText::read(
        &names,
        markers(None),
        "`[s1]` code, then [s2] and [s9] and [3].",
    );
    assert_eq!(reply.text, "`[s1]` code, then [s2] and [s9] and [3].");
    assert_eq!(reply.cited(), vec![2]);
}

#[test]
fn a_reply_is_stored_as_text_and_places_and_read_back_the_same() {
    let names = TurnNames::unstored();
    named(&names, &["doc-a", "doc-b", "doc-c"]);
    let reply = ReplyText::read(&names, markers(None), "Rule [s1], and é [s3]; also [s2].");
    let metadata = json!({ "references": reply.metadata() });
    assert_eq!(
        ReplyText::stored(&reply.text, &metadata),
        Some(reply.clone())
    );
    assert_eq!(reply.cited(), vec![1, 3, 2]);
    assert!(ReplyText::stored(&reply.text, &json!({ "sources": [] })).is_none());
}

#[test]
fn a_stored_place_that_does_not_fit_its_text_is_dropped() {
    let metadata = json!({ "references": [
        { "start": 0, "end": 99, "prefix": "s", "number": 1, "lines": null, "reference": null },
        { "start": 2, "end": 6, "prefix": "z", "number": 1, "lines": null, "reference": null },
    ]});
    let reply = ReplyText::stored("a [s1] b", &metadata).unwrap();
    assert!(reply.references.is_empty());
}

#[test]
fn what_a_range_cites_and_says_leaves_out_the_markers() {
    let names = TurnNames::unstored();
    named(&names, &["doc-a", "doc-b"]);
    let text = "First claim [s1][s2]. Second claim [s2].";
    let reply = ReplyText::read(&names, markers(None), text);
    let split = text.find(". Second").unwrap() + 1;
    assert_eq!(reply.cited_in(0..split), vec![1, 2]);
    assert_eq!(reply.cited_in(split..text.len()), vec![2]);
    assert_eq!(reply.without_references_in(0..split), "First claim.");
    assert_eq!(reply.without_references(), "First claim. Second claim.");
}

#[test]
fn the_frontend_gets_text_and_references_in_order() {
    let names = TurnNames::unstored();
    named(&names, &["doc-a"]);
    let reply = ReplyText::read(&names, markers(None), "See [s1] now");
    let pieces = reply.pieces();
    assert_eq!(pieces.len(), 3);
    assert_eq!(
        pieces[0],
        ReplyPieceDto::Text {
            text: "See ".to_owned()
        }
    );
    match &pieces[1] {
        ReplyPieceDto::Reference { reference } => {
            assert_eq!(reference.written, "[s1]");
            assert_eq!(reference.kind, "source");
            assert_eq!(reference.number, 1);
            assert!(reference.lines.is_none() && reference.name.is_none());
        }
        other => panic!("not a reference: {other:?}"),
    }
}

fn folder_source(names: Arc<TurnNames>) -> (tempfile::TempDir, TurnSource) {
    let dir = tempfile::tempdir().unwrap();
    let scope = lattice_core::shared::fs::scope::Scope::open(dir.path().to_str().unwrap()).unwrap();
    let turn =
        crate::features::explorer::prompt::ExplorerTurn::with_index(scope, None, None, names);
    (dir, Arc::new(turn))
}

#[test]
fn an_explorer_turn_reads_an_old_backtick_line_reference_as_a_file_reference() {
    let names = Arc::new(TurnNames::unstored());
    let (_dir, source) = folder_source(Arc::clone(&names));
    let reply = ReplyText::legacy(
        &names,
        Some(&source),
        "See `src/a.rs:3-5` and `cargo build`.",
        &[],
    )
    .unwrap();
    assert_eq!(reply.text, "See [f1:3-5] and `cargo build`.");
    assert_eq!(reply.references.len(), 1);
    let wire = wire(&reply.references[0].reference);
    assert_eq!(wire.kind, "file");
    assert_eq!(wire.name.as_deref(), Some("src/a.rs"));
    assert_eq!(wire.lines, Some(LinesDto { first: 3, last: 5 }));

    let plain = ReplyText::legacy(&names, None, "See `src/a.rs:3-5`.", &[]).unwrap();
    assert_eq!(plain.text, "See `src/a.rs:3-5`.");
}

#[test]
fn a_reply_of_a_turn_without_a_folder_keeps_a_file_marker_as_text() {
    let names = Arc::new(TurnNames::unstored());
    let (_dir, source) = folder_source(Arc::clone(&names));
    ReplyText::legacy(&names, Some(&source), "`src/a.rs:1`", &[]).unwrap();
    let reply = ReplyText::read(&names, markers(None), "See [f1:2].");
    assert_eq!(reply.text, "See [f1:2].");
    assert!(reply.references.is_empty());
    let with_folder = ReplyText::read(&names, markers(Some(&source)), "See [f1:2].");
    assert_eq!(with_folder.references.len(), 1);
}

#[test]
fn an_old_reply_whose_sources_cannot_be_named_is_an_error_and_not_read_without_them() {
    let names = TurnNames::unstored();
    names.name(ClashingWith::<Source>::new()).unwrap();
    let sources = vec![source("doc-a", Some(1))];

    let error = ReplyText::legacy(&names, None, "See [1].", &sources).unwrap_err();

    assert!(error.to_string().contains("handle prefix 's'"), "{error}");
}

/// A version of a file in a review is pointed at as `[r1:11-12]`, saved with
/// the version it names, and drawn by the page as a path and a target.
#[test]
fn a_reply_points_at_lines_of_a_version_of_a_file_in_a_review() {
    use lattice_core::application::contracts::replies::{RevisionSideDto, RevisionTargetDto};
    use lattice_core::application::services::model_contract::reply::Place;
    use lattice_core::application::services::tool_handles::{
        RevisionFile, RevisionFileRef, RevisionSide,
    };

    let names = TurnNames::unstored();
    names
        .name(RevisionFile(RevisionFileRef::InSnapshot {
            snapshot_id: "s1".to_owned(),
            side: RevisionSide::Head,
            path: "src/a.rs".to_owned(),
        }))
        .unwrap();
    names
        .name(RevisionFile(RevisionFileRef::AtCommit {
            commit: "d".repeat(40),
            path: "src/b.rs".to_owned(),
        }))
        .unwrap();
    let revision_markers = markers(None).of_lines::<RevisionFile>(Place::Inline);

    let reply = ReplyText::read(
        &names,
        revision_markers,
        "It overflows at [r1:11-12] and [r2:3].",
    );
    assert_eq!(reply.text, "It overflows at [r1:11-12] and [r2:3].");
    assert_eq!(reply.references.len(), 2);

    let in_round = wire(&reply.references[0].reference);
    assert_eq!(in_round.kind, "revision");
    assert_eq!(in_round.name.as_deref(), Some("src/a.rs"));
    assert_eq!(
        in_round.lines,
        Some(LinesDto {
            first: 11,
            last: 12
        })
    );
    assert_eq!(
        in_round.revision,
        Some(RevisionTargetDto::InSnapshot {
            snapshot_id: "s1".to_owned(),
            side: RevisionSideDto::Head,
            path: "src/a.rs".to_owned(),
        })
    );
    let at_commit = wire(&reply.references[1].reference);
    assert_eq!(at_commit.name.as_deref(), Some("src/b.rs"));
    assert_eq!(
        at_commit.revision,
        Some(RevisionTargetDto::AtCommit {
            commit: "d".repeat(40),
            path: "src/b.rs".to_owned(),
        })
    );

    let metadata = json!({ "references": reply.metadata() });
    assert_eq!(
        ReplyText::stored(&reply.text, &metadata),
        Some(reply.clone()),
        "a saved reply gives its references back"
    );

    let plain = ReplyText::read(&names, markers(None), "See [r1:11].");
    assert!(
        plain.references.is_empty(),
        "a turn that cannot point into a review keeps the marker as text"
    );
}
