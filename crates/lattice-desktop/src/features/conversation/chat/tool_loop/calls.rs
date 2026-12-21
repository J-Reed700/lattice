//! The calls one round asked for. Calls that only read run together, a few at
//! a time; anything else runs alone, in the order the model wrote it. Results
//! go back in call order whatever order they finish in, so the replayed
//! transcript and its cached prefix never depend on timing.

use super::call_labels::{
    available_tool_names, canonical_tool_name, is_tool_allowed, recalled_page_notice,
    tool_activity_label, tool_argument_summary, tool_step_kind,
};
use super::clock::TurnClock;
use super::document_evidence::DocumentEvidence;
use super::document_progress::DocumentProgress;
use super::images::{self, FIND_IMAGE};
use super::research_notes::Labels;
use super::stagnation::{
    is_empty_search_output, is_search_like_tool, RoundCallObservation, ToolOutcome,
};
use super::tool_sources::{collect_tool_sources, passage_sources, render_with_citations};
use super::{
    chars_in_flight, elapsed_ms, scoped_document_tools, tool_result_allowance, RequestedCall,
    ToolLoopTimingMetrics, ToolOutputSettingsDto,
};
use crate::features::conversation::chat::cancellation::cancelled_error;
use crate::features::conversation::chat::dto::SourceDto;
use crate::features::conversation::chat::fetch_memory::{self, Delivery, FetchMemory, Recall};
use crate::features::conversation::chat::focus::FocusScope;
use crate::features::conversation::chat::history_tools::{self, HistoryToolMemo};
use crate::features::conversation::chat::ports::{ChatRecords, ChatRuntime, TurnSource};
use crate::features::conversation::chat::retrieval::source_names::name_sources;
use crate::features::conversation::chat::retrieval::{
    citation_ids_by_chunk, deduplicate_sources, document_page_room, fetched_page_text_room,
    format_tool_result, merge_tool_sources, record_tool_document_references, render_source_result,
};
use crate::features::conversation::chat::turn_record::{StepGuard, TurnRecorder, TurnStepKind};
use crate::features::conversation::chat::{
    source_snapshots, web_steps, ChatEventSink, ChatStreamEventDto, RetrievalTraceDto,
};
use crate::features::conversation::ConversationServiceTrait;
use futures::{FutureExt, StreamExt};
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::contracts::web::FetchUrlContentOutput;
use lattice_core::application::ports::llm_port::CompletionInput;
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::harness::read_dedup::{
    canonical_json_args, normalize_relative_path, parse_u32_arg, ReadDedupCache, ReadDedupKey,
};
use lattice_core::application::services::harness::turn_work_summary::TurnWorkSummary;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::tool_handles::{
    CallView, SourceResult, ToolHandles, READ_MORE,
};
use lattice_core::shared::error::Result;
use lattice_core::shared::http::url_identity::identity;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Calls of one round in flight at once: enough to overlap a round's page
/// reads, few enough that one round does not hammer a search provider or a
/// site's queue.
pub(super) const MAX_CONCURRENT_CALLS: usize = 4;

/// Whether `tool` may run alongside the other calls of its round: a built-in
/// that only reads, or one of the turn source's tools that only reads.
fn runs_alongside(tool: &str, source: Option<&TurnSource>) -> bool {
    runs_alongside_others(tool)
        || source.is_some_and(|source| source.owns_tool(tool) && source.reads_only(tool))
}

/// Whether a tool only reads, so it may run alongside the other calls of its
/// round. Named one by one so a new tool runs alone until decided otherwise.
/// History tools share one per-turn memo, a custom query tool could do
/// anything, `find_image` numbers `img-N` refs, and `read_more` carries on
/// any of them, so those stay sequential.
pub(super) fn runs_alongside_others(tool: &str) -> bool {
    matches!(
        tool,
        "web_search"
            | "find_sources"
            | "fetch_url_content"
            | "follow_links"
            | "wiki_search"
            | "wiki_summary"
            | "semantic_search"
            | "get_document"
            | "list_documents"
            | "list_attachments"
    )
}

/// The page a call reads, when the call is a `fetch_url_content`. `follow_links`
/// names a page too, but asks for its links, which page memory cannot answer.
fn page_read_target<'v>(tool: &str, arguments: &'v serde_json::Value) -> Option<&'v str> {
    if tool == "fetch_url_content" {
        fetch_memory::fetch_target(arguments)
    } else {
        None
    }
}

