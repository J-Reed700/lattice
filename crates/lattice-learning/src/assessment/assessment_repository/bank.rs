//! The course's item bank: what it holds per quiz requirement, what each quiz
//! still needs written, and storing what was written.
use super::unverified::unverified_candidates_in;
use super::{
    candidate_from_row, candidate_outcomes_in, decode, format_name, json,
    LearningAssessmentRepository, StoredCandidate, CANDIDATE_COLUMNS,
};
use crate::assessment::item_review::RepeatKey;
use crate::assessment_engine::{self as engine, LearningBlueprintRequirement, Shortfall};
use crate::assessment_generation::{
    AuthoredItem, AuthoringNeed, BankPass, MaterialPassage, StoredItem,
};
use crate::bank_writing::bank_steps;
use crate::content_verification::verified_text::CodeFences;
use crate::dto::{LearningQuizScopeDto, LearningQuizScopeKind};
use crate::lessons::claim_reviews::repository::waiting_questions_in;
use crate::persistence::now;
use crate::quiz_blueprints;
use crate::repository::verified_text::verified_block_bodies_in;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::persistence::{Database, WriteTx};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

/// Persisted review standing of a quiz candidate question in `learning_assessment_candidates`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateReviewStatus {
    Agreed,
    Disputed,
    Dropped,
    Reported,
}

impl CandidateReviewStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agreed => "agreed",
            Self::Disputed => "disputed",
            Self::Dropped => "dropped",
            Self::Reported => "reported",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "agreed" => Ok(Self::Agreed),
            "disputed" => Ok(Self::Disputed),
            "dropped" => Ok(Self::Dropped),
            "reported" => Ok(Self::Reported),
            other => Err(AppError::InvalidState(format!(
                "Unknown candidate review status: {other}"
            ))),
        }
    }
}

pub(crate) async fn candidate_review_status_in(
    connection: &mut SqliteConnection,
    candidate_id: &str,
) -> Result<Option<CandidateReviewStatus>> {
    let raw: Option<String> =
        sqlx::query_scalar("SELECT review_status FROM learning_assessment_candidates WHERE id=?")
            .bind(candidate_id)
            .fetch_optional(&mut *connection)
            .await?;
    raw.as_deref().map(CandidateReviewStatus::parse).transpose()
}

pub(crate) async fn set_candidate_review_status_in(
    tx: &mut WriteTx,
    candidate_id: &str,
    status: CandidateReviewStatus,
) -> Result<()> {
    sqlx::query("UPDATE learning_assessment_candidates SET review_status=? WHERE id=?")
        .bind(status.as_str())
        .bind(candidate_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) async fn mark_candidate_reported_in(
    tx: &mut WriteTx,
    candidate_id: &str,
    program_id: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE learning_assessment_candidates SET review_status=? WHERE id=? AND program_id=?",
    )
    .bind(CandidateReviewStatus::Reported.as_str())
    .bind(candidate_id)
    .bind(program_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Origin of a candidate row in `learning_assessment_candidates`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CandidateOrigin {
    Lesson,
    Bank,
    Migrated,
}

impl CandidateOrigin {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lesson => "lesson",
            Self::Bank => "bank",
            Self::Migrated => "migrated",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "lesson" => Ok(Self::Lesson),
            "bank" => Ok(Self::Bank),
            "migrated" => Ok(Self::Migrated),
            other => Err(AppError::InvalidState(format!(
                "Unknown candidate origin: {other}"
            ))),
        }
    }

    pub const fn is_lesson_own(self) -> bool {
        matches!(self, Self::Lesson | Self::Migrated)
    }
}

