//! One turn's triage outside the single-call path: the recent document, a turn
//! that is already decided, and a turn whose intent and route are asked
//! separately.

use super::*;

/// One turn being triaged: what the caller handed in, and what was read off it
/// once.
pub(super) struct Triage<'a> {
    pub(super) container: &'a dyn ChatRuntime,
    pub(super) input: TurnTriageInput<'a>,
    pub(super) router_may_search: bool,
    pub(super) recent_doc: Option<RecentDocumentMetadata>,
}

/// The conversation's recent document: the scope's where it was resolved,
/// otherwise looked up from the document context.
pub(super) async fn recent_document(
    container: &dyn ChatRuntime,
    scope: &ScopeSnapshot,
    document_context: &[DocumentReference],
) -> Option<RecentDocumentMetadata> {
    if scope.resolved {
        scope.recent_document.clone()
    } else if !document_context.is_empty() {
        load_recent_document_metadata(container, document_context).await
    } else {
        None
    }
}

impl Triage<'_> {
    /// Whether the router has a choice to make for this turn.
    pub(super) fn has_a_choice(&self) -> bool {
        router_has_a_choice(
            self.input.router_settings,
            self.input.document_context,
            self.recent_doc.as_ref(),
        )
    }

    /// A turn the user, or its source, already decided: nothing is inferred.
    pub(super) async fn already_decided(
        self,
        metrics: &mut ConversationFlowTimingMetrics,
    ) -> Result<TurnTriageOutcome> {
        let flags = self.input.requested_flags;
        // A turn the user marked as a follow-up has answered the router's
        // question, but only where the router would have been asked.
        if flags.force_followup_mode
            && !flags.force_kb_search
            && may_reuse_recent_document(flags, self.router_may_search)
            && self.has_a_choice()
        {
            return Ok(TurnTriageOutcome::unrecorded(
                InferredIntent::as_requested(flags),
                RouterDecisionOutcome {
                    action: RouterAction::UseLastDocument,
                    recent_doc_meta: self.recent_doc,
                    clarify_message: None,
                    router_may_search: self.router_may_search,
                },
            ));
        }
        self.route(InferredIntent::as_requested(flags), metrics)
            .await
    }

    /// Routes on the flags in `inferred`, asking the router model where it has
    /// a choice, and times it.
    pub(super) async fn route(
        self,
        inferred: InferredIntent,
        metrics: &mut ConversationFlowTimingMetrics,
    ) -> Result<TurnTriageOutcome> {
        let router_start = Instant::now();
        let (decision, record) = resolve_router_decision_with_recent(
            self.container,
            self.input.document_context,
            self.recent_doc,
            self.input.validated_message,
            inferred.flags,
            self.input.source,
            self.input.router_settings,
            self.input.recorder,
            self.input.cancel,
        )
        .await?;
        metrics.router_ms = elapsed_ms(router_start);
        Ok(TurnTriageOutcome {
            inferred,
            decision,
            record,
        })
    }

    /// Asks the utility model what the turn needs, then routes on its answer.
    pub(super) async fn classify_then_route(
        self,
        can_route_recent_doc: bool,
        metrics: &mut ConversationFlowTimingMetrics,
    ) -> Result<TurnTriageOutcome> {
        let inferred = infer_turn_intent(
            self.container,
            self.input.chat_llm,
            self.input.requested_flags,
            self.input.validated_message,
            self.input.context,
            self.input.tangent_focus,
            self.input.cancel.clone(),
        )
        .await;

        if !can_route_recent_doc {
            let recent_doc_meta = if inferred.flags.skip_auto_kb || inferred.flags.web_planned() {
                None
            } else {
                self.recent_doc
            };
            let decision =
                RouterDecisionOutcome::new_search(recent_doc_meta, self.router_may_search);
            return Ok(TurnTriageOutcome::unrecorded(inferred, decision));
        }

        self.route(inferred, metrics).await
    }
}
