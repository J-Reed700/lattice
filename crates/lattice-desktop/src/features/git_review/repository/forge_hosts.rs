//! The code hosts a person added (design §11.8, §11.9).
//!
//! A row holds what the registry needs to talk to a host and what the
//! settings list shows of it: never its token, which is in the keychain.

use super::{db_error, flag, optional_integer, optional_text, text};
use crate::features::git_review::errors::unreadable;
use lattice_core::domain::git_review::{ForgeHost, ForgeKind};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::Result;
use sqlx::sqlite::SqliteRow;

/// A configured host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRecord {
    pub host: ForgeHost,
    pub kind: ForgeKind,
    pub api_base: String,
    pub web_base: String,
    pub aliases: Vec<String>,
    /// Who the token was last found to belong to.
    pub username: Option<String>,
    pub read_only: bool,
    pub added_at: i64,
    /// When the token was last tested.
    pub verified_at: Option<i64>,
}

/// What removing a host did to its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostRemoval {
    /// The row is gone.
    Deleted,
    /// Reviews of this host's change requests still need the row (it is what
    /// they were linked through), so it stays, without who it was verified
    /// as. Its token is the caller's to delete.
    Kept { reviews: u32 },
}

pub async fn list_hosts(db: &Database) -> Result<Vec<HostRecord>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the code hosts"))?;
    let rows = sqlx::query(
        "SELECT host, kind, api_base, web_base, aliases_json, username, read_only, added_at, verified_at
         FROM git_review_forge_hosts ORDER BY added_at, host",
    )
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("read the code hosts"))?;
    read.commit()
        .await
        .map_err(db_error("read the code hosts"))?;
    rows.iter().map(host_from_row).collect()
}

pub async fn find_host(db: &Database, host: &ForgeHost) -> Result<Option<HostRecord>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the code host"))?;
    let row = sqlx::query(
        "SELECT host, kind, api_base, web_base, aliases_json, username, read_only, added_at, verified_at
         FROM git_review_forge_hosts WHERE host = ?",
    )
    .bind(host.as_str())
    .fetch_optional(&mut *read)
    .await
    .map_err(db_error("read the code host"))?;
    read.commit()
        .await
        .map_err(db_error("read the code host"))?;
    row.as_ref().map(host_from_row).transpose()
}

/// Saves a host. A host already saved keeps the moment it was added; every
/// other column is replaced by `record`'s.
pub async fn save_host(db: &Database, record: &HostRecord) -> Result<()> {
    let aliases = serde_json::to_string(&record.aliases).map_err(|error| {
        lattice_core::shared::AppError::InternalError(format!(
            "Could not store a host's aliases: {error}"
        ))
    })?;
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("save the code host"))?;
    sqlx::query(
        "INSERT INTO git_review_forge_hosts
            (host, kind, api_base, web_base, aliases_json, username, read_only, added_at,
             verified_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(host) DO UPDATE SET
            kind = excluded.kind,
            api_base = excluded.api_base,
            web_base = excluded.web_base,
            aliases_json = excluded.aliases_json,
            username = excluded.username,
            read_only = excluded.read_only,
            verified_at = excluded.verified_at",
    )
    .bind(record.host.as_str())
    .bind(record.kind.as_str())
    .bind(&record.api_base)
    .bind(&record.web_base)
    .bind(aliases)
    .bind(record.username.as_deref())
    .bind(i64::from(record.read_only))
    .bind(record.added_at)
    .bind(record.verified_at)
    .execute(&mut *tx)
    .await
    .map_err(db_error("save the code host"))?;
    tx.commit().await.map_err(db_error("save the code host"))
}

/// Records whom the host's token was found to belong to, and when it was
/// tested. `username` is `None` when the test failed.
pub async fn record_verified(
    db: &Database,
    host: &ForgeHost,
    username: Option<&str>,
    at: i64,
) -> Result<()> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("save the code host"))?;
    sqlx::query("UPDATE git_review_forge_hosts SET username = ?, verified_at = ? WHERE host = ?")
        .bind(username)
        .bind(username.map(|_| at))
        .bind(host.as_str())
        .execute(&mut *tx)
        .await
        .map_err(db_error("save the code host"))?;
    tx.commit().await.map_err(db_error("save the code host"))
}

/// Removes the host unless reviews are linked through it, in which case the
/// row stays (see [`HostRemoval::Kept`]).
pub async fn remove_host(db: &Database, host: &ForgeHost) -> Result<HostRemoval> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("remove the code host"))?;
    let reviews: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM git_review_change_requests WHERE host = ?")
            .bind(host.as_str())
            .fetch_one(&mut *tx)
            .await
            .map_err(db_error("remove the code host"))?;
    let removal = if reviews == 0 {
        sqlx::query("DELETE FROM git_review_forge_hosts WHERE host = ?")
            .bind(host.as_str())
            .execute(&mut *tx)
            .await
            .map_err(db_error("remove the code host"))?;
        HostRemoval::Deleted
    } else {
        sqlx::query(
            "UPDATE git_review_forge_hosts SET username = NULL, verified_at = NULL WHERE host = ?",
        )
        .bind(host.as_str())
        .execute(&mut *tx)
        .await
        .map_err(db_error("remove the code host"))?;
        HostRemoval::Kept {
            reviews: u32::try_from(reviews).unwrap_or(u32::MAX),
        }
    };
    tx.commit()
        .await
        .map_err(db_error("remove the code host"))?;
    Ok(removal)
}

