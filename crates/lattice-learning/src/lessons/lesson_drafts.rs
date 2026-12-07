//! Unpublished candidate checkpoints for durable lesson jobs. A checkpoint is
//! never publication approval. A completed teaching check is reused only for
//! identical content and inputs; what a teaching review judged follows the
//! job's inputs, so a later review of a changed draft starts from it. Factual
//! verification remains required.
use crate::curriculum_repository::LearningCurriculumRepository;
use crate::dto::LearningSourceDto;
use crate::teaching::{references_hold, versions};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Drafts {
    pub drafts: BTreeMap<String, Draft>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Draft {
    pub input_hash: String,
    pub candidate: String,
    #[serde(default)]
    pub teaching_receipt: Option<String>,
    #[serde(default)]
    pub claim_inventory: Option<String>,
    /// Failed checks and evidence for a pending rewrite, never approval.
    #[serde(default)]
    pub pending_repair: Option<String>,
    /// What a teaching review of this job judged and what decides when it
    /// stops; it carries to the job's later drafts.
    #[serde(default)]
    pub teaching_passes: Option<String>,
}

/// What a lesson was written from, kept in a job checkpoint so the author's
/// original citation indices stay stable when research adds new references,
/// and so an interruption after research resumes with the same `input_hash`
/// and reuses the stage checkpoints keyed by it. These inputs can be reused
/// only while every original snapshot remains active and unchanged; factual
/// approval is never inherited.
#[derive(Clone, Deserialize, Serialize)]
pub struct AuthoringContext {
    pub input_hash: String,
    pub prompt: String,
    pub sources: Vec<LearningSourceDto>,
    pub reference_hashes: Vec<(String, String)>,
}

impl AuthoringContext {
    fn holds(&self, references: &[LearningSourceDto]) -> bool {
        references_hold(&self.reference_hashes, &versions(references))
    }
}

#[derive(Clone)]
struct Context {
    database: Database,
    repo: LearningCurriculumRepository,
    job_id: String,
    lesson_id: String,
    base_revision: i64,
    input_hash: Arc<Mutex<Option<String>>>,
}
tokio::task_local! { static CURRENT: Context; }

/// The lesson a running preparation is writing, for logs.
pub(crate) fn lesson_id() -> Option<String> {
    CURRENT.try_with(|context| context.lesson_id.clone()).ok()
}

/// The job and lesson a running preparation writes its drafts for, and the
/// database it writes them to: where the lesson's claim ledger is kept.
pub(crate) struct DraftScope {
    pub database: Database,
    pub job_id: String,
    pub lesson_id: String,
}

pub(crate) fn scope() -> Option<DraftScope> {
    CURRENT
        .try_with(|context| DraftScope {
            database: context.database.clone(),
            job_id: context.job_id.clone(),
            lesson_id: context.lesson_id.clone(),
        })
        .ok()
}

/// Learner progress can change the program's revision without changing these
/// authoring inputs. Keep the job's original identity through resume and retry.
pub(crate) fn authoring_revision(current: i64) -> i64 {
    CURRENT
        .try_with(|context| context.base_revision)
        .unwrap_or(current)
}

/// Receipts are keyed by their caller's exact inputs and policy. Repository
/// writes merge one key atomically, including when claim checks finish together.
pub(crate) async fn checkpoint(key: &str) -> Result<Option<serde_json::Value>> {
    let Ok(context) = CURRENT.try_with(Clone::clone) else {
        return Ok(None);
    };
    context
        .repo
        .lesson_checkpoint(&context.job_id, &context.lesson_id, key)
        .await
}

/// A saved value read as `T`: one whose shape no longer reads is `None`, as if
/// nothing had been saved.
pub async fn saved<T: DeserializeOwned>(key: &str) -> Result<Option<T>> {
    Ok(checkpoint(key)
        .await?
        .and_then(|value| parse_saved(&value.to_string())))
}

/// Saved text read as `T`; text that does not read is `None` and a warning.
pub fn parse_saved<T: DeserializeOwned>(raw: &str) -> Option<T> {
    serde_json::from_str(raw)
        .map_err(|error| tracing::warn!(%error, "A saved value could not be read; ignoring it"))
        .ok()
}

pub(crate) async fn record_checkpoint(key: &str, value: serde_json::Value) -> Result<()> {
    let Ok(context) = CURRENT.try_with(Clone::clone) else {
        return Ok(());
    };
    context
        .repo
        .save_lesson_checkpoint(&context.job_id, &context.lesson_id, key, value)
        .await?;
    crate::lesson_progress::checkpoint_saved();
    Ok(())
}

pub(crate) async fn run<T>(
    database: &Database,
    repo: &LearningCurriculumRepository,
    job_id: &str,
    lesson_id: &str,
    future: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    let base_revision = i64::from(repo.job(job_id).await?.base_revision_number);
    CURRENT
        .scope(
            Context {
                database: database.clone(),
                repo: repo.clone(),
                job_id: job_id.into(),
                lesson_id: lesson_id.into(),
                base_revision,
                input_hash: Default::default(),
            },
            future,
        )
        .await
}

/// The checkpoint holding the authoring context of the lessons written under
/// one scope.
fn authoring_key(scope_hash: &str) -> String {
    format!("authoring:{scope_hash}")
}

/// Keeps the context a lesson is about to be written from, before any writing
/// starts.
pub(crate) async fn keep_authoring(scope_hash: &str, context: &AuthoringContext) -> Result<()> {
    record_checkpoint(&authoring_key(scope_hash), serde_json::to_value(context)?).await
}

/// The context kept for this scope, when every reference it was written from
/// still holds in `references`.
pub(crate) async fn reusable_authoring(
    scope_hash: &str,
    references: &[LearningSourceDto],
) -> Result<Option<AuthoringContext>> {
    Ok(saved::<AuthoringContext>(&authoring_key(scope_hash))
        .await?
        .filter(|context| context.holds(references)))
}

/// What the job saved under `key`, else what `run` writes, saved for an
/// interrupted job to resume from. Outside a job nothing is saved.
pub(crate) async fn staged<T>(
    key: &str,
    run: impl std::future::Future<Output = Result<T>>,
) -> Result<T>
where
    T: Serialize + DeserializeOwned,
{
    if let Some(saved) = saved::<T>(key).await? {
        return Ok(saved);
    }
    let written = run.await?;
    record_checkpoint(key, serde_json::to_value(&written)?).await?;
    Ok(written)
}

pub(crate) async fn resume(input_hash: String) -> Result<Option<String>> {
    let Ok(context) = CURRENT.try_with(Clone::clone) else {
        return Ok(None);
    };
    *context.input_hash.lock().unwrap_or_else(|e| e.into_inner()) = Some(input_hash.clone());
    Ok(context
        .repo
        .lesson_draft(&context.job_id, &context.lesson_id)
        .await?
        .filter(|draft| draft.input_hash == input_hash)
        .map(|draft| draft.candidate))
}

pub(crate) async fn save(candidate: &str) -> Result<()> {
    save_checkpoint(candidate, None, None).await
}

pub(crate) async fn save_repair(candidate: &str, pending: Option<String>) -> Result<()> {
    save_checkpoint(candidate, Some(pending), None).await
}

/// The draft and the stopping state of the teaching review repairing it, in
/// one write.
pub(crate) async fn save_with_passes(candidate: &str, passes: String) -> Result<()> {
    save_checkpoint(candidate, None, Some(passes)).await
}

async fn save_checkpoint(
    candidate: &str,
    repair_override: Option<Option<String>>,
    passes_override: Option<String>,
) -> Result<()> {
    let Ok(context) = CURRENT.try_with(Clone::clone) else {
        return Ok(());
    };
    let hash = context
        .input_hash
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(input_hash) = hash {
        let same_input = context
            .repo
            .lesson_draft(&context.job_id, &context.lesson_id)
            .await?
            .filter(|draft| draft.input_hash == input_hash);
        let teaching_state = same_input
            .as_ref()
            .and_then(|draft| draft.teaching_passes.clone());
        let previous = same_input.filter(|draft| same_draft(&draft.candidate, candidate));
        let teaching_receipt = previous
            .as_ref()
            .and_then(|draft| draft.teaching_receipt.clone());
        let claim_inventory = previous
            .as_ref()
            .and_then(|draft| draft.claim_inventory.clone());
        let teaching_passes = passes_override.or(teaching_state);
        let pending_repair =
            repair_override.unwrap_or_else(|| previous.and_then(|draft| draft.pending_repair));
        context
            .repo
            .save_lesson_draft(
                &context.job_id,
                &context.lesson_id,
                Draft {
                    input_hash,
                    candidate: candidate.into(),
                    teaching_receipt,
                    claim_inventory,
                    pending_repair,
                    teaching_passes,
                },
            )
            .await?;
        crate::lesson_progress::checkpoint_saved();
    }
    Ok(())
}

async fn current(candidate: &str) -> Result<Option<(Context, Draft)>> {
    let Ok(context) = CURRENT.try_with(Clone::clone) else {
        return Ok(None);
    };
    let hash = context
        .input_hash
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let draft = context
        .repo
        .lesson_draft(&context.job_id, &context.lesson_id)
        .await?
        .filter(|draft| {
            Some(&draft.input_hash) == hash.as_ref() && same_draft(&draft.candidate, candidate)
        });
    Ok(draft.map(|draft| (context, draft)))
}

/// Whether `saved` and `candidate` are one draft: the same text, or the same
/// JSON written another way.
fn same_draft(saved: &str, candidate: &str) -> bool {
    saved == candidate
        || serde_json::from_str::<serde_json::Value>(saved)
            .ok()
            .zip(serde_json::from_str::<serde_json::Value>(candidate).ok())
            .is_some_and(|(saved, requested)| saved == requested)
}

/// This is the source-independent claim inventory and its coverage audit,
/// never a factual approval. The verifier validates its policy and content.
pub(crate) async fn claim_inventory(candidate: &str) -> Result<Option<String>> {
    Ok(current(candidate)
        .await?
        .and_then(|(_, draft)| draft.claim_inventory))
}

pub(crate) async fn record_claim_inventory(candidate: &str, inventory: String) -> Result<()> {
    if let Some((context, mut draft)) = current(candidate).await? {
        draft.claim_inventory = Some(inventory);
        context
            .repo
            .save_lesson_draft(&context.job_id, &context.lesson_id, draft)
            .await?;
        crate::lesson_progress::checkpoint_saved();
    }
    Ok(())
}

pub(crate) async fn pending_repair(candidate: &str) -> Result<Option<String>> {
    Ok(current(candidate)
        .await?
        .and_then(|(_, draft)| draft.pending_repair))
}

/// What the job's teaching reviews saved, whichever draft they saved it with.
pub(crate) async fn teaching_passes() -> Result<Option<String>> {
    let Ok(context) = CURRENT.try_with(Clone::clone) else {
        return Ok(None);
    };
    let hash = context
        .input_hash
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    Ok(context
        .repo
        .lesson_draft(&context.job_id, &context.lesson_id)
        .await?
        .filter(|draft| Some(&draft.input_hash) == hash.as_ref())
        .and_then(|draft| draft.teaching_passes))
}

pub(crate) async fn record_pending_repair(candidate: &str, repair: String) -> Result<()> {
    set_pending_repair(candidate, Some(repair)).await
}

async fn set_pending_repair(candidate: &str, repair: Option<String>) -> Result<()> {
    if let Some((context, mut draft)) = current(candidate).await? {
        draft.pending_repair = repair;
        context
            .repo
            .save_lesson_draft(&context.job_id, &context.lesson_id, draft)
            .await?;
        crate::lesson_progress::checkpoint_saved();
    }
    Ok(())
}

pub(crate) async fn teaching_completed(candidate: &str, receipt: &str) -> Result<bool> {
    Ok(current(candidate)
        .await?
        .is_some_and(|(_, draft)| draft.teaching_receipt.as_deref() == Some(receipt)))
}

pub(crate) async fn record_teaching(candidate: &str, receipt: String) -> Result<()> {
    if let Some((context, mut draft)) = current(candidate).await? {
        draft.teaching_receipt = Some(receipt);
        context
            .repo
            .save_lesson_draft(&context.job_id, &context.lesson_id, draft)
            .await?;
        crate::lesson_progress::checkpoint_saved();
    }
    Ok(())
}

#[cfg(test)]
#[path = "lesson_drafts_tests.rs"]
pub(crate) mod tests;
