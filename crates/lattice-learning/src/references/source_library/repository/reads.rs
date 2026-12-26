use super::*;
use futures::{stream::BoxStream, StreamExt};

fn summary(r: &sqlx::sqlite::SqliteRow) -> LearningSourceVersionSummaryDto {
    LearningSourceVersionSummaryDto {
        id: r.get("id"),
        version_number: r.get("version_number"),
        title: r.get("title"),
        publisher: r.get("publisher"),
        resolved_url: r.get("resolved_url"),
        excerpt: r.get("excerpt"),
        content_sha256: r.get("content_sha256"),
        word_count: r.get::<i64, _>("word_count").max(0) as usize,
        truncated: r.get::<i64, _>("truncated") != 0,
        extraction_version: r.get("extraction_version"),
        acquired_at: r.get("acquired_at"),
        snapshot_hash: r.get("snapshot_hash"),
    }
}

/// Read source metadata and history through an existing database snapshot.
pub(crate) async fn workspace_in(
    connection: &mut SqliteConnection,
    program_id: &str,
    include_deleted: bool,
) -> Result<LearningSourceWorkspaceDto> {
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM learning_programs WHERE id=?")
        .bind(program_id)
        .fetch_optional(&mut *connection)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound("Learning program not found".into()));
    }
    let query = if include_deleted {
        "SELECT * FROM learning_source_library WHERE program_id=? ORDER BY created_at,id"
    } else {
        "SELECT * FROM learning_source_library WHERE program_id=? AND deleted_at IS NULL ORDER BY created_at,id"
    };
    let rows = sqlx::query(query)
        .bind(program_id)
        .fetch_all(&mut *connection)
        .await?;
    // Project explicit summary columns (never `full_text`) and batch versions +
    // refresh checks once for the whole program instead of 2*N queries per source.
    let mut versions_by_source = all_version_summaries(connection, program_id).await?;
    let mut checks_by_source = all_refresh_checks(connection, program_id).await?;
    let mut sources = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row.get("id");
        let versions = versions_by_source.remove(&id).unwrap_or_default();
        let active_id: Option<String> = row.try_get("active_version_id")?;
        let pending_id: Option<String> = row.try_get("pending_version_id")?;
        let checks = checks_by_source.remove(&id).unwrap_or_default();
        sources.push(LearningSourceLibraryItemDto {
            id: id.clone(),
            kind: parse_kind(row.get("kind"))?,
            added_by: parse_added_by(row.get("added_by"))?.into(),
            found_by_search: Some(row.get::<i64, _>("found_by_search") != 0),
            origin: row.get("origin"),
            requested_url: row.get("requested_url"),
            freshness_policy: parse_policy(row.get("freshness_policy"))?,
            active_version_id: active_id.clone(),
            pending_version_id: pending_id.clone(),
            revision: row.get("revision"),
            deleted_at: row.get("deleted_at"),
            deletion_reason: row.get("deletion_reason"),
            active_version: active_id
                .as_deref()
                .and_then(|vid| versions.iter().find(|v| v.id == vid).cloned()),
            pending_version: pending_id
                .as_deref()
                .and_then(|vid| versions.iter().find(|v| v.id == vid).cloned()),
            versions,
            latest_check: checks.first().cloned(),
            checks,
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        });
    }
    Ok(LearningSourceWorkspaceDto {
        program_id: program_id.into(),
        sources,
        not_sources: Vec::new(),
        unused_research: Vec::new(),
        recheck: None,
    })
}