/// Scope for querying a lesson's own candidate questions (`origin IN ('lesson','migrated')`).
pub(crate) enum LessonQuestionScope<'a> {
    Program(&'a str),
    Lesson(&'a str),
}

/// One of a lesson's own questions in `learning_assessment_candidates`, ordered
/// by `rowid` with its 0-based `ordinal` within `lesson_id`.
pub(crate) struct LessonQuestionRow {
    pub id: String,
    pub lesson_id: String,
    pub ordinal: usize,
    pub review_status: CandidateReviewStatus,
}

/// Canonical SQL derivation of each lesson's own questions in deterministic
/// `rowid` order across all assessment/bank readers and claim sync.
pub(crate) async fn lesson_questions_in(
    connection: &mut SqliteConnection,
    scope: LessonQuestionScope<'_>,
) -> Result<Vec<LessonQuestionRow>> {
    let rows: Vec<(String, String, String)> = match scope {
        LessonQuestionScope::Program(program_id) => {
            sqlx::query_as(
                "SELECT id, lesson_id, review_status FROM learning_assessment_candidates \
             WHERE program_id=? AND origin IN ('lesson','migrated') AND lesson_id IS NOT NULL \
             ORDER BY rowid",
            )
            .bind(program_id)
            .fetch_all(&mut *connection)
            .await?
        }
        LessonQuestionScope::Lesson(lesson_id) => {
            sqlx::query_as(
                "SELECT id, lesson_id, review_status FROM learning_assessment_candidates \
             WHERE lesson_id=? AND origin IN ('lesson','migrated') \
             ORDER BY rowid",
            )
            .bind(lesson_id)
            .fetch_all(&mut *connection)
            .await?
        }
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    rows.into_iter()
        .map(|(id, lesson_id, status)| {
            let ordinal = *seen.entry(lesson_id.clone()).or_insert(0);
            if let Some(count) = seen.get_mut(&lesson_id) {
                *count += 1;
            }
            Ok(LessonQuestionRow {
                id,
                lesson_id,
                ordinal,
                review_status: CandidateReviewStatus::parse(&status)?,
            })
        })
        .collect()
}

/// Source version IDs referenced by `lesson_id`'s blocks and non-dropped own
/// questions (`origin IN ('lesson','migrated')`).
pub(crate) async fn lesson_question_source_ids_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
) -> Result<Vec<String>> {
    let mut source_ids = Vec::new();
    for row in sqlx::query(
        "SELECT source_ids_json FROM learning_blocks WHERE lesson_id=? \
         UNION ALL \
         SELECT source_version_ids_json AS source_ids_json \
         FROM learning_assessment_candidates \
         WHERE lesson_id=? AND origin IN ('lesson','migrated') AND review_status<>'dropped'",
    )
    .bind(lesson_id)
    .bind(lesson_id)
    .fetch_all(&mut *connection)
    .await?
    {
        let ids: Vec<String> = decode(row.get("source_ids_json"))?;
        source_ids.extend(ids);
    }
    Ok(source_ids)
}

/// Resolves ungrounded external company names once for `program_id`.
pub(crate) async fn program_companies_on(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<Vec<String>> {
    let program = crate::repository::LearningRepository::get_on(connection, program_id).await?;
    Ok(crate::lessons::company_framing::ungrounded_companies(
        &[&program.summary.goal, &program.prior_knowledge],
        &program.sources,
    ))
}

/// An item on its way into the bank.
#[derive(Debug, Clone)]
pub struct BankItem {
    pub item: StoredItem,
    pub source_quote: String,
    pub lesson_id: Option<String>,
    /// `lesson` for the lesson's own reviewed questions, `bank` for items
    /// written for a quiz.
    pub origin: &'static str,
    /// `agreed` for items forms may draw, `dropped` for a lesson question the
    /// bank's checks reject, kept so the lesson's questions keep their places.
    pub review_status: CandidateReviewStatus,
}

impl From<AuthoredItem> for BankItem {
    fn from(authored: AuthoredItem) -> Self {
        Self {
            item: authored.candidate,
            source_quote: authored.source_quote,
            lesson_id: authored.lesson_id,
            origin: CandidateOrigin::Bank.as_str(),
            review_status: CandidateReviewStatus::Agreed,
        }
    }
}

/// A stable content token: same format, stem and options, same item.
pub(crate) fn content_hash(item: &StoredItem) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format_name(item.format));
    hasher.update([0]);
    hasher.update(engine::normalize_answer(&item.prompt));
    for option in item.left.iter().chain(&item.options) {
        hasher.update([0]);
        hasher.update(engine::normalize_answer(option));
    }
    format!("{:x}", hasher.finalize())
}

