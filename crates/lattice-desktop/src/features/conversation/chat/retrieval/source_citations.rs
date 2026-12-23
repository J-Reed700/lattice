use std::collections::{HashMap, HashSet};

use tracing::warn;

use super::source_names::marker;
use crate::features::conversation::chat::ports::ChatStorage;
use lattice_core::application::contracts::search::SearchResultDto;
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::contracts::tools::{DocumentResult, GetDocumentOutput};
use lattice_core::application::contracts::web::WebSearchResult;
use lattice_core::shared::text::build_excerpt;

/// Marks a `SourceDto` that came from the web rather than the user's vault.
///
/// A web result is shaped like a document source so citations can treat both
/// alike, which means the id prefix is the only thing telling them apart.
/// Anything that counts, scopes or filters vault documents must check it.
pub const WEB_SOURCE_PREFIX: &str = "web:";

/// One web or Wikipedia result as the prompt will show it, less its number.
///
/// Kept structured until the source list is final: the number in front of it
/// has to be the one [`name_sources`] gives the matching source, and
/// that is only known once attachments, KB passages and the rest are merged.
#[derive(Debug, Clone)]
pub struct WebContextItem {
    pub(super) url: String,
    pub(super) title: String,
    /// Everything after the title line: URL, snippet, date, page text.
    pub(super) detail: String,
}

impl WebContextItem {
    pub(in crate::features::conversation::chat) fn render(&self, label: u32) -> String {
        format!("{} {}\n{}", marker(label), self.title, self.detail)
    }
}

/// Render web and wiki results under the citation numbers their sources carry.
///
/// A result whose URL has no numbered source is left out rather than shown
/// under a number nothing in the list answers to; a URL the wiki and web
/// searches both returned is shown once. The turn renders them through
/// [`web_context_entries`], one item each, so it can cut them one at a time;
/// this is the section they make whole.
#[cfg(test)]
pub(in crate::features::conversation::chat) fn render_web_context(
    items: &[WebContextItem],
    sources: &[SourceDto],
) -> Option<String> {
    let rendered = web_context_entries(items, sources)
        .into_iter()
        .map(|(_, page)| page)
        .collect::<Vec<_>>();
    (!rendered.is_empty()).then(|| rendered.join("\n\n"))
}

/// Each web or wiki result [`render_web_context`] would show, beside its
/// citation number, in the order the turn ranked them.
pub(in crate::features::conversation::chat) fn web_context_entries(
    items: &[WebContextItem],
    sources: &[SourceDto],
) -> Vec<(u32, String)> {
    let labels: HashMap<&str, u32> = sources
        .iter()
        .filter_map(|source| {
            let url = source.document_id.strip_prefix(WEB_SOURCE_PREFIX)?;
            Some((url, source.citation_id?))
        })
        .collect();
    // One item per URL: the one that says most, which carries the fetched page's
    // text when there is one.
    let mut fullest: HashMap<&str, usize> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        let chosen = fullest.entry(item.url.trim()).or_insert(index);
        if items
            .get(*chosen)
            .is_some_and(|kept| kept.detail.len() < item.detail.len())
        {
            *chosen = index;
        }
    }
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let url = item.url.trim();
            let label = *labels.get(url)?;
            (fullest.get(url) == Some(&index)).then(|| (label, item.render(label)))
        })
        .collect()
}

/// Drops the KB sources whose passage the prompt budget cut: a passage the
/// model never saw is not a source. Only chunks of `searched` missing from
/// `kept` go.
pub(in crate::features::conversation::chat) fn drop_unbudgeted_sources(
    sources: &mut Vec<SourceDto>,
    searched: &[SearchResultDto],
    kept: &[&SearchResultDto],
) {
    let kept: HashSet<&str> = kept.iter().map(|result| result.id.as_str()).collect();
    let cut: HashSet<&str> = searched
        .iter()
        .map(|result| result.id.as_str())
        .filter(|id| !kept.contains(id))
        .collect();
    if !cut.is_empty() {
        sources.retain(|source| !cut.contains(source.chunk_id.as_str()));
    }
}

