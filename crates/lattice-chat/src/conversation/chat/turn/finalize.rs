//! Stage 7: save the answer, return it, and start the work that runs after.
use super::generate::GeneratedAnswer;
use super::prepare::PreparedTurn;
use super::*;
use crate::conversation::chat::reply_text::{self, ReplyText};
use crate::conversation::chat::source_snapshots::CitationCapture;

pub(super) async fn finalize_turn(
    container: &dyn ChatRuntime,
    turn: &PreparedTurn,
    flags: SearchFlags,
    generated: GeneratedAnswer,
    router: Option<TurnRouterDto>,
    user_message_id: &str,
    message_tokens: usize,
    emit: &ChatEventSink,
    flow_start: Instant,
    mut metrics: ConversationFlowTimingMetrics,
) -> Result<ChatResponse> {
    let GeneratedAnswer {
        response,
        sources,
        retrieval_trace,
        mut tokens,
        memory_usage,
        summary_refold,
        work_summary,
    } = generated;
    if let Err(error) = turn.names.save().await {
        tracing::error!(
            conversation_id = turn.conv_id.as_str(),
            error = %error,
            "chat_with_conversation: failed to save turn names before commit"
        );
        let reason = human_readable_error(&error);
        mark_user_message_failed_with_reason(&turn.conv_service, user_message_id, Some(&reason))
            .await;
        crate::conversation::chat::persistence::release_turn_images(container, &turn.turn_id).await;
        metrics.total_ms = elapsed_ms(flow_start);
        log_flow_timing(&turn.conv_id, &metrics, true);
        return Err(error);
    }
    tracing::info!(
        conversation_id = turn.conv_id.as_str(),
        response_length = response.len(),
        "chat_with_conversation: LLM generation successful"
    );

    // Some providers can terminate a stream without yielding content.
    // Persist a friendly fallback message instead of failing the whole turn.
    let assistant_response = if response.trim().is_empty() {
        warn!(
            conversation_id = turn.conv_id.as_str(),
            "LLM returned empty response; using fallback message"
        );
        "I couldn't generate a response for that turn. Please try rephrasing your question."
            .to_string()
    } else {
        response
    };
    let reply = ReplyText::read(
        &turn.names,
        reply_text::markers(turn.source.as_ref()),
        &assistant_response,
    );
    let verification_start = Instant::now();
    // A closed-book turn cites nothing, so there is nothing to ground it
    // against — judging it only reports every sentence unsupported.
    let verification_enabled = turn.settings.llm.verification.enabled && !flags.closed_book;
    let (verifies_cited_only, _) = verification_policy_for(turn, flags);
    let needs_background_check =
        needs_background_verification(verification_enabled, verifies_cited_only, &reply, &sources);
    // Begun here and left running only when claims actually need checking: the
    // check itself happens after the answer is persisted and returned (see
    // `BackgroundVerification`), which finishes this step when it lands.
    if needs_background_check {
        turn.recorder
            .begin(TurnStepKind::Verify, "Checking the answer", None);
    }
    let grounding_mode = grounding_mode_for(turn, flags);
    let verification_metadata = Some(initial_verification_metadata(
        verification_enabled,
        needs_background_check,
        verifies_cited_only,
        grounding_mode,
    ));
    metrics.verification_ms = elapsed_ms(verification_start);

    // Built here rather than after persistence so `totalMs` is time to the
    // answer the reader is about to see, and so the step list is exactly what
    // was streamed.
    if tokens.completion.is_none() {
        tokens.completion = Some(turn.llm.count_tokens(&reply.text) as u64);
    }
    let turn_record = TurnRecordDto {
        model: Some(turn.model.clone()),
        steps: turn.recorder.steps(),
        timing: TurnTimingDto {
            total_ms: elapsed_ms(flow_start),
            router_ms: metrics.router_ms,
            retrieval_ms: metrics.retrieval_pipeline_ms,
            generation_ms: metrics.generation_ms,
            verification_ms: metrics.verification_ms,
            tool_ms: generation_subtimings_or_default(&metrics).tool_execution_ms,
        },
        tokens,
        router,
    };

    let background_verification =
        needs_background_check.then(|| (reply.clone(), sources.clone(), turn_record.clone()));

    let finalize_start = Instant::now();
    // Finalization marks the question failed itself when the commit does not
    // land, and reports success once it has: a failure after the answer is
    // saved is not a failed turn.
    let saved = match finalize_successful_turn(
        container,
        turn.chat_turn(),
        user_message_id,
        message_tokens,
        turn.history_len,
        FinishedAnswer {
            reply,
            sources,
            verification: verification_metadata,
            memory_usage,
            retrieval_trace,
            turn_record: Some(turn_record),
            summary_refold,
            work_summary,
        },
    )
    .await
    {
        Ok(saved) => saved,
        Err(error) => {
            metrics.total_ms = elapsed_ms(flow_start);
            log_flow_timing(&turn.conv_id, &metrics, true);
            return Err(error);
        }
    };
    metrics.finalize_persistence_ms = elapsed_ms(finalize_start);

    let verification = background_verification.map(|(reply, sources, record)| {
        background_verification_for(
            container,
            turn,
            flags,
            grounding_mode,
            saved.message_id.clone(),
            reply,
            sources,
            record,
            verification_start,
            emit,
        )
    });
    let mut chat_response = saved.response;
    if saved.uncaptured.is_empty() {
        if let Some(verification) = verification {
            verification.spawn().await;
        }
    } else {
        // The check reads the archived pages, so it waits for the capture.
        CitationCapture {
            runtime: container.share(),
            conversation_service: Arc::clone(&turn.conv_service),
            conversation_id: turn.conv_id.clone(),
            request_id: turn.turn_id.clone(),
            message_id: saved.message_id,
            sources: chat_response.sources.clone(),
            pages: saved.uncaptured,
            emit: background_emit(emit, "Failed to emit the captured cited pages"),
            background: container.background(),
            then: verification,
        }
        .spawn()
        .await;
    }
    metrics.total_ms = elapsed_ms(flow_start);
    log_flow_timing(&turn.conv_id, &metrics, false);

    chat_response.timing_metrics = Some(metrics);
    Ok(chat_response)
}