fn host_from_row(row: &SqliteRow) -> Result<HostRecord> {
    let bad = |what: &str, error: &dyn std::fmt::Display| unreadable(what, error);
    let aliases: Vec<String> = serde_json::from_str(&text(row, "aliases_json")?)
        .map_err(|error| bad("host aliases", &error))?;
    Ok(HostRecord {
        host: ForgeHost::parse(&text(row, "host")?).map_err(|error| bad("host", &error))?,
        kind: ForgeKind::parse(&text(row, "kind")?).map_err(|error| bad("host kind", &error))?,
        api_base: text(row, "api_base")?,
        web_base: text(row, "web_base")?,
        aliases,
        username: optional_text(row, "username")?,
        read_only: flag(row, "read_only")?,
        added_at: super::integer(row, "added_at")?,
        verified_at: optional_integer(row, "verified_at")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::shared::persistence::Database;

    async fn database() -> Database {
        Database::new(
            lattice_core::shared::testing::sqlite::migrated_in_memory()
                .await
                .unwrap(),
        )
    }

    fn record(host: &str, kind: ForgeKind) -> HostRecord {
        HostRecord {
            host: ForgeHost::parse(host).unwrap(),
            kind,
            api_base: format!("https://{host}/api/v3"),
            web_base: format!("https://{host}"),
            aliases: vec!["work".to_owned()],
            username: Some("alice".to_owned()),
            read_only: false,
            added_at: 10,
            verified_at: Some(20),
        }
    }

    #[tokio::test]
    async fn a_saved_host_reads_back_and_saving_again_keeps_when_it_was_added() {
        let db = database().await;
        assert!(list_hosts(&db).await.unwrap().is_empty());
        let first = record("ghe.example.com", ForgeKind::GitHub);
        save_host(&db, &first).await.unwrap();
        assert_eq!(list_hosts(&db).await.unwrap(), vec![first.clone()]);

        let changed = HostRecord {
            read_only: true,
            username: None,
            verified_at: None,
            added_at: 999,
            aliases: Vec::new(),
            ..first.clone()
        };
        save_host(&db, &changed).await.unwrap();
        let found = find_host(&db, &first.host).await.unwrap().unwrap();
        assert!(found.read_only);
        assert_eq!(found.username, None);
        assert_eq!(found.aliases, Vec::<String>::new());
        assert_eq!(found.added_at, 10, "the first moment stays");
        assert_eq!(list_hosts(&db).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_test_of_the_token_records_who_it_is_and_a_failed_one_forgets_it() {
        let db = database().await;
        let saved = record("gitlab.example.com", ForgeKind::GitLab);
        save_host(&db, &saved).await.unwrap();
        record_verified(&db, &saved.host, Some("bob"), 50)
            .await
            .unwrap();
        let found = find_host(&db, &saved.host).await.unwrap().unwrap();
        assert_eq!(
            (found.username.as_deref(), found.verified_at),
            (Some("bob"), Some(50))
        );
        record_verified(&db, &saved.host, None, 60).await.unwrap();
        let found = find_host(&db, &saved.host).await.unwrap().unwrap();
        assert_eq!((found.username, found.verified_at), (None, None));
    }

    #[tokio::test]
    async fn removing_a_host_deletes_the_row_when_nothing_is_linked_through_it() {
        let db = database().await;
        let saved = record("ghe.example.com", ForgeKind::GitHub);
        save_host(&db, &saved).await.unwrap();
        assert_eq!(
            remove_host(&db, &saved.host).await.unwrap(),
            HostRemoval::Deleted
        );
        assert_eq!(find_host(&db, &saved.host).await.unwrap(), None);
        assert_eq!(
            remove_host(&db, &saved.host).await.unwrap(),
            HostRemoval::Deleted,
            "removing what is not there is not an error"
        );
    }

    #[tokio::test]
    async fn a_host_that_reviews_are_linked_through_keeps_its_row_but_forgets_who_it_was() {
        let db = database().await;
        let saved = record("ghe.example.com", ForgeKind::GitHub);
        save_host(&db, &saved).await.unwrap();
        let mut tx = db.begin_write().await.unwrap();
        sqlx::query(
            "INSERT INTO git_reviews (id, root, title, comparison_json, state, created_at, updated_at)
             VALUES ('r1', NULL, 'T', '{}', 'open', 1, 1)",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO git_review_change_requests
                (review_id, host, project, number, last_seen_json)
             VALUES ('r1', 'ghe.example.com', 'o/r', 3, '{}')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();

        assert_eq!(
            remove_host(&db, &saved.host).await.unwrap(),
            HostRemoval::Kept { reviews: 1 }
        );
        let kept = find_host(&db, &saved.host).await.unwrap().unwrap();
        assert_eq!((kept.username, kept.verified_at), (None, None));
    }
}