/// Map each chunk id to the citation number the model was given.
pub(in crate::features::conversation::chat) fn citation_ids_by_chunk(
    sources: &[SourceDto],
) -> HashMap<String, u32> {
    sources
        .iter()
        .filter_map(|source| source.citation_id.map(|id| (source.chunk_id.clone(), id)))
        .collect()
}

/// Folds sources produced by a tool call into the turn's list, returning the
/// chunk ids to quote back to the model as citable passages. A web page is one
/// source however often the turn reaches for it: a fetch upgrades the search
/// snippet's entry in place and keeps its number. Two passages of one vault
/// document stay two sources.
pub(in crate::features::conversation::chat) fn merge_tool_sources(
    sources: &mut Vec<SourceDto>,
    incoming: Vec<SourceDto>,
) -> HashSet<String> {
    let mut citable_chunk_ids = HashSet::new();

    for source in incoming {
        let existing = if is_web_document_id(&source.document_id) {
            sources
                .iter_mut()
                .find(|candidate| candidate.document_id == source.document_id)
        } else {
            None
        };

        match existing {
            Some(existing) => {
                citable_chunk_ids.insert(existing.chunk_id.clone());
                // The rank, the number and the identity stay; only the evidence
                // improves, and only when the newcomer actually carries more.
                if source.content.len() > existing.content.len() {
                    existing.content = source.content;
                    existing.excerpt = source.excerpt;
                    existing.file_size_bytes = source.file_size_bytes;
                    existing.mime_type = source.mime_type;
                    if existing.file_name == existing.file_path && !source.file_name.is_empty() {
                        existing.file_name = source.file_name;
                    }
                }
            }
            None => {
                citable_chunk_ids.insert(source.chunk_id.clone());
                sources.push(source);
            }
        }
    }

    citable_chunk_ids
}

/// Web sources are keyed by their URL, so one document id means one page.
fn is_web_document_id(document_id: &str) -> bool {
    document_id.starts_with("web:")
}

/// Deduplicate repeated chunks while retaining distinct passages from each document.
pub(in crate::features::conversation::chat) fn deduplicate_sources(
    sources: Vec<SourceDto>,
) -> Vec<SourceDto> {
    // Keep separate passages from the same file and preserve numbers already
    // exposed to the model when tool calls append evidence. A web page is one
    // source however many searches returned it: wiki and web results for the
    // same URL carry different chunk ids, and the prompt shows the page once.
    let mut seen = HashSet::new();
    sources
        .into_iter()
        .filter(|source| {
            let chunk = if is_web_document_id(&source.document_id) {
                String::new()
            } else {
                source.chunk_id.clone()
            };
            seen.insert((source.document_id.clone(), chunk))
        })
        .collect()
}

