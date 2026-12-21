//! Stage 5: fit what the turn found to its budget, number it, render the
//! prompt, and plan the typed request the model is sent.
use super::carry::CarriedMaterial;
use super::message::{MessageFrame, TurnMessage};
use super::prepare::PreparedTurn;
use super::retrieve::Retrieved;
use super::*;
use crate::features::conversation::chat::fetch_memory::FetchMemory;
use crate::features::conversation::chat::prompting::{kb_passage, kb_passages};
use crate::features::conversation::chat::retrieval::source_names::name_sources;
use crate::features::conversation::chat::retrieval::WEB_SOURCE_PREFIX;
use lattice_core::application::ports::llm_port::CompletionInput;
use lattice_core::application::ports::{LLMPort, ToolDefinition};
use lattice_core::application::services::context_assembler::{render, InlineEvidence};
use std::collections::HashSet;

/// The rendered prompt and the numbered sources it cites.
pub(super) struct RenderedPrompt {
    /// The message with all of its evidence.
    pub(super) enhanced_message: String,
    /// The same message in parts, so the request can carry less of its
    /// evidence than this when the window cannot hold it all. `None` for a
    /// resumed turn, whose request was saved whole.
    pub(super) message: Option<TurnMessage>,
    pub(super) sources: Vec<SourceDto>,
    pub(super) retrieval_trace: Option<RetrievalTraceDto>,
    /// A canned answer the router chose; no model call is made for it.
    pub(super) short_circuit_response: Option<String>,
    /// Every page retrieval opened, so the tool loop never fetches one again.
    pub(super) pages_read: FetchMemory,
    /// Web context is in the prompt, so the model may open pages.
    pub(super) can_open_pages: bool,
    pub(super) has_grounded_context: bool,
    pub(super) attachment_names: Vec<String>,
    pub(super) attachment_ids: Vec<String>,
    /// The attached pictures, ready for the request's final user message.
    pub(super) pictures: super::pictures::CarriedPictures,
}

impl RenderedPrompt {
    /// A saved research turn's prompt: what it cites and what it has read.
    /// The request itself was saved whole, so nothing here is rendered again.
    pub(super) fn resumed(
        sources: Vec<SourceDto>,
        retrieval_trace: Option<RetrievalTraceDto>,
        short_circuit_response: Option<String>,
        pages_read: FetchMemory,
    ) -> Self {
        Self {
            enhanced_message: String::new(),
            message: None,
            sources,
            retrieval_trace,
            short_circuit_response,
            pages_read,
            can_open_pages: false,
            has_grounded_context: false,
            attachment_names: Vec::new(),
            attachment_ids: Vec::new(),
            pictures: super::pictures::CarriedPictures::default(),
        }
    }

    /// Drop the sources of the evidence the request could not carry: a
    /// passage the model was not shown is not a source of its answer, and the
    /// trace should not count it as read.
    fn keep_evidence(&mut self, kept: usize) {
        let Some(message) = &self.message else {
            return;
        };
        let before = self.sources.len();
        let web_pages = |sources: &[SourceDto]| -> HashSet<String> {
            sources
                .iter()
                .filter(|source| source.document_id.starts_with(WEB_SOURCE_PREFIX))
                .map(|source| source.file_path.trim().to_string())
                .collect()
        };
        let pages_before = web_pages(&self.sources);
        message.keep_sources(kept, &mut self.sources);
        if self.sources.len() == before {
            return;
        }
        // A page cut from the prompt was recorded as read when it was fetched;
        // withdraw it so a request for it gets its text.
        let pages_after = web_pages(&self.sources);
        for url in pages_before.difference(&pages_after) {
            self.pages_read.withdraw(url);
        }
        if let Some(trace) = self.retrieval_trace.as_mut() {
            let TraceCounts {
                passages,
                files,
                web_pages,
            } = trace_counts(&self.sources);
            trace.passages = passages;
            trace.files = files;
            trace.web_pages = web_pages;
        }
    }
}