/// Store items, skipping any generated item the bank already holds (same
/// content). A lesson's own
/// question is always stored in its place: one whose content the program
/// already holds is stored `dropped`, its token salted by its ID. Returns how
/// many were stored.
pub(crate) async fn insert_bank_items_in(
    tx: &mut WriteTx,
    program_id: &str,
    items: &[BankItem],
    author_model: Option<&str>,
) -> Result<usize> {
    let mut stored = 0;
    for entry in items {
        let item = &entry.item;
        let Some(outcome) = item.outcome_ids.first() else {
            continue;
        };
        let mut hash = content_hash(item);
        let mut review_status = entry.review_status.as_str();
        let id_taken: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM learning_assessment_candidates WHERE program_id=? AND id=?",
        )
        .bind(program_id)
        .bind(&item.id)
        .fetch_optional(&mut **tx)
        .await?;
        if id_taken.is_some() {
            continue;
        }
        let repeated: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM learning_assessment_candidates WHERE program_id=? AND content_sha256=?",
        )
        .bind(program_id)
        .bind(&hash)
        .fetch_optional(&mut **tx)
        .await?;
        let origin = CandidateOrigin::parse(entry.origin)?;
        if repeated.is_some() {
            if !origin.is_lesson_own() {
                continue;
            }
            hash = sha256_hex(format!("{hash}\0{}", item.id));
            review_status = CandidateReviewStatus::Dropped.as_str();
        }
        sqlx::query("INSERT INTO learning_assessment_candidates(id,program_id,outcome_id,format,difficulty,prompt,options_json,artifact_kind,rubric_json,source_version_ids_json,authored_by,author_model,content_sha256,created_at,review_status,origin,lesson_id,source_quote,left_items_json) VALUES(?,?,?,?,?,?,?,NULL,?,?,'model',?,?,?,?,?,?,?,?)")
            .bind(&item.id)
            .bind(program_id)
            .bind(outcome)
            .bind(format_name(item.format))
            .bind(i64::from(item.difficulty))
            .bind(&item.prompt)
            .bind(json(&item.options)?)
            .bind(json(&item.rubric)?)
            .bind(json(&item.source_version_ids)?)
            .bind(author_model)
            .bind(&hash)
            .bind(now())
            .bind(review_status)
            .bind(origin.as_str())
            .bind(&entry.lesson_id)
            .bind(&entry.source_quote)
            .bind(json(&item.left)?)
            .execute(&mut **tx)
            .await?;
        for outcome in &item.outcome_ids {
            sqlx::query("INSERT OR IGNORE INTO learning_assessment_candidate_outcomes(candidate_id,outcome_id) VALUES(?,?)")
                .bind(&item.id)
                .bind(outcome)
                .execute(&mut **tx)
                .await?;
        }
        sqlx::query("INSERT INTO learning_assessment_answer_keys(candidate_id,explanation,key_json,distractor_rationales_json) VALUES(?,?,?,?)")
            .bind(&item.id)
            .bind(&item.explanation)
            .bind(json(&item.key)?)
            .bind(json(&item.distractor_rationales)?)
            .execute(&mut **tx)
            .await?;
        stored += 1;
    }
    Ok(stored)
}

/// How a quiz's requirements stand in the bank.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct BankState {
    /// A form can be built from the bank.
    pub ready: bool,
    pub size: usize,
    pub fresh: usize,
    /// Three forms' worth (section 5.2).
    pub target: usize,
    /// Per requirement: items that can fill it, and how many of those are unseen.
    pub per_requirement: Vec<(usize, usize)>,
    /// The first requirement a form cannot fill from its outcome's items; None when a form can be built or there are no requirements.
    pub shortfall: Option<Shortfall>,
}

