//! What this device sends to a Hub, and what it keeps: nothing from a Restricted
//! space goes out, and forgetting here is not taken for the Hub withdrawing.

use crate::features::hub::commands::vaults::hub_set_uplink_space_impl;
use crate::features::hub::memory_forwarding::{
    HubMemoryForwardJobHandler, HubMemoryForwardingService,
};
use crate::features::hub::repository::pull_sync_store::SyncCompletion;
use crate::features::hub::repository::{pull_sync_store, spoke_store};
use crate::features::hub::spoke_client::SpokeError;
use crate::features::hub::uplink::{HubUplinkJobHandler, HubUplinkService, SpokeTokenProvider};
use crate::infrastructure::persistence::memory_ledger;
use async_trait::async_trait;
use lattice_core::shared::error::{AppError, ErrorClass, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{JobRuntime, JobStatus};
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{InstanceId, RevisionAction};
use sqlx::SqlitePool;
use std::sync::Arc;
use std::time::Duration;
use zeroize::Zeroizing;

/// Fails any job that gets as far as needing a token, which is every job that
/// would send something.
struct NoToken;

#[async_trait]
impl SpokeTokenProvider for NoToken {
    async fn resolve(&self, _credential_ref: Option<&str>) -> Result<Zeroizing<String>> {
        Err(AppError::InvalidInput("a token was asked for".into()))
    }
}

struct AnyToken;

#[async_trait]
impl SpokeTokenProvider for AnyToken {
    async fn resolve(&self, _credential_ref: Option<&str>) -> Result<Zeroizing<String>> {
        Ok(Zeroizing::new("token".into()))
    }
}

/// A device connected to a Hub where nothing listens, so whatever is sent fails.
async fn connected_device() -> (Database, SqlitePool, Arc<JobRuntime>) {
    let pool = migrated_in_memory().await.unwrap();
    let db = Database::new(pool.clone());
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    spoke_store::save_spoke_settings(
        &db,
        &spoke_store::SpokeSettings {
            role: spoke_store::SpokeRole::Spoke,
            hub_url: Some(format!("http://{closed}")),
            credential_ref: None,
            memory_forwarding: spoke_store::MemoryForwarding::ProposeToHub,
            allow_insecure_http: false,
        },
    )
    .await
    .unwrap();
    let jobs = JobRuntime::with_poll_interval(db.clone(), Duration::from_millis(10));
    (db, pool, jobs)
}

async fn connect_to(db: &Database, hub_url: &str) {
    let mut settings = spoke_store::load_spoke_settings(db).await.unwrap();
    settings.hub_url = Some(hub_url.into());
    spoke_store::save_spoke_settings(db, &settings)
        .await
        .unwrap();
}

async fn insert_space(pool: &SqlitePool, id: &str, sensitivity: &str) {
    sqlx::query("INSERT INTO conversation_spaces (id, name, sensitivity) VALUES (?, ?, ?)")
        .bind(id)
        .bind(id)
        .bind(sensitivity)
        .execute(pool)
        .await
        .unwrap();
}

async fn set_level(pool: &SqlitePool, id: &str, sensitivity: &str) {
    sqlx::query("UPDATE conversation_spaces SET sensitivity = ? WHERE id = ?")
        .bind(sensitivity)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

async fn insert_document(pool: &SqlitePool, id: &str, spaces: &[&str]) {
    sqlx::query(
        "INSERT INTO documents \
            (id, file_path, file_name, size_bytes, modified_at, checksum, owner_conversation_id) \
         VALUES (?, '/files/' || ?, ?, 1, '2026-12-01T00:00:00Z', ?, NULL)",
    )
    .bind(id)
    .bind(id)
    .bind(id)
    .bind("a".repeat(64))
    .execute(pool)
    .await
    .unwrap();
    for space in spaces {
        sqlx::query("INSERT INTO document_space_memberships (document_id, space_id) VALUES (?, ?)")
            .bind(id)
            .bind(space)
            .execute(pool)
            .await
            .unwrap();
    }
}

async fn insert_memory(pool: &SqlitePool, id: &str, space: &str, scope: (&str, Option<&str>)) {
    sqlx::query("INSERT INTO conversations (id, title, space_id) VALUES (?, ?, ?)")
        .bind(format!("chat_{id}"))
        .bind(id)
        .bind(space)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence) \
         VALUES (?, ?, 'user_fact', ?, 1, 1)",
    )
    .bind(id)
    .bind(format!("chat_{id}"))
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_attributes (item_id, scope_kind, scope_key) \
         VALUES (?, ?, ?)",
    )
    .bind(id)
    .bind(scope.0)
    .bind(scope.1)
    .execute(pool)
    .await
    .unwrap();
}