/// What every call of the turn reads and none changes.
pub(super) struct CallScope<'a> {
    pub(super) container: &'a dyn ChatRuntime,
    pub(super) conv_service: &'a Arc<dyn ConversationServiceTrait>,
    pub(super) conv_id: &'a str,
    pub(super) request_id: &'a str,
    pub(super) sink: &'a ChatEventSink,
    pub(super) tools: Option<&'a [ToolDefinition]>,
    pub(super) highlight_terms: &'a [String],
    pub(super) tool_output_settings: &'a ToolOutputSettingsDto,
    pub(super) focus: &'a FocusScope,
    /// The source the conversation reads beside the chat; its tools are only
    /// offered then.
    pub(super) source: Option<&'a TurnSource>,
    pub(super) recorder: &'a TurnRecorder,
    /// Reading this conversation's own transcript is not a vault read, so it
    /// does not go through the space/focus scope path.
    pub(super) history: Arc<dyn ChatRecords>,
    pub(super) cancel: &'a CancellationToken,
    pub(super) clock: &'a TurnClock,
    pub(super) window_chars: usize,
    /// The schemas ride along with every round and take room like any message.
    pub(super) tool_schema_chars: usize,
    /// The turn's model: `find_image` shows it the candidates when it can see.
    pub(super) llm: &'a Arc<dyn lattice_core::application::ports::LLMPort>,
    /// The reader's question, the context a `find_image` pick is judged in.
    pub(super) question: &'a str,
    /// The conversation's scope for this turn.
    pub(super) names: &'a Arc<TurnNames>,
}

/// The turn's tool calls, and what they have learned so far.
pub(super) struct ToolCalls<'a> {
    scope: CallScope<'a>,
    /// Pages remembered for the whole turn, starting from what retrieval already
    /// opened.
    pub(super) fetch_memory: FetchMemory,
    pub(super) queries: Vec<String>,
    pub(super) fetched: Vec<String>,
    /// One memo for the whole turn, so a repeated read of an exhausted range answers
    /// with a reference. Locked only so a round's calls can share `self`; history
    /// calls never run together.
    history_memo: tokio::sync::Mutex<HistoryToolMemo>,
    /// What this turn's results showed, under the names a later call passes back.
    handles: ToolHandles,
    document_evidence: DocumentEvidence,
    document_progress: DocumentProgress,
    /// The result each page read in the loop went out in, by page.
    pages_in_results: Vec<(String, String)>,
    /// Pages whose results were condensed into notes.
    condensed_pages: HashSet<String>,
    /// Where each result's labelled sources' own text stands, for the notes.
    labels: Labels,
    /// Read deduplication cache for Explorer and Git Review tools.
    read_dedup: ReadDedupCache,
    /// Compact cross-turn working-state summary persisted for `"continue"`.
    work_summary: TurnWorkSummary,
}

/// A call, decided before anything runs.
enum Planned<'a> {
    /// Answered without running: malformed, unavailable, a page that already
    /// failed, one already read, or a read-dedup cache hit.
    Answered {
        id: String,
        tool: String,
        arguments: serde_json::Value,
        output: String,
        outcome: ToolOutcome,
    },
    Run(Pending<'a>),
}

struct Pending<'a> {
    id: String,
    /// As the model wrote it, for the logs.
    name: String,
    tool: String,
    arguments: serde_json::Value,
    /// The characters its result may take.
    allowance: usize,
    step: StepGuard<'a>,
}

impl Planned<'_> {
    /// Actual characters consumed by an immediately answered call; pending
    /// parallel runs share the remaining window room fairly rather than
    /// pessimistically starving later calls in the same batch.
    fn immediate_chars(&self) -> usize {
        match self {
            Self::Answered { output, .. } => output.chars().count(),
            Self::Run(_) => 0,
        }
    }
}

/// How a tool call raced against Stop and the turn's deadline ended.
pub(super) enum ToolRun<T> {
    Finished(T),
    Cancelled,
    TimedOut,
}

/// Run one tool call, giving up when the turn is stopped or out of time.
pub(super) async fn run_tool_bounded<T>(
    tool: impl std::future::Future<Output = T>,
    remaining: Duration,
    cancelled: impl std::future::Future<Output = ()>,
) -> ToolRun<T> {
    tokio::select! {
        finished = timeout(remaining, tool) => match finished {
            Ok(result) => ToolRun::Finished(result),
            Err(_) => ToolRun::TimedOut,
        },
        () = cancelled => ToolRun::Cancelled,
    }
}

/// Where the batch of calls that starts at `start` ends. A call that may not run
/// alongside others is a batch of its own; a second read of the same page waits
/// for the first, so memory answers it as it would one call at a time.
#[cfg(test)]
fn batch_end(calls: &[RequestedCall], start: usize, source: Option<&TurnSource>) -> usize {
    batch_end_with_handles(calls, start, source, None)
}

