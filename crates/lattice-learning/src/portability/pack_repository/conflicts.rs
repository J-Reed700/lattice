//! What stands between a pack and this computer: a different database
//! schema, the course already being here, a replacement that cannot go
//! ahead, and records another course owns. Every conflict says which
//! policies clear it, so the renderer never re-derives these rules.
use super::{
    entries::CheckedPack,
    guards::active_job_exists,
    guards::PREPARING,
    invalid, parse,
    records::PreviewRecord,
    replacement::{replace_warnings, unrecoverable_reason},
    validate_uuid,
};
use crate::{
    dto::LearningProgramDto,
    pack::{sections::PROGRAM_ENTRY, DecodedLearningPack},
    portability_dto::{
        ExistingAction, LearningPackChangeDto, LearningPackConflictDto, LearningPackConflictKind,
        LearningPackConflictPolicy,
    },
};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use sqlx::{Row, SqliteConnection};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

impl LearningPackConflictKind {
    /// The policies under which a conflict of this kind goes away, most
    /// preferred first.
    pub fn clears_with(self) -> Vec<LearningPackConflictPolicy> {
        LearningPackConflictPolicy::ALL
            .into_iter()
            .filter(|policy| match self {
                Self::PackSchema => false,
                Self::Program => policy.on_existing() != ExistingAction::Block,
                // Raised only against a course that is here, so a policy
                // that stops at that course does not get past them either.
                Self::ProgramHistory | Self::ProgramJobs => {
                    policy.on_existing() == ExistingAction::Keep
                }
                Self::Module | Self::Lesson | Self::Record => policy.remaps_ids(),
            })
            .collect()
    }
}

fn conflict(
    kind: LearningPackConflictKind,
    existing_id: Option<String>,
    existing_title: Option<String>,
    reason: Option<String>,
) -> LearningPackConflictDto {
    LearningPackConflictDto {
        kind,
        existing_id,
        existing_title,
        reason,
        clears_with: kind.clears_with(),
    }
}

/// True when any conflict stands under `policy`.
pub(super) fn blocks(
    conflicts: &[LearningPackConflictDto],
    policy: LearningPackConflictPolicy,
) -> bool {
    conflicts
        .iter()
        .any(|conflict| !conflict.clears_with.contains(&policy))
}

/// An identifier a section would write, and how to find the course that
/// owns it here. Sections state claims without touching the database; the
/// scan runs them.
pub(super) struct IdClaim {
    kind: LearningPackConflictKind,
    /// Claims in one namespace are checked once per identifier.
    namespace: &'static str,
    /// Selects the owning program's ID first, and may select its `title`.
    owner_sql: Cow<'static, str>,
    id: String,
    title: Option<String>,
}

impl IdClaim {
    /// A record whose table names its program in `program_id`. The table
    /// and column are constants from the section rows, never pack input.
    pub(super) fn column(
        table: &'static str,
        column: &'static str,
        id: &str,
        title: Option<&str>,
    ) -> Self {
        Self {
            kind: LearningPackConflictKind::Record,
            namespace: table,
            owner_sql: Cow::Owned(format!(
                "SELECT {column} AS claimed_id, program_id FROM {table} WHERE {column} IN (SELECT value FROM json_each(?))"
            )),
            id: id.into(),
            title: title.map(str::to_owned),
        }
    }

    /// A record owned through another table, or a curriculum record whose
    /// query also selects its local `title`. The SQL must select
    /// `(claimed_id, owner_program_id [, title])` filtered by
    /// `IN (SELECT value FROM json_each(?))`.
    pub(super) fn owned_by(
        kind: LearningPackConflictKind,
        namespace: &'static str,
        owner_sql: &'static str,
        id: &str,
    ) -> Self {
        Self {
            kind,
            namespace,
            owner_sql: Cow::Borrowed(owner_sql),
            id: id.into(),
            title: None,
        }
    }
}

/// Evaluate all deduplicated claims in batched `json_each(?)` queries grouped
/// by `owner_sql`, preserving each claim's original report order.
async fn scan_claim_conflicts(
    connection: &mut SqliteConnection,
    program_id: &str,
    claims: &[IdClaim],
) -> Result<Vec<LearningPackConflictDto>> {
    let mut seen = HashSet::new();
    let mut unique: Vec<&IdClaim> = Vec::new();
    for claim in claims {
        if seen.insert((claim.namespace, claim.id.as_str())) {
            unique.push(claim);
        }
    }
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    let mut group_index: HashMap<&str, usize> = HashMap::new();
    for (idx, claim) in unique.iter().enumerate() {
        let sql = claim.owner_sql.as_ref();
        if let Some(&pos) = group_index.get(sql) {
            if let Some((_, indices)) = groups.get_mut(pos) {
                indices.push(idx);
            }
        } else {
            let pos = groups.len();
            group_index.insert(sql, pos);
            groups.push((sql, vec![idx]));
        }
    }
    let mut found: Vec<Option<LearningPackConflictDto>> = vec![None; unique.len()];
    for (sql, indices) in groups {
        let ids: Vec<&str> = indices
            .iter()
            .filter_map(|&idx| unique.get(idx).map(|claim| claim.id.as_str()))
            .collect();
        let ids_json = serde_json::to_string(&ids)
            .map_err(|e| lattice_core::shared::error::AppError::Serialization(e.to_string()))?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&ids_json)
            .fetch_all(&mut *connection)
            .await?;
        let mut owners: HashMap<String, (String, Option<String>)> = HashMap::new();
        for row in rows {
            let claimed_id: String = row.try_get(0)?;
            let owner: String = row.try_get(1)?;
            let title = row.try_get::<String, _>("title").ok();
            // Keep first non-self owner if multiple rows match the same claimed_id.
            let entry = owners
                .entry(claimed_id)
                .or_insert((owner.clone(), title.clone()));
            if entry.0 == program_id && owner != program_id {
                *entry = (owner, title);
            }
        }
        for idx in indices {
            let Some(claim) = unique.get(idx) else {
                continue;
            };
            if let Some((owner, row_title)) = owners.get(&claim.id) {
                if owner != program_id {
                    let title = row_title.clone().or_else(|| claim.title.clone());
                    if let Some(slot) = found.get_mut(idx) {
                        *slot = Some(conflict(claim.kind, Some(claim.id.clone()), title, None));
                    }
                }
            }
        }
    }
    Ok(found.into_iter().flatten().collect())
}

