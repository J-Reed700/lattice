//! Restore original source passages from completed turns, not the assistant's
//! prose. A recalled source keeps the name and number it had in the answer
//! that cited it.

use std::collections::HashSet;
use std::sync::Arc;

use crate::features::conversation::chat::ports::{ChatStorage, TangentFocus};
use crate::features::conversation::chat::reply_text::ReplyText;
use crate::features::conversation::chat::retrieval::source_names::{label, name_sources};
use lattice_core::application::contracts::sources::{SourceDto, COURSE_SOURCE_PREFIX};
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::domain::conversation::{ConversationMessage, MessageRole};
use lattice_core::shared::error::Result;
use lattice_core::shared::text::select_informative_terms;
use lattice_core::shared::text::{build_excerpt, safe_truncate};

use super::retrieval::WEB_SOURCE_PREFIX;

/// Below this many characters a recalled passage is too short to carry a
/// claim (the grounding check reads sources in windows of this size). It
/// decides how many sources the budget can carry, not how long any one may
/// be: a source the budget has room for is recalled whole.
const MIN_RECALLED_PASSAGE_CHARS: usize = 1_200;

/// What a recall brought back, and how many more earlier sources matched the
/// question but had no room.
#[derive(Debug, Default)]
pub(super) struct Recalled {
    pub(super) sources: Vec<SourceDto>,
    pub(super) left_out: usize,
}

/// Searches the entire saved source history before applying a prompt budget,
/// so an old citation is not excluded because newer research followed it.
/// Document evidence still obeys the current scope and focus. Sources are read
/// best first, stopping at the first the budget cannot give a useful share;
/// the rest are counted in the prompt.
pub(super) async fn recall(
    container: &dyn ChatStorage,
    conversation_id: &str,
    question: &str,
    tangent_focus: Option<&TangentFocus>,
    allowed_documents: &HashSet<String>,
    existing: &[SourceDto],
    token_budget: usize,
    llm: &Arc<dyn LLMPort>,
    names: &TurnNames,
) -> Result<Recalled> {
    let Some(aggregate) = container
        .conversation_history()
        .get_conversation(conversation_id)
        .await?
    else {
        return Ok(Recalled::default());
    };
    let terms = recall_query_terms(question, aggregate.messages(), tangent_focus);
    let candidates = rank_sources(
        aggregate.messages(),
        &terms,
        allowed_documents,
        existing,
        names,
    )?;
    let matched = candidates.len();
    if token_budget == 0 {
        return Ok(Recalled {
            sources: Vec::new(),
            left_out: matched,
        });
    }
    let budget_chars = lattice_core::application::ports::llm_port::chars_within_tokens(
        token_budget,
        llm.chars_per_token(),
    );
    let mut loaded = Vec::new();
    for mut source in candidates {
        if source.document_id.starts_with(WEB_SOURCE_PREFIX) {
            let url = source.path.as_deref().unwrap_or(&source.file_path);
            if let Some(page) =
                super::source_snapshots::archived_page(container, conversation_id, url).await
            {
                source.content = page.content;
            }
        }
        loaded.push(source);
        if useful_count(&loaded, budget_chars) < loaded.len() {
            loaded.pop();
            break;
        }
    }
    let mut recalled = Vec::new();
    let mut used = 0;
    for source in fit_to_budget(loaded, &terms, budget_chars) {
        // The character shares err short; the count is the backend's own.
        let cost = llm.count_tokens(&render_source(&source));
        if used + cost > token_budget {
            continue;
        }
        used += cost;
        recalled.push(source);
    }
    Ok(Recalled {
        left_out: matched - recalled.len(),
        sources: recalled,
    })
}

