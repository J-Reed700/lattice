use super::*;
use crate::application::services::model_contract::test_support::ClashingWith;
use serde_json::json;

fn name_sources(names: &TurnNames, document_ids: &[&str]) -> Vec<String> {
    let things: Vec<Source> = document_ids
        .iter()
        .map(|document_id| Source {
            document_id: (*document_id).to_owned(),
            chunk_id: format!("{document_id}-chunk"),
        })
        .collect();
    names
        .name_all(&things)
        .unwrap()
        .iter()
        .map(|handle| handle.bracketed())
        .collect()
}

/// A tool offered with `parameters`, each a string the model writes.
fn offered(name: &str, parameters: &[&str]) -> OfferedTool {
    let properties: serde_json::Map<String, Value> = parameters
        .iter()
        .map(|parameter| ((*parameter).to_owned(), json!({"type": "string"})))
        .collect();
    OfferedTool {
        name: name.to_owned(),
        description: String::new(),
        parameters: json!({"type": "object", "properties": properties}),
    }
}

/// The handles of a turn that offers `tools`.
fn offering(tools: &[OfferedTool]) -> ToolHandles {
    ToolHandles::in_turn(Arc::new(TurnNames::unstored()), tools)
}

#[test]
fn a_thing_the_turn_cannot_name_fails_the_naming_and_the_others_keep_their_names() {
    let names = Arc::new(TurnNames::unstored());
    names.name(ClashingWith::<Document>::new()).unwrap();
    let handles = ToolHandles::in_turn(names, &[]).in_request("request-1");

    let error = handles.document("doc-kiln").unwrap_err();
    assert!(error.to_string().contains("handle prefix 'd'"), "{error}");
    assert!(handles
        .more(Resume {
            tool: "get_document".to_owned(),
            arguments: json!({}),
        })
        .is_ok());
    assert_eq!(handles.message("msg-1").unwrap(), "[h1]");
    assert_eq!(
        handles.picture("![A lamp](img-2)").unwrap().as_deref(),
        Some("[i1]")
    );
}

#[test]
fn a_read_on_name_of_a_thing_the_turn_cannot_name_is_an_error() {
    let names = Arc::new(TurnNames::unstored());
    names.name(ClashingWith::<More>::new()).unwrap();
    let handles = ToolHandles::in_turn(names, &[]);
    let call = json!({});
    let view = CallView::new("get_document", &call, &handles);

    assert!(view.read_on(&[("offset", json!(10))]).is_err());
}

#[test]
fn a_document_a_result_showed_opens_by_its_name() {
    let handles = ToolHandles::unstored();
    let name = handles.document("doc-kiln").unwrap();
    let called = handles
        .read_call("get_document", &json!({"document": name}))
        .unwrap();
    assert_eq!(called.tool, "get_document");
    assert_eq!(called.arguments, json!({"document_id": "doc-kiln"}));
}

#[test]
fn a_name_is_written_with_or_without_brackets() {
    let handles = ToolHandles::unstored();
    let name = handles.document("doc-kiln").unwrap();
    let bare = name.trim_matches(|c| c == '[' || c == ']').to_string();
    let called = handles
        .read_call("get_document", &json!({"document": bare}))
        .unwrap();
    assert_eq!(called.arguments["document_id"], "doc-kiln");
}

#[test]
fn a_source_of_the_context_opens_by_its_name() {
    let names = Arc::new(TurnNames::unstored());
    let sources = name_sources(&names, &["doc-a", "doc-b"]);
    let handles = ToolHandles::in_turn(names, &[]);
    let called = handles
        .read_call("get_document", &json!({"document": sources[1]}))
        .unwrap();
    assert_eq!(called.arguments["document_id"], "doc-b");
}

#[test]
fn a_source_is_opened_by_its_name_in_a_later_turn_of_the_conversation() {
    let names = Arc::new(TurnNames::unstored());
    let first = name_sources(&names, &["doc-a"]);
    let later = name_sources(&names, &["doc-b", "doc-a"]);
    assert_eq!(later[1], first[0]);
    let handles = ToolHandles::in_turn(names, &[]);
    let called = handles
        .read_call("get_document", &json!({"document": first[0]}))
        .unwrap();
    assert_eq!(called.arguments["document_id"], "doc-a");
}