pub(crate) fn bank_state(
    requirements: &[LearningBlueprintRequirement],
    bank: &[StoredCandidate],
    exposed: &HashSet<String>,
) -> BankState {
    let mut all = HashSet::new();
    let mut fresh = HashSet::new();
    let mut per_requirement = Vec::new();
    for requirement in requirements {
        let eligible: Vec<&StoredCandidate> = bank
            .iter()
            .filter(|c| engine::eligible_for(&c.candidate, requirement))
            .collect();
        let unseen = eligible
            .iter()
            .filter(|c| !exposed.contains(&c.candidate.id))
            .count();
        for c in &eligible {
            all.insert(c.candidate.id.clone());
            if !exposed.contains(&c.candidate.id) {
                fresh.insert(c.candidate.id.clone());
            }
        }
        per_requirement.push((eligible.len(), unseen));
    }
    let shortfall = engine::form_items(
        requirements,
        &bank.iter().map(|c| &c.candidate).collect::<Vec<_>>(),
        exposed,
    )
    .err();
    BankState {
        ready: !requirements.is_empty() && shortfall.is_none(),
        shortfall,
        size: all.len(),
        fresh: fresh.len(),
        target: requirements.iter().map(|r| r.bank_target()).sum(),
        per_requirement,
    }
}