/// Terms used to rank prior cited sources for `question`.
///
/// Short referential questions (such as "can you go more into this?") inherit
/// terms from the highlighted tangent passage on a tangent's opening turn
/// instead of falling back to the parent conversation's initial question.
fn recall_query_terms(
    question: &str,
    messages: &[ConversationMessage],
    tangent_focus: Option<&TangentFocus>,
) -> Vec<String> {
    let mut terms = query_terms(question);
    if terms.len() < 3 {
        if let Some(focus) = tangent_focus.filter(|focus| focus.is_opening_turn) {
            terms.extend(query_terms(&focus.selected_text));
        } else if let Some(previous) = messages
            .iter()
            .rev()
            .find(|message| message.is_completed() && message.role == MessageRole::User)
        {
            terms.extend(query_terms(&previous.content));
        }
    }
    terms
}

/// How many of `sources`, from the front, `budget_chars` gives every one a
/// useful share of. Adding a source never raises another's share, so the
/// longest prefix that works is found by halving.
fn useful_count(sources: &[SourceDto], budget_chars: usize) -> usize {
    let lengths: Vec<usize> = sources
        .iter()
        .map(|source| source.content.trim().chars().count())
        .collect();
    let all_useful = |count: usize| {
        let prefix = lengths.get(..count).unwrap_or_default();
        super::retrieval::page_budget::allocate(prefix, budget_chars)
            .iter()
            .zip(prefix)
            .all(|(share, length)| *share >= (*length).clamp(1, MIN_RECALLED_PASSAGE_CHARS))
    };
    let (mut works, mut fails) = (0usize, lengths.len() + 1);
    while fails - works > 1 {
        let middle = works + (fails - works) / 2;
        if all_useful(middle) {
            works = middle;
        } else {
            fails = middle;
        }
    }
    works
}

/// Every ranked source the budget can carry, best first, each given a fair
/// share of `budget_chars`: shorter ones whole, longer ones cut to the stretch
/// that best matches `terms` and marked as an excerpt.
fn fit_to_budget(sources: Vec<SourceDto>, terms: &[String], budget_chars: usize) -> Vec<SourceDto> {
    let taken = useful_count(&sources, budget_chars);
    let lengths: Vec<usize> = sources
        .iter()
        .take(taken)
        .map(|source| source.content.trim().chars().count())
        .collect();
    let shares = super::retrieval::page_budget::allocate(&lengths, budget_chars);
    sources
        .into_iter()
        .take(taken)
        .zip(shares)
        .map(|(mut source, share)| {
            let content = source.content.trim();
            if content.chars().count() > share {
                // The excerpt rounds out to a sentence, which can run past
                // the share; the share is what was budgeted, so it binds.
                let room = share.saturating_sub(4);
                let mut excerpt = safe_truncate(&build_excerpt(content, terms, room), room);
                excerpt.push_str(" […]");
                source.content = excerpt;
            } else {
                source.content = content.to_string();
            }
            source.excerpt = Some(source.content.clone());
            source
        })
        .collect()
}

fn query_terms(question: &str) -> Vec<String> {
    let cleaned = super::retrieval::search_text_without_url_tracking(question);
    let terms = cleaned
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|term| term.len() >= 3)
        .map(str::to_lowercase)
        .collect();
    select_informative_terms(terms, 24)
}

