//! Deep research turns run as jobs, one at a time per conversation, so the
//! longest work in the app survives a restart.
//!
//! The command that sends a research turn saves it as a job and waits for the
//! answer, which streams to its window as any turn's does. The turn saves
//! itself as it goes (see [`super::turn::Research`]): after a restart its job
//! is delivered again and carries on from its last finished round, streaming
//! to every window, and the answer lands in the conversation. The chat's stop
//! button cancels the job: a stopped turn ends rather than resuming.
use super::cancellation;
use super::persistence::{mark_user_message_cancelled, mark_user_message_failed_with_reason};
use super::ports::ChatRuntime;
use super::turn::{
    self, AssembledTurn, Research, ResearchJournal, ResearchRound, Saved, TurnRequest,
};
use super::{
    get_or_create_conversation_id, tool_loop, validate_and_guard_chat_request, ChatEventSink,
    ChatResponse,
};
use async_trait::async_trait;
use lattice_core::application::services::completion_input::strip_images;
use lattice_core::shared::encoding::{from_json_value as decode, to_json_value as encode};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::runtime::jobs::{
    JobContext, JobHandler, JobKindConfig, JobOutcome, JobRecord, JobStatus, JobStore, NewJob,
    RecoveryPolicy,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::oneshot;
use tracing::{debug, warn};

/// The job kind of a deep research turn; its subject is the conversation.
pub const DEEP_RESEARCH: &str = "chat.deep_research";
const ASSEMBLED: &str = "assembled";
const ROUND: &str = "round";

/// One research turn per conversation at a time; a turn stopped by a restart
/// resumes from its last round.
pub fn job_config() -> JobKindConfig {
    JobKindConfig::new(RecoveryPolicy::Requeue).exclusive_per_subject()
}

/// The command waiting on a research turn: where the turn streams, and where
/// its answer goes.
struct Waiter {
    emit: ChatEventSink,
    reply: oneshot::Sender<Result<ChatResponse>>,
}

/// Commands waiting on their research turns, by request id. The composition
/// root builds one per process and hands it out through
/// [`ChatJobs::research_waiters`](super::ports::ChatJobs::research_waiters),
/// so the job that runs a turn answers the command waiting on it — and a test
/// never answers another test's command.
#[derive(Clone, Default)]
pub struct ResearchWaiters {
    waiting: Arc<Mutex<HashMap<String, Waiter>>>,
}

impl ResearchWaiters {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Waiter>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers the command waiting on `request_id`; it is forgotten when
    /// the returned guard drops.
    fn wait(&self, request_id: String, waiter: Waiter) -> Waiting {
        self.lock().insert(request_id.clone(), waiter);
        Waiting {
            request_id,
            waiters: self.clone(),
        }
    }

    /// Where the turn of `request_id` streams while a command waits on it.
    fn emit(&self, request_id: &str) -> Option<ChatEventSink> {
        self.lock()
            .get(request_id)
            .map(|waiter| Arc::clone(&waiter.emit))
    }

    /// The command waiting on `request_id`, no longer waiting.
    fn take(&self, request_id: &str) -> Option<Waiter> {
        self.lock().remove(request_id)
    }
}

/// Forgets a waiter when its command ends, however it ends.
struct Waiting {
    request_id: String,
    waiters: ResearchWaiters,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.waiters.take(&self.request_id);
    }
}

fn operation_id(request_id: &str) -> String {
    format!("{DEEP_RESEARCH}:{request_id}")
}

/// The requests of research turns still pending or running: each resumes at
/// a later start from its saved rounds, whose `find_image` results name
/// pictures leased to that request. The startup picture sweep keeps them.
///
/// # Errors
///
/// The job store could not be read.
pub async fn resumable_request_ids(jobs: &JobStore) -> Result<std::collections::HashSet<String>> {
    let prefix = operation_id("");
    Ok(jobs
        .live(DEEP_RESEARCH)
        .await?
        .into_iter()
        .filter_map(|job| job.operation_id.strip_prefix(&prefix).map(str::to_owned))
        .collect())
}

/// A research job's request and the turn it saved, read as a resume reads
/// them. A turn that has planned nothing yet has saved none.
///
/// # Errors
///
/// The job store could not be read, or what the job saved cannot be decoded,
/// which is [`AppError::Serialization`].
async fn saved_turn(jobs: &JobStore, job: &JobRecord) -> Result<(TurnRequest, Option<Saved>)> {
    let request: TurnRequest = decode(job.requested.clone())?;
    let Some(assembled) = jobs.checkpoint(&job.id, ASSEMBLED).await? else {
        return Ok((request, None));
    };
    let assembled: AssembledTurn = decode(assembled)?;
    let round: Option<ResearchRound> = jobs
        .checkpoint(&job.id, ROUND)
        .await?
        .map(decode)
        .transpose()?;
    Ok((request, Some(Saved { assembled, round })))
}

