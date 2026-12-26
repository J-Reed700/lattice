//! A memory corrected and forgotten here while the Hub, or its owner, has not
//! answered yet: whatever is asked last must reach the memory the Hub has, and
//! nothing superseded may be left there.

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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use url::Url;
use zeroize::Zeroizing;

const FIRST_TEXT: &str = "Works in Oslo";

/// The network between the device and the Hub. It passes everything on, and can
/// keep the Hub's answers to some of the requests from arriving.
struct Network {
    url: Url,
    keeps_answers: Arc<AtomicBool>,
    deliver: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Network {
    async fn to(hub: &Url) -> Self {
        let hub_addr = hub.socket_addrs(|| None).unwrap()[0];
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let keeps_answers = Arc::new(AtomicBool::new(false));
        let keeps = Arc::clone(&keeps_answers);
        let (deliver, delivered) = watch::channel(false);
        let task = tokio::spawn(async move {
            while let Ok((device, _)) = listener.accept().await {
                let hub = TcpStream::connect(hub_addr).await.unwrap();
                let is_kept = keeps.load(Ordering::SeqCst);
                let mut delivered = delivered.clone();
                tokio::spawn(async move {
                    let (mut from_device, mut to_device) = device.into_split();
                    let (mut from_hub, mut to_hub) = hub.into_split();
                    let answers = async {
                        if is_kept {
                            let _ = delivered.wait_for(|deliver| *deliver).await;
                        }
                        let _ = tokio::io::copy(&mut from_hub, &mut to_device).await;
                    };
                    let _ = tokio::join!(tokio::io::copy(&mut from_device, &mut to_hub), answers);
                });
            }
        });
        Self {
            url,
            keeps_answers,
            deliver,
            task,
        }
    }

    /// Whether the answers to requests made from now on are kept back.
    fn keep_answers(&self, keep: bool) {
        self.keeps_answers.store(keep, Ordering::SeqCst);
    }

    /// Lets every answer that was kept back arrive.
    fn deliver_answers(&self) {
        self.deliver.send(true).unwrap();
    }
}

/// A device that sends its memories to a Hub, both running.
struct Connected {
    hub_db: Database,
    network: Network,
    hub_pool: SqlitePool,
    spoke_pool: SqlitePool,
    spoke_db: Database,
    jobs: Arc<JobRuntime>,
    trigger: JobRuntimeSpokeTrigger,
    server: tokio::task::JoinHandle<()>,
    audit: BatchedAuditLog,
}

impl Connected {
    async fn start() -> Self {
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
        let network = Network::to(&hub_url).await;
        spoke_store::save_spoke_settings(
            &spoke_db,
            &spoke_store::SpokeSettings {
                role: spoke_store::SpokeRole::Spoke,
                hub_url: Some(network.url.to_string()),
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
        Self {
            trigger: JobRuntimeSpokeTrigger::new(spoke_db.clone(), Arc::clone(&jobs)),
            hub_db,
            network,
            hub_pool,
            spoke_pool,
            spoke_db,
            jobs,
            server,
            audit,
        }
    }

    /// Starts both, with the memory `m1` accepted by the Hub's owner. Returns the
    /// id it has there too.
    async fn with_an_accepted_memory() -> (Self, String) {
        let device = Self::start().await;
        device.learn_first_memory().await;
        device.settle().await;
        let remote_id = device.accept_first_memory().await;
        (device, remote_id)
    }

    /// The same, but the Hub's answer to being sent `m1` has not arrived yet, so
    /// the device does not know that the Hub has it.
    async fn with_an_accepted_memory_it_does_not_know_of() -> (Self, String) {
        let device = Self::start().await;
        device.network.keep_answers(true);
        device.learn_first_memory().await;
        tokio::time::timeout(Duration::from_secs(30), async {
            while device.waiting().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the Hub must get the memory");
        device.network.keep_answers(false);
        let remote_id = device.accept_first_memory().await;
        (device, remote_id)
    }

    async fn learn_first_memory(&self) {
        seed_memory(
            &self.spoke_pool,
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
        self.trigger.on_memory_committed("m1").await;
    }

    async fn accept_first_memory(&self) -> String {
        let proposal: String =
            sqlx::query_scalar("SELECT id FROM hub_proposals WHERE state = 'pending'")
                .fetch_one(&self.hub_pool)
                .await
                .unwrap();
        proposal_store::accept_proposal(&self.hub_db, &proposal)
            .await
            .unwrap()
            .memory_id
            .unwrap()
    }

    /// Waits until nothing is left to send.
    async fn settle(&self) {
        self.finish_jobs_of("%").await;
    }

    /// Waits for the jobs of the memories whose ids are like `memory_id`.
    async fn finish_jobs_of(&self, memory_id: &str) {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let unfinished: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM jobs \
                     WHERE kind = ? AND subject_id LIKE ? \
                       AND status NOT IN ('completed', 'failed', 'cancelled')",
                )
                .bind(HUB_MEMORY_FORWARD_JOB_KIND)
                .bind(memory_id)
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
        self.network.task.abort();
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

#[tokio::test]
async fn a_memory_corrected_and_forgotten_while_it_was_being_sent_is_forgotten_there() {
    for its_answer_comes_first in [true, false] {
        let (device, remote_id) = Connected::with_an_accepted_memory_it_does_not_know_of().await;
        let corrected = device.correct_locally("m1", "Works in Bergen").await;
        forget_locally(&device.spoke_db, &corrected).await;

        // The correction queued this job, which starts only now.
        if its_answer_comes_first {
            device.network.deliver_answers();
            device.settle().await;
            device.trigger.on_memory_committed(&corrected).await;
        } else {
            device.trigger.on_memory_committed(&corrected).await;
            device.finish_jobs_of(&corrected).await;
            assert!(device.waiting().await.is_empty());
            device.network.deliver_answers();
        }
        device.settle().await;

        assert_only_asks(&device.waiting().await, "forget", &remote_id);
        device.stop().await;
    }
}

#[tokio::test]
async fn a_memory_that_got_there_after_a_later_version_of_it_is_forgotten_there() {
    let (device, remote_id) = Connected::with_an_accepted_memory_it_does_not_know_of().await;
    let second = device.correct_locally("m1", "Works in Bergen").await;
    let third = device.correct_locally(&second, "Works in Tromsø").await;
    device.trigger.on_memory_committed(&third).await;
    device.finish_jobs_of(&third).await;

    device.network.deliver_answers();
    device.settle().await;

    let waiting = device.waiting().await;
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    assert!(waiting[0].contains("Works in Tromsø"), "{waiting:?}");
    assert_only_asks(&waiting[1..], "forget", &remote_id);
    device.stop().await;
}