pub(super) fn render_prompt(
    container: &dyn ChatRuntime,
    turn: &PreparedTurn,
    flags: SearchFlags,
    tool_preferences: Option<&ToolPreferences>,
    carried: CarriedMaterial,
    retrieved: Retrieved,
    emit: &ChatEventSink,
    metrics: &mut ConversationFlowTimingMetrics,
) -> Result<RenderedPrompt> {
    let prompt_build_start = Instant::now();
    let CarriedMaterial {
        attachments,
        pictures,
        source_context,
        source_passages,
        attachment_names,
        attachment_ids,
    } = carried;
    let Retrieved {
        prior_sources,
        prior_left_out,
        mut retrieval,
    } = retrieved;
    retrieval.lead_with(source_passages);
    let llm = &turn.llm;

    // An attachment is in the prompt whole, so its search passages would be a
    // second copy.
    let carried_attachment_ids = attachments.carried_document_ids();
    if !carried_attachment_ids.is_empty() {
        retrieval.search_response.results.retain(|result| {
            result
                .document_id
                .as_deref()
                .map(|id| !carried_attachment_ids.contains(id))
                .unwrap_or(true)
        });
    }
    // Fetched web pages are carried whole where the window allows, so they count
    // against the user's own passages. Counted before the numbers exist; a label
    // is a token or two either way.
    let mut evidence = retrieval.evidence;
    evidence.charge(
        retrieval
            .web_context
            .iter()
            .map(|item| llm.count_tokens(&item.render(0)))
            .sum(),
    );
    // The pages earlier turns linked and the document a follow-up reopens are in
    // the prompt too, so they are charged.
    if let Some(linked) = turn.linked_web_sources_context.as_deref() {
        evidence.charge(llm.count_tokens(linked));
    }
    if let Some((document, followup_sources)) = retrieval.followup_context.as_ref() {
        let attached = !followup_sources.is_empty()
            && followup_sources
                .iter()
                .all(|source| carried_attachment_ids.contains(&source.document_id));
        if !attached {
            evidence.charge(llm.count_tokens(&document.render_for_count()));
        }
    }
    let passage_room = evidence.remaining();
    // Priced as the prompt shows a passage, under its document's name and id,
    // rather than as its bare text: on a small window those lines add up.
    let budgeted_results = evidence.select(&retrieval.search_response.results, |result| {
        llm.count_tokens(&kb_passage(result, 0))
    });
    if budgeted_results.len() < retrieval.search_response.results.len() {
        info!(
            kept = budgeted_results.len(),
            total = retrieval.search_response.results.len(),
            tokens_used = passage_room - evidence.remaining(),
            budget = passage_room,
            "RAG context truncated by token budget"
        );
    }
    retrieval::drop_unbudgeted_sources(
        &mut retrieval.sources,
        &retrieval.search_response.results,
        &budgeted_results,
    );

    // Which sources each block of the prompt shows, kept so the sources of a
    // block the request has to leave out can be dropped with it.
    let mut followup_chunks = HashSet::new();
    let followup_document = match retrieval.followup_context.take() {
        // The document under discussion and the file just attached are the
        // same document: it is already carried whole, and reusing it as well
        // would put the same text in the prompt twice under two headings.
        Some((_, followup_sources))
            if !followup_sources.is_empty()
                && followup_sources
                    .iter()
                    .all(|source| carried_attachment_ids.contains(&source.document_id)) =>
        {
            None
        }
        Some((document, mut followup_sources)) => {
            info!(
                conversation_id = turn.conv_id.as_str(),
                "Follow-up detected: reusing conversation document context"
            );
            followup_chunks = followup_sources
                .iter()
                .map(|source| source.chunk_id.clone())
                .collect();
            // Ahead of any web results the turn also fetched, which stay: the
            // prompt shows them, so the list has to number them.
            followup_sources.append(&mut retrieval.sources);
            retrieval.sources = deduplicate_sources(followup_sources);
            Some(document)
        }
        None => None,
    };

    // Attachments lead the list: they are the reader's own material. Whatever
    // is left pointing at a carried document goes: the whole text is already
    // there.
    let attachment_chunks: HashSet<String> = attachments
        .sources()
        .into_iter()
        .map(|source| source.chunk_id)
        .collect();
    if !attachments.is_empty() {
        retrieval
            .sources
            .retain(|source| !carried_attachment_ids.contains(&source.document_id));
        let mut sources = attachments.sources();
        sources.append(&mut retrieval.sources);
        retrieval.sources = deduplicate_sources(sources);
    }

    let prior_start = retrieval.sources.len();
    let existing_prior_keys: HashSet<_> = retrieval
        .sources
        .iter()
        .map(prior_evidence::source_key)
        .collect();
    retrieval
        .sources
        .extend(prior_sources.into_iter().filter(|source| {
            !carried_attachment_ids.contains(&source.document_id)
                && !existing_prior_keys.contains(&prior_evidence::source_key(source))
        }));

    // Number the sources *after* every step that can reorder or replace the
    // list (including the follow-up swap above), then build the prompt from
    // those same numbers. Assigning earlier would let the follow-up path
    // renumber behind the prompt's back.
    name_sources(&turn.names, &mut retrieval.sources)?;
    let citations_of = |chunks: &HashSet<String>| -> Vec<u32> {
        retrieval
            .sources
            .iter()
            .filter(|source| chunks.contains(&source.chunk_id))
            .filter_map(|source| source.citation_id)
            .collect()
    };
    let attachment_context = attachments.render(&retrieval.sources);
    let attachment_citations = citations_of(&attachment_chunks);
    let followup_context_text =
        followup_document.and_then(|document| document.render(&retrieval.sources));
    let followup_citations = citations_of(&followup_chunks);
    let web_pages = retrieval::web_context_entries(&retrieval.web_context, &retrieval.sources);
    let prior = retrieval.sources.get(prior_start..).unwrap_or_default();
    let prior_evidence_context = prior_evidence::render(prior, prior_left_out);
    let prior_citations: Vec<u32> = prior
        .iter()
        .filter_map(|source| source.citation_id)
        .collect();

    let retrieval_trace = emit_retrieval_trace(turn, &retrieval, emit);

    let library = kb_passages(
        &budgeted_results,
        &citation_ids_by_chunk(&retrieval.sources),
    );
    let linked_web_sources_context = turn.linked_web_sources_context.clone();
    let can_open_pages = !web_pages.is_empty() || linked_web_sources_context.is_some();
    let has_grounded_context = attachment_context.is_some()
        || followup_context_text.is_some()
        || !budgeted_results.is_empty()
        || can_open_pages
        || prior_evidence_context.is_some();

    // A turn that is offered nothing outside its source (a review) has no
    // web search to go back to, so deep research doesn't ask for one.
    let searches_again =
        deep_research_searches_again(flags, tool_preferences, llm.supports_tool_calling())
            && turn
                .source
                .as_ref()
                .is_none_or(|source| source.policy().offers_outside_tools);
    let offered = offered_tools(
        container,
        llm,
        &turn.settings.llm.custom_tools,
        turn.source.as_ref(),
        flags,
        tool_preferences,
        Grounding {
            can_open_pages,
            has_grounded_context,
        },
    );
    let document_tools_available = offers_document_tools(&offered);
    let message = TurnMessage::new(MessageFrame {
        prompt_settings: turn.prompt_settings.clone(),
        question: turn.message.clone(),
        is_greeting: retrieval.interpretation.query_type == QueryType::Greeting,
        source: turn.source.as_ref().map(|source| source.policy()),
        tangent_focus: turn
            .tangent_focus
            .as_ref()
            .map(|focus| focus.render_for_model(turn.llm.as_ref())),
        flags,
        deep_research_searches: searches_again.then(|| retrieval.web_queries.clone()),
        web_search_error: retrieval.web_search_error.clone(),
        kb_unavailable_reason: retrieval.kb_unavailable_reason.clone(),
        kb_attempted: retrieval.kb_attempted,
        sufficiency: retrieval.sufficiency.clone(),
        document_tools_available,
    })
    .with_attachments(attachment_context, attachment_citations)
    .with_source(source_context)
    .with_prior_evidence(prior_evidence_context, prior_citations)
    .with_followup(followup_context_text, followup_citations)
    .with_library(library)
    .with_linked_pages(linked_web_sources_context)
    .with_web_pages(web_pages);
    let enhanced_message = message.render(message.items());
    metrics.prompt_build_ms = elapsed_ms(prompt_build_start);

    Ok(RenderedPrompt {
        enhanced_message,
        message: Some(message),
        sources: retrieval.sources,
        retrieval_trace,
        short_circuit_response: retrieval.short_circuit_response.take(),
        pages_read: std::mem::take(&mut retrieval.pages_read),
        can_open_pages,
        has_grounded_context,
        attachment_names,
        attachment_ids,
        pictures,
    })
}