#[test]
fn a_source_name_nothing_showed_is_an_error_the_model_can_act_on() {
    let names = Arc::new(TurnNames::unstored());
    name_sources(&names, &["doc-a"]);
    let handles = ToolHandles::in_turn(names, &[]);
    let error = handles
        .read_call("get_document", &json!({"document": "[s7]"}))
        .unwrap_err();
    assert!(error.0.contains("names nothing shown"), "{error:?}");
}

#[test]
fn a_bare_number_is_no_name() {
    let names = Arc::new(TurnNames::unstored());
    name_sources(&names, &["doc-a"]);
    let handles = ToolHandles::in_turn(names, &[]);
    let error = handles
        .read_call("get_document", &json!({"document": "[1]"}))
        .unwrap_err();
    assert!(error.0.contains("names nothing shown"), "{error:?}");
}

#[test]
fn an_unknown_name_is_an_error_and_not_a_document() {
    let handles = ToolHandles::unstored();
    let error = handles
        .read_call("get_document", &json!({"document": "d9"}))
        .unwrap_err();
    assert!(error.0.contains("names nothing shown"), "{error:?}");
}

#[test]
fn an_id_or_an_offset_the_model_writes_is_not_taken() {
    let handles = offering(&[offered(
        "get_document",
        &[DOCUMENT_PARAMETER, "max_content_length"],
    )]);
    let name = handles.document("doc-kiln").unwrap();
    let called = handles
        .read_call(
            "get_document",
            &json!({"document": name, "document_id": "other", "offset": 40, "max_content_length": 900}),
        )
        .unwrap();
    assert_eq!(
        called.arguments,
        json!({"max_content_length": 900, "document_id": "doc-kiln"})
    );
}

/// What the offered schema lists is the model's to write; an offset, a page
/// or a position it does not list is the app's, and is not taken.
#[test]
fn an_argument_the_offered_schema_does_not_list_is_not_taken() {
    let handles = offering(&[
        offered("read_chapter", &["chapter"]),
        offered("search_tides", &["query", "max_results"]),
    ]);
    let read = handles
        .read_call("read_chapter", &json!({"chapter": "[c1]", "offset": 40}))
        .unwrap();
    assert_eq!(read.arguments, json!({"chapter": "[c1]"}));
    let searched = handles
        .read_call(
            "search_tides",
            &json!({"query": "tide tables", "page": 4, "position": 30, "max_results": 5}),
        )
        .unwrap();
    assert_eq!(
        searched.arguments,
        json!({"query": "tide tables", "max_results": 5})
    );
}

/// A tool the turn did not offer lists nothing, so nothing the model wrote
/// for it is taken.
#[test]
fn a_tool_the_turn_did_not_offer_takes_nothing_the_model_wrote() {
    let handles = offering(&[offered("read_chapter", &["chapter"])]);
    let called = handles
        .read_call("read_glaze", &json!({"glaze": "celadon", "offset": 40}))
        .unwrap();
    assert_eq!(called.arguments, json!({}));
}

#[test]
fn read_more_runs_the_call_that_stopped_from_where_it_stopped() {
    let handles = ToolHandles::unstored();
    let call = json!({"document_id": "doc-kiln"});
    let view = CallView::new("get_document", &call, &handles);
    let name = view.read_on(&[("offset", json!(4000))]).unwrap();
    let called = handles
        .read_call(READ_MORE, &json!({"handle": name}))
        .unwrap();
    assert_eq!(called.tool, "get_document");
    assert_eq!(
        called.arguments,
        json!({"document_id": "doc-kiln", "offset": 4000})
    );
}

#[test]
fn the_same_stopping_point_has_one_name() {
    let handles = ToolHandles::unstored();
    let call = json!({"query": "kiln"});
    let view = CallView::new("semantic_search", &call, &handles);
    assert_eq!(
        view.read_on(&[("offset", json!(10))]).unwrap(),
        view.read_on(&[("offset", json!(10))]).unwrap()
    );
    assert_ne!(
        view.read_on(&[("offset", json!(10))]).unwrap(),
        view.read_on(&[("offset", json!(20))]).unwrap()
    );
}

