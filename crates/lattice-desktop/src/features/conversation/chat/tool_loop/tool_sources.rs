//! The verifiable sources a tool result adds to the turn: a search's results,
//! a page the model read, a Wikipedia summary. Each becomes a citation the
//! answer can point at.

use super::ToolOutputSettingsDto;
use crate::features::conversation::chat::dto::SourceDto;
use crate::features::conversation::chat::retrieval::source_names::marker;
use crate::features::conversation::chat::retrieval::{
    build_document_part_citation, build_library_source_citations, build_web_source_citations,
};
use crate::features::conversation::chat::retrieval::{Legend, Passage, Rendered};
use lattice_core::application::contracts::images::FindImageOutput;
use lattice_core::application::contracts::tools::{
    FunctionResult, GetDocumentOutput, SemanticSearchOutput, WikiSearchOutput, WikiSummaryOutput,
};
use lattice_core::application::contracts::web::{
    FetchUrlContentOutput, WebSearchOutput, WebSearchResult,
};
use lattice_core::application::services::tool_handles::{
    Resume, SourceBody, SourceResult, ToolHandles, READ_MORE,
};
use lattice_core::shared::error::Result;
use lattice_core::shared::text::build_excerpt;

/// Preview length for a page the model fetched itself, matching the preview a
/// vault passage gets.
const FETCHED_PAGE_EXCERPT_CHARS: usize = 480;

/// The lines that give a result's new sources their citation numbers, and what
/// is left of `allowance` for the result itself. A source the result already
/// shows is named by number, title and address; any other carries its text,
/// each an equal share of half the allowance, cut and marked when longer. The
/// lines say where each passage's text and each legend line stand.
pub(super) fn citable_passages(
    citable: &[(u32, &SourceDto)],
    shown: &str,
    allowance: usize,
    handles: &ToolHandles,
) -> Result<(Rendered, usize)> {
    if citable.is_empty() {
        return Ok((Rendered::default(), allowance));
    }
    let unshown = citable
        .iter()
        .filter(|(_, source)| !is_shown(shown, &source.content))
        .count();
    let share = (allowance / 2) / unshown.max(1);
    let mut text = String::new();
    let mut passages = Vec::new();
    let mut legend = Vec::new();
    for (number, source) in citable {
        let content = source.content.trim();
        if is_shown(shown, content) {
            let line = format!(
                "Citable passage {} — {} ({}): its text is in this result above.",
                marker(*number),
                source.file_name,
                source.file_path
            );
            text.push_str("\n\n");
            let at = text.len()..text.len() + line.len();
            text.push_str(&line);
            legend.push(Legend { line, at });
            continue;
        }
        let heading = format!("Citable passage {} — {}", marker(*number), source.file_name);
        let room = share.saturating_sub(heading.chars().count() + 3);
        text.push_str("\n\n");
        let line = text.len()..text.len() + heading.len();
        text.push_str(&heading);
        text.push('\n');
        let body_start = text.len();
        let total = content.chars().count();
        if total <= room {
            text.push_str(content);
        } else {
            // Where the passage stops and how to read on, so the rest is a
            // call away rather than gone: the note is sized with a worst-case
            // offset before the cut is made.
            let sized = continues_note(total, total, SIZING_NAME);
            let part = lattice_core::shared::text::split_into_parts(
                content,
                room.saturating_sub(sized.chars().count()).max(1),
            );
            let part = part.first().copied().unwrap_or_default();
            let at = part.chars().count();
            text.push_str(part);
            let name = handles.more(read_on(source, at))?;
            text.push_str(&continues_note(at, total, &name));
        }
        passages.push(Passage {
            heading,
            line,
            body: body_start..text.len(),
        });
    }
    let used = text.chars().count();
    let rendered = Rendered {
        text,
        passages,
        legend,
    };
    Ok((rendered, allowance.saturating_sub(used)))
}

/// A bracketed name as long as the longest one the note may carry, for sizing the note before its name exists.
const SIZING_NAME: &str = "[m99999]";