/// Batch boundary resolver that also permits independent `read_more`
/// continuations targeting read-only tools to execute concurrently.
fn batch_end_with_handles(
    calls: &[RequestedCall],
    start: usize,
    source: Option<&TurnSource>,
    handles: Option<&ToolHandles>,
) -> usize {
    let can_parallelize = |call: &RequestedCall| -> Option<(String, Option<String>)> {
        let canonical = canonical_tool_name(&call.name);
        if runs_alongside(canonical, source) {
            let page = page_read_target(canonical, &call.arguments).map(identity);
            return Some((canonical.to_owned(), page));
        }
        if canonical == READ_MORE {
            let called = handles?.read_call(READ_MORE, &call.arguments).ok()?;
            let underlying = canonical_tool_name(&called.tool);
            if runs_alongside(underlying, source) {
                let page = page_read_target(underlying, &called.arguments).map(identity);
                return Some((underlying.to_owned(), page));
            }
        }
        None
    };

    match calls.get(start) {
        Some(first) if can_parallelize(first).is_some() => {}
        _ => return start + 1,
    }
    let mut pages = HashSet::new();
    let mut read_more_handles = HashSet::new();
    let mut end = start;
    while let Some(call) = calls.get(end) {
        let Some((_, page)) = can_parallelize(call) else {
            break;
        };
        if let Some(url) = page {
            if !pages.insert(url) {
                break;
            }
        }
        if canonical_tool_name(&call.name) == READ_MORE {
            if let Some(handle) = call
                .arguments
                .get("handle")
                .and_then(serde_json::Value::as_str)
            {
                if !read_more_handles.insert(handle.trim().to_owned()) {
                    break;
                }
            }
        }
        end += 1;
    }
    end
}

impl<'a> ToolCalls<'a> {
    pub(super) fn new(
        scope: CallScope<'a>,
        pages_already_read: FetchMemory,
        queries: Vec<String>,
        fetched: Vec<String>,
        sources: &[SourceDto],
    ) -> Self {
        let handles = ToolHandles::in_turn(Arc::clone(scope.names), scope.tools.unwrap_or(&[]))
            .in_conversation(scope.conv_id)
            .in_request(scope.request_id);
        Self {
            scope,
            handles,
            fetch_memory: pages_already_read,
            queries,
            fetched,
            history_memo: tokio::sync::Mutex::new(HistoryToolMemo::default()),
            document_evidence: DocumentEvidence::default(),
            document_progress: DocumentProgress::new(sources),
            pages_in_results: Vec::new(),
            condensed_pages: HashSet::new(),
            labels: Labels::default(),
            read_dedup: ReadDedupCache::new(),
            work_summary: TurnWorkSummary::new(),
        }
    }

    /// Run one round's calls and append their results to `input`, in the
    /// order the model asked for them, returning observed outcomes for the
    /// orthogonal [`StagnationGuard`](super::stagnation::StagnationGuard).
    pub(super) async fn run_round(
        &mut self,
        calls: &[RequestedCall],
        input: &mut Vec<CompletionInput>,
        timings: &mut ToolLoopTimingMetrics,
        sources: &mut Vec<SourceDto>,
        retrieval_trace: &mut Option<RetrievalTraceDto>,
    ) -> Result<Vec<RoundCallObservation>> {
        // Wall time, not the sum of each call's: calls overlap, and a resumed
        // turn's deadline is worked out from this.
        let started = Instant::now();
        let mut observations = Vec::with_capacity(calls.len());
        let mut start = 0;
        while start < calls.len() {
            let end = batch_end_with_handles(calls, start, self.scope.source, Some(&self.handles));
            let planned = self.prepare(calls, start..end, input, timings)?;
            let outcomes = self.execute(&planned).await?;
            for (plan, outcome) in planned.into_iter().zip(outcomes) {
                let obs = self
                    .settle(plan, outcome, input, timings, sources, retrieval_trace)
                    .await?;
                observations.push(obs);
            }
            start = end;
        }
        timings.tool_execution_ms = timings
            .tool_execution_ms
            .saturating_add(elapsed_ms(started));
        Ok(observations)
    }

    /// Record why the turn stopped early on the cross-turn work summary.
    pub(super) fn set_stop_reason(&mut self, reason: &str) {
        self.work_summary.set_stop_reason(reason);
    }

    /// Take the accumulated cross-turn work summary if any tool work was recorded.
    pub(super) fn take_work_summary(&mut self) -> Option<TurnWorkSummary> {
        let summary = std::mem::take(&mut self.work_summary);
        (!summary.is_empty()).then_some(summary)
    }

    /// The window as this turn's latest count of its prompt puts it.
    pub(super) fn set_window_chars(&mut self, window_chars: usize) {
        self.scope.window_chars = window_chars;
    }

    /// The results with these ids were condensed into notes, so the pages
    /// they carried are no longer in the context: a repeat request for one is
    /// read again rather than told the text is above.
    pub(super) fn results_condensed(&mut self, result_ids: &HashSet<String>) {
        self.labels.forget(result_ids);
        self.read_dedup.invalidate_results(result_ids);
        let condensed = &mut self.condensed_pages;
        self.pages_in_results.retain(|(page, result_id)| {
            let gone = result_ids.contains(result_id);
            if gone {
                condensed.insert(page.clone());
            }
            !gone
        });
    }