/// Waits for a job to end, and returns its status and what it reported.
async fn ended(jobs: &Arc<JobRuntime>, job_id: &str) -> (JobStatus, String) {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let job = jobs.store().get(job_id).await.unwrap();
            if matches!(job.status, JobStatus::Completed | JobStatus::Failed) {
                return (job.status, format!("{job:?}"));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the job must end")
}

#[tokio::test]
async fn a_restricted_document_is_not_queued_until_its_level_is_lowered() {
    let (db, pool, jobs) = connected_device().await;
    insert_space(&pool, "open", "personal").await;
    insert_space(&pool, "secret", "restricted").await;
    insert_document(&pool, "in_both", &["open", "secret"]).await;
    insert_document(&pool, "unfiled", &[]).await;
    spoke_store::set_uplink_space_enabled(&db, "open", true)
        .await
        .unwrap();
    let service = HubUplinkService::new(db.clone(), Arc::clone(&jobs));
    let spaces = ["open".to_owned()];
    let automatic = || service.enqueue_document_if_configured("in_both", &spaces);
    let queued = || async {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM jobs WHERE kind = 'hub.uplink'")
            .fetch_one(&pool)
            .await
            .unwrap()
    };

    assert_eq!(automatic().await.unwrap(), None);
    assert!(matches!(
        service.enqueue_document("in_both", None).await,
        Err(AppError::InvalidInput(_))
    ));
    sqlx::query("UPDATE hub_host_settings SET default_vault_sensitivity = 'restricted'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(service.enqueue_document("unfiled", None).await.is_err());
    assert_eq!(queued().await, 0);

    set_level(&pool, "secret", "sensitive").await;
    assert!(automatic().await.unwrap().is_some());
}

#[tokio::test]
async fn a_document_that_became_restricted_while_queued_is_not_sent() {
    let (db, pool, jobs) = connected_device().await;
    insert_space(&pool, "work", "personal").await;
    insert_document(&pool, "report", &["work"]).await;
    let job = HubUplinkService::new(db.clone(), Arc::clone(&jobs))
        .enqueue_document("report", None)
        .await
        .unwrap();
    set_level(&pool, "work", "restricted").await;

    let handler = Arc::new(HubUplinkJobHandler::new(
        db,
        InstanceId::new("device").unwrap(),
        Arc::new(NoToken),
    ));
    let registration = handler.registration();
    jobs.register(
        &registration.kind,
        registration.handler,
        registration.config,
    )
    .await
    .unwrap();

    let (status, report) = ended(&jobs, &job).await;
    assert_eq!(status, JobStatus::Failed);
    assert!(report.contains("restricted_space"), "{report}");
}

#[tokio::test]
async fn a_document_that_was_not_sent_can_be_sent_again_and_to_another_hub() {
    let (db, pool, jobs) = connected_device().await;
    insert_document(&pool, "report", &[]).await;
    let service = HubUplinkService::new(db.clone(), Arc::clone(&jobs));
    let send = || async { service.enqueue_document("report", None).await.unwrap() };
    connect_to(&db, "https://first.example.com").await;

    let mut attempts = vec![send().await];
    for _ in 0..2 {
        let unsent = attempts.last().unwrap();
        jobs.cancel(unsent).await.unwrap();
        let again = send().await;
        assert!(!attempts.contains(&again));
        assert_eq!(
            send().await,
            again,
            "one that is still queued is not doubled"
        );
        attempts.push(again);
    }

    connect_to(&db, "https://second.example.com").await;
    let elsewhere = send().await;
    assert!(!attempts.contains(&elsewhere));
    let job = jobs.store().get(&elsewhere).await.unwrap();
    assert_eq!(job.requested["hub_url"], "https://second.example.com");
}

#[tokio::test]
async fn a_memory_remembered_again_goes_to_the_hub_connected_now() {
    let (db, _pool, jobs) = connected_device().await;
    let service = HubMemoryForwardingService::new(db.clone(), Arc::clone(&jobs));
    connect_to(&db, "https://first.example.com").await;
    let first = service.enqueue("fact").await.unwrap();
    assert_eq!(service.enqueue("fact").await.unwrap(), first);

    connect_to(&db, "https://second.example.com").await;
    let second = service.enqueue("fact").await.unwrap();
    let job = jobs.store().get(&second).await.unwrap();
    assert_eq!(job.requested["hub_url"], "https://second.example.com");
}

#[tokio::test]
async fn automatic_sending_cannot_be_switched_on_for_a_restricted_space() {
    let (db, pool, _jobs) = connected_device().await;
    insert_space(&pool, "secret", "restricted").await;

    assert!(matches!(
        hub_set_uplink_space_impl(&db, "secret".into(), true).await,
        Err(AppError::InvalidInput(_))
    ));
    hub_set_uplink_space_impl(&db, "secret".into(), false)
        .await
        .unwrap();
    set_level(&pool, "secret", "personal").await;
    hub_set_uplink_space_impl(&db, "secret".into(), true)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_memory_of_a_restricted_space_is_not_sent_whoever_may_read_it() {
    let (db, pool, jobs) = connected_device().await;
    insert_space(&pool, "secret", "restricted").await;
    insert_space(&pool, "open", "personal").await;
    insert_memory(&pool, "personal", "secret", ("personal", None)).await;
    insert_memory(&pool, "shared", "open", ("space", Some("secret"))).await;
    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        db.clone(),
        InstanceId::new("device").unwrap(),
        Arc::new(AnyToken),
    ));
    let registration = handler.registration();
    jobs.register(
        &registration.kind,
        registration.handler,
        registration.config,
    )
    .await
    .unwrap();
    let service = HubMemoryForwardingService::new(db, Arc::clone(&jobs));

    for id in ["personal", "shared"] {
        let correct = RevisionAction::Correct {
            statement: "secret text".into(),
        };
        for job in [
            service.enqueue(id).await.unwrap(),
            service.enqueue_revise(id, "remote", correct).await.unwrap(),
        ] {
            let (status, report) = ended(&jobs, &job).await;
            assert_eq!(status, JobStatus::Completed, "{report}");
            assert!(report.contains("kept on this device"), "{report}");
        }
    }
}

/// An outage is the one failure a job waits out however often it repeats.
#[test]
fn only_a_hub_that_does_not_answer_is_waited_for_without_end() {
    let http = |status| SpokeError::HttpStatus {
        status,
        body: String::new(),
    };
    let tool = |code: &str| SpokeError::Tool {
        tool: "remember".into(),
        code: code.into(),
        message: String::new(),
    };
    for (error, class) in [
        (tool("timed_out"), ErrorClass::Unavailable),
        (tool("internal_error"), ErrorClass::Unavailable),
        (tool("invalid_query"), ErrorClass::Fault),
        (SpokeError::Transport("refused".into()), ErrorClass::Outage),
        (http(429), ErrorClass::Outage),
        (http(502), ErrorClass::Outage),
        (http(503), ErrorClass::Outage),
        (http(500), ErrorClass::Unavailable),
        (
            SpokeError::UploadInterrupted("reset".into()),
            ErrorClass::Unavailable,
        ),
        (http(413), ErrorClass::Fault),
        (SpokeError::Unauthorized, ErrorClass::Fault),
    ] {
        let shown = error.to_string();
        assert_eq!(ErrorClass::of(&error.into()), class, "{shown}");
    }
}

#[tokio::test]
async fn a_correction_forgotten_before_it_was_sent_is_not_sent() {
    let (db, pool, jobs) = connected_device().await;
    insert_space(&pool, "open", "personal").await;
    insert_memory(&pool, "fact", "open", ("personal", None)).await;
    let correct = RevisionAction::Correct {
        statement: "forgotten text".into(),
    };
    let job = HubMemoryForwardingService::new(db.clone(), Arc::clone(&jobs))
        .enqueue_revise("fact", "remote", correct)
        .await
        .unwrap();
    forget(&db, "fact").await;
    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        db,
        InstanceId::new("device").unwrap(),
        Arc::new(AnyToken),
    ));
    let registration = handler.registration();
    jobs.register(
        &registration.kind,
        registration.handler,
        registration.config,
    )
    .await
    .unwrap();

    let (status, report) = ended(&jobs, &job).await;
    assert_eq!(status, JobStatus::Completed, "{report}");
    assert!(report.contains("forgotten or replaced"), "{report}");
}