#[test]
fn read_more_with_a_name_nothing_showed_says_how_to_get_one() {
    let handles = ToolHandles::unstored();
    let error = handles
        .read_call(READ_MORE, &json!({"handle": "m3"}))
        .unwrap_err();
    assert!(error.0.contains("names nothing shown"), "{error:?}");
}

#[test]
fn a_history_message_is_read_by_its_name_and_never_by_sequence_or_byte() {
    let handles = offering(&[offered(
        READ_CONVERSATION_HISTORY,
        &["message", "max_bytes"],
    )]);
    let name = handles.message("msg-1").unwrap();
    let called = handles
        .read_call(
            READ_CONVERSATION_HISTORY,
            &json!({"message": name, "from_sequence": 3, "start_byte": 90, "max_bytes": 2000}),
        )
        .unwrap();
    assert_eq!(
        called.arguments,
        json!({"message_ids": ["msg-1"], "max_bytes": 2000})
    );
}

#[test]
fn the_handle_parameters_are_plain_strings_in_a_static_schema() {
    assert_eq!(document_property()["type"], "string");
    assert!(document_property().get("enum").is_none());
    assert_eq!(message_property()["type"], "string");
    let definition = read_more_definition().unwrap();
    assert_eq!(definition.name, READ_MORE);
    assert_eq!(definition.input_schema["required"], json!(["handle"]));
}

mod pictures {
    use super::*;
    use crate::application::services::model_contract::kept::TurnNames;
    use crate::application::services::model_contract::reply::{split, Markers, Piece, Place};
    use std::sync::Arc;

    const LINE: &str = "![A kiln](img-1)";

