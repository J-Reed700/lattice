//! A database as the app's migrations leave it just before one of them runs,
//! and a course for its tangents.
use sqlx::migrate::{Migrate, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;

/// A database with every migration before `version` applied, and the
/// migrator that applies `version` and the rest.
pub(super) async fn database_before(version: i64) -> (SqlitePool, Migrator) {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .unwrap()
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(options)
        .await
        .unwrap();
    let migrator = sqlx::migrate!("../lattice-desktop/migrations");
    assert!(
        migrator.iter().any(|m| m.version == version),
        "migration {version} is one of the app's"
    );
    let mut conn = pool.acquire().await.unwrap();
    conn.ensure_migrations_table("_sqlx_migrations")
        .await
        .unwrap();
    for migration in migrator
        .iter()
        .filter(|m| m.version < version && !m.migration_type.is_down_migration())
    {
        conn.apply("_sqlx_migrations", migration).await.unwrap();
    }
    drop(conn);
    (pool, migrator)
}

/// Runs one statement of a test's fixture.
pub(super) async fn exec(pool: &SqlitePool, statement: &str) {
    sqlx::query(sqlx::AssertSqlSafe(statement))
        .execute(pool)
        .await
        .unwrap_or_else(|e| panic!("{statement}: {e}"));
}

/// The Tides course `p1`, with module `m1`, lesson `l1` and the course's space,
/// as a database from before these migrations holds them.
pub(super) async fn tides_course(pool: &SqlitePool) {
    exec(pool, "INSERT INTO learning_programs (id, title, goal, status, revision, prior_knowledge, minutes_per_session, model_name, created_at) VALUES ('p1', 'Tides', 'Read a tide table', 'active', 1, 'none', 30, 'qwen', 1000)").await;
    exec(pool, "INSERT INTO learning_modules (id, program_id, ordinal, title, summary, outcomes_json) VALUES ('m1', 'p1', 0, 'Reading tables', 'How a table is laid out', '[]')").await;
    exec(pool, "INSERT INTO learning_lessons (id, program_id, module_id, ordinal, title, objective, estimated_minutes, preparation, completed) VALUES ('l1', 'p1', 'm1', 0, 'High water', 'Find the next high water', 20, 'outline', 0)").await;
    exec(
        pool,
        "INSERT INTO conversation_spaces (id, name) VALUES ('space_learning_p1', 'Course')",
    )
    .await;
}