/// The question a research turn saved pending on its thread, as its
/// `assembled` checkpoint names it, however old the rest of that checkpoint is.
#[derive(serde::Deserialize)]
struct SavedQuestion {
    user_message_id: String,
}

/// The question the `assembled` checkpoint of a research job names, if it has
/// one.
async fn saved_question(jobs: &JobStore, job_id: &str) -> Result<Option<String>> {
    let Some(assembled) = jobs.checkpoint(job_id, ASSEMBLED).await? else {
        return Ok(None);
    };
    Ok(Some(decode::<SavedQuestion>(assembled)?.user_message_id))
}

/// Fails the question a research job saved on its thread, if it saved one: the
/// job runs no turn that would settle it.
async fn fail_saved_question(
    container: &dyn ChatRuntime,
    jobs: &JobStore,
    job_id: &str,
    reason: Option<&str>,
) {
    match saved_question(jobs, job_id).await {
        Ok(Some(question)) => {
            mark_user_message_failed_with_reason(
                &container.conversation_service(),
                &question,
                reason,
            )
            .await;
        }
        Ok(None) => {}
        Err(error) => {
            warn!(job_id, %error, "Could not find the question of a research job that runs no turn");
        }
    }
}

async fn cancel_saved_question(container: &dyn ChatRuntime, jobs: &JobStore, job_id: &str) {
    match saved_question(jobs, job_id).await {
        Ok(Some(question)) => {
            mark_user_message_cancelled(&container.conversation_service(), &question).await;
        }
        Ok(None) => {}
        Err(error) => {
            warn!(job_id, %error, "Could not find the question of a stopped research job");
        }
    }
}

/// The questions of research turns still pending or running whose saved turn
/// can be read as a resume reads it, each saved pending on its thread: such a
/// turn resumes at a later start and answers it, so the startup sweep of
/// interrupted turns leaves it pending. A turn that has planned nothing yet has
/// saved no question, and one whose saved turn cannot be read cannot resume.
///
/// # Errors
///
/// The job store could not be read.
pub async fn resumable_question_ids(jobs: &JobStore) -> Result<std::collections::HashSet<String>> {
    let mut questions = std::collections::HashSet::new();
    for job in jobs.live(DEEP_RESEARCH).await? {
        match saved_turn(jobs, &job).await {
            Ok((_, Some(saved))) => {
                questions.insert(saved.assembled.user_message_id);
            }
            Ok((_, None)) => {}
            Err(error @ AppError::Serialization(_)) => {
                warn!(job_id = job.id.as_str(), %error, "A research turn cannot resume: its saved turn cannot be read");
            }
            Err(error) => return Err(error),
        }
    }
    Ok(questions)
}

/// Saves a research turn as a job and waits for its answer.
pub(super) async fn run(
    container: &dyn ChatRuntime,
    mut request: TurnRequest,
    emit: ChatEventSink,
) -> Result<ChatResponse> {
    let request_id = request
        .request_id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    request.request_id = Some(request_id.clone());
    // The job's subject is its conversation, so a new one is opened first.
    let conversation_id = match request.conversation_id.clone() {
        Some(id) if !id.trim().is_empty() => id,
        _ => {
            let message = validate_and_guard_chat_request(container, &request.message).await?;
            get_or_create_conversation_id(container, None, &message).await?
        }
    };
    request.conversation_id = Some(conversation_id);

    let (reply, answer) = oneshot::channel();
    let _waiting = container
        .research_waiters()
        .wait(request_id, Waiter { emit, reply });
    let job = container.jobs().submit(&research_job(&request)?).await?;
    if job.status.is_finished() {
        return Err(AppError::InvalidState(
            "This research request has already run.".into(),
        ));
    }
    // A job stopped before it ran drops its waiter without an answer.
    answer
        .await
        .unwrap_or_else(|_| Err(cancellation::cancelled_error()))
}

/// The job a research turn runs as. The request names its conversation and
/// request id by now.
fn research_job(request: &TurnRequest) -> Result<NewJob> {
    let requested = encode(request)?;
    Ok(NewJob {
        kind: DEEP_RESEARCH.into(),
        subject_id: request.conversation_id.clone(),
        operation_id: operation_id(request.request_id.as_deref().unwrap_or_default()),
        payload_hash: sha256_hex(requested.to_string()),
        requested,
        progress_total: rounds_total(),
        message: "Waiting to research".into(),
    })
}