/// Emitted before generation so the UI can show its reading before its
/// writing, and persisted into the assistant message metadata so it survives
/// a reload. Nothing is emitted when KB retrieval never ran — an absent trace
/// is not a trace of zeros.
fn emit_retrieval_trace(
    turn: &PreparedTurn,
    retrieval: &retrieval::RetrievalPipelineOutcome,
    emit: &ChatEventSink,
) -> Option<RetrievalTraceDto> {
    if retrieval.searched_documents == 0
        && retrieval.sources.is_empty()
        && retrieval.kb_unavailable_reason.is_none()
    {
        return None;
    }
    let TraceCounts {
        passages,
        files,
        web_pages,
    } = trace_counts(&retrieval.sources);
    let trace = RetrievalTraceDto {
        searched_documents: retrieval.searched_documents,
        passages,
        files,
        web_pages,
        scope: if retrieval.scope_is_linked {
            "linked"
        } else {
            "vault"
        }
        .to_string(),
        unavailable_reason: retrieval.kb_unavailable_reason.clone(),
        // Only reported when the check actually ran. A turn that never
        // searched the vault has no verdict, and zeros would read as one.
        kb_sufficient: retrieval.sufficiency.as_ref().map(|v| v.sufficient),
        kb_corrective_retries: retrieval
            .sufficiency
            .as_ref()
            .map(|_| retrieval.sub_timings.kb_corrective_retries),
        kb_planner_skipped: retrieval
            .sufficiency
            .as_ref()
            .map(|_| retrieval.sub_timings.kb_planner_skipped),
        sufficiency_reasons: retrieval
            .sufficiency
            .as_ref()
            .map(|v| v.reasons.iter().map(|r| (*r).to_owned()).collect())
            .unwrap_or_default(),
        focused_documents: turn.focus.reported_count(),
    };
    if let Err(e) = emit(ChatStreamEventDto {
        status: Some("retrieval".to_owned()),
        retrieval: Some(trace.clone()),
        ..ChatStreamEventDto::new(&turn.conv_id, &turn.turn_id)
    }) {
        warn!(error = %e, "Failed to emit retrieval trace");
    }
    Some(trace)
}