impl LearningAssessmentRepository {
    /// The bank's agreed items: what forms may draw from, less a lesson question
    /// whose check finding still waits for the user.
    pub(crate) async fn bank_in(
        connection: &mut SqliteConnection,
        program_id: &str,
    ) -> Result<Vec<StoredCandidate>> {
        let outcomes = candidate_outcomes_in(connection, program_id).await?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!("SELECT {CANDIDATE_COLUMNS} FROM learning_assessment_candidates c JOIN learning_assessment_answer_keys k ON k.candidate_id=c.id WHERE c.program_id=? AND c.review_status='agreed' ORDER BY c.id")))
            .bind(program_id)
            .fetch_all(&mut *connection)
            .await?;
        let waiting = waiting_questions_in(connection, program_id).await?;
        let mut held_back = Box::pin(unverified_candidates_in(connection, program_id)).await?;
        if !waiting.is_empty() {
            for question in
                lesson_questions_in(connection, LessonQuestionScope::Program(program_id)).await?
            {
                if waiting.contains(&(question.lesson_id, question.ordinal)) {
                    held_back.insert(question.id);
                }
            }
        }
        rows.iter()
            .filter(|row| !held_back.contains(&row.get::<String, _>("id")))
            .map(|row| {
                let id: String = row.get("id");
                candidate_from_row(row, outcomes.get(&id).cloned().unwrap_or_default())
            })
            .collect()
    }

    /// Items the learner has already seen in a submitted or paused form.
    pub(crate) async fn exposed_in(
        connection: &mut SqliteConnection,
        program_id: &str,
    ) -> Result<HashSet<String>> {
        Ok(sqlx::query_scalar::<_, String>("SELECT i.candidate_id FROM learning_assessment_form_items i JOIN learning_assessment_forms f ON f.id=i.form_id WHERE f.program_id=? AND f.status IN ('submitted','interrupted')")
            .bind(program_id)
            .fetch_all(&mut *connection)
            .await?
            .into_iter()
            .collect())
    }

    /// A lesson's blocks as authoring material, with unverified/`no_source`
    /// sentences removed so quiz authoring never builds answer keys on them.
    pub(crate) async fn lesson_material_in(
        connection: &mut SqliteConnection,
        lesson_id: &str,
    ) -> Result<Vec<MaterialPassage>> {
        let rows = sqlx::query("SELECT b.ordinal,b.title,b.body,b.source_ids_json,l.title lesson_title FROM learning_blocks b JOIN learning_lessons l ON l.id=b.lesson_id WHERE b.lesson_id=? ORDER BY b.ordinal")
            .bind(lesson_id)
            .fetch_all(&mut *connection)
            .await?;
        let ordinals_and_bodies: Vec<(usize, String)> = rows
            .iter()
            .enumerate()
            .map(|(fallback, row)| {
                let ordinal = usize::try_from(row.get::<i64, _>("ordinal")).unwrap_or(fallback);
                (ordinal, row.get("body"))
            })
            .collect();
        let verified_bodies = verified_block_bodies_in(
            connection,
            lesson_id,
            &ordinals_and_bodies,
            CodeFences::Strip,
        )
        .await?;
        rows.into_iter()
            .zip(verified_bodies)
            .map(|(row, body)| {
                Ok(MaterialPassage {
                    lesson_title: row.get("lesson_title"),
                    title: row.get("title"),
                    text: body,
                    source_version_ids: decode(row.get("source_ids_json"))?,
                })
            })
            .filter(|p: &Result<MaterialPassage>| {
                p.as_ref().map_or(true, |p| !p.text.trim().is_empty())
            })
            .collect()
    }

    /// A lesson's own reviewed questions that are in the bank.
    pub(crate) async fn lesson_seeds_in(
        connection: &mut SqliteConnection,
        program_id: &str,
        lesson_id: &str,
    ) -> Result<Vec<StoredItem>> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!("SELECT {CANDIDATE_COLUMNS} FROM learning_assessment_candidates c JOIN learning_assessment_answer_keys k ON k.candidate_id=c.id WHERE c.program_id=? AND c.lesson_id=? AND c.origin IN ('lesson','migrated') AND c.review_status='agreed' ORDER BY c.id")))
            .bind(program_id)
            .bind(lesson_id)
            .fetch_all(&mut *connection)
            .await?;
        let waiting = waiting_questions_in(connection, program_id).await?;
        let mut held_back = Box::pin(unverified_candidates_in(connection, program_id)).await?;
        if !waiting.is_empty() {
            for question in
                lesson_questions_in(connection, LessonQuestionScope::Lesson(lesson_id)).await?
            {
                if waiting.contains(&(question.lesson_id, question.ordinal)) {
                    held_back.insert(question.id);
                }
            }
        }
        rows.iter()
            .filter(|row| !held_back.contains(&row.get::<String, _>("id")))
            .map(|row| candidate_from_row(row, vec![]).map(|c| c.candidate.into()))
            .collect()
    }

    /// Needs, program-level ungrounded company names, and typed repeat keys per outcome.
    pub(crate) async fn bank_plan(
        database: &Database,
        program_id: &str,
        scope: &LearningQuizScopeDto,
        top_up: bool,
    ) -> Result<BankAuthoringPlan> {
        let mut tx = database.begin_write().await?;
        let (needs, bank) = Box::pin(Self::bank_needs_with_bank_in(
            &mut tx, program_id, scope, top_up,
        ))
        .await?;
        let companies = if needs.is_empty() {
            Vec::new()
        } else {
            program_companies_on(&mut tx, program_id).await?
        };
        tx.commit().await?;
        let mut held_keys: HashMap<String, Vec<RepeatKey>> = HashMap::new();
        for stored in &bank {
            let key = RepeatKey::of(&stored.candidate);
            for outcome_id in &stored.candidate.outcome_ids {
                held_keys
                    .entry(outcome_id.clone())
                    .or_default()
                    .push(key.clone());
            }
        }
        Ok(BankAuthoringPlan {
            needs,
            companies,
            held_keys,
        })
    }

    /// [`Self::bank_needs_in`] as a unit of work of its own: working out a
    /// need stores the outcomes and the blueprint revision it reads.
    #[cfg(test)]
    pub(crate) async fn bank_needs(
        database: &Database,
        program_id: &str,
        scope: &LearningQuizScopeDto,
        top_up: bool,
    ) -> Result<Vec<AuthoringNeed>> {
        let mut tx = database.begin_write().await?;
        let needs = Box::pin(Self::bank_needs_in(&mut tx, program_id, scope, top_up)).await?;
        tx.commit().await?;
        Ok(needs)
    }

    /// The first requirement a quiz's first form cannot fill from the bank, with the items that could fill it;
    /// None when a form can be built or the quiz has no requirements yet.
    pub async fn first_form_shortfall(
        database: &Database,
        program_id: &str,
        scope: &LearningQuizScopeDto,
    ) -> Result<Option<Shortfall>> {
        let mut tx = database.begin_write().await?;
        Self::ensure_outcomes(&mut tx, program_id).await?;
        let Some((blueprint, _)) =
            quiz_blueprints::ensure_blueprint_in(&mut tx, program_id, scope).await?
        else {
            tx.commit().await?;
            return Ok(None);
        };
        let requirements = quiz_blueprints::requirements_in(&mut tx, &blueprint).await?;
        let bank = Box::pin(Self::bank_in(&mut tx, program_id)).await?;
        tx.commit().await?;
        Ok(bank_state(&requirements, &bank, &HashSet::new()).shortfall)
    }

    /// [`insert_bank_items_in`] as a unit of work of its own.
    pub(crate) async fn insert_bank_items(
        database: &Database,
        program_id: &str,
        items: &[BankItem],
        author_model: Option<&str>,
    ) -> Result<usize> {
        let mut tx = database.begin_write().await?;
        let stored = insert_bank_items_in(&mut tx, program_id, items, author_model).await?;
        tx.commit().await?;
        Ok(stored)
    }

    /// What a quiz still needs written. Not a top-up: per requirement, up to three forms' worth, planned by
    /// [`bank_steps`] as the first form's worth of every requirement and then the rest, the lesson's own needs first
    /// within each pass. With `top_up`, one more form's worth wherever fewer unseen items remain than a form asks.
    /// Empty when the quiz has nothing to ask yet or its bank is full.
    pub(crate) async fn bank_needs_in(
        tx: &mut WriteTx,
        program_id: &str,
        scope: &LearningQuizScopeDto,
        top_up: bool,
    ) -> Result<Vec<AuthoringNeed>> {
        let (needs, _) =
            Box::pin(Self::bank_needs_with_bank_in(tx, program_id, scope, top_up)).await?;
        Ok(needs)
    }

    async fn bank_needs_with_bank_in(
        tx: &mut WriteTx,
        program_id: &str,
        scope: &LearningQuizScopeDto,
        top_up: bool,
    ) -> Result<(Vec<AuthoringNeed>, Vec<StoredCandidate>)> {
        Self::ensure_outcomes(tx, program_id).await?;
        let Some((blueprint, _)) =
            quiz_blueprints::ensure_blueprint_in(tx, program_id, scope).await?
        else {
            return Ok((vec![], vec![]));
        };
        let requirements = quiz_blueprints::requirements_in(tx, &blueprint).await?;
        let bank = Box::pin(Self::bank_in(tx, program_id)).await?;
        let exposed = Self::exposed_in(tx, program_id).await?;
        let state = bank_state(&requirements, &bank, &exposed);
        let steps: Vec<(usize, usize, BankPass)> = if top_up {
            requirements
                .iter()
                .zip(&state.per_requirement)
                .enumerate()
                .filter(|(_, (requirement, (_, unseen)))| *unseen < requirement.count)
                .map(|(index, (requirement, _))| (index, requirement.count, BankPass::Retakes))
                .collect()
        } else {
            let held: Vec<usize> = state
                .per_requirement
                .iter()
                .map(|(held, _)| *held)
                .collect();
            bank_steps(&requirements, &held)
        };
        let mut writable: HashMap<usize, NeedSource> = HashMap::new();
        let mut needs = Vec::new();
        for (index, count, pass) in steps {
            let Some(requirement) = requirements.get(index) else {
                continue;
            };
            let source = match writable.entry(index) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(unknown) => {
                    let Some(source) =
                        Box::pin(Self::need_source_in(tx, program_id, requirement)).await?
                    else {
                        continue;
                    };
                    unknown.insert(source)
                }
            };
            needs.push(AuthoringNeed {
                requirement: requirement.clone(),
                outcome_title: source.title.clone(),
                outcome_description: source.description.clone(),
                lesson_id: source.lesson_id.clone(),
                count,
                pass,
                material: source.material.clone(),
                existing_prompts: bank
                    .iter()
                    .filter(|c| c.candidate.outcome_ids.contains(&requirement.outcome_id))
                    .map(|c| RepeatKey::of(&c.candidate).describe())
                    .collect(),
            });
        }
        // Module and course banks reuse lesson items; only what is missing is
        // written, the first forms come first, and within each pass the lesson
        // scope's own needs come first.
        if scope.kind != LearningQuizScopeKind::Lesson {
            needs.sort_by_key(|n| (n.pass, n.lesson_id.is_none()));
        }
        Ok((needs, bank))
    }

    /// What a requirement's items are written from: its outcome and the lesson text under it; None when no
    /// prepared lesson text exists yet.
    async fn need_source_in(
        tx: &mut WriteTx,
        program_id: &str,
        requirement: &LearningBlueprintRequirement,
    ) -> Result<Option<NeedSource>> {
        let outcome = sqlx::query("SELECT title,description,module_id,lesson_id FROM learning_outcome_definitions WHERE id=? AND program_id=?")
            .bind(&requirement.outcome_id)
            .bind(program_id)
            .fetch_one(&mut **tx)
            .await?;
        let lesson_id: Option<String> = outcome.get("lesson_id");
        let lessons: Vec<String> = match (&lesson_id, outcome.get::<Option<String>, _>("module_id")) {
            (Some(lesson), _) => vec![lesson.clone()],
            (None, Some(module)) => sqlx::query_scalar("SELECT id FROM learning_lessons WHERE program_id=? AND module_id=? AND preparation='ready' ORDER BY ordinal")
                .bind(program_id)
                .bind(module)
                .fetch_all(&mut **tx)
                .await?,
            (None, None) => vec![],
        };
        let mut material = Vec::new();
        for lesson in &lessons {
            material.extend(Box::pin(Self::lesson_material_in(tx, lesson)).await?);
        }
        if material.is_empty() {
            return Ok(None);
        }
        Ok(Some(NeedSource {
            title: outcome.get("title"),
            description: outcome.get("description"),
            lesson_id,
            material,
        }))
    }
}

