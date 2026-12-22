//! The single-call path of triage: one utility-model call says both what the
//! turn needs and what to do about the recent document.

use super::triage::Triage;
use super::*;
use crate::features::conversation::chat::cancellation::cancelled_error;
use crate::features::conversation::chat::router::settle_unsure;
use crate::features::conversation::chat::turn_record::StepGuard;
use lattice_core::application::ports::LLMPort;

impl Triage<'_> {
    /// Loads the deciding model, asks it, and turns its answer into the turn's
    /// flags and route, all under one Route step.
    pub(super) async fn decide_in_one_call(
        self,
        metrics: &mut ConversationFlowTimingMetrics,
    ) -> Result<TurnTriageOutcome> {
        let router_start = Instant::now();
        let recorder = self.input.recorder;
        let step = recorder.begin_guarded(TurnStepKind::Route, "Deciding how to answer", None);
        let Some(classifier_llm) = self.load_deciding_model().await? else {
            let why = "Could not load the model that decides; searching afresh";
            return Ok(self.undecided(step, why, router_start, metrics));
        };
        let triage = self.ask(classifier_llm).await?;
        if triage.used_fallback {
            let why = "No decision from the model; searching afresh";
            return Ok(self.undecided(step, why, router_start, metrics));
        }

        let flags = apply_turn_triage(self.input.requested_flags, &triage);
        log_unified_triage(&triage, flags);
        let (outcome, summary) = if flags.skip_auto_kb || flags.web_planned() {
            self.past_the_document(flags, triage)
        } else {
            self.about_the_document(flags, triage)
        };
        step.done(Some(summary));
        metrics.router_ms = elapsed_ms(router_start);
        Ok(outcome)
    }

    /// The utility model when one is configured, the chat model otherwise.
    /// `None` when loading it failed; an error when the turn was stopped.
    async fn load_deciding_model(&self) -> Result<Option<Arc<dyn LLMPort>>> {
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
                    "Utility LLM load failed — skipping unified turn triage"
                );
                Ok(None)
            }
        }
    }

    /// Asks the one question about both the turn and its recent document.
    async fn ask(&self, classifier_llm: Arc<dyn LLMPort>) -> Result<UnifiedTurnTriage> {
        let cancel = &self.input.cancel;
        let recent_title = self.recent_title();
        let classifier = IntentClassifier::new(classifier_llm).with_cancellation(cancel.clone());
        let triage_input = classifier.input_for_recent_document_with_tangent(
            self.input.validated_message,
            self.input.context,
            recent_title,
            self.input.tangent_focus,
        );
        let triage = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled_error()),
            triage = classifier.triage_with_recent_document(&triage_input, recent_title) => triage,
        };
        if cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        Ok(triage)
    }

    fn recent_title(&self) -> &str {
        self.recent_doc
            .as_ref()
            .map(|meta| meta.title.as_str())
            .unwrap_or_default()
    }

    /// No decision, from a model that would not load or an answer that could
    /// not be used: the step says which, and the turn searches afresh.
    fn undecided(
        self,
        step: StepGuard<'_>,
        why: &str,
        router_start: Instant,
        metrics: &mut ConversationFlowTimingMetrics,
    ) -> TurnTriageOutcome {
        step.failed(Some(why.to_string()));
        metrics.router_ms = elapsed_ms(router_start);
        TurnTriageOutcome::unrecorded(
            InferredIntent::as_requested(self.input.requested_flags),
            RouterDecisionOutcome::new_search(self.recent_doc, self.router_may_search),
        )
    }

    /// A turn that skips the vault, or has the web in its plan, leaves no
    /// router record. Returns the outcome and the line its Route step ends on.
    fn past_the_document(
        self,
        flags: SearchFlags,
        triage: UnifiedTurnTriage,
    ) -> (TurnTriageOutcome, String) {
        let what = if flags.skip_auto_kb {
            "Answering without searching your files"
        } else {
            router_action_label(&RouterAction::NewSearch)
        };
        let summary = confidence_line(what, triage.intent.confidence);
        let recent_doc_meta = if flags.skip_auto_kb {
            None
        } else {
            self.recent_doc
        };
        let inferred = InferredIntent {
            flags,
            standalone_question: triage.intent.standalone_question,
        };
        let decision = RouterDecisionOutcome::new_search(recent_doc_meta, self.router_may_search);
        (TurnTriageOutcome::unrecorded(inferred, decision), summary)
    }

    /// The answer's document action as the turn's route and record. Returns
    /// the outcome and the line its Route step ends on.
    fn about_the_document(
        self,
        mut flags: SearchFlags,
        triage: UnifiedTurnTriage,
    ) -> (TurnTriageOutcome, String) {
        let settings = self.input.router_settings;
        let action = document_route(&triage, settings.ambiguity_threshold);
        if matches!(
            action,
            RouterAction::UseLastDocument | RouterAction::Clarify
        ) && !self.input.requested_flags.user_requested_kb
        {
            flags.force_kb_search = false;
        }
        let clarify_message = if action == RouterAction::Clarify {
            Some(
                triage
                    .clarify_question
                    .filter(|q| !q.trim().is_empty())
                    .unwrap_or_else(|| {
                        settings
                            .clarify_prompt_template
                            .replace("{recent_document_title}", self.recent_title())
                    }),
            )
        } else {
            None
        };
        let summary = confidence_line(router_action_label(&action), triage.intent.confidence);
        let record = TurnRouterDto {
            action: router_action_code(&action),
            confidence: triage.intent.confidence,
            rationale: triage.rationale,
        };
        let outcome = TurnTriageOutcome {
            inferred: InferredIntent {
                flags,
                standalone_question: triage.intent.standalone_question,
            },
            decision: RouterDecisionOutcome {
                action,
                recent_doc_meta: self.recent_doc,
                clarify_message,
                router_may_search: self.router_may_search,
            },
            record: Some(record),
        };
        (outcome, summary)
    }
}

/// What the model said about documents as a router action, held to the router's
/// rule for an unsure answer.
fn document_route(triage: &UnifiedTurnTriage, ambiguity_threshold: f32) -> RouterAction {
    let said = match triage.document_action {
        TriageDocumentAction::UseLastDocument => RouterAction::UseLastDocument,
        TriageDocumentAction::Clarify => RouterAction::Clarify,
        TriageDocumentAction::NewSearch | TriageDocumentAction::None => RouterAction::NewSearch,
    };
    settle_unsure(said, triage.intent.confidence, ambiguity_threshold)
}

fn log_unified_triage(triage: &UnifiedTurnTriage, flags: SearchFlags) {
    info!(
        needs_knowledge_base = triage.intent.needs_knowledge_base,
        needs_web = triage.intent.needs_web,
        is_followup = triage.intent.is_followup,
        document_action = ?triage.document_action,
        confidence = triage.intent.confidence,
        skip_auto_kb = flags.skip_auto_kb,
        web_fallback = flags.web_fallback,
        "chat_with_conversation: unified turn triage"
    );
}