/// Build source citations from search results with batched metadata lookups.
///
/// Fetches document and chunk metadata in batches, then constructs
/// `SourceDto` entries with full citation metadata for frontend display.
pub(super) async fn build_source_citations(
    results: &[SearchResultDto],
    container: &dyn ChatStorage,
    highlight_terms: &[String],
) -> Vec<SourceDto> {
    if results.is_empty() {
        return Vec::new();
    }

    let doc_repo = container.document_repository();
    let chunk_repo = container.chunk_repository();

    let mut doc_ids = HashSet::new();
    for doc_id in results.iter().filter_map(|r| r.document_id.as_deref()) {
        if !doc_id.is_empty() {
            doc_ids.insert(doc_id);
        }
    }
    let doc_ids: Vec<String> = doc_ids.into_iter().map(str::to_owned).collect();

    let chunk_ids: Vec<String> = results.iter().map(|r| r.id.clone()).collect();

    let mut doc_map = HashMap::new();
    match doc_repo.find_metadata_by_ids(&doc_ids).await {
        Ok(documents) => {
            for document in documents {
                doc_map.insert(document.id().as_str().to_owned(), document);
            }
        }
        Err(e) => {
            warn!(error = %e, "Failed to fetch document metadata for citation batch");
        }
    }

    let mut chunk_map = HashMap::new();
    match chunk_repo.find_by_ids(&chunk_ids).await {
        Ok(chunks) => {
            for chunk in chunks {
                chunk_map.insert(chunk.id().as_str().to_string(), chunk);
            }
        }
        Err(e) => {
            warn!(error = %e, "Failed to fetch chunk metadata for citation batch");
        }
    }

    let mut sources = Vec::with_capacity(results.len());
    for result in results {
        let doc_id = result.document_id.as_deref().unwrap_or(&result.id);
        let document = doc_map.get(doc_id);

        let (file_path, file_name, mime_type, file_size_bytes, modified_at) =
            if let Some(doc) = document {
                (
                    doc.file_path().display().to_string(),
                    doc.file_name().to_string(),
                    doc.mime_type().to_string(),
                    doc.size_bytes(),
                    doc.modified_at().to_rfc3339(),
                )
            } else {
                let fallback_path = result.path.as_deref().unwrap_or("");
                let fallback_name = std::path::Path::new(fallback_path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&result.title)
                    .to_string();
                (
                    fallback_path.to_string(),
                    fallback_name,
                    String::new(),
                    0,
                    String::new(),
                )
            };

        let category = infer_category(&file_path);

        let chunk_meta = chunk_map.get(&result.id);
        let section = chunk_meta.and_then(|chunk| chunk.section().map(|s| s.to_string()));
        let chunk_index = chunk_meta.map(|chunk| chunk.index());

        let excerpt = if result.content.trim().is_empty() {
            None
        } else {
            Some(build_excerpt(&result.content, highlight_terms, 480))
        };

        let highlights = if highlight_terms.is_empty() {
            None
        } else {
            Some(highlight_terms.to_vec())
        };

        sources.push(SourceDto {
            page_number: chunk_meta.and_then(|c| c.page_number()),
            from_ocr: chunk_meta.is_some_and(|c| c.from_ocr()),
            document_id: doc_id.to_string(),
            chunk_id: result.id.clone(),
            content: result.content.clone(),
            score: result.score,
            path: if file_path.is_empty() {
                None
            } else {
                Some(file_path.clone())
            },
            position: result.position,
            file_name,
            file_path,
            mime_type,
            category,
            file_size_bytes,
            modified_at,
            excerpt,
            highlights,
            section,
            chunk_index,
            chunk_excerpts: None,
            citation_id: None,

            web_snapshot: None,
        });
    }
    sources
}

/// Build source citations from web search results.
pub(in crate::features::conversation::chat) fn build_web_source_citations(
    results: &[WebSearchResult],
    highlight_terms: &[String],
    excerpt_chars: usize,
) -> Vec<SourceDto> {
    if results.is_empty() {
        return Vec::new();
    }

    let mut seen_urls: HashSet<&str> = HashSet::new();
    let total = results.len() as f32;
    let mut sources = Vec::with_capacity(results.len());

    for (idx, result) in results.iter().enumerate() {
        let url = result.url.trim();
        if url.is_empty() || !seen_urls.insert(url) {
            continue;
        }

        let content = result.snippet.trim().to_string();
        let excerpt = if content.is_empty() {
            None
        } else {
            Some(build_excerpt(&content, highlight_terms, excerpt_chars))
        };

        let highlights = if highlight_terms.is_empty() {
            None
        } else {
            Some(highlight_terms.to_vec())
        };

        let published_at = result
            .published_date
            .map(|d| d.to_rfc3339())
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());

        let score = ((results.len() - idx) as f32) / total.max(1.0);
        let title = result.title.trim();
        let file_name = if title.is_empty() {
            url.to_string()
        } else {
            title.to_string()
        };

        sources.push(SourceDto {
            page_number: None,
            from_ocr: false,
            document_id: format!("{WEB_SOURCE_PREFIX}{url}"),
            chunk_id: format!("web-result-{}", idx + 1),
            content,
            score,
            path: Some(url.to_string()),
            position: Some(idx + 1),
            file_name,
            file_path: url.to_string(),
            mime_type: "text/html".to_string(),
            category: "Web Article".to_string(),
            file_size_bytes: 0,
            modified_at: published_at,
            excerpt,
            highlights,
            section: None,
            chunk_index: Some(idx + 1),
            chunk_excerpts: None,
            citation_id: None,

            web_snapshot: None,
        });
    }

    sources
}

