//! A memory the Hub has already accepted, corrected and forgotten here while the
//! Hub's owner has not answered yet: whatever is asked last must reach the memory
//! the Hub has, and nothing superseded may be left waiting there.

use super::round3_tests::{
    forget_locally, seed_memory, seed_space, spawn_full_hub, test_db, StaticToken,
};
use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::memory_forwarding::{
    HubMemoryForwardJobHandler, HUB_MEMORY_FORWARD_JOB_KIND,
};
use crate::features::hub::repository::{grant_store, proposal_store, spoke_store};
use crate::features::hub::spoke_trigger::JobRuntimeSpokeTrigger;
use crate::infrastructure::persistence::memory_ledger::{self, CorrectParams};
use lattice_core::application::ports::{HubSpokeTriggerPort, MemoryRevisionForwardKind};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::JobRuntime;
use lattice_hub::domain::{
    Capability, CapabilitySet, Grant, GrantableSensitivity, InstanceId, VaultSelector,
};
use sqlx::SqlitePool;
use std::sync::Arc;
use std::time::Duration;
use zeroize::Zeroizing;

const FIRST_TEXT: &str = "Works in Oslo";

/// A device that sends its memories to a Hub, both running.
struct Connected {
    hub_pool: SqlitePool,
    spoke_pool: SqlitePool,
    spoke_db: Database,
    jobs: Arc<JobRuntime>,
    trigger: JobRuntimeSpokeTrigger,
    server: tokio::task::JoinHandle<()>,
    audit: BatchedAuditLog,
}

impl Connected {
    /// Starts both, with the memory `m1` accepted by the Hub's owner. Returns the
    /// id it has there too.
    async fn with_an_accepted_memory() -> (Self, String) {
        let (hub_pool, hub_db) = test_db().await;
        let (spoke_pool, spoke_db) = test_db().await;
        seed_space(&hub_pool, "sp_shared", "Shared", "personal").await;
        seed_space(&spoke_pool, "sp_shared", "Shared", "personal").await;
        let grant = Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::PERSONAL))
            .include_personal_memory(true)
            .write_vaults(VaultSelector::all())
            .capabilities(CapabilitySet::from_iter([
                Capability::Recall,
                Capability::Propose,
                Capability::Revise,
            ]))
            .build()
            .unwrap();
        let client = grant_store::create_client(&hub_db, "spoke", &grant)
            .await
            .unwrap();
        let (hub_url, server, audit) = spawn_full_hub(hub_db.clone(), "hub-chain").await;
        spoke_store::save_spoke_settings(
            &spoke_db,
            &spoke_store::SpokeSettings {
                role: spoke_store::SpokeRole::Spoke,
                hub_url: Some(hub_url.to_string()),
                credential_ref: None,
                memory_forwarding: spoke_store::MemoryForwarding::ProposeToHub,
                allow_insecure_http: false,
            },
        )
        .await
        .unwrap();
        let jobs = JobRuntime::with_poll_interval(spoke_db.clone(), Duration::from_millis(20));
        let handler = Arc::new(HubMemoryForwardJobHandler::new(
            spoke_db.clone(),
            InstanceId::new("spoke-inst").unwrap(),
            Arc::new(StaticToken(Zeroizing::new(client.token))),
        ));
        let registration = handler.registration();
        jobs.register(
            &registration.kind,
            registration.handler,
            registration.config,
        )
        .await
        .unwrap();
        let device = Self {
            trigger: JobRuntimeSpokeTrigger::new(spoke_db.clone(), Arc::clone(&jobs)),
            hub_pool,
            spoke_pool,
            spoke_db,
            jobs,
            server,
            audit,
        };

        seed_memory(
            &device.spoke_pool,
            "c1",
            "sp_shared",
            "m1",
            "user_fact",
            FIRST_TEXT,
            Some("space"),
            Some("sp_shared"),
            "active",
            "2026-12-01T00:00:00.000Z",
        )
        .await;
        device.trigger.on_memory_committed("m1").await;
        device.settle().await;
        let proposal: String =
            sqlx::query_scalar("SELECT id FROM hub_proposals WHERE state = 'pending'")
                .fetch_one(&device.hub_pool)
                .await
                .unwrap();
        let accepted = proposal_store::accept_proposal(&hub_db, &proposal)
            .await
            .unwrap();
        (device, accepted.memory_id.unwrap())
    }

    /// Waits until nothing is left to send.
    async fn settle(&self) {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let unfinished: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM jobs \
                     WHERE kind = ? AND status NOT IN ('completed', 'failed', 'cancelled')",
                )
                .bind(HUB_MEMORY_FORWARD_JOB_KIND)
                .fetch_one(&self.spoke_pool)
                .await
                .unwrap();
                if unfinished == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the jobs must finish");
    }

    /// Corrects a memory, as the app does before it tells the Hub. Returns the id
    /// of the new version.
    async fn correct_locally(&self, id: &str, text: &str) -> String {
        let mut tx = self.spoke_db.begin_write().await.unwrap();
        let new_id = memory_ledger::correct_memory_tx(
            &mut tx,
            CorrectParams {
                write_conv_id: "c1",
                target_id: id,
                target_owner_conv_id: "c1",
                text,
                scope_kind: None,
                scope_key: None,
                keep_target_scope_if_none: true,
                valid_from: None,
                valid_until: None,
                verified_at: None,
                now: "2026-12-02T00:00:00.000Z",
                operation: "user_correct",
                event_operation_id: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        new_id
    }

    async fn correct(&self, id: &str, text: &str) -> String {
        let new_id = self.correct_locally(id, text).await;
        self.trigger
            .on_memory_revised(
                id,
                MemoryRevisionForwardKind::Correct,
                Some(&new_id),
                Some(text),
            )
            .await;
        new_id
    }

    async fn forget(&self, id: &str) {
        forget_locally(&self.spoke_db, id).await;
        self.trigger
            .on_memory_revised(id, MemoryRevisionForwardKind::Forget, None, None)
            .await;
    }

    /// What waits for the Hub's owner, as JSON.
    async fn waiting(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT payload_json FROM hub_proposals WHERE state = 'pending' ORDER BY created_at",
        )
        .fetch_all(&self.hub_pool)
        .await
        .unwrap()
    }

    async fn stop(self) {
        self.jobs.close();
        self.jobs.drain().await;
        self.server.abort();
        self.audit.shutdown().await;
    }
}