/// Everything a preview reports about importing `program` under `policy`:
/// the course itself, then every record another course owns. A copy remaps
/// every identifier, so its claims are read for validation only.
pub(super) async fn scan(
    database: &Database,
    program: &LearningProgramDto,
    policy: LearningPackConflictPolicy,
    checked: CheckedPack,
) -> Result<PreviewRecord> {
    let mut read = database.begin_read().await?;
    let id = &program.summary.id;
    let local_title: Option<String> =
        sqlx::query_scalar("SELECT title FROM learning_programs WHERE id=?")
            .bind(id)
            .fetch_optional(&mut *read)
            .await?;
    let mut conflicts = Vec::new();
    let mut warnings = checked.warnings;
    let mut action = "import";
    match (local_title, policy.on_existing()) {
        (None, ExistingAction::Replace) => action = "create",
        (None, _) => {}
        (Some(title), ExistingAction::Replace) => {
            conflicts.extend(replace_conflicts(&mut read, id, &title).await?);
            warnings.extend(replace_warnings(&mut read, id).await?);
        }
        (Some(title), _) => conflicts.push(conflict(
            LearningPackConflictKind::Program,
            Some(id.clone()),
            Some(title),
            None,
        )),
    }
    if !policy.remaps_ids() {
        conflicts.extend(scan_claim_conflicts(&mut read, id, &checked.claims).await?);
    }
    read.commit().await?;
    Ok(PreviewRecord {
        program_id: id.clone(),
        title: program.summary.title.clone(),
        conflicts,
        changes: vec![LearningPackChangeDto {
            entity_kind: "program".into(),
            entity_id: id.clone(),
            action: action.into(),
            description: format!("Import {}", program.summary.title),
        }],
        warnings,
    })
}

/// Why a replacement of the course here cannot go ahead right now: data no
/// pack can restore, or a job still running.
async fn replace_conflicts(
    connection: &mut SqliteConnection,
    program_id: &str,
    title: &str,
) -> Result<Vec<LearningPackConflictDto>> {
    let blocked = |kind, reason: String| {
        conflict(
            kind,
            Some(program_id.into()),
            Some(title.into()),
            Some(reason),
        )
    };
    let mut conflicts = Vec::new();
    if let Some(reason) = unrecoverable_reason(connection, program_id).await? {
        conflicts.push(blocked(LearningPackConflictKind::ProgramHistory, reason));
    }
    if active_job_exists(connection, program_id).await? {
        conflicts.push(blocked(
            LearningPackConflictKind::ProgramJobs,
            PREPARING.into(),
        ));
    }
    Ok(conflicts)
}

/// A pack from another build of Lattice may describe its data differently,
/// so it is shown as blocked before anything else in it is trusted. The
/// course identity is read loosely: only enough to name it in the preview.
fn schema_conflict(pack: &DecodedLearningPack, local_schema: i64) -> Result<Option<PreviewRecord>> {
    if pack.manifest.schema_version == local_schema {
        return Ok(None);
    }
    let raw: serde_json::Value = parse(
        pack.entries
            .get(PROGRAM_ENTRY)
            .ok_or_else(|| invalid("Pack is missing its program."))?,
    )?;
    let id = raw
        .pointer("/summary/id")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| invalid("Pack program has no ID."))?;
    validate_uuid(id, "program")?;
    let title = raw
        .pointer("/summary/title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&pack.manifest.title);
    let reason = format!(
        "This pack was made by a different build of Lattice (database schema {}; this computer has {local_schema}). Install the same Lattice version on both computers, then export the course again.",
        pack.manifest.schema_version
    );
    Ok(Some(PreviewRecord {
        program_id: id.into(),
        title: title.into(),
        conflicts: vec![conflict(
            LearningPackConflictKind::PackSchema,
            None,
            None,
            Some(reason),
        )],
        changes: vec![],
        warnings: vec![],
    }))
}

/// The blocked preview of a pack written by another build, if it is one.
pub(super) async fn schema_mismatch(
    database: &Database,
    pack: &DecodedLearningPack,
) -> Result<Option<PreviewRecord>> {
    let mut read = database.begin_read().await?;
    let local = super::guards::schema_version(&mut read).await?;
    read.commit().await?;
    schema_conflict(pack, local)
}

/// Apply checks the stamp again: a preview never authorizes changed data.
pub(super) async fn require_same_schema(
    database: &Database,
    pack: &DecodedLearningPack,
) -> Result<()> {
    match schema_mismatch(database, pack).await? {
        Some(mut blocked) => Err(invalid(
            blocked
                .conflicts
                .pop()
                .and_then(|conflict| conflict.reason)
                .unwrap_or_default(),
        )),
        None => Ok(()),
    }
}