/// The typed request: the tools offered, and the input the context
/// assembler planned.
pub(super) struct PlannedRequest {
    pub(super) input: Vec<CompletionInput>,
    pub(super) tools: Vec<ToolDefinition>,
    pub(super) max_output_tokens: usize,
    pub(super) input_budget: usize,
    /// The memory the answer was given, recorded on it.
    pub(super) memory_usage: Option<serde_json::Value>,
    /// The plan asking for the working summary to be refolded, because its
    /// window had to drop turns the summary does not cover.
    pub(super) summary_refold: Option<lattice_core::domain::conversation::memory::SummaryRefold>,
}

/// Chooses the turn's tools and plans its input. With bounded memory on, the
/// context assembler plans the whole request against the window, compacting
/// once if it would drop unprocessed history; evidence it cannot carry is cut
/// and its sources dropped from `prompt`. With it off, the string history goes
/// out whole.
///
/// # Errors
///
/// The assembler's refusals: a prompt larger than the window, an unusable
/// model, requirements that do not fit, or history compaction could not cover.
pub(super) async fn plan_request(
    container: &dyn ChatRuntime,
    turn: &PreparedTurn,
    flags: SearchFlags,
    tool_preferences: Option<&ToolPreferences>,
    prompt: &mut RenderedPrompt,
    metrics: &mut ConversationFlowTimingMetrics,
) -> Result<PlannedRequest> {
    let tool_prep_start = Instant::now();
    let tools = select_tools(container, turn, flags, tool_preferences, prompt);
    metrics.tool_prep_ms = elapsed_ms(tool_prep_start);
    // Keep the system prompt fixed at token 0 across turns so the KV prefix
    // cache never invalidates; communicate per-turn tool guidance inside the
    // final user message instead.
    let system_policy = turn.system_prompt.as_str();
    let plain_system_prompt = turn.prompt_settings.system_prompt.as_str();
    let per_turn_guidance = per_turn_tool_guidance(&tools, prompt.has_grounded_context);

    // Enabled memory must account for unprocessed history before generation,
    // including conversations that have no extracted ledger yet.
    let memory_plan_start = Instant::now();
    let records = container
        .chat_records()
        .with_recall_embedding(container.get_or_load_embedding().await.ok());
    // Counted as sent: the JSON `parameters` of every tool are prompt text the
    // model reads, and on a 4k-token local window they are a large share of it.
    let tool_schema_tokens = if tools.is_empty() {
        0
    } else {
        turn.llm.count_tokens(&tool_loop::tool_schema_text(&tools))
    };
    let picture_tokens = prompt.pictures.tokens;
    // Read once, so a compaction retry and every tool round carry the same day.
    let today = chrono::Local::now().date_naive();
    // The message without its evidence is what the plan charges as fixed;
    // the evidence is charged after the history and cut, lowest-ranked first,
    // if the request will not fit.
    let inline_message = prompt
        .message
        .as_ref()
        .filter(|message| message.items() > 0);
    let with_guidance = |base: String| -> String {
        if per_turn_guidance.is_empty() {
            base
        } else {
            format!("{base}\n{per_turn_guidance}")
        }
    };
    let bare_message = inline_message.map(|message| with_guidance(message.render(0)));
    let fallback_message = with_guidance(prompt.enhanced_message.clone());
    let render_kept = |keep: usize| {
        inline_message.map_or_else(String::new, |message| with_guidance(message.render(keep)))
    };
    let inline_evidence = inline_message.map(|message| InlineEvidence {
        items: message.items(),
        render: &render_kept,
    });
    let current_input = bare_message.as_deref().unwrap_or(fallback_message.as_str());
    let memory_turn = memory_context::prepare_memory_turn(
        || async {
            let memory_turn = memory_context::build_memory_plan_for_query(
                records.as_ref(),
                records.as_ref(),
                &turn.llm,
                &turn.conv_id,
                memory_context::TurnPrompt {
                    system_policy,
                    current_input,
                    inline_evidence,
                    // The attached pictures ride with every round as the
                    // tool schemas do, and like them are not in the plan's
                    // text, so both are charged as fixed tokens.
                    tool_schema_tokens: tool_schema_tokens + picture_tokens,
                    document_evidence: Vec::new(),
                    replay: Some(super::super::replay::Replay {
                        conv_service: &turn.conv_service,
                        names: &turn.names,
                        source: turn.source.as_ref(),
                    }),
                },
                turn.settings.llm.bounded_conversation_memory,
                &turn.message,
                today,
            )
            .await?;

            if let Some(memory_turn) = &memory_turn {
                info!(
                    conversation_id = turn.conv_id.as_str(),
                    memory_revision = memory_turn.plan.memory_revision,
                    active_mandatory = memory_turn.plan.accounting.active_mandatory_count,
                    conflicts = memory_turn.plan.accounting.active_conflict_count,
                    total_input_tokens = memory_turn.plan.accounting.total_input,
                    input_budget = memory_turn.plan.accounting.input_budget,
                    accounting = ?memory_turn.plan.accounting.accounting_method,
                    recall_passages = memory_turn.plan.retrieval.passages_selected,
                    recall_error = ?memory_turn.plan.retrieval.index_error,
                    compaction_required = memory_turn.plan.compaction_required,
                    summary_refold = ?memory_turn.plan.summary_refold,
                    evicted = ?memory_turn.plan.accounting.evicted,
                    elapsed_ms = elapsed_ms(memory_plan_start),
                    "Assembled bounded conversation memory for this turn"
                );
            }
            Ok(memory_turn)
        },
        || {
            container.compact_for_turn(
                turn.conv_id.as_str(),
                Arc::clone(&turn.llm),
                turn.cancel_token(),
            )
        },
    )
    .await?;
    let carried = inline_message
        .zip(memory_turn.as_ref())
        .map(|(message, memory_turn)| {
            (
                memory_turn.plan.accounting.inline_evidence_kept,
                message.items(),
            )
        });
    if let Some((kept, items)) = carried.filter(|(kept, items)| kept < items) {
        info!(
            conversation_id = turn.conv_id.as_str(),
            kept, items, "Cut the turn's lowest-ranked evidence to fit the model's window"
        );
        prompt.keep_evidence(kept);
    }

    let mut planned = match memory_turn {
        Some(memory_turn) => PlannedRequest {
            memory_usage: Some(serde_json::json!({
                "items": memory_turn.plan.used_memory_ids,
                "revision": memory_turn.plan.memory_revision,
                "recallPassages": memory_turn.plan.retrieval.passages_selected,
            })),
            input: memory_turn.plan.messages,
            tools,
            max_output_tokens: memory_turn.plan.max_output_tokens,
            input_budget: memory_turn.plan.accounting.input_budget,
            summary_refold: memory_turn.plan.summary_refold,
        },
        None => PlannedRequest {
            // The date leads the final message here too, never the system
            // prompt: that would change the head of the request every day.
            input: lattice_core::application::services::completion_input::from_context(
                plain_system_prompt,
                &turn.context,
                &format!(
                    "{}\n\n{}",
                    render::render_date_line(today),
                    fallback_message
                ),
            ),
            tools,
            max_output_tokens: turn.budget.output_tokens,
            input_budget: turn.budget.input_budget,
            memory_usage: None,
            summary_refold: None,
        },
    };
    // Both paths end in the question as the final user message, and the
    // pictures go with it: images ahead of the text, captions after it.
    prompt.pictures.apply(&mut planned.input);
    Ok(planned)
}