/// The rounds a research turn may spend: its progress counts them.
fn rounds_total() -> u32 {
    u32::try_from(tool_loop::max_tool_rounds(true, None)).unwrap_or(u32::MAX)
}

/// Cancels the research job of `request_id` in a conversation, or every live
/// one when no request is named. True when one was live.
pub(super) async fn stop(
    container: &dyn ChatRuntime,
    conversation_id: &str,
    request_id: Option<&str>,
) -> Result<bool> {
    let jobs = container.jobs();
    let waiters = container.research_waiters();
    let wanted = request_id.map(operation_id);
    let mut stopped = false;
    for job in jobs
        .store()
        .list_for_subject(DEEP_RESEARCH, conversation_id)
        .await?
    {
        if job.status.is_finished()
            || wanted
                .as_deref()
                .is_some_and(|wanted| job.operation_id != wanted)
        {
            continue;
        }
        if let Err(error) = jobs.cancel(&job.id).await {
            // It finished between the read and the cancel.
            debug!(job_id = job.id.as_str(), %error, "Research job ended before its stop");
            continue;
        }
        stopped = true;
        // A job that never started has no turn to answer its command or to
        // settle its question.
        if job.status == JobStatus::Pending {
            if let Some(request_id) = job.operation_id.strip_prefix(&operation_id("")) {
                waiters.take(request_id);
            }
            cancel_saved_question(container, jobs.store(), &job.id).await;
        }
    }
    Ok(stopped)
}

/// Runs saved research turns.
pub struct DeepResearchJob {
    runtime: Arc<dyn ChatRuntime>,
    /// Where a turn streams when no command is waiting on it: after a restart.
    emit: ChatEventSink,
}

impl DeepResearchJob {
    pub fn new(runtime: Arc<dyn ChatRuntime>, emit: ChatEventSink) -> Self {
        Self { runtime, emit }
    }
}

#[async_trait]
impl JobHandler for DeepResearchJob {
    /// The turn will not run: its waiting command is answered with the
    /// failure, and the question it saved is failed, as when its saved turn
    /// cannot be read.
    async fn failed_by_runtime(&self, job: &JobRecord, _code: &str) {
        let message = job.error_message.clone().unwrap_or_default();
        if let Some(request_id) = job.operation_id.strip_prefix(&operation_id("")) {
            if let Some(waiter) = self.runtime.research_waiters().take(request_id) {
                let _ = waiter
                    .reply
                    .send(Err(AppError::InternalError(message.clone())));
            }
        }
        let reason = (!message.trim().is_empty()).then_some(message.as_str());
        fail_saved_question(
            self.runtime.as_ref(),
            self.runtime.jobs().store(),
            &job.id,
            reason,
        )
        .await;
    }

    async fn run(&self, context: &JobContext) -> Result<JobOutcome> {
        let (request, saved) = match saved_turn(context.store(), context.job()).await {
            Ok(turn) => turn,
            Err(error @ AppError::Serialization(_)) => {
                let message =
                    format!("The saved research turn cannot be read, so it cannot resume: {error}");
                fail_saved_question(
                    self.runtime.as_ref(),
                    context.store(),
                    context.id(),
                    Some(&message),
                )
                .await;
                return Ok(JobOutcome::Failed {
                    code: "failed".into(),
                    message,
                });
            }
            Err(error) => return Err(error),
        };
        let request_id = request.request_id.clone().unwrap_or_default();
        let waiters = self.runtime.research_waiters();
        let emit = waiters
            .emit(&request_id)
            .unwrap_or_else(|| Arc::clone(&self.emit));
        let journal = JobJournal { context };
        let answered = turn::run_stages(
            self.runtime.as_ref(),
            request,
            &emit,
            Some(Research {
                journal: &journal,
                cancel: context.cancellation().clone(),
                saved,
            }),
        )
        .await;
        let outcome = match &answered {
            Ok(response) => JobOutcome::Completed {
                result_ref: answer_ref(response),
                message: "Answered".into(),
            },
            Err(_) if journal.resumes_later().await => JobOutcome::Stopped,
            Err(error) if cancellation::is_cancellation(error) || context.is_cancelled() => {
                // A stop that reached the turn before its job ends the job too.
                if let Err(error) = context.store().cancel(context.id()).await {
                    debug!(job_id = context.id(), %error, "Research job was already cancelled");
                }
                JobOutcome::Stopped
            }
            Err(error) => JobOutcome::Failed {
                code: "failed".into(),
                message: error.to_string(),
            },
        };
        if let Some(waiter) = waiters.take(&request_id) {
            // The command may have gone; the answer is saved either way.
            let _ = waiter.reply.send(answered);
        }
        Ok(outcome)
    }
}