/// Persists a partial streamed reply when the user presses Stop so neither the
/// prompt nor already-streamed tokens are lost or marked failed.
#[allow(clippy::too_many_arguments)]
pub(super) async fn finalize_cancelled_turn(
    container: &dyn ChatRuntime,
    turn: &PreparedTurn,
    generated: GeneratedAnswer,
    router: Option<TurnRouterDto>,
    user_message_id: &str,
    flow_start: Instant,
    metrics: &ConversationFlowTimingMetrics,
) -> Result<()> {
    let GeneratedAnswer {
        response,
        sources,
        retrieval_trace,
        mut tokens,
        memory_usage,
        ..
    } = generated;
    if let Err(error) = turn.names.save().await {
        tracing::warn!(%error, "Failed to save turn names for cancelled partial reply");
    }
    let reply = ReplyText::read(
        &turn.names,
        reply_text::markers(turn.source.as_ref()),
        &response,
    );
    if tokens.completion.is_none() {
        tokens.completion = Some(turn.llm.count_tokens(&reply.text) as u64);
    }
    let turn_record = TurnRecordDto {
        model: Some(turn.model.clone()),
        steps: turn.recorder.steps(),
        timing: TurnTimingDto {
            total_ms: elapsed_ms(flow_start),
            router_ms: metrics.router_ms,
            retrieval_ms: metrics.retrieval_pipeline_ms,
            generation_ms: metrics.generation_ms,
            verification_ms: 0,
            tool_ms: generation_subtimings_or_default(metrics).tool_execution_ms,
        },
        tokens,
        router,
    };
    crate::conversation::chat::persistence::finalize_cancelled_partial_turn(
        container,
        turn.chat_turn(),
        user_message_id,
        reply,
        sources,
        memory_usage,
        retrieval_trace,
        Some(turn_record),
    )
    .await
}

pub(super) fn grounding_mode_for(turn: &PreparedTurn, flags: SearchFlags) -> Option<&'static str> {
    turn.source.is_none().then_some(if flags.strict_sources {
        "strict"
    } else {
        "hybrid"
    })
}

pub(super) fn verification_policy_for(turn: &PreparedTurn, flags: SearchFlags) -> (bool, bool) {
    match turn.source.as_ref().map(|source| source.policy()) {
        None => (!flags.strict_sources, false),
        Some(policy) if policy.verifies_cited_only => (true, false),
        Some(policy) if policy.drops_session_talk => (!flags.strict_sources, flags.strict_sources),
        Some(_) => (false, false),
    }
}

pub(super) fn needs_background_verification(
    verification_enabled: bool,
    verifies_cited_only: bool,
    reply: &ReplyText,
    sources: &[SourceDto],
) -> bool {
    verification_enabled
        && !sources.is_empty()
        && (!verifies_cited_only || !reply.cited().is_empty())
}

