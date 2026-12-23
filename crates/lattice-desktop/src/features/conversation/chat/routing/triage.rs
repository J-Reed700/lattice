//! One turn's triage outside the single-call path: the recent document, a turn
//! that is already decided, and a turn whose intent and route are asked
//! separately.

use super::*;
use crate::features::conversation::chat::cancellation::cancelled_error;
use lattice_core::application::ports::LLMPort;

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
        let inferred = match self.load_deciding_model().await? {
            Some(classifier_llm) => self.infer_intent(classifier_llm).await?,
            None => InferredIntent::as_requested(self.input.requested_flags),
        };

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

    /// The utility model when one is configured, the chat model otherwise.
    /// `None` when loading it failed; an error when the turn was stopped.
    pub(super) async fn load_deciding_model(&self) -> Result<Option<Arc<dyn LLMPort>>> {
        let cancel = &self.input.cancel;
        let loaded = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled_error()),
            loaded = (self.container.utility_llm_loader())() => loaded,
        };
        match loaded {
            Ok(Some(utility)) => Ok(Some(utility)),
            Ok(None) => Ok(Some(Arc::clone(self.input.chat_llm))),
            Err(e) => {
                if cancel.is_cancelled() {
                    return Err(cancelled_error());
                }
                warn!(
                    error = %e,
                    "Utility LLM load failed — the turn goes ahead as requested"
                );
                Ok(None)
            }
        }
    }

    /// Asks what a turn left on its defaults needs, and folds the answer into
    /// the search flags. An error when the turn was stopped.
    async fn infer_intent(&self, classifier_llm: Arc<dyn LLMPort>) -> Result<InferredIntent> {
        let cancel = &self.input.cancel;
        // As much recent history as the classifier's window gives it, newest
        // first, rather than a fixed number of turns.
        let classifier = IntentClassifier::new(classifier_llm).with_cancellation(cancel.clone());
        let input = classifier.input_for_with_tangent(
            self.input.validated_message,
            self.input.context,
            self.input.tangent_focus,
        );
        let intent = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled_error()),
            intent = classifier.classify(&input) => intent,
        };
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }

        let flags = apply_turn_intent(self.input.requested_flags, &intent);
        // `web_fallback` is what the turn does with `needs_web`: the web is asked
        // only if the vault falls short, and the turn record says when it was.
        info!(
            needs_knowledge_base = intent.needs_knowledge_base,
            needs_web = intent.needs_web,
            is_followup = intent.is_followup,
            confidence = intent.confidence,
            skip_auto_kb = flags.skip_auto_kb,
            web_fallback = flags.web_fallback,
            "chat_with_conversation: inferred turn intent"
        );
        Ok(InferredIntent {
            flags,
            standalone_question: intent.standalone_question,
        })
    }
}