/// Authoring needs plus program-wide company context and typed held repeat keys.
pub(crate) struct BankAuthoringPlan {
    pub needs: Vec<AuthoringNeed>,
    pub companies: Vec<String>,
    pub held_keys: HashMap<String, Vec<RepeatKey>>,
}

/// What one requirement's needs are written from.
struct NeedSource {
    title: String,
    description: String,
    lesson_id: Option<String>,
    material: Vec<MaterialPassage>,
}

/// A bank question carrying a verbatim quote from a lesson's sections.
pub(crate) struct QuotedQuestion {
    pub id: String,
    pub prompt: String,
    pub source_quote: String,
}

/// Active questions for `lesson_id` whose `source_quote` came from the lesson.
pub(crate) async fn quoted_questions_in(
    connection: &mut SqliteConnection,
    lesson_id: &str,
) -> Result<Vec<QuotedQuestion>> {
    let rows = sqlx::query(
        "SELECT id, prompt, source_quote \
         FROM learning_assessment_candidates \
         WHERE lesson_id=? AND source_quote<>'' AND review_status<>'dropped' \
         ORDER BY rowid",
    )
    .bind(lesson_id)
    .fetch_all(&mut *connection)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| QuotedQuestion {
            id: row.get("id"),
            prompt: row.get("prompt"),
            source_quote: row.get("source_quote"),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use crate::assessment_engine::{
        build_assessment_form, LearningAssessmentBlueprint, LearningAssessmentCandidate,
        LearningAssessmentKey, LearningAssessmentPurpose, LearningFeedbackTiming,
        LearningItemFormat,
    };
    use lattice_core::shared::error::AppError;

    fn requirement(outcome: u128, count: usize) -> LearningBlueprintRequirement {
        LearningBlueprintRequirement {
            outcome_id: uuid::Uuid::from_u128(outcome).to_string(),
            format: LearningItemFormat::SingleChoice,
            count,
            difficulty_min: 2,
            difficulty_max: 4,
        }
    }

    fn stored(seed: u128) -> StoredCandidate {
        StoredCandidate {
            candidate: LearningAssessmentCandidate {
                id: uuid::Uuid::from_u128(seed).to_string(),
                outcome_ids: vec![
                    uuid::Uuid::from_u128(2).to_string(),
                    uuid::Uuid::from_u128(3).to_string(),
                ],
                format: LearningItemFormat::SingleChoice,
                difficulty: 3,
                prompt: format!("Which shelf takes parcel {seed}?"),
                options: vec!["Left".into(), "Middle".into(), "Right".into()],
                left: vec![],
                source_version_ids: vec![],
                rubric: vec![],
                key: LearningAssessmentKey::Choice(1),
                explanation: "The middle shelf.".into(),
                distractor_rationales: vec![],
            },
            artifact_kind: None,
            source_quote: String::new(),
        }
    }

    #[test]
    fn a_bank_is_ready_only_when_a_form_can_be_built_from_it() {
        let requirements = vec![requirement(2, 2), requirement(3, 1)];
        let bank = vec![stored(10), stored(11)];
        let blueprint = LearningAssessmentBlueprint {
            id: uuid::Uuid::from_u128(1).to_string(),
            purpose: LearningAssessmentPurpose::Checkpoint,
            title: "Parcels".into(),
            instructions: "Answer each question.".into(),
            expected_minutes: 5,
            allowed_aids: vec![],
            feedback_timing: LearningFeedbackTiming::AfterSubmission,
            requirements: requirements.clone(),
        };
        let candidates: Vec<LearningAssessmentCandidate> =
            bank.iter().map(|c| c.candidate.clone()).collect();

        let state = bank_state(&requirements, &bank, &HashSet::new());
        let form = build_assessment_form(
            &blueprint,
            &candidates,
            &HashSet::new(),
            uuid::Uuid::new_v4().to_string(),
            0,
        );

        assert!(
            matches!(form, Err(AppError::InvalidState(_))),
            "the form was built or refused for another reason: {form:?}"
        );
        assert!(!state.ready, "{state:?}");
    }

    #[test]
    fn a_bank_short_of_one_format_is_ready_when_the_outcome_has_items_enough() {
        let mut asked = requirement(2, 1);
        asked.format = LearningItemFormat::TrueFalse;
        let requirements = vec![requirement(2, 2), asked];
        let bank = vec![stored(10), stored(11), stored(12)];
        let blueprint = LearningAssessmentBlueprint {
            id: uuid::Uuid::from_u128(1).to_string(),
            purpose: LearningAssessmentPurpose::Checkpoint,
            title: "Parcels".into(),
            instructions: "Answer each question.".into(),
            expected_minutes: 5,
            allowed_aids: vec![],
            feedback_timing: LearningFeedbackTiming::AfterSubmission,
            requirements: requirements.clone(),
        };
        let candidates: Vec<LearningAssessmentCandidate> =
            bank.iter().map(|c| c.candidate.clone()).collect();

        let state = bank_state(&requirements, &bank, &HashSet::new());
        let form = build_assessment_form(
            &blueprint,
            &candidates,
            &HashSet::new(),
            uuid::Uuid::new_v4().to_string(),
            0,
        );

        assert!(state.ready, "{state:?}");
        assert_eq!(state.shortfall, None);
        assert_eq!(form.unwrap().items.len(), 3);
    }
}