async fn all_version_summaries(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<HashMap<String, Vec<LearningSourceVersionSummaryDto>>> {
    let rows = sqlx::query(
        "SELECT source_id,id,version_number,title,publisher,resolved_url,excerpt,content_sha256,word_count,truncated,extraction_version,acquired_at,snapshot_hash FROM learning_source_versions WHERE program_id=? ORDER BY version_number DESC",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?;
    let mut by_source: HashMap<String, Vec<LearningSourceVersionSummaryDto>> = HashMap::new();
    for r in rows {
        let source_id: String = r.get("source_id");
        by_source.entry(source_id).or_default().push(summary(&r));
    }
    Ok(by_source)
}

async fn all_refresh_checks(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<HashMap<String, Vec<LearningSourceCheckDto>>> {
    let rows = sqlx::query(
        "SELECT source_id,operation_id,status,checked_at,active_digest,pending_version_id,message FROM learning_source_refresh_checks WHERE program_id=? ORDER BY checked_at DESC,rowid DESC",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?;
    let mut by_source: HashMap<String, Vec<LearningSourceCheckDto>> = HashMap::new();
    for r in rows {
        let source_id: String = r.get("source_id");
        by_source
            .entry(source_id)
            .or_default()
            .push(LearningSourceCheckDto {
                operation_id: r.get("operation_id"),
                status: parse_check(r.get("status"))?,
                checked_at: r.get("checked_at"),
                active_digest: r.get("active_digest"),
                pending_version_id: r.get("pending_version_id"),
                message: r.get("message"),
            });
    }
    Ok(by_source)
}

/// One stored version: its summary and the whole captured text.
pub(in super::super) struct StoredVersion {
    pub summary: LearningSourceVersionSummaryDto,
    pub full_text: String,
}

pub(in super::super) async fn stored_version(
    database: &Database,
    program_id: &str,
    source_id: &str,
    version_id: &str,
) -> Result<Option<StoredVersion>> {
    let mut read = database.begin_read().await?;
    let row = sqlx::query(
        "SELECT * FROM learning_source_versions WHERE program_id=? AND source_id=? AND id=?",
    )
    .bind(program_id)
    .bind(source_id)
    .bind(version_id)
    .fetch_optional(&mut *read)
    .await?;
    read.commit().await?;
    Ok(row.map(|row| StoredVersion {
        summary: summary(&row),
        full_text: row.get("full_text"),
    }))
}

pub(in super::super) async fn version_usage(
    database: &Database,
    program_id: &str,
    version_id: &str,
) -> Result<Vec<LearningSourceUsageDto>> {
    let mut read = database.begin_read().await?;
    let usage = version_usage_on(&mut read, program_id, version_id).await?;
    read.commit().await?;
    Ok(usage)
}

/// Every row that uses the version: one query for each table that cites versions.
async fn version_usage_on(
    connection: &mut SqliteConnection,
    program_id: &str,
    version_id: &str,
) -> Result<Vec<LearningSourceUsageDto>> {
    let mut out = Vec::new();
    for (kind, sql) in super::super::citations::usage_queries() {
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(program_id)
            .bind(version_id)
            .fetch_all(&mut *connection)
            .await?;
        out.extend(rows.iter().map(|row| LearningSourceUsageDto {
            lesson_id: row.get("lesson_id"),
            lesson_title: row.get("lesson_title"),
            reference_kind: kind.into(),
            reference_title: row.get("ref_title"),
        }));
    }
    Ok(out)
}

/// A stored version's text, as a search reads it.
pub(in super::super) struct SearchedVersion {
    pub source_id: String,
    pub version_id: String,
    pub title: String,
    pub text: String,
}

/// Every version of the program, newest first, read as the caller pulls them.
pub(in super::super) fn searchable_versions<'a>(
    connection: &'a mut SqliteConnection,
    program_id: &'a str,
) -> BoxStream<'a, Result<SearchedVersion>> {
    sqlx::query("SELECT source_id,id,title,full_text FROM learning_source_versions WHERE program_id=? ORDER BY acquired_at DESC,id")
        .bind(program_id)
        .fetch(connection)
        .map(|row| -> Result<SearchedVersion> {
            let r = row?;
            Ok(SearchedVersion {
                source_id: r.get("source_id"),
                version_id: r.get("id"),
                title: r.get("title"),
                text: r.get("full_text"),
            })
        })
        .boxed()
}

fn source_dto(r: &sqlx::sqlite::SqliteRow) -> LearningSourceDto {
    LearningSourceDto {
        id: r.get("id"),
        title: r.get("title"),
        url: r
            .get::<Option<String>, _>("resolved_url")
            .or_else(|| r.get("requested_url")),
        excerpt: r.get("excerpt"),
        acquired_at: r.get("acquired_at"),
    }
}

pub(in super::super) async fn excerpted_sources(
    database: &Database,
    program_id: &str,
) -> Result<Vec<LearningSourceDto>> {
    let mut read = database.begin_read().await?;
    let rows=sqlx::query("SELECT v.id,v.title,v.resolved_url,v.requested_url,v.excerpt,v.acquired_at FROM learning_source_library s JOIN learning_source_versions v ON v.program_id=s.program_id AND v.id=s.active_version_id WHERE s.program_id=? AND s.deleted_at IS NULL AND v.not_a_source IS NULL ORDER BY s.created_at,s.id")
        .bind(program_id).fetch_all(&mut *read).await?;
    read.commit().await?;
    Ok(rows.iter().map(source_dto).collect())
}

pub(in super::super) async fn full_text_sources(
    database: &Database,
    program_id: &str,
) -> Result<Vec<LearningSourceDto>> {
    let mut read = database.begin_read().await?;
    let rows=sqlx::query("SELECT v.id,v.title,v.resolved_url,v.requested_url,v.full_text AS excerpt,v.acquired_at FROM learning_source_library s JOIN learning_source_versions v ON v.program_id=s.program_id AND v.id=s.active_version_id WHERE s.program_id=? AND s.deleted_at IS NULL AND v.not_a_source IS NULL ORDER BY s.created_at,s.id")
        .bind(program_id).fetch_all(&mut *read).await?;
    read.commit().await?;
    Ok(rows.iter().map(source_dto).collect())
}

pub(in super::super) async fn active_versions(
    database: &Database,
    program_id: &str,
) -> Result<Vec<ActiveVersion>> {
    let mut read = database.begin_read().await?;
    let rows = sqlx::query("SELECT v.id,v.title,v.content_sha256 FROM learning_source_library s JOIN learning_source_versions v ON v.program_id=s.program_id AND v.id=s.active_version_id WHERE s.program_id=? AND s.deleted_at IS NULL AND v.not_a_source IS NULL ORDER BY s.created_at,s.id")
        .bind(program_id)
        .fetch_all(&mut *read)
        .await?;
    read.commit().await?;
    Ok(rows
        .into_iter()
        .map(|row| ActiveVersion {
            id: row.get("id"),
            title: row.get("title"),
            content_sha256: row.get("content_sha256"),
        })
        .collect())
}

pub(in super::super) async fn version_text(
    database: &Database,
    program_id: &str,
    version_id: &str,
) -> Result<Option<String>> {
    let mut read = database.begin_read().await?;
    let text = sqlx::query_scalar(
        "SELECT full_text FROM learning_source_versions WHERE program_id=? AND id=?",
    )
    .bind(program_id)
    .bind(version_id)
    .fetch_optional(&mut *read)
    .await?;
    read.commit().await?;
    Ok(text)
}

pub(crate) async fn version_texts_on(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<HashMap<String, String>> {
    let rows = sqlx::query("SELECT id,full_text FROM learning_source_versions WHERE program_id=?")
        .bind(program_id)
        .fetch_all(&mut *connection)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.get("id"), r.get("full_text")))
        .collect())
}

pub(crate) async fn version_sources_on(
    connection: &mut SqliteConnection,
    program_id: &str,
) -> Result<HashMap<String, (String, String)>> {
    let rows = sqlx::query(
        "SELECT id,source_id,full_text FROM learning_source_versions WHERE program_id=?",
    )
    .bind(program_id)
    .fetch_all(&mut *connection)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.get("id"), (r.get("source_id"), r.get("full_text"))))
        .collect())
}

pub(crate) async fn version_texts(
    database: &Database,
    program_id: &str,
) -> Result<HashMap<String, String>> {
    let mut read = database.begin_read().await?;
    let texts = version_texts_on(&mut read, program_id).await?;
    read.commit().await?;
    Ok(texts)
}