fn rank_sources(
    messages: &[ConversationMessage],
    terms: &[String],
    allowed_documents: &HashSet<String>,
    existing: &[SourceDto],
    names: &TurnNames,
) -> Result<Vec<SourceDto>> {
    let seen: HashSet<String> = existing.iter().map(source_key).collect();
    let mut positions = std::collections::HashMap::<String, usize>::new();
    let mut ranked: Vec<(usize, SourceDto)> = Vec::new();
    for message in messages
        .iter()
        .rev()
        .filter(|message| message.is_completed() && message.role == MessageRole::Assistant)
    {
        let Some(metadata) = message
            .metadata
            .as_deref()
            .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
        else {
            continue;
        };
        let Some(values) = metadata
            .get("sources")
            .and_then(serde_json::Value::as_array)
        else {
            continue;
        };
        let mut sources: Vec<SourceDto> = values
            .iter()
            .filter_map(|value| serde_json::from_value(value.clone()).ok())
            .collect();
        let reply = match ReplyText::stored(&message.content, &metadata) {
            Some(reply) => reply,
            None => ReplyText::legacy(names, None, &message.content, &sources)?,
        };
        let cited = reply.cited();
        if cited.is_empty() {
            continue;
        }
        name_sources(names, &mut sources)?;
        for mut source in sources {
            if !source.citation_id.is_some_and(|id| cited.contains(&id)) {
                continue;
            }
            if !outside_the_library(&source.document_id)
                && !allowed_documents.contains(&source.document_id)
            {
                continue;
            }
            if source.content.trim().is_empty() {
                continue;
            }
            let title = source.file_name.to_lowercase();
            let body = source.content.to_lowercase();
            let score: usize = terms
                .iter()
                .map(|term| {
                    usize::from(title.contains(term)) * 3 + usize::from(body.contains(term))
                })
                .sum();
            let key = source_key(&source);
            if score == 0 || seen.contains(&key) {
                continue;
            }
            // Old web-result-N ids are reused by every search. Give recalled
            // passages a distinct chunk id before the chunk-keyed maps run; a
            // source's name is read through `source_names::passage`, which undoes this.
            if !source.chunk_id.starts_with("recalled:") {
                source.chunk_id = format!("recalled:{}:{}", source.document_id, source.chunk_id);
            }
            if let Some(index) = positions.get(&key) {
                if let Some(existing) = ranked.get_mut(*index) {
                    // A later answer may carry only a clipped excerpt. Keep
                    // the original, fuller evidence when it is still saved.
                    if source.content.len() > existing.1.content.len() {
                        *existing = (score, source);
                    }
                }
            } else {
                positions.insert(key, ranked.len());
                ranked.push((score, source));
            }
        }
    }
    // Stable ties retain newest-first order; relevance beats recency.
    ranked.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    Ok(ranked.into_iter().map(|(_, source)| source).collect())
}

/// A web page or a course's passage: evidence no document scope governs.
fn outside_the_library(document_id: &str) -> bool {
    document_id.starts_with(WEB_SOURCE_PREFIX) || document_id.starts_with(COURSE_SOURCE_PREFIX)
}

pub(super) fn source_key(source: &SourceDto) -> String {
    if source.document_id.starts_with(WEB_SOURCE_PREFIX) {
        source.document_id.clone()
    } else {
        // Strip the recall wrapper so carrying a passage again cannot multiply it.
        let prefix = format!("recalled:{}:", source.document_id);
        format!(
            "{}:{}",
            source.document_id,
            source
                .chunk_id
                .strip_prefix(&prefix)
                .unwrap_or(&source.chunk_id)
        )
    }
}

fn render_source(source: &SourceDto) -> String {
    format!(
        "{} {}\nLocation: {}\nPreviously read source passage: {}",
        label(source),
        source.file_name,
        source.path.as_deref().unwrap_or(&source.file_path),
        source.content
    )
}