/// The call that reads on from character `at` of the source's document or page.
fn read_on(source: &SourceDto, at: usize) -> Resume {
    use crate::features::conversation::chat::retrieval::WEB_SOURCE_PREFIX;
    match source.document_id.strip_prefix(WEB_SOURCE_PREFIX) {
        Some(url) => Resume {
            tool: "fetch_url_content".to_owned(),
            arguments: serde_json::json!({"url": url, "offset": at}),
        },
        None => Resume {
            tool: "get_document".to_owned(),
            arguments: serde_json::json!({"document_id": source.document_id, "offset": at}),
        },
    }
}

/// The note a cut passage ends with: the character it stops at, and the name
/// of the point to read on from.
fn continues_note(at: usize, total: usize, name: &str) -> String {
    format!(" […passage continues at character {at} of {total}; call {READ_MORE} with {name} to read on]")
}

/// A tool result and its citation lines, together within `allowance`, with the
/// lines decided against the result as finally rendered. The room shrinks until
/// the render fits what its lines leave; a smaller render only grows the lines,
/// so this ends.
pub(super) fn render_with_citations(
    citable: &[(u32, &SourceDto)],
    allowance: usize,
    handles: &ToolHandles,
    render: impl Fn(usize) -> Result<Rendered>,
) -> Result<Rendered> {
    let mut room = allowance;
    loop {
        let mut rendered = render(room)?;
        let (citations, left) = citable_passages(citable, &rendered.text, allowance, handles)?;
        if room <= left || room == 0 {
            rendered.append(citations);
            return Ok(rendered);
        }
        room = left;
    }
}

/// Whether `shown` already carries `content`: its opening, whitespace aside.
fn is_shown(shown: &str, content: &str) -> bool {
    let probe: String = content
        .split_whitespace()
        .take(24)
        .collect::<Vec<_>>()
        .join(" ");
    if probe.is_empty() {
        return true;
    }
    let shown: String = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    shown.contains(&probe)
}

