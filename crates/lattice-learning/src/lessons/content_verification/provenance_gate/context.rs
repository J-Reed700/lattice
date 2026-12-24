//! The judgements the provenance gate reads for one verification pass:
//! overrides, relations, calibrated bars, each claim's profile, and each
//! supporting version's provenance, standing and ownership. A missing
//! judgement is made once with the lesson's model (§12) and saved, so later
//! re-decisions need no model (§18.3).
//! Design: docs/design/2026-10-18-source-provenance-and-trust.md §5, §12, §16;
//! docs/design/2026-10-21-claim-official-sources.md §4.3.

use super::{repository, SavedText, VersionFacts};
use crate::references::trust::{calibration, SqliteSourceTrustStore};
use lattice_core::application::ports::{LLMPort, SourceTrustStore, StoredJudgement};
use lattice_core::application::services::source_trust::{
    claim_profile_key, judge_ownership, judge_standing, ownership_key, profile_claims,
    standing_key, ClaimToProfile, OwnershipRequest, ProfileRequest, OWNERSHIP_POLICY,
    PREVIOUS_OWNERSHIP_POLICY,
};
use lattice_core::domain::provenance::{
    containment, effective_date, known_classes, markdown_links, shingles, trust_level, AddedBy,
    AuthorityAssessment, Chosen, ClaimProfile, ClaimSubject, ContentEvidence, EffectiveBars,
    InheritedTrust, Judged, LevelInputs, Origin, Overrides, ProvenanceRecord, Reason, ReasonCode,
    RelationEvidence, RelationKind, RelationTarget, SourceDates, SourceRelation,
    StandingAssessment, TrustLevel, POLICY,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use std::collections::HashMap;
use std::sync::Arc;

/// Milliseconds in a second: the library stores times in milliseconds, the
/// provenance domain in seconds.
const MILLIS_PER_SECOND: i64 = 1000;

/// The relations through which a version may inherit a level (§5 step 4).
const COPY_RELATIONS: [RelationKind; 4] = [
    RelationKind::CopyOf,
    RelationKind::ContainsCopyOf,
    RelationKind::ArchiveOf,
    RelationKind::CanonicalOf,
];

/// The course a lesson preparation job weighs its claims' support in.
#[derive(Clone)]
struct Course {
    database: Database,
    program_id: String,
    /// The course and lesson the judgements are asked about (§12).
    topic: String,
}

tokio::task_local! {
    static COURSE: Course;
}

/// Runs `future` with the provenance gate on for a course: inside it every
/// supported claim's support is weighed, and passages carry their source's
/// label. The lesson preparation job installs it beside research
/// (`research::run`); outside it, nothing is weighed and the claim ledger's
/// gate applies the quotation rule alone.
pub(crate) async fn with_trust<T>(
    database: Database,
    program_id: String,
    topic: String,
    future: impl std::future::Future<Output = T>,
) -> T {
    COURSE
        .scope(
            Course {
                database,
                program_id,
                topic,
            },
            future,
        )
        .await
}

tokio::task_local! {
    static OUTLINE_DATABASE: Database;
}

/// Turns the provenance gate on for the outline that `future` drafts or
/// repairs. The outline commands install it, as the lesson preparation job
/// installs [`with_trust`]; the course may not exist yet, so the outline's
/// review and repair loop opens the course's scope itself
/// ([`outline_trust`]). Outside it (unit tests) no outline is weighed.
pub async fn with_outline_trust<T>(
    database: Database,
    future: impl std::future::Future<Output = T>,
) -> T {
    OUTLINE_DATABASE.scope(database, future).await
}

/// Runs `future` in `program_id`'s trust scope when an outline command
/// turned the gate on; otherwise runs it as it is.
pub(crate) async fn outline_trust<T>(
    program_id: String,
    topic: String,
    future: impl std::future::Future<Output = T>,
) -> T {
    match OUTLINE_DATABASE.try_with(Clone::clone) {
        Ok(database) => with_trust(database, program_id, topic, future).await,
        Err(_) => future.await,
    }
}

fn course() -> Option<Course> {
    COURSE.try_with(Clone::clone).ok()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A judgement a cache-only read needed and the store does not hold.
fn not_judged(what: &str, origin: &str) -> AppError {
    AppError::NotFound(format!(
        "No saved {what} judgement for {origin}; re-deciding without a model cannot level it."
    ))
}

fn stored<T>(
    key: lattice_core::domain::provenance::JudgementKey,
    judged: Judged<T>,
) -> StoredJudgement<T> {
    StoredJudgement {
        key,
        value: judged.value,
        input_tokens: judged.input_tokens,
        output_tokens: judged.output_tokens,
        assessed_at: now(),
    }
}

/// One supporting version as the gate reads it, whatever the subject.
struct VersionRecord {
    source_id: String,
    added_by: AddedBy,
    acquired_at: i64,
    saved: Arc<SavedText>,
    /// `None` when capture recorded no provenance for the version.
    judged: Option<(ProvenanceRecord, StandingAssessment)>,
}

/// The judgements of one verification pass.
pub(crate) struct Judgements {
    store: SqliteSourceTrustStore,
    database: Database,
    program_id: String,
    topic: String,
    model: String,
    overrides: Overrides,
    relations: Vec<SourceRelation>,
    bars: EffectiveBars,
    /// Subject classes the user's site overrides name, so profiles reuse
    /// their wording and class matching stays exact.
    known_classes: Vec<String>,
    versions: HashMap<String, Arc<VersionRecord>>,
}

impl Judgements {
    /// The pass's judgements inside a preparation job; `None` elsewhere,
    /// where no provenance is stored.
    pub(in crate::lessons::content_verification) async fn open(
        llm: &dyn LLMPort,
    ) -> Result<Option<Self>> {
        let Some(course) = course() else {
            return Ok(None);
        };
        Self::load(course, llm.model_name()).await.map(Some)
    }

    /// The judgements already made for a course under `model`, with the
    /// course's overrides, relations and bars as they are now: what a trust
    /// change re-decides from. Nothing here calls a model; a judgement the
    /// store lacks is an error (`facts` with no model).
    pub(crate) async fn cached(database: Database, program_id: &str, model: &str) -> Result<Self> {
        let course = Course {
            database,
            program_id: program_id.to_owned(),
            topic: String::new(),
        };
        Self::load(course, model).await
    }

    async fn load(course: Course, model: &str) -> Result<Self> {
        let store = SqliteSourceTrustStore::new(course.database.clone());
        let overrides = store.overrides(&course.program_id).await?;
        let relations = store.relations(&course.program_id).await?;
        let bars = calibration::bars_of(&store.outcomes().await?);
        let known_classes = known_classes(&overrides.entries);
        Ok(Self {
            store,
            database: course.database,
            program_id: course.program_id,
            topic: course.topic,
            model: model.to_owned(),
            overrides,
            relations,
            bars,
            known_classes,
            versions: HashMap::new(),
        })
    }

    pub(in crate::lessons::content_verification) fn relations(&self) -> &[SourceRelation] {
        &self.relations
    }

    pub(in crate::lessons::content_verification) fn bars(&self) -> &EffectiveBars {
        &self.bars
    }

    /// The profile of each `(unit title, statement)`, in order: from the store,
    /// or judged one call per unit title for the claims it lacks (§12.3).
    pub(in crate::lessons::content_verification) async fn profiles(
        &mut self,
        llm: &dyn LLMPort,
        claims: &[(&str, &str)],
    ) -> Result<Vec<ClaimProfile>> {
        let mut known: HashMap<String, ClaimProfile> = HashMap::new();
        let mut missing: Vec<(&str, Vec<String>)> = Vec::new();
        for (title, statement) in claims {
            if known.contains_key(*statement) {
                continue;
            }
            let key = claim_profile_key(statement, &self.known_classes, &self.model);
            match self.store.claim_profile(&key).await? {
                Some(saved) => {
                    known.insert((*statement).to_owned(), saved.value);
                }
                None => {
                    let at = match missing.iter().position(|(held, _)| *held == *title) {
                        Some(at) => at,
                        None => {
                            missing.push((*title, Vec::new()));
                            missing.len() - 1
                        }
                    };
                    if let Some((_, unit_claims)) = missing.get_mut(at) {
                        if !unit_claims.iter().any(|claim| claim.as_str() == *statement) {
                            unit_claims.push((*statement).to_owned());
                        }
                    }
                }
            }
        }
        let (topic, known_classes) = (&self.topic, &self.known_classes);
        let (store, model) = (&self.store, &self.model);
        let tasks = missing
            .into_iter()
            .map(|(unit_title, statements)| async move {
                let to_profile: Vec<ClaimToProfile> = statements
                    .iter()
                    .map(|statement| ClaimToProfile {
                        statement: statement.clone(),
                    })
                    .collect();
                let judged = profile_claims(
                    llm,
                    &ProfileRequest {
                        unit_title,
                        course_topic: topic,
                        known_classes,
                        claims: &to_profile,
                    },
                )
                .await?;
                if judged.len() != statements.len() {
                    return Err(AppError::InternalError(
                        "The claim profile call answered for a different number of claims.".into(),
                    ));
                }
                let mut profiles = Vec::new();
                let mut rows = Vec::new();
                for (statement, judged) in statements.into_iter().zip(judged) {
                    profiles.push((statement.clone(), judged.value.clone()));
                    rows.push(stored(
                        claim_profile_key(&statement, known_classes, model),
                        judged,
                    ));
                }
                store.save_claim_profiles(&rows).await?;
                Ok::<_, AppError>(profiles)
            });
        let mut first_error = None;
        for outcome in futures::future::join_all(tasks).await {
            match outcome {
                Ok(profiles) => known.extend(profiles),
                Err(error) if first_error.is_none() => first_error = Some(error),
                Err(_) => {}
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        claims
            .iter()
            .map(|(_, statement)| {
                known.get(*statement).cloned().ok_or_else(|| {
                    AppError::InternalError("A claim was left without a profile.".into())
                })
            })
            .collect()
    }

    /// Judges at once the ownership of every distinct (origin, subject) pair
    /// that weighing `wanted`, each a subject and the versions cited for it,
    /// will ask for; the store then holds each answer. Waits for all and
    /// returns the first error.
    pub(in crate::lessons::content_verification) async fn owners(
        &mut self,
        llm: &dyn LLMPort,
        wanted: &[(Option<ClaimSubject>, Vec<String>)],
    ) -> Result<()> {
        let read: Vec<String> = wanted
            .iter()
            .flat_map(|(_, versions)| versions)
            .flat_map(|version| {
                let originals = self.relations.iter().filter_map(move |relation| {
                    match (&relation.to, relation.from == *version) {
                        (RelationTarget::Version(to), true)
                            if COPY_RELATIONS.contains(&relation.kind) =>
                        {
                            Some(to.clone())
                        }
                        _ => None,
                    }
                });
                std::iter::once(version.clone()).chain(originals)
            })
            .collect();
        self.load_versions(Some(llm), &read).await?;
        let mut seen = std::collections::HashSet::new();
        let mut pairs = Vec::new();
        for (subject, versions) in wanted {
            let Some(subject) = subject else {
                continue;
            };
            for version in versions {
                let record = self.version(Some(llm), version).await?;
                let Some((provenance, _)) = &record.judged else {
                    continue;
                };
                if provenance.origin.host.is_some()
                    && seen.insert((provenance.origin.key.0.clone(), subject.key.0.clone()))
                {
                    pairs.push((record.clone(), subject));
                }
            }
        }
        let this = &*self;
        let tasks = pairs.iter().map(|(record, subject)| async move {
            match &record.judged {
                Some((provenance, _)) => this
                    .authority(Some(llm), provenance, subject)
                    .await
                    .map(|_| ()),
                None => Ok(()),
            }
        });
        futures::future::join_all(tasks)
            .await
            .into_iter()
            .collect::<Result<Vec<()>>>()
            .map(|_| ())
    }

    /// The facts of each of `versions` for `profile`'s subject: the version's
    /// level from its standing, its ownership of the subject, its copy
    /// relations and the overrides (§5). With no `llm`, only judgements
    /// already stored are read, and a missing one is an error.
    pub(in crate::lessons::content_verification) async fn facts(
        &mut self,
        llm: Option<&dyn LLMPort>,
        versions: &[String],
        profile: &ClaimProfile,
    ) -> Result<HashMap<String, VersionFacts>> {
        let subject = profile.authority_subject();
        let mut facts = HashMap::new();
        for version in versions {
            let record = self.version(llm, version).await?;
            let inherited = self
                .inherited(llm, version, &record, subject.as_ref())
                .await?;
            let own = self
                .facts_of(llm, version, &record, subject.as_ref(), &inherited)
                .await?;
            facts.insert(version.clone(), own);
        }
        Ok(facts)
    }

    /// Levels a version may inherit through a copy relation to another
    /// version of the course, each that version's own level for the subject.
    async fn inherited(
        &mut self,
        llm: Option<&dyn LLMPort>,
        version: &str,
        record: &VersionRecord,
        subject: Option<&ClaimSubject>,
    ) -> Result<Vec<InheritedTrust>> {
        let copies: Vec<(String, RelationKind, Option<f64>)> = self
            .relations
            .iter()
            .filter(|relation| relation.from == version && COPY_RELATIONS.contains(&relation.kind))
            .filter_map(|relation| match &relation.to {
                RelationTarget::Version(to) => Some((
                    to.clone(),
                    relation.kind,
                    match relation.evidence {
                        RelationEvidence::Text { containment, .. } => Some(containment),
                        _ => None,
                    },
                )),
                RelationTarget::Url(_) => None,
            })
            .collect();
        let mut inherited = Vec::new();
        for (original, kind, measured) in copies {
            let source = self.version(llm, &original).await?;
            let contained = measured.unwrap_or_else(|| {
                containment(
                    &shingles(&source.saved.text, &POLICY),
                    &shingles(&record.saved.text, &POLICY),
                )
            });
            let level = self.facts_of(llm, &original, &source, subject, &[]).await?;
            inherited.push(InheritedTrust {
                of: original,
                of_origin: level.origin,
                relation: kind,
                level: level.trust.level,
                containment: contained,
            });
        }
        Ok(inherited)
    }

    async fn facts_of(
        &self,
        llm: Option<&dyn LLMPort>,
        version: &str,
        record: &VersionRecord,
        subject: Option<&ClaimSubject>,
        inherited: &[InheritedTrust],
    ) -> Result<VersionFacts> {
        let Some((provenance, standing)) = &record.judged else {
            return Ok(VersionFacts {
                origin: lattice_core::domain::provenance::OriginKey(format!("version:{version}")),
                trust: lattice_core::domain::provenance::Trust {
                    level: TrustLevel::Unknown,
                    reasons: vec![Reason::new(
                        ReasonCode::NoSignals,
                        "No provenance was recorded when this source was saved",
                    )],
                    override_: None,
                },
                dates: SourceDates {
                    acquired_at: record.acquired_at,
                    ..SourceDates::default()
                },
                added_by: record.added_by,
                saved: record.saved.clone(),
                owner_hints: Vec::new(),
            });
        };
        let relation = match subject {
            Some(subject) if provenance.origin.host.is_some() => {
                Some(self.authority(llm, provenance, subject).await?)
            }
            _ => None,
        };
        let trust = trust_level(&LevelInputs {
            program_id: &self.program_id,
            source_id: &record.source_id,
            origin: &provenance.origin,
            signals: &provenance.signals,
            standing,
            subject,
            relation: relation.as_ref(),
            inherited,
            overrides: &self.overrides,
            added_by: record.added_by,
            policy: &POLICY,
        });
        Ok(VersionFacts {
            origin: provenance.origin.key.clone(),
            trust,
            dates: provenance.signals.dates().cloned().unwrap_or(SourceDates {
                acquired_at: record.acquired_at,
                ..SourceDates::default()
            }),
            added_by: record.added_by,
            saved: record.saved.clone(),
            owner_hints: relation
                .map(|relation| relation.owner_origin_hints)
                .unwrap_or_default(),
        })
    }

    /// The stored ownership judgement of `provenance`'s origin for
    /// `subject` under `policy`.
    async fn saved_authority(
        &self,
        provenance: &ProvenanceRecord,
        subject: &ClaimSubject,
        policy: &str,
    ) -> Result<Option<AuthorityAssessment>> {
        let saved = self
            .store
            .authority(
                &self.program_id,
                &provenance.origin.key,
                &subject.key,
                policy,
                &self.model,
            )
            .await?;
        Ok(saved.map(|saved| saved.value))
    }

    /// Whether the version's origin owns `subject` (§12.2), judged once per
    /// course, origin and subject. With no `llm`, a judgement saved under the
    /// previous policy answers where the current one has none.
    async fn authority(
        &self,
        llm: Option<&dyn LLMPort>,
        provenance: &ProvenanceRecord,
        subject: &ClaimSubject,
    ) -> Result<AuthorityAssessment> {
        if let Some(saved) = self
            .saved_authority(provenance, subject, OWNERSHIP_POLICY)
            .await?
        {
            return Ok(saved);
        }
        let Some(llm) = llm else {
            return self
                .saved_authority(provenance, subject, PREVIOUS_OWNERSHIP_POLICY)
                .await?
                .ok_or_else(|| not_judged("ownership", &provenance.origin.key.0));
        };
        let request = OwnershipRequest {
            subject,
            origin: &provenance.origin,
            signals: &provenance.signals,
            course_topic: &self.topic,
        };
        let key = ownership_key(&request, &self.model);
        let judged = judge_ownership(llm, &request).await?;
        let value = judged.value.clone();
        self.store
            .save_authority(&self.program_id, &stored(key, judged))
            .await?;
        Ok(value)
    }

    /// A version's text, library facts, provenance and standing: read once
    /// per pass, the standing judged once per distinct signals (§12.1).
    async fn version(
        &mut self,
        llm: Option<&dyn LLMPort>,
        version: &str,
    ) -> Result<Arc<VersionRecord>> {
        if let Some(record) = self.versions.get(version) {
            return Ok(record.clone());
        }
        let record = self.build_version(llm, version).await?;
        self.versions.insert(version.to_owned(), record.clone());
        Ok(record)
    }

    /// Reads at once every one of `versions` this pass has not read yet, so
    /// the standings they lack are judged together; the first error is
    /// returned once all have finished.
    async fn load_versions(
        &mut self,
        llm: Option<&dyn LLMPort>,
        versions: &[String],
    ) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        let missing: Vec<&String> = versions
            .iter()
            .filter(|version| !self.versions.contains_key(*version) && seen.insert(*version))
            .collect();
        let this = &*self;
        let built = futures::future::join_all(missing.iter().map(|version| async move {
            this.build_version(llm, version)
                .await
                .map(|record| ((*version).clone(), record))
        }))
        .await;
        let mut first_error = None;
        for outcome in built {
            match outcome {
                Ok((version, record)) => {
                    self.versions.insert(version, record);
                }
                Err(error) if first_error.is_none() => first_error = Some(error),
                Err(_) => {}
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    async fn build_version(
        &self,
        llm: Option<&dyn LLMPort>,
        version: &str,
    ) -> Result<Arc<VersionRecord>> {
        let row = repository::version_row(&self.database, &self.program_id, version).await?;
        let added_by = AddedBy::from_column(&row.added_by).ok_or_else(|| {
            AppError::InternalError(format!("Unknown source origin \"{}\".", row.added_by))
        })?;
        let selection_note = row.selection_note;
        let text = row.full_text;
        let acquired_at = row.acquired_at;
        let provenance = self.store.provenance(version).await?;
        let links = provenance
            .as_ref()
            .map_or_else(|| markdown_links(&text), |record| record.links.clone());
        let saved = SavedText { text, links };
        let chosen = Chosen {
            by: added_by,
            note: selection_note,
        };
        let judged = match provenance {
            Some(provenance) => {
                let standing = self.standing(llm, &provenance, &saved, chosen).await?;
                Some((provenance, standing))
            }
            None => None,
        };
        Ok(Arc::new(VersionRecord {
            source_id: row.source_id,
            added_by,
            acquired_at: acquired_at / MILLIS_PER_SECOND,
            saved: Arc::new(saved),
            judged,
        }))
    }

    /// A version's standing (`source-standing-v2`): judged from its signals
    /// and the content evidence of its saved text and links, keyed by both.
    async fn standing(
        &self,
        llm: Option<&dyn LLMPort>,
        provenance: &ProvenanceRecord,
        saved: &SavedText,
        chosen: Chosen,
    ) -> Result<StandingAssessment> {
        let content = ContentEvidence::of(&saved.text, &saved.links, &provenance.origin, chosen);
        let key = standing_key(&provenance.signals, &content, &self.model);
        if let Some(saved) = self.store.standing(&key).await? {
            return Ok(saved.value);
        }
        let llm = llm.ok_or_else(|| not_judged("standing", &provenance.origin.key.0))?;
        let track_record = self.store.track_record(&provenance.origin.key).await?;
        let judged = judge_standing(llm, &provenance.signals, &content, track_record).await?;
        let value = judged.value.clone();
        self.store.save_standing(&stored(key, judged)).await?;
        Ok(value)
    }
}

/// The label each passage carries to the checker (§18.6) inside a trust
/// scope: the source's title, its registrable domain and its effective
/// date, so a passage is never read as another source's and its date is in
/// view. The level is not in it: it is relative to the claim's subject,
/// which the gate judges after the check, and it is context for the
/// checker, never its verdict. Outside a trust scope passages are unlabelled.
pub(in crate::lessons::content_verification) async fn passage_labels(
    references: &crate::reference_collection::ReferenceCollection<'_>,
) -> Result<HashMap<String, String>> {
    let Some(course) = course() else {
        return Ok(HashMap::new());
    };
    let records: HashMap<String, ProvenanceRecord> = SqliteSourceTrustStore::new(course.database)
        .program_provenance(&course.program_id)
        .await?
        .into_iter()
        .map(|record| (record.source_version_id.clone(), record))
        .collect();
    Ok(references
        .sources
        .iter()
        .map(|source| {
            let record = records.get(&source.id);
            let domain = record
                .and_then(|record| record.origin.registrable_domain.clone())
                .or_else(|| {
                    source
                        .url
                        .as_deref()
                        .and_then(|url| Origin::of_url(url).ok())
                        .and_then(|origin| origin.registrable_domain)
                });
            let date = record
                .and_then(|record| record.signals.dates())
                .and_then(|dates| effective_date(dates).at)
                .and_then(|at| chrono::DateTime::from_timestamp(at, 0))
                .map(|at| at.format("%Y-%m-%d").to_string());
            let label = std::iter::once(format!("From \"{}\"", source.title.trim()))
                .chain(domain)
                .chain(date.map(|date| format!("dated {date}")))
                .collect::<Vec<_>>()
                .join(" · ");
            (source.id.clone(), label)
        })
        .collect())
}
