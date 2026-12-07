//! How a tool call is named, labelled and answered from memory: the parts of
//! running one that are about words, not about running it.

use crate::features::conversation::chat::fetch_memory::{self, Recall};
use crate::features::conversation::chat::turn_record::TurnStepKind;
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::tool_handles::CallView;
use lattice_core::shared::error::Result;
use lattice_core::shared::http::host_of;
use std::collections::HashSet;

pub(super) fn canonical_tool_name(tool_name: &str) -> &str {
    match tool_name {
        "browser.search" => "web_search",
        "browser.open" | "browser.fetch" => "fetch_url_content",
        "repo_browser.search" => "semantic_search",
        "repo_browser.read" => "get_document",
        "repo_browser.list" => "list_documents",
        _ => tool_name,
    }
}

pub(super) fn is_tool_allowed(tool_name: &str, tools_ref: Option<&[ToolDefinition]>) -> bool {
    tools_ref.is_some_and(|tools| tools.iter().any(|tool| tool.name.as_str() == tool_name))
}

pub(super) fn available_tool_names(tools_ref: Option<&[ToolDefinition]>) -> Vec<String> {
    let mut names = tools_ref
        .map(|tools| {
            tools
                .iter()
                .map(|tool| tool.name.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if names.is_empty() {
        return vec!["none".to_string()];
    }
    let mut seen = HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names.sort();
    names
}

/// Which kind of step a tool call is, so the timeline groups a document search
/// with the retrieval pipeline's rather than filing it under "tool".
pub(super) fn tool_step_kind(tool: &str) -> TurnStepKind {
    match tool {
        "semantic_search" => TurnStepKind::SearchDocuments,
        "get_document" | "list_documents" | "list_attachments" => TurnStepKind::OpenDocument,
        "web_search" | "find_sources" => TurnStepKind::WebSearch,
        "fetch_url_content" | "follow_links" => TurnStepKind::ReadPage,
        "wiki_search" | "wiki_summary" => TurnStepKind::Wiki,
        "find_image" => TurnStepKind::FindImage,
        _ => TurnStepKind::Tool,
    }
}

/// A tool call's short, commonly named arguments in one line, for the step's
/// detail.
pub(super) fn tool_argument_summary(arguments: &serde_json::Value) -> String {
    const INTERESTING: [&str; 7] = [
        "query",
        "url",
        "document_id",
        "offset",
        "page",
        "path",
        "pattern",
    ];
    let Some(object) = arguments.as_object() else {
        return arguments.to_string();
    };
    let summary = INTERESTING
        .iter()
        .filter_map(|key| object.get(*key).map(|value| (key, value)))
        .map(|(key, value)| match value.as_str() {
            Some(text) => format!("{key}: {text}"),
            None => format!("{key}: {value}"),
        })
        .collect::<Vec<_>>()
        .join(" · ");
    if summary.is_empty() {
        arguments.to_string()
    } else {
        summary
    }
}

/// What the model is told when it asks for a page this turn already read. It
/// says where the text is, since "already fetched" alone makes models ask again.
pub(super) fn recalled_page_notice(
    url: &str,
    recall: &Recall,
    call: &CallView<'_>,
) -> Result<String> {
    let read_on = |at: usize| {
        call.read_on(&[("offset", serde_json::json!(at))])
            .map(|name| call.read_on_line(&name))
    };
    Ok(match recall {
        Recall::AlreadyWhole { word_count } => format!(
            "Not fetched again: {url} was already read in full this turn ({word_count} words) and its complete text is in your context above. There is nothing more on that page. Answer from it, or choose a different source.",
        ),
        Recall::Remainder {
            text,
            shown_chars,
            next: None,
            unread: None,
        } => format!(
            "Continuation of {url} from character {shown_chars}. This part runs to the end of the page; with the earlier parts you have the whole page:\n\n{text}",
        ),
        Recall::Remainder {
            text,
            shown_chars,
            next: None,
            unread: Some(unread),
        } => format!(
            "Part of {url} from character {shown_chars} to the end of the page. The part starting at character {unread} has not been given to you yet: {}\n\n{text}",
            read_on(*unread)?
        ),
        Recall::Remainder {
            text,
            shown_chars,
            next: Some(next),
            ..
        } => format!(
            "Continuation of {url}: characters {shown_chars} to {next}, as much as this result has room for. The page goes on: {}\n\n{text}",
            read_on(*next)?
        ),
        Recall::PastTheEnd {
            offset,
            chars,
            unread,
        } => {
            let unread = match unread {
                Some(unread) => format!(
                    " The part starting at character {unread} has not been given to you yet: {}",
                    read_on(*unread)?
                ),
                None => " Every part of it has been given to you.".to_string(),
            };
            format!(
                "Nothing at character {offset} of {url}: the page is {chars} characters long, so offsets run from 0 to {}.{unread}",
                chars.saturating_sub(1)
            )
        }
        // Never answered from memory: the call runs and reads the archive.
        Recall::Reread { offset } => format!(
            "Read {url} again from character {offset}: {}",
            read_on(*offset)?
        ),
    })
}

/// What to show while one tool call runs. Names the host for a fetch so progress
/// and a blocked site are visible.
pub(super) fn tool_activity_label(tool: &str, arguments: &serde_json::Value) -> String {
    match tool {
        "fetch_url_content" => match fetch_memory::fetch_target(arguments).and_then(host_of) {
            Some(host) => format!("Reading {host}"),
            None => "Reading a web page".to_string(),
        },
        "follow_links" => match fetch_memory::fetch_target(arguments).and_then(host_of) {
            Some(host) => format!("Following links on {host}"),
            None => "Following links on a page".to_string(),
        },
        "find_sources" => "Finding primary sources".to_string(),
        "web_search" => "Searching the web".to_string(),
        "find_image" => match arguments
            .get("query")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|query| !query.is_empty())
        {
            Some(query) => format!("Finding a picture of \"{query}\""),
            None => "Finding a picture".to_string(),
        },
        "wiki_search" | "wiki_summary" => "Checking Wikipedia".to_string(),
        "semantic_search" => "Searching your documents".to_string(),
        "list_documents" => "Looking through your documents".to_string(),
        "list_attachments" => "Checking what you attached".to_string(),
        "get_document" => "Opening a document".to_string(),
        "search_conversation_history" | "read_conversation_history" => {
            "Looking back through this conversation".to_string()
        }
        other => format!("Running {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::application::services::model_contract::kept::TurnNames;
    use lattice_core::application::services::model_contract::test_support::ClashingWith;
    use lattice_core::application::services::tool_handles::{More, ToolHandles};
    use std::sync::Arc;

    #[test]
    fn a_notice_fails_when_the_point_to_read_on_from_cannot_be_named() {
        let names = Arc::new(TurnNames::unstored());
        names.name(ClashingWith::<More>::new()).unwrap();
        let handles = ToolHandles::in_turn(names, &[]);
        let arguments = serde_json::json!({});

        let error = recalled_page_notice(
            "https://example.test/book",
            &Recall::Remainder {
                text: "chapter two".to_string(),
                shown_chars: 12_000,
                next: Some(24_000),
                unread: Some(24_000),
            },
            &page_call(&handles, &arguments),
        )
        .unwrap_err();

        assert!(error.to_string().contains("handle prefix 'm'"), "{error}");
    }

    /// "Already fetched" alone invites the model to think the text was lost.
    #[test]
    fn a_page_already_read_in_full_is_pointed_back_to_the_context() {
        let handles = ToolHandles::unstored();
        let arguments = serde_json::json!({});
        let notice = recalled_page_notice(
            "https://example.test/recap",
            &Recall::AlreadyWhole { word_count: 3521 },
            &page_call(&handles, &arguments),
        )
        .unwrap();
        assert!(notice.contains("https://example.test/recap"), "{notice}");
        assert!(notice.contains("3521 words"), "{notice}");
        assert!(notice.contains("in your context above"), "{notice}");
    }

    fn page_call<'a>(handles: &'a ToolHandles, arguments: &'a serde_json::Value) -> CallView<'a> {
        CallView::new("fetch_url_content", arguments, handles)
    }

    #[test]
    fn a_part_of_a_long_page_says_where_the_next_part_starts() {
        let handles = ToolHandles::unstored();
        let arguments = serde_json::json!({"url": "https://example.test/book"});
        let notice = recalled_page_notice(
            "https://example.test/book",
            &Recall::Remainder {
                text: "chapter two".to_string(),
                shown_chars: 12_000,
                next: Some(24_000),
                unread: Some(24_000),
            },
            &page_call(&handles, &arguments),
        )
        .unwrap();
        assert!(notice.contains("call read_more with [m1]"), "{notice}");
        assert!(!notice.contains("offset"), "{notice}");
        assert!(notice.ends_with("chapter two"), "{notice}");
        let resumed = handles
            .read_call("read_more", &serde_json::json!({"handle": "[m1]"}))
            .unwrap();
        assert_eq!(resumed.arguments["offset"], 24_000);
        assert_eq!(resumed.arguments["url"], "https://example.test/book");
    }

    #[test]
    fn the_rest_of_a_clipped_page_says_where_the_first_part_is() {
        let handles = ToolHandles::unstored();
        let arguments = serde_json::json!({});
        let notice = recalled_page_notice(
            "https://example.test/recap",
            &Recall::Remainder {
                text: "and then the flames came down.".to_string(),
                shown_chars: 12_000,
                next: None,
                unread: None,
            },
            &page_call(&handles, &arguments),
        )
        .unwrap();
        assert!(notice.contains("from character 12000"), "{notice}");
        assert!(notice.contains("whole page"), "{notice}");
        assert!(
            notice.ends_with("and then the flames came down."),
            "{notice}"
        );
    }

    /// A part that reaches the end while an earlier stretch is still unread
    /// says where that stretch starts, instead of calling the page whole.
    #[test]
    fn a_last_part_with_a_gap_before_it_names_the_gap() {
        let handles = ToolHandles::unstored();
        let arguments = serde_json::json!({"url": "https://example.test/recap"});
        let notice = recalled_page_notice(
            "https://example.test/recap",
            &Recall::Remainder {
                text: "the end.".to_string(),
                shown_chars: 20_000,
                next: None,
                unread: Some(8_000),
            },
            &page_call(&handles, &arguments),
        )
        .unwrap();
        let resumed = handles
            .read_call("read_more", &serde_json::json!({"handle": "m1"}))
            .unwrap();
        assert_eq!(resumed.arguments["offset"], 8_000);
        assert!(!notice.contains("offset"), "{notice}");
        assert!(!notice.contains("whole page"), "{notice}");
    }

    #[test]
    fn tool_step_kind_and_activity_for_find_sources_and_follow_links() {
        assert_eq!(tool_step_kind("find_sources"), TurnStepKind::WebSearch);
        assert_eq!(tool_step_kind("follow_links"), TurnStepKind::ReadPage);

        let find_args = serde_json::json!({ "query": "tokio" });
        assert_eq!(
            tool_activity_label("find_sources", &find_args),
            "Finding primary sources"
        );

        let follow_args = serde_json::json!({ "url": "https://example.com/doc" });
        assert_eq!(
            tool_activity_label("follow_links", &follow_args),
            "Following links on example.com"
        );

        let follow_no_host = serde_json::json!({ "url": "not-a-valid-url" });
        assert_eq!(
            tool_activity_label("follow_links", &follow_no_host),
            "Following links on a page"
        );
    }
}