/// The chunk behind a library result, which is how the turn knows a passage it
/// has already numbered.
pub(in crate::features::conversation::chat) fn library_chunk_id(hit: &DocumentResult) -> String {
    hit.chunk_id
        .clone()
        .unwrap_or_else(|| format!("{}:{}", hit.document_id, hit.chunk_index.unwrap_or(0)))
}

/// A library search's results as sources, so a fact a later search finds is
/// cited as one the turn opened with is.
pub(in crate::features::conversation::chat) fn build_library_source_citations(
    results: &[DocumentResult],
    highlight_terms: &[String],
) -> Vec<SourceDto> {
    results
        .iter()
        .filter(|hit| !hit.snippet.trim().is_empty())
        .map(|hit| SourceDto {
            page_number: None,
            from_ocr: false,
            document_id: hit.document_id.clone(),
            chunk_id: library_chunk_id(hit),
            content: hit.snippet.clone(),
            score: hit.score,
            path: (!hit.file_path.is_empty()).then(|| hit.file_path.clone()),
            position: hit.chunk_index,
            file_name: hit.filename.clone(),
            file_path: hit.file_path.clone(),
            mime_type: hit.mime_type.clone(),
            category: infer_category(&hit.file_path),
            file_size_bytes: hit.size_bytes,
            modified_at: hit.modified_at.to_rfc3339(),
            excerpt: Some(build_excerpt(&hit.snippet, highlight_terms, 480)),
            highlights: (!highlight_terms.is_empty()).then(|| highlight_terms.to_vec()),
            section: None,
            chunk_index: hit.chunk_index,
            chunk_excerpts: None,
            citation_id: None,

            web_snapshot: None,
        })
        .collect()
}

/// The part of a document a `get_document` call read, as a source. Each part is
/// a source of its own, so one the model read on to is not mistaken for the
/// first.
pub(in crate::features::conversation::chat) fn build_document_part_citation(
    document: &GetDocumentOutput,
    highlight_terms: &[String],
) -> Vec<SourceDto> {
    let Some(metadata) = document.metadata.as_ref() else {
        return Vec::new();
    };
    let part = DocumentResult {
        document_id: document.document_id.clone(),
        filename: metadata.filename.clone(),
        file_path: metadata.file_path.clone(),
        mime_type: metadata.mime_type.clone(),
        score: 1.0,
        snippet: document.content.clone(),
        chunk_index: None,
        chunk_id: Some(format!(
            "document:{}:{}",
            document.document_id, document.offset
        )),
        modified_at: metadata.modified_at,
        size_bytes: metadata.size_bytes,
    };
    build_library_source_citations(std::slice::from_ref(&part), highlight_terms)
}

/// Infer human-readable category from file path/extension.
pub(in crate::features::conversation::chat) fn infer_category(path: &str) -> String {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();

    match ext.as_str() {
        "pdf" => "PDF Document".to_string(),
        "md" | "markdown" => "Markdown".to_string(),
        "txt" | "text" => "Text File".to_string(),
        "rs" => "Rust Source".to_string(),
        "py" => "Python Source".to_string(),
        "js" | "jsx" => "JavaScript".to_string(),
        "ts" | "tsx" => "TypeScript".to_string(),
        "html" | "htm" => "HTML Document".to_string(),
        "json" => "JSON".to_string(),
        "yaml" | "yml" => "YAML".to_string(),
        "toml" => "TOML".to_string(),
        "csv" => "CSV".to_string(),
        "doc" | "docx" => "Word Document".to_string(),
        "xls" | "xlsx" => "Spreadsheet".to_string(),
        "ppt" | "pptx" => "Presentation".to_string(),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" => "Image".to_string(),
        _ if ext.is_empty() => "Unknown".to_string(),
        other => format!("{} File", other.to_uppercase()),
    }
}

#[cfg(test)]
mod merge_tool_sources_tests {
    use super::*;