const DOCUMENT_TOOL_NAMES: &[&str] = &["get_document", "semantic_search"];

/// Whether the model is actually offered vault/document lookup tools on this turn
/// (`read_more` alone is a history continuation tool that remains enabled even on
/// `closed_book` turns where `get_document` and `semantic_search` are stripped).
pub(super) fn offers_document_tools(tools: &[ToolDefinition]) -> bool {
    tools
        .iter()
        .any(|tool| DOCUMENT_TOOL_NAMES.contains(&tool.name.as_str()))
}

/// What the tool schemas a turn sends cost once its prompt carries evidence,
/// and whether document tools are available on that grounded turn.
pub(super) fn grounded_tool_budget(
    container: &dyn ChatRuntime,
    llm: &Arc<dyn LLMPort>,
    custom_tools: &[CustomToolSettingsDto],
    source: Option<&TurnSource>,
    flags: SearchFlags,
    tool_preferences: Option<&ToolPreferences>,
) -> (usize, bool) {
    let tools = offered_tools(
        container,
        llm,
        custom_tools,
        source,
        flags,
        tool_preferences,
        Grounding {
            can_open_pages: true,
            has_grounded_context: true,
        },
    );
    let has_document_tools = offers_document_tools(&tools);
    let tokens = if tools.is_empty() {
        0
    } else {
        llm.count_tokens(&tool_loop::tool_schema_text(&tools))
            + llm.count_tokens(&tool_guidance(&tools))
    };
    (tokens, has_document_tools)
}