pub(super) fn initial_verification_metadata(
    verification_enabled: bool,
    needs_background_check: bool,
    verifies_cited_only: bool,
    grounding_mode: Option<&'static str>,
) -> serde_json::Value {
    if !verification_enabled {
        return serde_json::json!({ "enabled": false });
    }
    let mut metadata = if needs_background_check {
        pending_metadata()
    } else {
        crate::conversation::chat::verification::GroundingReport::default().metadata_json()
    };
    if let Some(obj) = metadata.as_object_mut() {
        if verifies_cited_only {
            obj.insert("citedOnly".to_string(), serde_json::json!(true));
        }
        if let Some(mode) = grounding_mode {
            obj.insert("groundingMode".to_string(), serde_json::json!(mode));
        }
    }
    metadata
}

/// The grounding check, after the answer is saved and returned: it reports
/// through its own event and finishes the turn's verify step when it lands.
#[allow(clippy::too_many_arguments)]
pub(super) fn background_verification_for(
    container: &dyn ChatRuntime,
    turn: &PreparedTurn,
    flags: SearchFlags,
    grounding_mode: Option<&'static str>,
    message_id: String,
    reply: ReplyText,
    sources: Vec<SourceDto>,
    record: TurnRecordDto,
    started: Instant,
    emit: &ChatEventSink,
) -> BackgroundVerification {
    let (verifies_cited_only, drops_session_talk) = verification_policy_for(turn, flags);
    BackgroundVerification {
        conversation_repository: container.chat_records(),
        conversation_service: Arc::clone(&turn.conv_service),
        load_utility_llm: container.utility_llm_loader(),
        conversation_id: turn.conv_id.clone(),
        request_id: turn.turn_id.clone(),
        message_id,
        reply,
        sources,
        verifies_cited_only,
        grounding_mode,
        drops_session_talk,
        tuning: turn.settings.llm.verification.clone(),
        chat_llm: Arc::clone(&turn.llm),
        turn: Some(record),
        started,
        emit: background_emit(emit, "Failed to emit a finished grounding check"),
        background: container.background(),
    }
}

/// The turn's event sink for work that reports after the turn returned, which
/// has no caller left to hand a failed emit to.
fn background_emit(
    emit: &ChatEventSink,
    failure: &'static str,
) -> Arc<dyn Fn(ChatStreamEventDto) + Send + Sync> {
    let emit = Arc::clone(emit);
    Arc::new(move |payload| {
        if let Err(error) = emit(payload) {
            warn!(%error, "{failure}");
        }
    })
}

macro_rules! flow_timing_event {
    ($level:expr, $conversation_id:expr, $metrics:expr, $message:literal) => {{
        let metrics = $metrics;
        let retrieval_sub = retrieval_subtimings_or_default(metrics);
        let generation_sub = generation_subtimings_or_default(metrics);
        tracing::event!(
            $level,
            conversation_id = $conversation_id,
            validate_request_ms = metrics.validate_request_ms,
            load_llm_ms = metrics.load_llm_ms,
            conversation_init_ms = metrics.conversation_init_ms,
            settings_load_ms = metrics.settings_load_ms,
            context_build_ms = metrics.context_build_ms,
            router_ms = metrics.router_ms,
            retrieval_pipeline_ms = metrics.retrieval_pipeline_ms,
            retrieval_sub_total_ms = retrieval_sub.total_ms,
            retrieval_sub_kb_total_ms = retrieval_sub.kb_total_ms,
            retrieval_sub_kb_scope_load_ms = retrieval_sub.kb_scope_load_ms,
            retrieval_sub_kb_hyde_interpretation_ms = retrieval_sub.kb_hyde_interpretation_ms,
            retrieval_sub_kb_search_plan_ms = retrieval_sub.kb_search_plan_ms,
            retrieval_sub_kb_shortlist_planning_ms = retrieval_sub.kb_shortlist_planning_ms,
            retrieval_sub_kb_query_execution_ms = retrieval_sub.kb_query_execution_ms,
            retrieval_sub_kb_merge_shortlist_gate_ms = retrieval_sub.kb_merge_shortlist_gate_ms,
            retrieval_sub_kb_post_filters_ms = retrieval_sub.kb_post_filters_ms,
            retrieval_sub_kb_rerank_ms = retrieval_sub.kb_rerank_ms,
            retrieval_sub_kb_build_sources_ms = retrieval_sub.kb_build_sources_ms,
            retrieval_sub_kb_persist_references_ms = retrieval_sub.kb_persist_references_ms,
            retrieval_sub_external_hyde_interpretation_ms =
                retrieval_sub.external_hyde_interpretation_ms,
            retrieval_sub_wiki_search_ms = retrieval_sub.wiki_search_ms,
            retrieval_sub_web_search_ms = retrieval_sub.web_search_ms,
            prompt_build_ms = metrics.prompt_build_ms,
            persist_user_message_ms = metrics.persist_user_message_ms,
            tool_prep_ms = metrics.tool_prep_ms,
            generation_ms = metrics.generation_ms,
            generation_sub_total_ms = generation_sub.total_ms,
            generation_sub_iterations = generation_sub.iterations,
            generation_sub_llm_stream_ms = generation_sub.llm_stream_ms,
            generation_sub_tool_execution_ms = generation_sub.tool_execution_ms,
            generation_sub_tool_call_count = generation_sub.tool_call_count,
            generation_sub_tool_success_count = generation_sub.tool_success_count,
            generation_sub_tool_failure_count = generation_sub.tool_failure_count,
            verification_ms = metrics.verification_ms,
            finalize_persistence_ms = metrics.finalize_persistence_ms,
            total_ms = metrics.total_ms,
            $message
        );
    }};
}