    fn source(document_id: &str, chunk_id: &str, content: &str) -> SourceDto {
        SourceDto {
            page_number: None,
            from_ocr: false,
            document_id: document_id.to_string(),
            chunk_id: chunk_id.to_string(),
            content: content.to_string(),
            score: 1.0,
            path: Some(document_id.to_string()),
            position: Some(1),
            file_name: document_id.to_string(),
            file_path: document_id.to_string(),
            mime_type: "text/html".to_string(),
            category: "Web Article".to_string(),
            file_size_bytes: 0,
            modified_at: String::new(),
            excerpt: None,
            highlights: None,
            section: None,
            chunk_index: Some(1),
            chunk_excerpts: None,
            citation_id: None,

            web_snapshot: None,
        }
    }

    /// The search snippet and the fetched article are the same page, so they stay
    /// one entry with one number.
    #[test]
    fn fetching_a_page_already_in_the_list_upgrades_it_instead_of_adding_a_source() {
        let mut sources = vec![source(
            "web:https://example.com/a",
            "web-result-1",
            "snippet",
        )];
        sources[0].citation_id = Some(1);

        let citable = merge_tool_sources(
            &mut sources,
            vec![source(
                "web:https://example.com/a",
                "web-content-1",
                "the full article text",
            )],
        );

        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].citation_id, Some(1));
        assert_eq!(sources[0].chunk_id, "web-result-1");
        assert_eq!(sources[0].content, "the full article text");
        assert!(citable.contains("web-result-1"));
    }

    #[test]
    fn a_shorter_fetch_does_not_replace_the_evidence_already_held() {
        let mut sources = vec![source(
            "web:https://example.com/a",
            "web-result-1",
            "a long and detailed snippet",
        )];

        merge_tool_sources(
            &mut sources,
            vec![source(
                "web:https://example.com/a",
                "web-content-1",
                "short",
            )],
        );

        assert_eq!(sources[0].content, "a long and detailed snippet");
    }

    #[test]
    fn a_new_page_is_still_appended() {
        let mut sources = vec![source(
            "web:https://example.com/a",
            "web-result-1",
            "snippet",
        )];

        let citable = merge_tool_sources(
            &mut sources,
            vec![source(
                "web:https://example.com/b",
                "web-content-1",
                "other",
            )],
        );

        assert_eq!(sources.len(), 2);
        assert!(citable.contains("web-content-1"));
    }

    /// Two passages of one vault document are two pieces of evidence; folding
    /// them together would silently drop one.
    #[test]
    fn vault_chunks_of_the_same_document_are_kept_apart() {
        let mut sources = vec![source("doc-1", "chunk-1", "first passage")];

        merge_tool_sources(
            &mut sources,
            vec![source("doc-1", "chunk-2", "a much longer second passage")],
        );

        assert_eq!(sources.len(), 2);
    }

    #[test]
    fn a_page_returned_by_wiki_and_web_is_one_source() {
        let deduped = deduplicate_sources(vec![
            source("web:https://a.example/page", "wiki-1", "wiki snippet"),
            source("web:https://a.example/page", "web-1", "web snippet"),
            source("web:https://b.example/page", "web-2", "other page"),
        ]);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].chunk_id, "wiki-1");
        assert_eq!(deduped[1].document_id, "web:https://b.example/page");
    }
}

#[cfg(test)]
mod web_context_label_tests {
    use super::super::source_names::name_sources;
    use super::*;
    use lattice_core::application::services::model_contract::kept::TurnNames;

    fn kb_source(chunk_id: &str) -> SourceDto {
        SourceDto {
            page_number: None,
            from_ocr: false,
            document_id: "doc-kb".to_string(),
            chunk_id: chunk_id.to_string(),
            content: "passage".to_string(),
            score: 1.0,
            path: None,
            position: None,
            file_name: "notes.md".to_string(),
            file_path: "notes.md".to_string(),
            mime_type: "text/markdown".to_string(),
            category: "Markdown".to_string(),
            file_size_bytes: 0,
            modified_at: String::new(),
            excerpt: None,
            highlights: None,
            section: None,
            chunk_index: None,
            chunk_excerpts: None,
            citation_id: None,

            web_snapshot: None,
        }
    }