/// The answer a turn saved, else its conversation.
fn answer_ref(response: &ChatResponse) -> String {
    response
        .messages
        .iter()
        .rev()
        .find(|message| message.role == "assistant")
        .map_or_else(
            || response.conversation_id.clone(),
            |message| message.id.clone(),
        )
}

/// Saves a research turn on its job.
struct JobJournal<'a> {
    context: &'a JobContext,
}

impl JobJournal<'_> {
    /// A job that is no longer running takes no more saves, and its turn
    /// stops.
    async fn save(&self, key: &str, value: &serde_json::Value) -> Result<()> {
        if self.context.put_checkpoint(key, value).await? {
            Ok(())
        } else {
            Err(cancellation::cancelled_error())
        }
    }

    async fn report(&self, round: usize, message: &str, activity: serde_json::Value) {
        let current = u32::try_from(round).unwrap_or(u32::MAX).min(rounds_total());
        if let Err(error) = self
            .context
            .progress(current, message, Some(&activity))
            .await
        {
            warn!(job_id = self.context.id(), %error, "Could not save research progress");
        }
    }
}

#[async_trait]
impl ResearchJournal for JobJournal<'_> {
    /// Pictures are never saved: a resumed turn replays their captions, as a
    /// later turn would, and their bytes stay out of the job store.
    async fn assembled(&self, turn: &AssembledTurn) -> Result<()> {
        let turn = AssembledTurn {
            input: strip_images(&turn.input),
            ..turn.clone()
        };
        self.save(ASSEMBLED, &encode(&turn)?).await?;
        self.report(
            0,
            "Researching",
            serde_json::json!({ "round": 0, "queries": 0, "pages": 0 }),
        )
        .await;
        Ok(())
    }

    async fn round(&self, round: &ResearchRound) -> Result<()> {
        let round = ResearchRound {
            transcript: strip_images(&round.transcript),
            ..round.clone()
        };
        self.save(ROUND, &encode(&round)?).await?;
        self.report(
            round.completed,
            &format!("Finished research round {}", round.completed),
            serde_json::json!({
                "round": round.completed,
                "queries": round.queries.len(),
                "pages": round.fetched.len(),
            }),
        )
        .await;
        Ok(())
    }

    /// The app is closing: the job's stop fired while it still runs. A user's
    /// cancellation is committed before it fires.
    async fn resumes_later(&self) -> bool {
        if !self.context.is_cancelled() {
            return false;
        }
        match self.context.store().get(self.context.id()).await {
            Ok(job) => job.status == JobStatus::Running,
            Err(error) => {
                warn!(job_id = self.context.id(), %error, "Could not read a stopped research job");
                false
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used)]
pub fn saved_by_a_turn(
    chat: &str,
    request_id: &str,
    question: &str,
) -> (serde_json::Value, serde_json::Value) {
    use super::routing::SearchFlags;
    use super::ToolPreferences;
    use lattice_core::application::ports::llm_port::CompletionInput;

    const SAMPLE_QUESTION: &str = "How are lithium-ion batteries recycled?";
    let request = TurnRequest {
        conversation_id: Some(chat.to_string()),
        message: SAMPLE_QUESTION.into(),
        tool_preferences: Some(ToolPreferences {
            deep_research_mode: true,
            ..Default::default()
        }),
        request_id: Some(request_id.to_string()),
        ..TurnRequest::default()
    };
    let assembled = AssembledTurn {
        user_message_id: question.to_string(),
        message_tokens: 8,
        history_len: 0,
        flags: SearchFlags::from_preferences(request.tool_preferences.as_ref()),
        router: None,
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: SAMPLE_QUESTION.into(),
        }],
        tools: Vec::new(),
        max_output_tokens: 1_024,
        input_budget: 16_000,
        memory_usage: None,
        short_circuit_response: None,
        sources: Vec::new(),
        retrieval_trace: None,
        pages_read: Default::default(),
        steps: Vec::new(),
        elapsed_ms: 50,
    };
    (encode(&request).unwrap(), encode(&assembled).unwrap())
}

#[cfg(test)]
mod tests;