    /// What the app wrote as a label in the results it has put in the transcript.
    pub(super) fn labels_mut(&mut self) -> &mut Labels {
        &mut self.labels
    }

    fn prepare(
        &mut self,
        calls: &[RequestedCall],
        batch: Range<usize>,
        input: &[CompletionInput],
        timings: &mut ToolLoopTimingMetrics,
    ) -> Result<Vec<Planned<'a>>> {
        let mut planned = Vec::with_capacity(batch.len());
        // Share remaining window room fairly across every call in the parallel
        // batch rather than subtracting worst-case allowances sequentially
        // (which starved calls 3-4 in a 4-way batch). Immediate `Answered`
        // outputs still account for their exact character size.
        let remaining_in_round = calls.len().saturating_sub(batch.start);
        let mut immediate_used = 0usize;
        for call in calls.iter().take(batch.end).skip(batch.start) {
            if self.scope.cancel.is_cancelled() {
                return Err(cancelled_error());
            }
            let plan =
                self.prepare_call(call, input, immediate_used, remaining_in_round, timings)?;
            immediate_used = immediate_used.saturating_add(plan.immediate_chars());
            planned.push(plan);
        }
        Ok(planned)
    }

    fn prepare_call(
        &mut self,
        call: &RequestedCall,
        input: &[CompletionInput],
        reserved: usize,
        calls_left: usize,
        timings: &mut ToolLoopTimingMetrics,
    ) -> Result<Planned<'a>> {
        timings.tool_call_count = timings.tool_call_count.saturating_add(1);
        // What is left of the window, shared fairly across the batch.
        let allowance = tool_result_allowance(
            self.scope.window_chars,
            chars_in_flight(input) + self.scope.tool_schema_chars + reserved,
            calls_left,
        );
        let answered = |tool_name: &str,
                        arguments: serde_json::Value,
                        output: String,
                        outcome: ToolOutcome| {
            Ok(Planned::Answered {
                id: call.id.clone(),
                tool: tool_name.to_owned(),
                arguments,
                output,
                outcome,
            })
        };
        // A call the model wrote but that cannot be run is answered with why,
        // and the model tries again.
        if let Some(problem) =
            lattice_core::application::ports::llm_port::invalid_tool_call_problem(&call.arguments)
        {
            warn!(
                requested_function = call.name.as_str(),
                %problem,
                "Model wrote a tool call that cannot be run"
            );
            timings.tool_failure_count = timings.tool_failure_count.saturating_add(1);
            self.scope.recorder.note(
                TurnStepKind::Retry,
                "The model's tool call was malformed",
                None,
                Some(call.name.clone()),
            );
            return answered(
                &call.name,
                call.arguments.clone(),
                problem,
                ToolOutcome::Failed,
            );
        }
        let tool = canonical_tool_name(call.name.as_str());
        if !is_tool_allowed(tool, self.scope.tools) {
            warn!(
                requested_function = call.name.as_str(),
                resolved_function = tool,
                available_tools = available_tool_names(self.scope.tools).join(", "),
                "Skipping unavailable tool requested by LLM"
            );
            return answered(
                tool,
                call.arguments.clone(),
                format!(
                    "There is no tool named \"{}\" in this turn. The tools you can call are: {}.",
                    call.name,
                    available_tool_names(self.scope.tools).join(", ")
                ),
                ToolOutcome::Failed,
            );
        }
        // The names the model wrote become the app's own arguments here, and
        // nothing the app owns is taken from the model.
        let called = match self.handles.read_call(tool, &call.arguments) {
            Ok(called) => called,
            Err(problem) => {
                timings.tool_failure_count = timings.tool_failure_count.saturating_add(1);
                return answered(tool, call.arguments.clone(), problem.0, ToolOutcome::Failed);
            }
        };
        let tool = called.tool.as_str();
        if !is_tool_allowed(tool, self.scope.tools) {
            return answered(
                tool,
                called.arguments.clone(),
                format!(
                    "That result's tool, {tool}, is not available in this turn. The tools you can call are: {}.",
                    available_tool_names(self.scope.tools).join(", ")
                ),
                ToolOutcome::Failed,
            );
        }
        let call_arguments = &called.arguments;
        if let Some(hit) =
            read_dedup_key(tool, call_arguments).and_then(|key| self.read_dedup.check(&key))
        {
            info!(
                requested_function = call.name.as_str(),
                resolved_function = tool,
                "Answered a duplicate Explorer/Review read from this turn's read dedup cache"
            );
            timings.tool_success_count = timings.tool_success_count.saturating_add(1);
            return answered(
                tool,
                call_arguments.clone(),
                hit.notice,
                ToolOutcome::Progress,
            );
        }
        let mut reread_from = None;
        if let Some(url) = page_read_target(tool, call_arguments) {
            // A URL this turn already failed on is answered from memory rather than
            // requested again.
            if let Some(reason) = self.fetch_memory.previous_failure(url) {
                warn!(
                    requested_function = call.name.as_str(),
                    resolved_function = tool,
                    url,
                    reason,
                    "Skipping a URL that already failed this turn"
                );
                let notice = format!(
                    "Not retried: {url} already failed this turn ({reason}). Use a different source.",
                );
                timings.tool_failure_count = timings.tool_failure_count.saturating_add(1);
                return answered(tool, call_arguments.clone(), notice, ToolOutcome::Failed);
            }
            // A page whose result was condensed into notes is not "above"
            // any more: it is read again, from the conversation's archive.
            let condensed = self.condensed_pages.remove(&identity(url));
            // A page this turn already read is answered from memory: no
            // request, no politeness delay, and nothing re-sent that the
            // model has. A page whose text memory no longer holds is read
            // again from the archive, from where the model's copy stops.
            let recall = (!condensed)
                .then(|| {
                    self.fetch_memory.recall(
                        url,
                        fetch_memory::fetch_offset(call_arguments),
                        fetched_page_text_room(allowance),
                    )
                })
                .flatten();
            match recall {
                Some(Recall::Reread { offset }) => reread_from = Some(offset),
                Some(recall) => {
                    info!(
                        requested_function = call.name.as_str(),
                        resolved_function = tool,
                        url,
                        already_whole = matches!(recall, Recall::AlreadyWhole { .. }),
                        "Answered a repeat page request from this turn's memory"
                    );
                    timings.tool_success_count = timings.tool_success_count.saturating_add(1);
                    let view = CallView::new(tool, call_arguments, &self.handles);
                    return answered(
                        tool,
                        call_arguments.clone(),
                        recalled_page_notice(url, &recall, &view)?,
                        ToolOutcome::Progress,
                    );
                }
                None => {}
            }
        }
        // A picture's subject is not something the answer searched for
        // evidence on, so it stays out of the turn's queries.
        if let Some(query) = call_arguments
            .get("query")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|query| !query.is_empty() && tool != FIND_IMAGE)
        {
            self.queries.push(query.to_string());
        }
        let step = self.scope.recorder.begin_guarded_with_links(
            tool_step_kind(tool),
            self.scope
                .source
                .filter(|source| source.owns_tool(tool))
                .map_or_else(
                    || tool_activity_label(tool, call_arguments),
                    |source| source.activity_label(tool, call_arguments),
                ),
            web_steps::tool_detail(tool, call_arguments)
                .or_else(|| Some(tool_argument_summary(call_arguments))),
            web_steps::links_for_call(tool, call_arguments),
        );
        info!(
            requested_function = call.name.as_str(),
            resolved_function = tool,
            "Executing tool call from LLM"
        );
        let mut arguments = if tool == "get_document" {
            document_part_sized_to(call_arguments, allowance)
        } else {
            call_arguments.clone()
        };
        if let (Some(offset), Some(object)) = (reread_from, arguments.as_object_mut()) {
            object.insert("offset".into(), serde_json::json!(offset));
        }
        Ok(Planned::Run(Pending {
            id: call.id.clone(),
            name: call.name.clone(),
            tool: tool.to_string(),
            arguments,
            allowance,
            step,
        }))
    }

    /// Run a batch's calls, at most [`MAX_CONCURRENT_CALLS`] at once, with
    /// the outcomes in call order.
    async fn execute(
        &self,
        planned: &[Planned<'a>],
    ) -> Result<Vec<Option<ToolRun<Result<FunctionResult>>>>> {
        if !planned.iter().any(|plan| matches!(plan, Planned::Run(_))) {
            return Ok(planned.iter().map(|_| None).collect());
        }
        // A fetch can sit in a site's queue, then its HTTP timeout, then the
        // browser fallback. Stop and the turn's deadline must not wait for
        // all three.
        let remaining = self.scope.clock.remaining()?;
        // Boxed one by one rather than mapped by a closure: a closure over
        // the borrowed plans makes the future's `Send` depend on a
        // higher-ranked lifetime the compiler cannot prove.
        let mut runs = Vec::with_capacity(planned.len());
        for plan in planned {
            runs.push(self.run_planned(plan, remaining).boxed());
        }
        // `buffered`, not `buffer_unordered`: outcomes come back in the order
        // the calls were made.
        Ok(futures::stream::iter(runs)
            .buffered(MAX_CONCURRENT_CALLS)
            .collect()
            .await)
    }

    async fn run_planned(
        &self,
        plan: &Planned<'_>,
        remaining: Duration,
    ) -> Option<ToolRun<Result<FunctionResult>>> {
        let Planned::Run(pending) = plan else {
            return None;
        };
        Some(
            run_tool_bounded(
                self.execute_one(pending),
                remaining,
                self.scope.cancel.cancelled(),
            )
            .await,
        )
    }

    async fn execute_one(&self, pending: &Pending<'_>) -> Result<FunctionResult> {
        let scope = &self.scope;
        let tool = pending.tool.as_str();
        let call = FunctionCall::new(pending.id.clone(), tool, pending.arguments.clone());
        if let Some(source) = scope.source.filter(|source| source.owns_tool(tool)) {
            // Cut to the same allowance as every other result, at a line
            // boundary, with a note saying where to read on.
            return source.execute_tool(call, pending.allowance).await;
        }
        if history_tools::is_history_tool(tool) {
            let budget = history_tools::HistoryToolBudget {
                // A char allowance used as a byte ceiling is conservative in
                // the safe direction.
                max_response_bytes: pending.allowance,
                // The turn's history reads together come to at most one
                // window, however many rounds ask.
                turn_response_bytes: if scope.window_chars == 0 {
                    history_tools::HistoryToolBudget::default().turn_response_bytes
                } else {
                    scope.window_chars
                },
                deadline: Some(scope.clock.deadline()),
            };
            // The conversation id comes from the turn, and the scope has no
            // setter, so no tool argument can point it at another thread.
            let history_scope = history_tools::HistoryToolScope::new(scope.conv_id, budget);
            let mut memo = self.history_memo.lock().await;
            return history_tools::execute(scope.history.as_ref(), &history_scope, &mut memo, call)
                .await;
        }
        if tool == FIND_IMAGE {
            return images::execute(scope, call).await;
        }
        if tool == "fetch_url_content" {
            // A page this conversation already read is served from its
            // permanent archive — the citation's snapshot, not another
            // network request.
            if let Some(url) = fetch_memory::fetch_target(&pending.arguments) {
                if let Some(page) =
                    source_snapshots::archived_page(scope.container, scope.conv_id, url).await
                {
                    return Ok(FunctionResult::success(
                        serde_json::to_value(page).unwrap_or_default(),
                    ));
                }
            }
        }
        scoped_document_tools::execute(scope.container, scope.conv_id, scope.focus, call).await
    }

    /// What a turn source's tool read, decoded once for the sources it adds
    /// and the text the model reads. `None` for a call no turn source owns and
    /// for one that did not succeed; data that is not a source result is an
    /// error.
    fn source_read(&self, tool: &str, result: &FunctionResult) -> Result<Option<SourceResult>> {
        match result.data.as_ref() {
            Some(data)
                if result.success
                    && self
                        .scope
                        .source
                        .is_some_and(|source| source.owns_tool(tool)) =>
            {
                SourceResult::from_data(data).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Record one call's outcome and append its result.
    async fn settle(
        &mut self,
        plan: Planned<'a>,
        outcome: Option<ToolRun<Result<FunctionResult>>>,
        input: &mut Vec<CompletionInput>,
        timings: &mut ToolLoopTimingMetrics,
        sources: &mut Vec<SourceDto>,
        retrieval_trace: &mut Option<RetrievalTraceDto>,
    ) -> Result<RoundCallObservation> {
        let pending = match plan {
            Planned::Answered {
                id,
                tool,
                arguments,
                output,
                outcome,
            } => {
                if outcome == ToolOutcome::Failed {
                    self.work_summary
                        .record_call(&tool, &arguments, outcome, Some(&output));
                }
                input.push(CompletionInput::ToolResult {
                    id: id.clone(),
                    output,
                });
                let is_search = is_search_like_tool(&tool);
                return Ok(RoundCallObservation {
                    id,
                    tool,
                    arguments,
                    outcome,
                    is_search,
                });
            }
            Planned::Run(pending) => pending,
        };
        let executed = match outcome {
            Some(ToolRun::Finished(result)) => result,
            Some(ToolRun::Cancelled) => {
                pending.step.failed(Some("Stopped".into()));
                return Err(cancelled_error());
            }
            Some(ToolRun::TimedOut) | None => {
                pending.step.failed(Some("Out of time".into()));
                return Err(self.scope.clock.exhausted());
            }
        };
        let Pending {
            id,
            name,
            tool,
            arguments,
            allowance,
            step,
        } = pending;
        let tool_name = tool;
        let tool = tool_name.as_str();
        let result = match executed {
            Ok(result) => result,
            Err(error) => {
                let error_text = error.to_string();
                step.failed(Some(error_text.clone()));
                timings.tool_failure_count = timings.tool_failure_count.saturating_add(1);
                warn!(
                    requested_function = name.as_str(),
                    resolved_function = tool,
                    error = %error,
                    "Tool call failed"
                );
                self.work_summary.record_call(
                    tool,
                    &arguments,
                    ToolOutcome::Failed,
                    Some(&error_text),
                );
                input.push(CompletionInput::ToolResult {
                    id: id.clone(),
                    output: format!("Tool failed: {error}"),
                });
                if let Some(url) = page_read_target(tool, &arguments) {
                    self.fetch_memory.record_failure(url, &error_text);
                }
                let is_search = is_search_like_tool(tool);
                return Ok(RoundCallObservation {
                    id,
                    tool: tool_name,
                    arguments,
                    outcome: ToolOutcome::Failed,
                    is_search,
                });
            }
        };
        // What a turn source's tool read is decoded before its step is
        // finished, so data that is not a source result ends the step as
        // failed as it fails the turn.
        let read = match self.source_read(tool, &result) {
            Ok(read) => read,
            Err(error) => {
                step.failed(Some(error.to_string()));
                return Err(error);
            }
        };
        if result.success {
            web_steps::finish_tool_step(
                step,
                self.scope.recorder,
                tool,
                &arguments,
                result.data.as_ref(),
            );
            timings.tool_success_count = timings.tool_success_count.saturating_add(1);
        } else {
            step.failed(result.error_message.clone());
            timings.tool_failure_count = timings.tool_failure_count.saturating_add(1);
        }
        let settings = self.scope.tool_output_settings;
        let highlights = self.scope.highlight_terms;
        let tool_sources = match &read {
            Some(read) => passage_sources(read),
            None => collect_tool_sources(tool, &result, highlights, settings),
        };
        let mut tool_chunk_ids = HashSet::new();
        if !tool_sources.is_empty() {
            let offered = tool_sources.len();
            let before = sources.len();
            tool_chunk_ids = merge_tool_sources(sources, tool_sources);
            *sources = deduplicate_sources(std::mem::take(sources));
            name_sources(self.scope.names, sources)?;
            info!(
                requested_function = name.as_str(),
                resolved_function = tool,
                offered_sources = offered,
                added_sources = sources.len().saturating_sub(before),
                merged_sources = sources.len(),
                "Tool call added verifiable sources"
            );
        }
        if self.document_progress.record(tool, &result) {
            let trace = retrieval_trace.get_or_insert_with(|| RetrievalTraceDto {
                scope: "vault".to_string(),
                ..Default::default()
            });
            self.document_progress.update_trace(trace);
            if let Err(error) = (self.scope.sink)(ChatStreamEventDto {
                status: Some("retrieval".to_owned()),
                retrieval: Some(trace.clone()),
                ..ChatStreamEventDto::new(self.scope.conv_id, self.scope.request_id)
            }) {
                warn!(%error, "Failed to update retrieval trace after tool search");
            }
        }
        let page_offset = fetch_memory::fetch_offset(&arguments).unwrap_or(0);
        // The citation numbers this result's sources take come out of the
        // same allowance as the result, so the two together fit it.
        // A picture's source page is numbered for its caption, which the app
        // cites; the model is told not to cite the picture line, so the
        // number is not offered to it. A library search shows each result
        // under its number already, and so does a turn source's.
        let citable: Vec<(u32, &SourceDto)> = sources
            .iter()
            .filter(|_| tool != FIND_IMAGE && tool != "semantic_search" && read.is_none())
            .filter(|source| tool_chunk_ids.contains(&source.chunk_id))
            .filter_map(|source| source.citation_id.map(|number| (number, source)))
            .collect();
        let citations = citation_ids_by_chunk(sources);
        let call_view = CallView::new(tool, &arguments, &self.handles);
        let rendered =
            render_with_citations(&citable, allowance, &self.handles, |room| match &read {
                Some(read) => render_source_result(read, room, &citations, &call_view),
                None => format_tool_result(
                    tool,
                    &result,
                    settings,
                    room,
                    page_offset,
                    &citations,
                    &call_view,
                ),
            })?;
        let rendered = self
            .document_evidence
            .render(tool, &result, rendered, |excerpt| {
                input.iter().any(|item| {
                    matches!(item, CompletionInput::ToolResult { output, .. } if output == excerpt)
                })
            });
        let observed_outcome = if !result.success {
            ToolOutcome::Failed
        } else if is_empty_search_output(tool, &rendered.text) {
            ToolOutcome::Empty
        } else {
            ToolOutcome::Progress
        };
        if result.success {
            if let Some(key) = read_dedup_key(tool, &arguments) {
                let covered_end_line = read.as_ref().and_then(|src| {
                    src.read_on
                        .as_ref()
                        .and_then(|resume| resume.arguments.get("start_line"))
                        .and_then(serde_json::Value::as_u64)
                        .and_then(|next| u32::try_from(next).ok())
                        .map(|next| next.saturating_sub(1))
                });
                self.read_dedup.record(&id, key, covered_end_line);
            }
        }
        self.work_summary.record_call(
            tool,
            &arguments,
            observed_outcome,
            result.error_message.as_deref(),
        );
        self.labels.keep(&id, rendered.passages, rendered.legend);
        input.push(CompletionInput::ToolResult {
            id: id.clone(),
            output: rendered.text,
        });
        if let Err(error) = record_tool_document_references(
            self.scope.conv_service,
            self.scope.conv_id,
            tool,
            &result,
        )
        .await
        {
            warn!(
                error = %error,
                requested_function = name.as_str(),
                resolved_function = tool,
                "Failed to persist tool document references"
            );
        }
        let url = page_read_target(tool, &arguments);
        if let Some(url) = url.filter(|_| result.success) {
            let page = result
                .data
                .clone()
                .and_then(|data| serde_json::from_value::<FetchUrlContentOutput>(data).ok());
            if let Some(page) = page {
                let text = page.content.trim();
                // The part this result showed; a later request without an
                // offset carries on from the first part not yet shown.
                let total = text.chars().count();
                let delivery = Delivery::Part {
                    start: page_offset.min(total),
                    end: page_offset
                        .saturating_add(fetched_page_text_room(allowance))
                        .min(total),
                };
                self.fetch_memory.record_page(url, text, delivery);
                self.fetched.push(url.to_string());
                self.pages_in_results.push((identity(url), id.clone()));
                // A live read becomes the conversation's permanent archive; an
                // archived one already is.
                source_snapshots::archive_page_for_url(
                    self.scope.container,
                    self.scope.conv_id,
                    url,
                    &page,
                )
                .await;
            }
        }
        if !result.success {
            if let Some(url) = url {
                self.fetch_memory.record_failure(
                    url,
                    result
                        .error_message
                        .as_deref()
                        .unwrap_or("the fetch did not succeed"),
                );
            }
        }
        info!(
            requested_function = name.as_str(),
            resolved_function = tool,
            success = result.success,
            "Tool call executed"
        );
        let is_search = is_search_like_tool(tool);
        Ok(RoundCallObservation {
            id,
            tool: tool_name,
            arguments,
            outcome: observed_outcome,
            is_search,
        })
    }
}

/// Default line span covered by `blame_lines` when `end_line` is omitted or 0
/// (matches `git_review::tools::blame::BLAME_LINES_DEFAULT`).
const BLAME_LINES_DEFAULT_SPAN: u32 = 200;

/// Build a domain-pure [`ReadDedupKey`] for Explorer and Git Review read tools.
/// Non-dedup tools and malformed/inverted ranges return `None` so they bypass
/// deduplication and reach the tool's own validation/execution path.
fn read_dedup_key(tool: &str, arguments: &serde_json::Value) -> Option<ReadDedupKey> {
    let obj = arguments.as_object()?;
    match tool {
        "read_file" | "read_version" | "blame_lines" => {
            let path = normalize_relative_path(obj.get("path")?.as_str()?);
            if path.is_empty() {
                return None;
            }
            let start_line = obj
                .get("start_line")
                .and_then(parse_u32_arg)
                .filter(|v| *v >= 1)
                .unwrap_or(1);
            let raw_end = obj.get("end_line").and_then(parse_u32_arg).unwrap_or(0);
            let end_line = if raw_end == 0 {
                if tool == "blame_lines" {
                    start_line.saturating_add(BLAME_LINES_DEFAULT_SPAN - 1)
                } else {
                    u32::MAX
                }
            } else if raw_end < start_line {
                return None;
            } else {
                raw_end
            };
            let scope = match tool {
                "read_version" => {
                    let side = obj
                        .get("side")
                        .and_then(serde_json::Value::as_str)
                        .map(|s| s.trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    let commit = obj
                        .get("commit")
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    format!("side={side}|commit={commit}")
                }
                "blame_lines" => {
                    let side = obj
                        .get("side")
                        .and_then(serde_json::Value::as_str)
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "head".to_owned());
                    format!("side={side}")
                }
                _ => String::new(),
            };
            Some(ReadDedupKey::Range {
                tool: tool.to_owned(),
                resource: path,
                scope,
                start_line,
                end_line,
            })
        }
        "search_files" | "list_directory" | "find_files" | "search_folder" | "review_diff" => {
            let label = obj
                .get("path")
                .and_then(serde_json::Value::as_str)
                .map(normalize_relative_path)
                .filter(|p| !p.is_empty());
            Some(ReadDedupKey::Exact {
                tool: tool.to_owned(),
                label,
                canonical_args: canonical_json_args(obj),
            })
        }
        _ => None,
    }
}

/// A `get_document` call whose part is sized to this call's allowance, so the
/// part is shown whole. Parts are addressed by character offset, so parts of
/// different sizes neither overlap nor skip text.
fn document_part_sized_to(arguments: &serde_json::Value, allowance: usize) -> serde_json::Value {
    let mut arguments = arguments.clone();
    let room = document_page_room(allowance).max(1);
    let asked = arguments
        .get("max_content_length")
        .and_then(serde_json::Value::as_u64)
        .and_then(|asked| usize::try_from(asked).ok())
        .filter(|asked| *asked > 0)
        .unwrap_or(usize::MAX);
    if let Some(object) = arguments.as_object_mut() {
        object.insert(
            "max_content_length".into(),
            serde_json::json!(asked.min(room)),
        );
    }
    arguments
}

#[cfg(test)]
mod tests;