    fn web_result(url: &str) -> WebSearchResult {
        WebSearchResult {
            title: format!("Title of {url}"),
            url: url.to_string(),
            snippet: "snippet".to_string(),
            published_date: None,
            source: None,
        }
    }

    fn item(url: &str) -> WebContextItem {
        WebContextItem {
            url: url.to_string(),
            title: format!("Title of {url}"),
            detail: format!("URL: {url}"),
        }
    }

    /// Web results are numbered after the KB passages ahead of them, as the source
    /// list numbers them.
    #[test]
    fn web_results_after_two_passages_are_labelled_with_their_source_numbers() {
        let urls = ["https://a.test/one", "https://b.test/two"];
        let mut sources = vec![kb_source("c1"), kb_source("c2")];
        sources.extend(build_web_source_citations(&urls.map(web_result), &[], 200));
        name_sources(&TurnNames::unstored(), &mut sources).unwrap();

        let rendered = render_web_context(&urls.map(item), &sources).unwrap_or_default();

        assert!(
            rendered.starts_with("[s3] Title of https://a.test/one\n"),
            "{rendered}"
        );
        assert!(
            rendered.contains("\n\n[s4] Title of https://b.test/two\n"),
            "{rendered}"
        );
        assert_eq!(sources[2].citation_id, Some(3));
        assert_eq!(sources[3].citation_id, Some(4));
    }

    fn search_result(id: &str) -> SearchResultDto {
        SearchResultDto {
            id: id.to_string(),
            title: "notes.md".to_string(),
            content: "passage".to_string(),
            score: 1.0,
            path: None,
            document_id: Some("doc-kb".to_string()),
            position: None,
            vector_score: None,
            bm25_score: None,
            vector_rank: None,
            bm25_rank: None,
            metadata: HashMap::new(),
        }
    }

    /// Three passages found, one fits the budget: the list must not offer the
    /// other two as sources, while the web page stays.
    #[test]
    fn passages_the_budget_cut_are_not_listed_as_sources() {
        let searched = [
            search_result("c1"),
            search_result("c2"),
            search_result("c3"),
        ];
        let kept = [&searched[0]];
        let mut sources = vec![kb_source("c1"), kb_source("c2"), kb_source("c3")];
        sources.extend(build_web_source_citations(
            &[web_result("https://a.test")],
            &[],
            200,
        ));

        drop_unbudgeted_sources(&mut sources, &searched, &kept);

        let chunks: Vec<_> = sources.iter().map(|s| s.chunk_id.as_str()).collect();
        assert_eq!(chunks, ["c1", "web-result-1"]);
    }

    /// A result with no numbered source has no number the reader can open.
    #[test]
    fn a_result_without_a_source_is_left_out() {
        let mut sources = build_web_source_citations(&[web_result("https://a.test")], &[], 200);
        name_sources(&TurnNames::unstored(), &mut sources).unwrap();

        let rendered = render_web_context(
            &[
                item("https://a.test"),
                item("https://gone.test"),
                item("https://a.test"),
            ],
            &sources,
        );

        assert_eq!(
            rendered.as_deref(),
            Some("[s1] Title of https://a.test\nURL: https://a.test")
        );
    }

    /// When the wiki and the web search return the same URL, the item carrying the
    /// page's text is the one shown.
    #[test]
    fn the_item_carrying_the_page_text_wins_over_an_earlier_snippet() {
        let mut sources = build_web_source_citations(&[web_result("https://a.test")], &[], 200);
        name_sources(&TurnNames::unstored(), &mut sources).unwrap();
        let page = WebContextItem {
            detail: "URL: https://a.test\nPage text: the whole fetched article.".to_string(),
            ..item("https://a.test")
        };

        let rendered = render_web_context(&[item("https://a.test"), page], &sources);

        assert_eq!(
            rendered.as_deref(),
            Some(
                "[s1] Title of https://a.test\nURL: https://a.test\nPage text: the whole fetched article."
            )
        );
    }
}