/// One web source per page the stored pictures came from, so a picture's
/// caption cites its page like any other web source and the page is in the
/// footnotes. Keyed `web:<url>`, so a page the turn already cites keeps its
/// number. The chunk is the picture's ref, unique within the turn.
fn picture_sources(output: &FindImageOutput) -> Vec<SourceDto> {
    let modified_at = chrono::Utc::now().to_rfc3339();
    let mut sources: Vec<SourceDto> = Vec::new();
    for image in &output.images {
        let document_id = format!("web:{}", image.source_url);
        if sources
            .iter()
            .any(|source| source.document_id == document_id)
        {
            continue;
        }
        let file_name = image
            .source_title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or(&image.source_url)
            .to_string();
        sources.push(SourceDto {
            page_number: None,
            from_ocr: false,
            document_id,
            chunk_id: format!("image:{}", image.r#ref),
            content: image.caption.clone(),
            score: 1.0,
            path: Some(image.source_url.clone()),
            position: Some(1),
            file_name,
            file_path: image.source_url.clone(),
            mime_type: "text/html".to_string(),
            category: "Web image".to_string(),
            file_size_bytes: 0,
            modified_at: modified_at.clone(),
            // Short preview for the citation card alongside the full caption.
            excerpt: Some(build_excerpt(
                &image.caption,
                &[],
                FETCHED_PAGE_EXCERPT_CHARS,
            )),
            highlights: None,
            section: None,
            chunk_index: Some(1),
            chunk_excerpts: None,
            citation_id: None,
            web_snapshot: None,
        });
    }
    sources
}

/// The sources a turn source's result adds to the turn: the passages it
/// returned. Text, as all of a folder's results are, adds none.
pub(super) fn passage_sources(read: &SourceResult) -> Vec<SourceDto> {
    match &read.body {
        SourceBody::Passages(found) => found
            .passages
            .iter()
            .map(|passage| passage.source.clone())
            .collect(),
        SourceBody::Text(_) => Vec::new(),
    }
}

pub(super) fn collect_tool_sources(
    tool_name: &str,
    result: &FunctionResult,
    highlight_terms: &[String],
    tool_output_settings: &ToolOutputSettingsDto,
) -> Vec<SourceDto> {
    if !result.success {
        return Vec::new();
    }
    let data = match result.data.clone() {
        Some(value) => value,
        None => return Vec::new(),
    };

    match tool_name {
        "semantic_search" => serde_json::from_value::<SemanticSearchOutput>(data)
            .map(|output| build_library_source_citations(&output.results, highlight_terms))
            .unwrap_or_default(),
        "get_document" => serde_json::from_value::<GetDocumentOutput>(data)
            .map(|document| build_document_part_citation(&document, highlight_terms))
            .unwrap_or_default(),
        "web_search" | "find_sources" => {
            if let Ok(output) = serde_json::from_value::<WebSearchOutput>(data) {
                return build_web_source_citations(
                    &output.results,
                    highlight_terms,
                    tool_output_settings.excerpt_chars as usize,
                );
            }
            Vec::new()
        }
        "fetch_url_content" => {
            if let Ok(output) = serde_json::from_value::<FetchUrlContentOutput>(data) {
                // Stored whole, as a cited web page is archived whole: the
                // grounding check and synthesis read this text, and both
                // read in parts what does not fit them.
                let content = output.content.trim().to_string();
                let title = output
                    .title
                    .unwrap_or_else(|| output.url.clone())
                    .trim()
                    .to_string();
                let modified_at = chrono::Utc::now().to_rfc3339();
                let highlights = if highlight_terms.is_empty() {
                    None
                } else {
                    Some(highlight_terms.to_vec())
                };
                return vec![SourceDto {
                    page_number: None,
                    from_ocr: false,
                    document_id: format!("web:{}", output.url),
                    chunk_id: "web-content-1".to_string(),
                    content: content.clone(),
                    score: 1.0,
                    path: Some(output.url.clone()),
                    position: Some(1),
                    file_name: if title.is_empty() {
                        output.url.clone()
                    } else {
                        title
                    },
                    file_path: output.url.clone(),
                    mime_type: output
                        .content_type
                        .unwrap_or_else(|| "text/html".to_string()),
                    category: "Web Article".to_string(),
                    file_size_bytes: output.word_count as i64,
                    modified_at,
                    // Short preview for the citation card; the full page text
                    // is kept untruncated in `content` above.
                    excerpt: Some(build_excerpt(
                        &output.content,
                        highlight_terms,
                        FETCHED_PAGE_EXCERPT_CHARS,
                    )),
                    highlights,
                    section: None,
                    chunk_index: Some(1),
                    chunk_excerpts: None,
                    citation_id: None,

                    web_snapshot: None,
                }];
            }
            Vec::new()
        }
        "find_image" => serde_json::from_value::<FindImageOutput>(data)
            .map(|output| picture_sources(&output))
            .unwrap_or_default(),
        "wiki_search" => {
            if let Ok(output) = serde_json::from_value::<WikiSearchOutput>(data) {
                let as_web_results: Vec<_> = output
                    .results
                    .into_iter()
                    .map(|item| WebSearchResult {
                        title: item.title,
                        url: item.url,
                        snippet: item.snippet,
                        published_date: None,
                        source: Some("wikipedia".to_string()),
                    })
                    .collect();
                return build_web_source_citations(
                    &as_web_results,
                    highlight_terms,
                    tool_output_settings.excerpt_chars as usize,
                );
            }
            Vec::new()
        }
        "wiki_summary" => {
            if let Ok(output) = serde_json::from_value::<WikiSummaryOutput>(data) {
                // The whole extract; the card's preview is its own excerpt.
                let content = output.extract.trim().to_string();
                let highlights = if highlight_terms.is_empty() {
                    None
                } else {
                    Some(highlight_terms.to_vec())
                };
                return vec![SourceDto {
                    page_number: None,
                    from_ocr: false,
                    document_id: format!("wiki:{}", output.title.replace(' ', "_")),
                    chunk_id: "wiki-summary-1".to_string(),
                    content: content.clone(),
                    score: 1.0,
                    path: Some(output.url.clone()),
                    position: Some(1),
                    file_name: output.title.clone(),
                    file_path: output.url.clone(),
                    mime_type: "text/plain".to_string(),
                    category: "Wikipedia".to_string(),
                    file_size_bytes: output.extract.chars().count() as i64,
                    modified_at: chrono::Utc::now().to_rfc3339(),
                    excerpt: Some(build_excerpt(
                        &content,
                        highlight_terms,
                        FETCHED_PAGE_EXCERPT_CHARS,
                    )),
                    highlights,
                    section: None,
                    chunk_index: Some(1),
                    chunk_excerpts: None,
                    citation_id: None,

                    web_snapshot: None,
                }];
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod citable_tests {
    use super::*;
    use lattice_core::application::services::model_contract::kept::TurnNames;
    use lattice_core::application::services::model_contract::test_support::ClashingWith;
    use lattice_core::application::services::tool_handles::More;
    use std::sync::Arc;

    fn source(content: &str) -> SourceDto {
        SourceDto {
            page_number: None,
            from_ocr: false,
            document_id: "web:https://example.com/a".to_string(),
            chunk_id: "web-content-1".to_string(),
            content: content.to_string(),
            score: 1.0,
            path: None,
            position: Some(1),
            file_name: "Page A".to_string(),
            file_path: "https://example.com/a".to_string(),
            mime_type: "text/html".to_string(),
            category: "Web Article".to_string(),
            file_size_bytes: 0,
            modified_at: String::new(),
            excerpt: None,
            highlights: None,
            section: None,
            chunk_index: None,
            chunk_excerpts: None,
            citation_id: Some(1),
            web_snapshot: None,
        }
    }

    /// A passage cut short names the point to read on from, and a point the
    /// turn cannot name fails the lines rather than leaving the name out.
    #[test]
    fn a_cut_passage_whose_point_cannot_be_named_fails_the_citation_lines() {
        let names = Arc::new(TurnNames::unstored());
        names.name(ClashingWith::<More>::new()).unwrap();
        let handles = ToolHandles::in_turn(names, &[]);
        let cut = source(&"word ".repeat(400));

        let error = citable_passages(&[(1, &cut)], "something else", 600, &handles).unwrap_err();

        assert!(error.to_string().contains("handle prefix 'm'"), "{error}");
    }

    /// Citation lines come out of the result's allowance, and text the result
    /// already shows is not repeated.
    #[test]
    fn citable_passages_are_charged_to_the_allowance_and_not_repeated() {
        let page = "The station opened in 1932 and was rebuilt after the fire. ".repeat(20);
        let shown = source(&page);
        let (text, left) = citable_passages(
            &[(1, &shown)],
            &format!("Page A\n{page}"),
            10_000,
            &ToolHandles::unstored(),
        )
        .unwrap();
        assert!(text
            .text
            .contains("Citable passage [s1] — Page A (https://example.com/a)"));
        assert!(!text.text.contains("rebuilt after the fire"));
        assert_eq!(left, 10_000 - text.text.chars().count());

        let unshown = source(&page);
        let (rendered, left) = citable_passages(
            &[(1, &unshown)],
            "something else",
            600,
            &ToolHandles::unstored(),
        )
        .unwrap();
        let text = rendered.text;
        assert!(text.contains("Citable passage [s1] — Page A\n"));
        assert!(
            text.contains("call read_more with [m1] to read on]"),
            "{text}"
        );
        assert!(text.chars().count() <= 300, "{}", text.chars().count());
        assert_eq!(left, 600 - text.chars().count());
    }

    /// A fetched page and a Wikipedia summary are stored whole; the card keeps its
    /// short preview.
    #[test]
    fn fetched_and_wiki_sources_are_stored_whole() {
        let body = format!(
            "{}the closing line",
            "A long article sentence. ".repeat(2_000)
        );
        let settings = ToolOutputSettingsDto::default();
        let page = FunctionResult::success(
            serde_json::to_value(FetchUrlContentOutput {
                url: "https://example.com/a".into(),
                title: Some("Page A".into()),
                content: body.clone(),
                content_truncated: false,
                word_count: body.split_whitespace().count(),
                fetch_time_ms: 1.0,
                content_type: None,
                from_cache: false,
                read_via: Default::default(),
            })
            .unwrap(),
        );
        let fetched = collect_tool_sources("fetch_url_content", &page, &[], &settings);
        assert_eq!(fetched[0].content, body.trim());
        assert!(fetched[0].excerpt.as_ref().unwrap().chars().count() < 2_000);

        let summary = FunctionResult::success(
            serde_json::to_value(WikiSummaryOutput {
                title: "Topic".into(),
                url: "https://en.wikipedia.org/wiki/Topic".into(),
                language: "en".into(),
                extract: body.clone(),
            })
            .unwrap(),
        );
        let wiki = collect_tool_sources("wiki_summary", &summary, &[], &settings);
        assert_eq!(wiki[0].content, body.trim());
        assert!(wiki[0].excerpt.as_ref().unwrap().chars().count() < 2_000);
    }

    /// A cut passage says where it stops and names the point to read on from,
    /// and that point is where its shown text ends.
    #[test]
    fn a_cut_passage_names_the_point_to_read_on_from() {
        let handles = ToolHandles::unstored();
        let page = "word ".repeat(400);
        let cut = source(&page);
        let (rendered, _) =
            citable_passages(&[(1, &cut)], "something else", 600, &handles).unwrap();
        let text = rendered.text;
        let shown = text
            .split("Citable passage [s1] — Page A\n")
            .nth(1)
            .and_then(|rest| rest.split(" […passage continues at character ").next())
            .unwrap();
        let offset = shown.chars().count();
        let total = page.trim().chars().count();
        assert!(
            text.contains(&format!("continues at character {offset} of {total};")),
            "{text}"
        );
        assert!(!text.contains("offset"), "{text}");
        let name = handles
            .more(read_on(&cut, offset))
            .expect("the point to read on from has a name");
        assert!(
            text.contains(&format!("call read_more with {name} to read on]")),
            "{text}"
        );
    }

    /// Whether a source is already in the result is decided against the render
    /// the model gets, not the one with the whole allowance.
    #[test]
    fn shown_is_decided_against_the_final_render() {
        let page = format!("{} and then much more of the page.", "ab ".repeat(24));
        let cited = source(&page);
        let header = "A forty-character header for the result\n";
        let render = |room: usize| -> Rendered {
            format!("{header}{page}")
                .chars()
                .take(room)
                .collect::<String>()
                .into()
        };
        assert!(
            is_shown(&render(150).text, &page),
            "the whole allowance shows it"
        );

        let text = render_with_citations(&[(1, &cited)], 150, &ToolHandles::unstored(), |room| {
            Ok(render(room))
        })
        .unwrap()
        .text;
        assert!(text.chars().count() <= 150, "{}", text.chars().count());
        assert!(!text.contains("its text is in this result above"), "{text}");
        assert!(text.contains("Citable passage [s1] — Page A\n"), "{text}");
    }

    fn body_of(rendered: &Rendered, at: usize) -> &str {
        rendered
            .passages
            .get(at)
            .and_then(|passage| rendered.text.get(passage.body.clone()))
            .unwrap_or_default()
    }

    /// The ranges cut the passage's own text, its note included, and the
    /// heading line on its own.
    #[test]
    fn a_passage_s_range_is_its_text_and_the_note_that_ends_it() {
        let handles = ToolHandles::unstored();
        let page = "word ".repeat(400);
        let cut = source(&page);
        let (rendered, _) =
            citable_passages(&[(1, &cut)], "something else", 600, &handles).unwrap();
        let passage = &rendered.passages[0];
        assert_eq!(passage.heading, "Citable passage [s1] — Page A");
        assert_eq!(
            rendered.text.get(passage.line.clone()),
            Some("Citable passage [s1] — Page A")
        );
        let body = body_of(&rendered, 0);
        assert!(body.starts_with("word word"), "{body}");
        assert!(body.ends_with("to read on]"), "{body}");
        assert_eq!(passage.body.end, rendered.text.len());
        assert!(rendered.legend.is_empty());
    }

    #[test]
    fn a_source_shown_above_is_a_legend_line_and_no_passage() {
        let page = "The station opened in 1932 and was rebuilt after the fire. ".repeat(20);
        let shown = source(&page);
        let (rendered, _) = citable_passages(
            &[(1, &shown)],
            &format!("Page A\n{page}"),
            10_000,
            &ToolHandles::unstored(),
        )
        .unwrap();
        assert!(rendered.passages.is_empty());
        let legend = &rendered.legend[0];
        assert_eq!(
            legend.line,
            "Citable passage [s1] — Page A (https://example.com/a): its text is in this result above."
        );
        assert_eq!(
            rendered.text.get(legend.at.clone()),
            Some(legend.line.as_str())
        );
    }

    #[test]
    fn the_ranges_follow_the_result_the_passages_are_appended_to() {
        let page = "The station opened in 1932. ".repeat(60);
        let other = "Kilns fire at night. ".repeat(60);
        let (first, second) = (source(&page), source(&other));
        let render = |room: usize| -> Rendered {
            let mut result = Rendered::from(format!("Heading\n{}", "x".repeat(room.min(20))));
            result.passages.push(Passage {
                heading: "Heading".to_owned(),
                line: 0..7,
                body: 8..result.text.len(),
            });
            result
        };
        let rendered = render_with_citations(
            &[(1, &first), (2, &second)],
            1_000,
            &ToolHandles::unstored(),
            |room| Ok(render(room)),
        )
        .unwrap();
        assert_eq!(rendered.passages.len(), 3);
        assert_eq!(body_of(&rendered, 0), "x".repeat(20));
        assert!(body_of(&rendered, 1).starts_with("The station"));
        assert!(body_of(&rendered, 2).starts_with("Kilns fire"));
        for at in 1..3 {
            let passage = &rendered.passages[at];
            assert_eq!(
                rendered.text.get(passage.line.clone()),
                Some(passage.heading.as_str())
            );
        }
    }

    /// Each picture's page becomes one web source, so its caption can cite it;
    /// two pictures from one page are one source.
    #[test]
    fn find_image_adds_one_web_source_per_picture_page() {
        let picture = |r: &str, url: &str| {
            serde_json::json!({
                "ref": r, "caption": "Saturn V lifting off", "source_title": "File:Apollo 11 Launch.jpg",
                "source_url": url, "license": "Public domain", "width": 1280, "height": 1600,
                "markdown": format!("![Saturn V lifting off]({r})"),
            })
        };
        let result = FunctionResult::success(serde_json::json!({
            "images": [
                picture("img-1", "https://commons.wikimedia.org/wiki/File:A.jpg"),
                picture("img-2", "https://commons.wikimedia.org/wiki/File:A.jpg"),
                picture("img-3", "https://commons.wikimedia.org/wiki/File:B.jpg"),
            ],
            "note": null,
        }));
        let sources = collect_tool_sources(
            "find_image",
            &result,
            &[],
            &ToolOutputSettingsDto::default(),
        );
        assert_eq!(sources.len(), 2);
        assert_eq!(
            sources[0].document_id,
            "web:https://commons.wikimedia.org/wiki/File:A.jpg"
        );
        assert_eq!(sources[0].chunk_id, "image:img-1");
        assert_eq!(sources[0].category, "Web image");
        assert_eq!(sources[0].file_name, "File:Apollo 11 Launch.jpg");
        assert_eq!(sources[0].content, "Saturn V lifting off");
    }

    #[test]
    fn find_sources_collects_citations_same_as_web_search() {
        let result = FunctionResult::success(serde_json::json!({
            "results": [
                { "title": "Tokio", "url": "https://tokio.rs/", "snippet": "Async runtime" }
            ],
            "query": "tokio",
            "result_count": 1,
            "page": 1,
            "offset": 0,
            "total_results": 1,
            "has_more": false,
            "providers_used": ["mock"],
            "unique_query_count": 1,
            "unique_url_count": 1,
            "unique_domain_count": 1,
            "followup_queries": [],
            "outcomes": [],
            "owner": null
        }));
        let sources = collect_tool_sources(
            "find_sources",
            &result,
            &[],
            &ToolOutputSettingsDto::default(),
        );
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].document_id, "web:https://tokio.rs/");
        assert_eq!(sources[0].file_name, "Tokio");
    }

    fn library_search(chunks: &[&str]) -> FunctionResult {
        let results: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                serde_json::json!({
                    "document_id": "doc-1",
                    "filename": "Agreement.md",
                    "file_path": "/vault/Agreement.md",
                    "mime_type": "text/markdown",
                    "score": 0.5,
                    "snippet": format!("The text of {chunk}."),
                    "chunk_index": 2,
                    "chunk_id": chunk,
                    "modified_at": "2026-10-30T00:00:00Z",
                    "size_bytes": 10
                })
            })
            .collect();
        FunctionResult::success(serde_json::json!({
            "results": results,
            "total_found": chunks.len(),
            "search_time_ms": 1.0,
            "query": "notice"
        }))
    }

    fn collected(tool: &str, result: &FunctionResult) -> Vec<SourceDto> {
        collect_tool_sources(tool, result, &[], &ToolOutputSettingsDto::default())
    }

    /// A fact a follow-up search finds is cited as one the turn opened with:
    /// the passage it already showed keeps its number, and the new one takes
    /// another, so no number ever means two things.
    #[test]
    fn a_library_search_adds_new_passages_and_keeps_the_numbers_of_known_ones() {
        use crate::features::conversation::chat::retrieval::source_names::name_sources;
        use crate::features::conversation::chat::retrieval::{
            citation_ids_by_chunk, deduplicate_sources, merge_tool_sources,
        };
        use lattice_core::application::services::model_contract::kept::TurnNames;
        let names = TurnNames::unstored();
        let mut sources = collected("semantic_search", &library_search(&["known"]));
        name_sources(&names, &mut sources).unwrap();
        let known = sources[0].citation_id.unwrap();

        let found = collected("semantic_search", &library_search(&["known", "new"]));
        merge_tool_sources(&mut sources, found);
        let mut sources = deduplicate_sources(sources);
        name_sources(&names, &mut sources).unwrap();

        let numbers = citation_ids_by_chunk(&sources);
        assert_eq!(sources.len(), 2);
        assert_eq!(numbers["known"], known);
        assert_ne!(numbers["new"], known);
        assert_eq!(sources[1].document_id, "doc-1");
        assert_eq!(sources[1].content, "The text of new.");
        assert_eq!(sources[1].category, "Markdown");
    }

    #[test]
    fn a_document_part_is_a_source_of_its_own() {
        let read = |offset: usize| {
            FunctionResult::success(serde_json::json!({
                "document_id": "doc-1",
                "content": "Either party may prevent renewal by giving 70 hours of notice.",
                "content_truncated": false,
                "offset": offset,
                "total_chars": 62,
                "metadata": {
                    "filename": "Agreement.md",
                    "file_path": "/vault/Agreement.md",
                    "mime_type": "text/markdown",
                    "extension": "md",
                    "size_bytes": 62,
                    "created_at": null,
                    "modified_at": "2026-10-30T00:00:00Z",
                    "indexed_at": "2026-10-30T00:00:00Z",
                    "tags": [],
                    "chunk_count": 1
                }
            }))
        };

        let first = collected("get_document", &read(0));
        let second = collected("get_document", &read(6_000));

        assert_eq!(first.len(), 1);
        assert_eq!(first[0].file_name, "Agreement.md");
        assert!(first[0].content.contains("70 hours"));
        assert_ne!(first[0].chunk_id, second[0].chunk_id);
    }

    #[test]
    fn a_library_result_with_nothing_to_quote_is_no_source() {
        let result = FunctionResult::success(serde_json::json!({
            "results": [{
                "document_id": "doc-1",
                "filename": "Agreement.md",
                "file_path": "/vault/Agreement.md",
                "mime_type": "text/markdown",
                "score": 0.5,
                "snippet": "  ",
                "modified_at": "2026-10-30T00:00:00Z",
                "size_bytes": 10
            }],
            "total_found": 1,
            "search_time_ms": 1.0,
            "query": "notice"
        }));

        assert!(collected("semantic_search", &result).is_empty());
    }
}