/// How to place a picture, sent on every turn that offers `find_image` and on
/// no other: the same text each time, so it never moves the cached prefix of
/// a web turn.
const PICTURE_GUIDANCE: &str = "\nA picture helps when the reader would otherwise have to imagine a \
    concrete thing. Get one only with find_image and place it by writing its bracketed name alone \
    on its own line; never write an image address of your own, and do not add a citation to the picture line.";

/// When to search memory, sent on every turn that can. What memory holds for
/// the turn is already in the prompt, and a tool call is a whole extra round.
const SAVED_KNOWLEDGE_GUIDANCE: &str =
    "\nUse search_saved_knowledge only for something from before \
    that is not already in front of you.";

/// Guidance injected into the final user message when retrieval already
/// supplied grounded passages, keeping the system prompt and tool schemas
/// invariant at token 0.
const GROUNDED_TOOL_GUIDANCE: &str =
    "\nRelevant excerpts are already included above; answer from them when sufficient and call search tools only for missing details.";

/// What the tools a turn offers need said about them, placed in the final user
/// message so token 0 (the system prompt) never shifts across turns.
fn tool_guidance(tools: &[ToolDefinition]) -> String {
    let offers = |name: &str| tools.iter().any(|tool| tool.name == name);
    let mut guidance = String::new();
    if offers(history_tools::TOOL_SEARCH_SAVED_KNOWLEDGE) {
        guidance.push_str(SAVED_KNOWLEDGE_GUIDANCE);
    }
    if offers("find_image") {
        guidance.push_str(PICTURE_GUIDANCE);
    }
    guidance
}