#[tokio::test]
async fn a_correction_only_its_chat_can_read_is_not_sent() {
    let (db, pool, jobs) = connected_device().await;
    insert_space(&pool, "open", "personal").await;
    insert_memory(&pool, "private", "open", ("conversation", None)).await;
    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        db.clone(),
        InstanceId::new("device").unwrap(),
        Arc::new(AnyToken),
    ));
    let registration = handler.registration();
    jobs.register(
        &registration.kind,
        registration.handler,
        registration.config,
    )
    .await
    .unwrap();

    let correct = RevisionAction::Correct {
        statement: "private text".into(),
    };
    let job = HubMemoryForwardingService::new(db, Arc::clone(&jobs))
        .enqueue_revise("private", "remote", correct)
        .await
        .unwrap();

    let (status, report) = ended(&jobs, &job).await;
    assert_eq!(status, JobStatus::Completed, "{report}");
    assert!(report.contains("not shared with hub"), "{report}");
}

/// Pulls one memory from a Hub and returns its local copy.
async fn pull(db: &Database, pool: &SqlitePool, remote: &str) -> String {
    sync(db, remote, "active", "2026-12-01T00:00:00.000Z").await;
    sqlx::query_scalar("SELECT local_memory_id FROM hub_pulled_memories WHERE remote_memory_id = ?")
        .bind(remote)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn sync(db: &Database, remote: &str, status: &str, at: &str) {
    let entry = pull_sync_store::RemoteMemorySyncEntry {
        id: remote.into(),
        statement: "Works from Oslo".into(),
        kind: "user_fact".into(),
        scope_kind: "personal".into(),
        vault_id: None,
        status: status.into(),
        valid_from: None,
        valid_until: None,
        verified_at: None,
        origin_operation_id: None,
        created_at: "2026-12-01T00:00:00.000Z".into(),
        updated_at: at.into(),
    };
    pull_sync_store::reconcile_memory_page(db, "hub", &[entry], None, true)
        .await
        .unwrap();
}

async fn forget(db: &Database, id: &str) {
    let mut tx = db.begin_write().await.unwrap();
    memory_ledger::forget_memory_tx(
        &mut tx,
        id,
        &[],
        "2026-12-02T00:00:00.000Z",
        "user_forget",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn restore(db: &Database, id: &str) -> Result<()> {
    let mut tx = db.begin_write().await.unwrap();
    memory_ledger::restore_memory_tx(
        &mut tx,
        id,
        "2026-12-04T00:00:00.000Z",
        "user_restore",
        None,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn is_active(pool: &SqlitePool, id: &str) -> bool {
    sqlx::query_scalar::<_, String>("SELECT state FROM conversation_memory_items WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
        == "active"
}

#[tokio::test]
async fn a_memory_forgotten_here_can_be_restored_after_the_hub_forgets_it_too() {
    let (db, pool, _jobs) = connected_device().await;
    let forgotten_here = pull(&db, &pool, "r_here").await;
    let restored_first = pull(&db, &pool, "r_restored").await;
    let withdrawn = pull(&db, &pool, "r_withdrawn").await;

    for (local, remote) in [(&forgotten_here, "r_here"), (&restored_first, "r_restored")] {
        forget(&db, local).await;
        spoke_store::record_forget_requested_here(&db, local, remote)
            .await
            .unwrap();
    }
    restore(&db, &restored_first).await.unwrap();
    for remote in ["r_here", "r_restored", "r_withdrawn"] {
        sync(&db, remote, "forgotten", "2026-12-03T00:00:00.000Z").await;
    }

    assert!(is_active(&pool, &restored_first).await);
    assert!(!is_active(&pool, &forgotten_here).await);
    restore(&db, &forgotten_here).await.unwrap();
    assert!(is_active(&pool, &forgotten_here).await);
    assert!(!is_active(&pool, &withdrawn).await);
    assert!(matches!(
        restore(&db, &withdrawn).await,
        Err(AppError::PermissionDenied(_))
    ));
}

#[tokio::test]
async fn the_hub_is_asked_to_forget_only_what_is_still_forgotten() {
    let (db, pool, jobs) = connected_device().await;
    let undone = pull(&db, &pool, "r_undone").await;
    let forgotten = pull(&db, &pool, "r_forgotten").await;
    forget(&db, &undone).await;
    forget(&db, &forgotten).await;
    let service = HubMemoryForwardingService::new(db.clone(), Arc::clone(&jobs));
    let undone_job = service
        .enqueue_revise(&undone, "r_undone", RevisionAction::Forget)
        .await
        .unwrap();
    service
        .enqueue_revise(&forgotten, "r_forgotten", RevisionAction::Forget)
        .await
        .unwrap();
    restore(&db, &undone).await.unwrap();
    // The same for one the Hub's owner had not answered yet.
    let undone_pending_job = service
        .enqueue_revise_pending(&undone, &undone, "proposal", RevisionAction::Forget)
        .await
        .unwrap();

    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        db,
        InstanceId::new("device").unwrap(),
        Arc::new(AnyToken),
    ));
    let registration = handler.registration();
    jobs.register(
        &registration.kind,
        registration.handler,
        registration.config,
    )
    .await
    .unwrap();

    for job in [&undone_job, &undone_pending_job] {
        let (status, report) = ended(&jobs, job).await;
        assert_eq!(status, JobStatus::Completed, "{report}");
    }
    let asked = |remote: &'static str| {
        sqlx::query_scalar::<_, bool>(
            "SELECT forget_requested_here FROM hub_pulled_memories WHERE remote_memory_id = ?",
        )
        .bind(remote)
        .fetch_one(&pool)
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        while !asked("r_forgotten").await.unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the request is recorded before it is sent");
    assert!(!asked("r_undone").await.unwrap());
    jobs.close();
    jobs.drain().await;
}

async fn undelivered(db: &Database) -> Vec<spoke_store::UndeliveredForward> {
    let settings = spoke_store::load_spoke_settings(db).await.unwrap();
    let hub = settings.hub_url.unwrap().parse().unwrap();
    spoke_store::undelivered_forwards(db, &hub).await.unwrap()
}

#[tokio::test]
async fn a_memory_the_hub_never_received_is_sent_again() {
    let (db, pool, jobs) = connected_device().await;
    insert_space(&pool, "open", "personal").await;
    insert_memory(&pool, "fact", "open", ("personal", None)).await;
    let service = HubMemoryForwardingService::new(db.clone(), Arc::clone(&jobs));
    let job = service.enqueue("fact").await.unwrap();
    assert_eq!(
        service.send_again().await.unwrap(),
        0,
        "one that is still queued is not doubled"
    );
    let handler = Arc::new(HubMemoryForwardJobHandler::new(
        db.clone(),
        InstanceId::new("device").unwrap(),
        Arc::new(NoToken),
    ));
    let registration = handler.registration();
    jobs.register(
        &registration.kind,
        registration.handler,
        registration.config,
    )
    .await
    .unwrap();
    let (status, report) = ended(&jobs, &job).await;
    assert_eq!(status, JobStatus::Failed, "{report}");

    // A sync, a saved connection and a start of the app each ask for this.
    assert_eq!(service.send_again().await.unwrap(), 1);
    let [again] = undelivered(&db).await.try_into().unwrap();
    assert_ne!(again.job_id, job, "only the newest attempt counts");
    ended(&jobs, &again.job_id).await;

    // Of one the Hub has nothing to hear about, or that belongs to another Hub,
    // there is nothing to send.
    let elsewhere = "https://second.example.com".parse().unwrap();
    assert!(spoke_store::undelivered_forwards(&db, &elsewhere)
        .await
        .unwrap()
        .is_empty());
    sqlx::query("UPDATE jobs SET error_code = 'memory_not_found' WHERE id = ?")
        .bind(&again.job_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(service.send_again().await.unwrap(), 0);
}

#[tokio::test]
async fn a_device_stays_connected_until_the_hub_has_its_memory_changes() {
    let (db, pool, jobs) = connected_device().await;
    let job = HubMemoryForwardingService::new(db.clone(), Arc::clone(&jobs))
        .enqueue("fact")
        .await
        .unwrap();
    let hub_url = spoke_store::load_spoke_settings(&db)
        .await
        .unwrap()
        .hub_url
        .unwrap();
    pull_sync_store::begin_or_resume_sync(&db, &hub_url, true)
        .await
        .unwrap();
    sqlx::query("UPDATE hub_pull_sync_state SET docs_complete = 1, memories_complete = 1")
        .execute(&pool)
        .await
        .unwrap();
    let finish = || pull_sync_store::complete_sync_and_maybe_disconnect(&db, true);
    let role = || async { spoke_store::load_spoke_settings(&db).await.unwrap().role };

    let SyncCompletion::ChangesNotSent(waiting) = finish().await.unwrap() else {
        panic!("a change was still to be sent");
    };
    assert_eq!((waiting.changes, waiting.all_queued), (1, true));
    assert_eq!(role().await, spoke_store::SpokeRole::Spoke);

    // The user gave up on that one.
    jobs.cancel(&job).await.unwrap();
    assert!(matches!(
        finish().await.unwrap(),
        SyncCompletion::Completed(_)
    ));
    assert_eq!(role().await, spoke_store::SpokeRole::Hub);
}