/// Every stage's timing in one line: info for an answered turn, error for a
/// failed one.
pub(super) fn log_flow_timing(
    conversation_id: &str,
    metrics: &ConversationFlowTimingMetrics,
    failed: bool,
) {
    if failed {
        flow_timing_event!(
            tracing::Level::ERROR,
            conversation_id,
            metrics,
            "chat_with_conversation: flow timing metrics (failed turn)"
        );
    } else {
        flow_timing_event!(
            tracing::Level::INFO,
            conversation_id,
            metrics,
            "chat_with_conversation: flow timing metrics"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::chat::test_runtime::FakeRuntime;
    use crate::conversation::ConversationServiceTrait;
    use crate::testing::MockLLMPort;
    use lattice_core::application::ports::conversation_names::ConversationNames;
    use lattice_core::application::services::model_contract::kept::KeptNames;
    use lattice_core::application::services::model_contract::shown::{Drawn, Kind, Record};
    use lattice_core::domain::conversation::MessageRole;

    struct TestPassage(&'static str);

    impl Kind for TestPassage {
        const PREFIX: &'static str = "s";
        const DRAWN: Drawn = Drawn::Number;
        type Ref = String;

        fn reference(&self) -> String {
            self.0.to_owned()
        }
    }

    struct FailingNames;

    #[async_trait::async_trait]
    impl ConversationNames for FailingNames {
        async fn names(&self, _conversation_id: &str) -> Result<Vec<Record>> {
            Ok(Vec::new())
        }

        async fn keep(
            &self,
            _conversation_id: &str,
            _first: usize,
            _fresh: &[Record],
        ) -> Result<()> {
            Err(AppError::Database("injected names save failure".into()))
        }
    }

    #[tokio::test]
    async fn finalize_turn_marks_user_message_failed_and_releases_images_when_names_save_fails() {
        let runtime = FakeRuntime::default();
        let conversation = runtime
            .conversations
            .create_conversation("Chat".into(), None)
            .await
            .unwrap();
        let conv_id = conversation.id.to_string();
        let user = runtime
            .conversations
            .add_message_with_status(
                &conv_id,
                MessageRole::User,
                "question".into(),
                2,
                "pending".into(),
            )
            .await
            .unwrap();

        let llm: Arc<dyn lattice_core::application::ports::LLMPort> = Arc::new(MockLLMPort::new());
        let mut turn = PreparedTurn::for_test(
            &conv_id,
            "turn-names-fail",
            llm,
            runtime.conversations.clone(),
            runtime.turn_cancellation.clone(),
        )
        .unwrap();
        turn.names = KeptNames::new(Arc::new(FailingNames))
            .open(&conv_id)
            .await
            .unwrap();
        turn.names.name(TestPassage("doc-1")).unwrap();

        let sink: ChatEventSink = Arc::new(|_| Ok(()));
        let generated = GeneratedAnswer {
            response: "Answer".into(),
            sources: Vec::new(),
            retrieval_trace: None,
            tokens: TurnTokensDto::default(),
            memory_usage: None,
            summary_refold: None,
            work_summary: None,
        };

        let result = finalize_turn(
            &runtime,
            &turn,
            SearchFlags::from_preferences(None),
            generated,
            None,
            &user.id,
            2,
            &sink,
            Instant::now(),
            ConversationFlowTimingMetrics::default(),
        )
        .await;

        assert!(result.is_err());
        let saved = runtime
            .conversations
            .get_conversation(&conv_id)
            .await
            .unwrap()
            .unwrap();
        let saved_user = saved
            .messages()
            .iter()
            .find(|message| message.id == user.id)
            .unwrap();
        assert_eq!(saved_user.status, "failed");
        assert!(
            runtime
                .images
                .calls()
                .iter()
                .any(|call| call == "release_request turn-names-fail"),
            "turn images must be released when turn.names.save() fails"
        );
    }
}