/// Asserts that one request waits for the Hub's owner, about the memory `remote_id`.
fn assert_only_asks(waiting: &[String], action: &str, remote_id: &str) {
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert!(waiting[0].contains(action), "{waiting:?}");
    assert!(waiting[0].contains(remote_id), "{waiting:?}");
}

#[tokio::test]
async fn forgetting_a_correction_the_owner_has_not_accepted_forgets_the_memory_it_corrected() {
    let (device, remote_id) = Connected::with_an_accepted_memory().await;
    let corrected = device.correct("m1", "Works in Bergen").await;
    device.settle().await;
    assert_only_asks(&device.waiting().await, "Works in Bergen", &remote_id);

    device.forget(&corrected).await;
    device.settle().await;

    let waiting = device.waiting().await;
    assert_only_asks(&waiting, "forget", &remote_id);
    assert!(!waiting[0].contains("Bergen"), "{waiting:?}");
    device.stop().await;
}

#[tokio::test]
async fn correcting_a_correction_the_owner_has_not_accepted_corrects_the_same_memory() {
    let (device, remote_id) = Connected::with_an_accepted_memory().await;
    let corrected = device.correct("m1", "Works in Bergen").await;
    device.settle().await;

    device.correct(&corrected, "Works in Tromsø").await;
    device.settle().await;

    assert_only_asks(&device.waiting().await, "Works in Tromsø", &remote_id);
    device.stop().await;
}

#[tokio::test]
async fn forgetting_a_correction_that_was_never_sent_forgets_the_memory_it_corrected() {
    let (device, remote_id) = Connected::with_an_accepted_memory().await;
    let corrected = device.correct_locally("m1", "Works in Bergen").await;

    device.forget(&corrected).await;
    device.settle().await;

    assert_only_asks(&device.waiting().await, "forget", &remote_id);
    device.stop().await;
}