    fn references(names: &TurnNames, reply: &str) -> Vec<Reference> {
        let markers = Markers::new().of::<Picture>(Place::OwnLine);
        names
            .with(|scope| split(scope, markers, reply))
            .into_iter()
            .filter_map(|piece| match piece {
                Piece::Reference(reference) => Some(reference),
                Piece::Text(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_picture_is_named_only_within_a_request() {
        assert_eq!(ToolHandles::unstored().picture(LINE).unwrap(), None);
        let handles = ToolHandles::unstored().in_request("request-1");
        assert_eq!(handles.picture(LINE).unwrap().as_deref(), Some("[i1]"));
        assert_eq!(handles.picture(LINE).unwrap().as_deref(), Some("[i1]"));
        assert_eq!(
            handles.picture("![A lamp](img-2)").unwrap().as_deref(),
            Some("[i2]")
        );
    }

    #[test]
    fn a_picture_name_stands_for_the_line_of_its_own_request() {
        let names = Arc::new(TurnNames::unstored());
        let first = ToolHandles::in_turn(Arc::clone(&names), &[]).in_request("request-1");
        assert_eq!(first.picture(LINE).unwrap().as_deref(), Some("[i1]"));
        let found = references(&names, "Before.\n\n[i1]\n");
        assert_eq!(found.len(), 1);
        assert_eq!(
            found.first().and_then(|r| picture_line(r, "request-1")),
            Some(LINE.to_owned())
        );
        assert_eq!(
            found.first().and_then(|r| picture_line(r, "request-2")),
            None
        );
    }

    #[test]
    fn the_same_markdown_in_another_request_is_another_picture() {
        let names = Arc::new(TurnNames::unstored());
        let first = ToolHandles::in_turn(Arc::clone(&names), &[]).in_request("request-1");
        let second = ToolHandles::in_turn(Arc::clone(&names), &[]).in_request("request-2");
        assert_eq!(first.picture(LINE).unwrap().as_deref(), Some("[i1]"));
        assert_eq!(second.picture(LINE).unwrap().as_deref(), Some("[i2]"));
    }
}

mod source_results {
    use super::*;
    use crate::application::ports::turn_source::SourcePassages;

    fn resume() -> Resume {
        Resume {
            tool: "read_lesson".to_owned(),
            arguments: json!({"lesson": "[l1]", "offset": 1800}),
        }
    }

    fn text_of(result: &SourceResult) -> &str {
        match &result.body {
            SourceBody::Text(text) => text,
            SourceBody::Passages(_) => panic!("passages, not text"),
        }
    }

    #[test]
    fn a_text_that_read_to_the_end_is_that_text_alone() {
        let data = SourceResult::text("Spring tides come twice a month.", None)
            .into_data()
            .unwrap();
        assert_eq!(data, json!("Spring tides come twice a month."));

        let back = SourceResult::from_data(&data).unwrap();
        assert_eq!(text_of(&back), "Spring tides come twice a month.");
        assert_eq!(back.read_on, None);
    }

    #[test]
    fn a_text_that_stopped_carries_the_call_that_reads_on_and_gives_it_back() {
        let data = SourceResult::text("Spring tides come", Some(resume()))
            .into_data()
            .unwrap();
        assert_eq!(data["text"], "Spring tides come");
        assert_eq!(data["read_on"]["tool"], "read_lesson");

        let back = SourceResult::from_data(&data).unwrap();
        assert_eq!(text_of(&back), "Spring tides come");
        assert_eq!(back.read_on, Some(resume()));
    }

    #[test]
    fn a_text_object_without_a_call_to_read_on_is_a_text_alone() {
        let back = SourceResult::from_data(&json!({"text": "Neap tides"})).unwrap();
        assert_eq!(text_of(&back), "Neap tides");
        assert_eq!(back.read_on, None);
    }

    #[test]
    fn a_null_read_on_is_no_call_to_read_on() {
        let text =
            SourceResult::from_data(&json!({"text": "Neap tides", "read_on": null})).unwrap();
        assert_eq!(text_of(&text), "Neap tides");
        assert_eq!(text.read_on, None);

        let passages = SourceResult::from_data(&json!({"passages": [], "read_on": null})).unwrap();
        assert!(matches!(passages.body, SourceBody::Passages(_)));
        assert_eq!(passages.read_on, None);
    }

    #[test]
    fn passages_carry_the_call_that_reads_on_beside_their_own_note() {
        let passages = SourcePassages {
            passages: Vec::new(),
            note: Some("Characters 0 to 900 of 4000.".to_owned()),
        };
        let data = SourceResult::passages(passages, Some(resume()))
            .into_data()
            .unwrap();
        assert_eq!(data["note"], "Characters 0 to 900 of 4000.");
        assert_eq!(data["read_on"]["arguments"]["offset"], 1800);
        assert!(
            serde_json::from_value::<SourcePassages>(data.clone()).is_ok(),
            "a reader that wants only the passages still reads them"
        );

        let back = SourceResult::from_data(&data).unwrap();
        match &back.body {
            SourceBody::Passages(passages) => {
                assert_eq!(
                    passages.note.as_deref(),
                    Some("Characters 0 to 900 of 4000.")
                );
            }
            SourceBody::Text(text) => panic!("text, not passages: {text}"),
        }
        assert_eq!(back.read_on, Some(resume()));
    }

    #[test]
    fn passages_that_read_to_the_end_carry_no_call_to_read_on() {
        let data = SourceResult::passages(SourcePassages::default(), None)
            .into_data()
            .unwrap();
        assert!(data.get("read_on").is_none(), "{data}");
        let back = SourceResult::from_data(&data).unwrap();
        assert_eq!(back.read_on, None);
    }

    /// Data that is neither is no source result, whatever else it carries:
    /// the error names that, not the call to read on beside it.
    #[test]
    fn data_that_is_neither_text_nor_passages_is_an_error() {
        for data in [
            json!({"results": []}),
            json!({"results": [], "read_on": "later"}),
            json!({"text": 7, "read_on": {"tool": 3}}),
            json!(7),
            json!(null),
            json!([1]),
        ] {
            let error = SourceResult::from_data(&data).unwrap_err();
            assert!(
                error.to_string().contains("neither text nor passages"),
                "{data}: {error}"
            );
        }
    }

    #[test]
    fn a_call_to_read_on_that_cannot_be_read_is_an_error_and_not_a_text_alone() {
        for data in [
            json!({"text": "Spring tides", "read_on": {"tool": 3}}),
            json!({"passages": [], "read_on": "later"}),
        ] {
            assert!(SourceResult::from_data(&data).is_err(), "{data}");
        }
    }
}
