//! Review and single-shot repair for one authored quiz-item batch.
use super::{AuthoredItem, AuthoringNeed, BankPass, Batch, Repair, Unbuilt, Written};
use crate::assessment::item_review::{
    self, Background, Context, Entry, Findings, RepeatKey, RepeatOf,
};
use crate::assessment_engine::LearningAssessmentCandidate;
use crate::model_call::ErrorClass;
use crate::reference_collection::ReferenceCollection;
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::Result;

/// An item that was written and dropped, and whether it was dropped as a
/// repeat.
pub(super) struct Dropped {
    pub(super) reason: String,
    pub(super) repeat: bool,
}

impl Dropped {
    fn flawed(reason: String) -> Self {
        Self {
            reason,
            repeat: false,
        }
    }

    fn repeated(reason: String) -> Self {
        Self {
            reason,
            repeat: true,
        }
    }

    /// `held[n]` is whether the new item at position `n` is one the bank holds.
    fn of(findings: &Findings, held: &[bool]) -> Self {
        Self {
            reason: findings.texts().join(" "),
            repeat: !findings.has_defect()
                && findings.repeats.iter().any(|r| match r.of {
                    RepeatOf::Held => true,
                    RepeatOf::New(n) => held.get(n).copied().unwrap_or(false),
                }),
        }
    }
}

impl From<Unbuilt> for Repair {
    fn from(unbuilt: Unbuilt) -> Self {
        Self {
            question: unbuilt.prompt,
            options: unbuilt.options,
            findings: unbuilt.faults,
            difficulty: unbuilt.difficulty,
        }
    }
}

impl Repair {
    fn from_item(item: AuthoredItem, findings: Vec<String>) -> Self {
        Self {
            question: item.candidate.prompt,
            options: item.candidate.options,
            findings,
            difficulty: item.candidate.difficulty,
        }
    }
}

enum RepeatOutcome {
    Accepted,
    Repeated(Box<AuthoredItem>, String),
}

fn accept_non_repeat(
    item: AuthoredItem,
    known: &mut Vec<RepeatKey>,
    background: &Background,
    accepted: &mut Vec<AuthoredItem>,
) -> RepeatOutcome {
    let candidate: LearningAssessmentCandidate = item.candidate.clone().into();
    if let Some(reason) = item_review::repeat_overlap_reason(&candidate, known, background) {
        RepeatOutcome::Repeated(Box::new(item), reason)
    } else {
        known.push(RepeatKey::of(&candidate));
        accepted.push(item);
        RepeatOutcome::Accepted
    }
}

fn screen_written(
    written: Written,
    pass: BankPass,
    known_keys: &[RepeatKey],
    background: &Background,
) -> (Vec<AuthoredItem>, Vec<Repair>, Vec<Dropped>) {
    let mut fresh = Vec::new();
    let mut flawed = Vec::new();
    let mut dropped = Vec::new();
    let mut known_with_batch = known_keys.to_vec();
    for result in written {
        match result {
            Ok(item) => {
                if let RepeatOutcome::Repeated(item, reason) =
                    accept_non_repeat(item, &mut known_with_batch, background, &mut fresh)
                {
                    if pass == BankPass::Retakes {
                        dropped.push(Dropped::repeated(reason));
                    } else {
                        flawed.push(Repair::from_item(*item, vec![reason]));
                    }
                }
            }
            Err(unbuilt) => flawed.push(Repair::from(unbuilt)),
        }
    }
    (fresh, flawed, dropped)
}

/// What reviewing a set of items made of them: a finding list per item, or
/// the reason none could be reviewed.
async fn review_items(
    llm: &dyn LLMPort,
    need: &AuthoringNeed,
    items: &[AuthoredItem],
    learner_has: &[String],
) -> Result<std::result::Result<Vec<Findings>, String>> {
    let candidates: Vec<LearningAssessmentCandidate> =
        items.iter().map(|i| i.candidate.clone().into()).collect();
    let entries: Vec<Entry<'_>> = candidates
        .iter()
        .zip(items)
        .map(|(item, authored)| Entry {
            item,
            quote: &authored.source_quote,
        })
        .collect();
    let context = Context {
        outcome: &need.outcome_title,
        outcome_description: &need.outcome_description,
        learner_has,
    };
    match item_review::review(llm, &entries, &context).await {
        Ok(findings) => Ok(Ok(findings)),
        Err(error) if ErrorClass::of(&error) == ErrorClass::Unusable => {
            Ok(Err(format!("The question could not be reviewed: {error}")))
        }
        Err(error) => Err(error),
    }
}