/// Per-turn tool guidance appended to the final user message rather than the
/// system prompt, preserving prefix KV-cache stability across turns.
fn per_turn_tool_guidance(tools: &[ToolDefinition], has_grounded_context: bool) -> String {
    let mut guidance = tool_guidance(tools);
    if has_grounded_context && !tools.is_empty() {
        guidance.push_str(GROUNDED_TOOL_GUIDANCE);
    }
    guidance
}

/// The turn's standing instructions, with the guidance for the tools it offers.
#[cfg(test)]
pub(super) fn with_tool_guidance(system_prompt: &str, tools: &[ToolDefinition]) -> String {
    format!("{system_prompt}{}", tool_guidance(tools))
}

/// What the prompt carries, as far as the choice of tools goes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grounding {
    pub(super) can_open_pages: bool,
    pub(super) has_grounded_context: bool,
}

fn select_tools(
    container: &dyn ChatRuntime,
    turn: &PreparedTurn,
    flags: SearchFlags,
    tool_preferences: Option<&ToolPreferences>,
    prompt: &RenderedPrompt,
) -> Vec<ToolDefinition> {
    let grounding = Grounding {
        can_open_pages: prompt.can_open_pages,
        has_grounded_context: prompt.has_grounded_context,
    };
    let turn_tools = offered_tools(
        container,
        &turn.llm,
        &turn.settings.llm.custom_tools,
        turn.source.as_ref(),
        flags,
        tool_preferences,
        grounding,
    );
    let force_tools_for_turn = forces_tools(tool_preferences);
    info!(
        provider = turn.llm.provider_name(),
        supports_tools = turn.llm.supports_tool_calling(),
        tool_count = turn_tools.len(),
        history_tools_offered = turn_tools
            .iter()
            .filter(|tool| history_tools::is_history_tool(&tool.name))
            .count(),
        tools_enabled_for_turn = !turn_tools.is_empty(),
        force_tools_for_turn = force_tools_for_turn,
        has_grounded_context = grounding.has_grounded_context,
        "LLM capability check for conversation"
    );
    turn_tools
}