pub(super) fn render(sources: &[SourceDto], left_out: usize) -> Option<String> {
    if sources.is_empty() && left_out == 0 {
        return None;
    }
    let mut rendered = format!(
        "Evidence retained from earlier in this conversation. These are original source passages, \
         citable with the labels below. They were found for earlier questions: use them only where \
         they bear on the latest one. Combine them with new evidence; a new search does not \
         by itself invalidate prior findings. Apply later corrections and reconcile conflicting evidence.\n\n{}",
        sources.iter().map(render_source).collect::<Vec<_>>().join("\n\n")
    );
    if left_out > 0 {
        rendered.push_str(&format!(
            "\n\n[{left_out} more source(s) cited earlier in this conversation match this question but had no room here. Search or read them again if the passages above are not enough.]"
        ));
    }
    Some(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::domain::conversation::ConversationAggregate;

    fn source(id: &str, body: &str) -> SourceDto {
        SourceDto {
            document_id: id.into(),
            chunk_id: "web-result-1".into(),
            content: body.into(),
            score: 1.0,
            file_name: body.into(),
            file_path: "https://example.com/growing".into(),
            path: None,
            mime_type: "text/html".into(),
            category: "Web Article".into(),
            file_size_bytes: 0,
            modified_at: String::new(),
            excerpt: None,
            highlights: None,
            section: None,
            chunk_index: None,
            chunk_excerpts: None,
            citation_id: Some(1),
            page_number: None,
            from_ocr: false,
            position: None,

            web_snapshot: None,
        }
    }

    fn message(source: SourceDto) -> ConversationMessage {
        let mut aggregate = ConversationAggregate::new("test".into(), None).unwrap();
        aggregate
            .add_message(MessageRole::Assistant, "An earlier answer [1]".into(), 10)
            .unwrap();
        let mut message = aggregate.messages().last().unwrap().clone();
        message.metadata = Some(serde_json::json!({"sources": [source]}).to_string());
        message
    }

    /// A course's passage is no library document, so no document scope lists
    /// it: a follow-up in a tutor chat still has what the last answer cited.
    #[test]
    fn a_cited_course_passage_is_recalled_without_a_document_scope() {
        let cited = source("course:version-1", "Blueberry evidence from the course");
        let recalled = rank_sources(
            &[message(cited)],
            &["blueberry".to_string()],
            &HashSet::new(),
            &[],
            &TurnNames::unstored(),
        )
        .unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].document_id, "course:version-1");

        let library = source(
            "doc-outside-the-scope",
            "Blueberry evidence from the library",
        );
        let scoped_out = rank_sources(
            &[message(library)],
            &["blueberry".to_string()],
            &HashSet::new(),
            &[],
            &TurnNames::unstored(),
        )
        .unwrap();
        assert!(
            scoped_out.is_empty(),
            "a library document still obeys the scope"
        );
    }

    #[test]
    fn recalls_old_original_evidence_past_ten_newer_searches_under_the_number_it_had() {
        let old = source(
            "web:https://example.com/grow-lights",
            "Blueberry grow light requirements: original evidence.",
        );
        let mut messages = vec![message(old.clone())];
        for i in 0..30 {
            messages.push(message(source(
                &format!("web:https://example.com/solar/{i}"),
                "Solar panels for electricity",
            )));
        }
        let current = source("web:https://example.com/current", "new source");
        let names = TurnNames::unstored();
        let recalled = rank_sources(
            &messages,
            &query_terms("blueberry grow lights"),
            &HashSet::new(),
            std::slice::from_ref(&current),
            &names,
        )
        .unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].content, old.content);
        assert_ne!(recalled[0].chunk_id, current.chunk_id);
        let mut named_before = vec![old.clone()];
        name_sources(&names, &mut named_before).unwrap();
        assert!(recalled[0].citation_id.is_some());
        assert_eq!(recalled[0].citation_id, named_before[0].citation_id);
        let kept_number = recalled[0].citation_id;
        let mut combined = vec![current];
        combined.extend(recalled);
        name_sources(&names, &mut combined).unwrap();
        assert_eq!(combined[1].citation_id, kept_number);
        assert_ne!(combined[0].citation_id, kept_number);
        let prompt = render(&combined[1..], 0).unwrap();
        assert!(prompt.contains(&label(&combined[1])));
        assert!(prompt.contains("original evidence"));
        assert!(!prompt.contains("An earlier answer"));
    }

    #[test]
    fn scoped_documents_failed_answers_and_current_duplicates_are_excluded() {
        let web = source(
            "web:https://example.com/grow-lights",
            "Blueberry grow light evidence",
        );
        let doc = source("private-doc", "Blueberry grow light evidence");
        let mut failed = message(source(
            "web:https://example.com/failed",
            "Blueberry evidence",
        ));
        failed.status = "failed".into();
        let messages = vec![message(web.clone()), message(doc), failed];
        let terms = query_terms("blueberry light");
        let names = TurnNames::unstored();
        assert!(rank_sources(
            &messages,
            &terms,
            &HashSet::new(),
            std::slice::from_ref(&web),
            &names,
        )
        .unwrap()
        .is_empty());
        let allowed = ["private-doc".to_string()].into_iter().collect();
        let recalled = rank_sources(&messages, &terms, &allowed, &[web], &names).unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].document_id, "private-doc");
    }

    #[test]
    fn a_passage_an_answer_read_but_did_not_cite_is_not_recalled() {
        let read = SourceDto {
            citation_id: Some(2),
            ..source("web:https://example.com/read", "Blueberry evidence read")
        };
        let cited = source("web:https://example.com/cited", "Blueberry evidence cited");
        let mut answer = message(cited.clone());
        answer.metadata = Some(serde_json::json!({"sources": [cited, read]}).to_string());
        let recalled = rank_sources(
            &[answer],
            &query_terms("blueberry evidence"),
            &HashSet::new(),
            &[],
            &TurnNames::unstored(),
        )
        .unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].content, "Blueberry evidence cited");
    }

    #[test]
    fn a_later_excerpt_does_not_erase_the_original_document_passage() {
        let original = source(
            "doc",
            "Blueberry light requirements and the complete original growing instructions.",
        );
        let mut clipped = original.clone();
        clipped.content = "Blueberry light requirements".into();
        clipped.chunk_id = format!("recalled:{}:{}", original.document_id, original.chunk_id);
        let messages = vec![message(original.clone()), message(clipped)];
        let allowed = ["doc".to_string()].into_iter().collect();
        let recalled = rank_sources(
            &messages,
            &query_terms("blueberry light"),
            &allowed,
            &[],
            &TurnNames::unstored(),
        )
        .unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].content, original.content);
    }

    /// An answer saved with its references names its sources by the numbers
    /// they were shown under: the recalled source keeps that number.
    #[test]
    fn a_source_cited_in_a_saved_answer_is_recalled_under_its_saved_number() {
        let names = TurnNames::unstored();
        let mut shown = vec![SourceDto {
            chunk_id: "c1".into(),
            ..source("doc-a", "Blueberry evidence cited")
        }];
        name_sources(&names, &mut shown).unwrap();
        let number = shown[0].citation_id.unwrap();
        let mut answer = message(shown[0].clone());
        answer.content = format!("An earlier answer [s{number}]");
        answer.metadata = Some(
            serde_json::json!({
                "sources": [shown[0]],
                "references": [{
                    "start": 18, "end": answer.content.len(), "prefix": "s", "number": number,
                    "lines": null, "reference": ["doc-a", "c1"]
                }]
            })
            .to_string(),
        );
        let recalled = rank_sources(
            &[answer],
            &query_terms("blueberry evidence"),
            &["doc-a".to_string()].into_iter().collect(),
            &[],
            &names,
        )
        .unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].citation_id, Some(number));
    }

    #[test]
    fn recurring_recall_does_not_duplicate_passage_identity() {
        let original = source("doc", "Blueberry light evidence");
        let mut recalled = original.clone();
        recalled.chunk_id = format!("recalled:{}:{}", original.document_id, original.chunk_id);
        assert_eq!(source_key(&original), source_key(&recalled));
    }

    fn recalled(count: usize, body: &str) -> Vec<SourceDto> {
        (0..count)
            .map(|i| source(&format!("doc-{i}"), body))
            .collect()
    }

    /// With room, a long archived page comes back whole, and a ninth source is not
    /// dropped.
    #[test]
    fn a_budget_with_room_recalls_every_source_whole() {
        let page = format!("{}the closing finding", "Long page text. ".repeat(1_000));
        let mut sources = vec![source("web:https://example.com/a", &page)];
        sources.extend(recalled(11, &"A vault passage. ".repeat(100)));
        let fitted = fit_to_budget(sources, &["finding".to_string()], 1_000_000);
        assert_eq!(fitted.len(), 12);
        assert!(fitted[0].content.ends_with("the closing finding"));
        assert!(fitted.iter().all(|source| !source.content.ends_with("[…]")));
    }

    /// A tight budget shares itself out: a long source is cut to its share and
    /// says so, and only as many sources are taken as can each be given a
    /// passage worth citing.
    #[test]
    fn a_tight_budget_shares_out_excerpts_and_stops_where_shares_get_too_small() {
        let page = "Long page text. ".repeat(1_000);
        let mut sources = vec![source("web:https://example.com/a", &page)];
        sources.extend(recalled(20, &"A vault passage. ".repeat(200)));
        let budget = 6_000;
        let fitted = fit_to_budget(sources, &[], budget);
        assert_eq!(fitted.len(), budget / MIN_RECALLED_PASSAGE_CHARS);
        assert!(
            fitted[0].content.ends_with("[…]"),
            "the long page is an excerpt"
        );
        let total: usize = fitted.iter().map(|s| s.content.chars().count()).sum();
        assert!(total <= budget, "{total} characters in a {budget} budget");
    }

    #[test]
    fn short_sources_are_never_cut() {
        let fitted = fit_to_budget(recalled(3, "A short finding."), &[], 1_000);
        assert_eq!(fitted.len(), 3);
        assert!(fitted.iter().all(|s| s.content == "A short finding."));
    }

    /// Sources are read in rank order and reading stops at the first the
    /// budget has no useful share for; those not recalled are counted in the
    /// prompt instead of vanishing.
    #[test]
    fn reading_stops_at_the_first_source_without_room_and_the_rest_are_counted() {
        let sources = recalled(10, &"A long finding. ".repeat(300));
        let budget = 3 * MIN_RECALLED_PASSAGE_CHARS;
        assert_eq!(useful_count(&sources, budget), 3);
        let note = render(&fit_to_budget(sources, &[], budget), 7).unwrap();
        assert!(note.contains("7 more source(s)"), "{note}");
        assert!(render(&[], 2).unwrap().contains("2 more source(s)"));
        assert_eq!(render(&[], 0), None);
    }

    /// Halving finds the same prefix as trying every prefix, in a handful of
    /// allocations for two thousand sources.
    #[test]
    fn the_useful_count_is_found_by_halving_and_matches_every_prefix() {
        let every_prefix =
            |lengths: &[usize], budget: usize| {
                let mut taken = 0;
                for count in 1..=lengths.len() {
                    let prefix = &lengths[..count];
                    let shares = super::super::retrieval::page_budget::allocate(prefix, budget);
                    if !shares.iter().zip(prefix).all(|(share, length)| {
                        *share >= (*length).clamp(1, MIN_RECALLED_PASSAGE_CHARS)
                    }) {
                        break;
                    }
                    taken = count;
                }
                taken
            };
        let mut seed = 7u64;
        for case in 0..60 {
            let count = (case % 12) + 1;
            let lengths: Vec<usize> = (0..count)
                .map(|_| {
                    seed = seed
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    (seed >> 33) as usize % 4_000 + 1
                })
                .collect();
            let sources: Vec<SourceDto> = lengths
                .iter()
                .map(|length| source("doc", &"x".repeat(*length)))
                .collect();
            for budget in [0, 500, 2_400, 9_000, 40_000] {
                assert_eq!(
                    useful_count(&sources, budget),
                    every_prefix(&lengths, budget),
                    "{lengths:?} in {budget}"
                );
            }
        }
        let many: Vec<SourceDto> = (0..2_000).map(|_| source("doc", "short note")).collect();
        assert_eq!(useful_count(&many, 2_000 * 10), 2_000);
    }

    #[test]
    fn opening_tangent_turn_expands_prior_evidence_terms_from_highlighted_passage() {
        let parent_question = ConversationMessage {
            id: "q1".into(),
            conversation_id: Default::default(),
            role: MessageRole::User,
            content: "Compare medieval feudal taxation across England and France".into(),
            tokens: 10,
            created_at: chrono::Utc::now(),
            metadata: None,
            status: "completed".into(),
        };
        let focus = TangentFocus {
            selected_text: "Hanseatic kontor privileges in Bruges".into(),
            is_opening_turn: true,
        };
        let terms = recall_query_terms(
            "can you go more into this?",
            &[parent_question],
            Some(&focus),
        );
        assert!(terms.contains(&"hanseatic".to_string()), "{terms:?}");
        assert!(terms.contains(&"bruges".to_string()), "{terms:?}");
        assert!(!terms.contains(&"feudal".to_string()), "{terms:?}");
    }
}