async fn review_fresh(
    llm: &dyn LLMPort,
    need: &AuthoringNeed,
    fresh: Vec<AuthoredItem>,
    flawed: &mut Vec<Repair>,
    kept: &mut Vec<AuthoredItem>,
    dropped: &mut Vec<Dropped>,
) -> Result<()> {
    if fresh.is_empty() {
        return Ok(());
    }
    match review_items(llm, need, &fresh, &need.existing_prompts).await? {
        Ok(findings) => {
            for (item, findings) in fresh.into_iter().zip(findings) {
                if findings.unreviewed {
                    dropped.push(Dropped::flawed(item_review::UNREVIEWED.into()));
                } else if findings.is_sound() {
                    kept.push(item);
                } else {
                    flawed.push(Repair::from_item(item, findings.texts()));
                }
            }
        }
        Err(reason) => dropped.extend(fresh.iter().map(|_| Dropped::flawed(reason.clone()))),
    }
    Ok(())
}

async fn repair_and_review(
    llm: &dyn LLMPort,
    need: &AuthoringNeed,
    collection: &ReferenceCollection<'_>,
    flawed: Vec<Repair>,
    known_keys: &[RepeatKey],
    background: &Background,
    companies: &[String],
    kept: &mut Vec<AuthoredItem>,
    dropped: &mut Vec<Dropped>,
) -> Result<()> {
    let mut known_prompts = need.existing_prompts.clone();
    let mut second_known = known_keys.to_vec();
    for item in kept.iter() {
        let candidate: LearningAssessmentCandidate = item.candidate.clone().into();
        let key = RepeatKey::of(&candidate);
        known_prompts.push(key.describe());
        second_known.push(key);
    }
    let mut own = need.clone();
    own.existing_prompts = known_prompts.clone();
    let repairs = flawed.iter().map(|repair| {
        let batch = Batch {
            need: &own,
            count: 1,
            notes: vec![],
            repair: Some(Repair {
                question: repair.question.clone(),
                options: repair.options.clone(),
                findings: repair.findings.clone(),
                difficulty: repair.difficulty,
            }),
            companies,
        };
        async move {
            match batch.author(llm, collection).await {
                Ok(items) => Ok(items.and_then(|items| items.into_iter().next())),
                Err(error)
                    if matches!(
                        ErrorClass::of(&error),
                        ErrorClass::Unusable | ErrorClass::DoesNotFit
                    ) =>
                {
                    Ok(None)
                }
                Err(error) => Err(error),
            }
        }
    });
    let repaired = futures::future::try_join_all(repairs).await?;
    let mut again = Vec::new();
    for (repair, attempt) in flawed.into_iter().zip(repaired) {
        match attempt {
            Some(Ok(item)) => {
                if let RepeatOutcome::Repeated(_, reason) =
                    accept_non_repeat(item, &mut second_known, background, &mut again)
                {
                    dropped.push(Dropped::repeated(reason));
                }
            }
            Some(Err(unbuilt)) => dropped.push(Dropped::flawed(unbuilt.faults.join(" "))),
            None => dropped.push(Dropped::flawed(repair.findings.join(" "))),
        }
    }
    if again.is_empty() {
        return Ok(());
    }
    match review_items(llm, need, &again, &known_prompts).await? {
        Ok(second) => {
            let mut held: Vec<bool> = Vec::new();
            for (item, findings) in again.into_iter().zip(second) {
                if findings.is_sound() {
                    kept.push(item);
                    held.push(true);
                } else {
                    let drop = Dropped::of(&findings, &held);
                    held.push(drop.repeat);
                    dropped.push(drop);
                }
            }
        }
        Err(reason) => dropped.extend(again.iter().map(|_| Dropped::flawed(reason.clone()))),
    }
    Ok(())
}

/// Review one round's items: the sound ones are kept as written; each the
/// checks refused or review found findings on is rewritten once, concurrently,
/// and the rewrites are reviewed together. Returns the items kept and why the
/// others were dropped.
pub(super) async fn reviewed_round(
    llm: &dyn LLMPort,
    need: &AuthoringNeed,
    collection: &ReferenceCollection<'_>,
    written: Written,
    known_keys: &[RepeatKey],
    companies: &[String],
) -> Result<(Vec<AuthoredItem>, Vec<Dropped>)> {
    let background = Background::from_outcome(&need.outcome_title, &need.outcome_description);
    let (fresh, mut flawed, mut dropped) =
        screen_written(written, need.pass, known_keys, &background);
    let mut kept = Vec::new();
    review_fresh(llm, need, fresh, &mut flawed, &mut kept, &mut dropped).await?;
    if !flawed.is_empty() {
        repair_and_review(
            llm,
            need,
            collection,
            flawed,
            known_keys,
            &background,
            companies,
            &mut kept,
            &mut dropped,
        )
        .await?;
    }
    Ok((kept, dropped))
}