/// A turn in "query" mode is offered every tool, grounded or not.
fn forces_tools(tool_preferences: Option<&ToolPreferences>) -> bool {
    tool_preferences
        .and_then(|preferences| preferences.turn_mode.as_deref())
        .map(str::trim)
        .is_some_and(|mode| mode.eq_ignore_ascii_case("query"))
}

pub(super) fn offered_tools(
    container: &dyn ChatRuntime,
    llm: &Arc<dyn LLMPort>,
    custom_tools: &[CustomToolSettingsDto],
    source: Option<&TurnSource>,
    flags: SearchFlags,
    tool_preferences: Option<&ToolPreferences>,
    grounding: Grounding,
) -> Vec<ToolDefinition> {
    let supports_tools = llm.supports_tool_calling();
    // Enforce the security boundary: `fetch_url_content` and `follow_links`
    // are offered only when web tools are explicitly enabled or the turn
    // already carries allowed web pages (`grounding.can_open_pages`), never on
    // non-web / vault-only turns where prompt-injected documents could attempt
    // URL exfiltration.
    let tool_definitions = build_llm_tool_definitions(
        container,
        llm,
        tool_preferences,
        custom_tools,
        grounding.can_open_pages,
    );
    let enabled_custom_names: HashSet<&str> = offerable_custom_tools(custom_tools)
        .map(|tool| tool.name.as_str())
        .collect();
    // A closed-book turn loses every external tool (`semantic_search` would
    // reopen the vault) but keeps read-only access to its own transcript, which
    // is task context, not an external source. Gated on `supports_tools`: a model
    // without tool calling must not be handed a schema.
    let mut turn_tools =
        history_tools::tools_for_turn(&tool_definitions, flags.closed_book, supports_tools);
    // An Explorer turn searches the library only when the user turns it on
    // (`triage_turn_with_scope`); reading a document the message names stays open.
    if source.is_some_and(|source| !source.policy().offers_library_tools) && !flags.force_kb_search
    {
        turn_tools.retain(|tool| !LIBRARY_TOOL_NAMES.contains(&tool.name.as_str()));
    }
    // A source whose content others wrote (a repository under review) can
    // carry text that asks the model to read or send what it was not asked
    // about. Whatever the user turned on, such a turn has no tool that reaches
    // outside the source and the conversation.
    if source.is_some_and(|source| !source.policy().offers_outside_tools) {
        turn_tools.retain(|tool| {
            !OUTSIDE_TOOL_NAMES.contains(&tool.name.as_str())
                && !enabled_custom_names.contains(tool.name.as_str())
        });
    }
    // The folder tools ride on top of whichever branch was chosen above, the
    // way history access does: a turn grounded in library passages may still
    // need to open the file the question is about. A closed-book turn reads
    // nothing outside its message, the folder included.
    if let Some(source) = source.filter(|_| supports_tools && !flags.closed_book) {
        // The source runs every call to a name it owns, so a custom tool of
        // that name gives way: the model must see the schema of the tool that
        // will run.
        turn_tools.retain(|tool| {
            !(enabled_custom_names.contains(tool.name.as_str()) && source.owns_tool(&tool.name))
        });
        source.add_tools(&mut turn_tools);
    }
    // Keep the final offered tool list deterministically sorted by name so the
    // rendered tool-schema prefix stays byte-identical at token 0 across turns.
    turn_tools.sort_by(|a, b| a.name.cmp(&b.name));
    turn_tools
}
