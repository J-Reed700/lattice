use super::*;
use crate::features::sync::crypto::{AeadSyncCrypto, SyncArgon2Params};
use crate::features::sync::repository::{setup_sync_test_database, SqliteSyncStateStore};
use crate::features::sync::transport::HttpSyncTransport;
use crate::features::sync::types::{
    AckResponse, ChangeSummary, DeviceResponse, PullChangesResponse, PushChangesResponse,
};
use lattice_core::application::services::credentials::memory::InMemoryCredentials;
use std::sync::Mutex as StdMutex;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const TEST_TOKEN: &str = "e2ee-sync-test-bearer-token-with-sufficient-length-012345";
const TEST_PASSPHRASE: &str = "correct-horse-battery-staple";

/// In-memory replica of `crates/lattice-sync`'s HTTP routes & version/conflict semantics.
#[derive(Default)]
struct MockSyncServerState {
    devices: HashMap<Uuid, DeviceResponse>,
    heads: HashMap<String, i64>,
    ops: Vec<(Uuid, ChangeSummary)>,
    conflicts: Vec<ConflictInfo>,
    checkpoints: HashMap<Uuid, i64>,
    next_seq: i64,
    next_conflict_id: i64,
    observed_wire_payloads: Vec<PushChange>,
    resolved_payloads: Vec<ResolveConflictRequest>,
}

struct SyncServerResponder {
    state: Arc<StdMutex<MockSyncServerState>>,
    expected_token: String,
}

impl SyncServerResponder {
    fn check_auth(&self, req: &Request) -> bool {
        req.headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|header| header == format!("Bearer {}", self.expected_token))
    }
}

impl Respond for SyncServerResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let path = req.url.path();
        if path == "/healthz" {
            return ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": "ok",
                "db": "up"
            }));
        }
        if !self.check_auth(req) {
            return ResponseTemplate::new(401)
                .set_body_json(serde_json::json!({ "error": "unauthorized" }));
        }

        let mut state = self.state.lock().unwrap();
        match path {
            "/v1/sync/devices/register" => {
                let body: RegisterDeviceRequest = req.body_json().unwrap();
                let now = Utc::now();
                let resp = DeviceResponse {
                    device_id: body.device_id,
                    device_name: body.device_name,
                    last_seen_at: now,
                    created_at: now,
                };
                state.devices.insert(body.device_id, resp.clone());
                ResponseTemplate::new(200).set_body_json(resp)
            }
            "/v1/sync/push" => {
                let body: PushChangesRequest = req.body_json().unwrap();
                if body.changes.len() > MAX_PUSH_BATCH_SIZE {
                    return ResponseTemplate::new(400).set_body_json(serde_json::json!({
                        "error": "push requests are limited to 1000 changes"
                    }));
                }
                let mut accepted_paths = Vec::new();
                let mut conflicts = Vec::new();
                for change in body.changes {
                    state.observed_wire_payloads.push(change.clone());
                    state.next_seq += 1;
                    let seq = state.next_seq;
                    let current_ver = *state.heads.get(&change.path).unwrap_or(&0);
                    if let Some(base) = change.base_version {
                        if base != current_ver {
                            state.next_conflict_id += 1;
                            let conflict = ConflictInfo {
                                id: state.next_conflict_id,
                                path: change.path.clone(),
                                server_version: Some(current_ver),
                                incoming_base_version: Some(base),
                                status: ConflictStatus::Pending,
                                created_at: Utc::now(),
                                resolved_at: None,
                            };
                            state.conflicts.push(conflict.clone());
                            conflicts.push(conflict);
                            continue;
                        }
                    }
                    let applied = current_ver + 1;
                    state.heads.insert(change.path.clone(), applied);
                    state.ops.push((
                        body.device_id,
                        ChangeSummary {
                            seq,
                            client_op_id: change.client_op_id,
                            action: change.action,
                            path: change.path.clone(),
                            title: change.title,
                            content: change.content,
                            content_hash: change.content_hash,
                            base_version: change.base_version,
                            applied_version: Some(applied),
                            created_at: Utc::now(),
                        },
                    ));
                    accepted_paths.push(change.path);
                }
                ResponseTemplate::new(200).set_body_json(PushChangesResponse {
                    accepted_paths,
                    conflicts,
                    high_watermark_seq: state.next_seq,
                })
            }
            "/v1/sync/pull" => {
                let body: PullChangesRequest = req.body_json().unwrap();
                let since = body.since_seq.unwrap_or(0).max(0);
                let limit = body.limit.unwrap_or(200).clamp(1, 1000) as usize;
                let changes: Vec<ChangeSummary> = state
                    .ops
                    .iter()
                    .filter(|(dev, op)| op.seq > since && *dev != body.device_id)
                    .map(|(_, op)| op.clone())
                    .take(limit)
                    .collect();
                let pending_conflicts: Vec<ConflictInfo> = state
                    .conflicts
                    .iter()
                    .filter(|c| c.status == ConflictStatus::Pending)
                    .cloned()
                    .collect();
                let next_seq = if changes.len() < limit {
                    since.max(state.next_seq)
                } else {
                    changes.last().map(|c| c.seq).unwrap_or(since)
                };
                ResponseTemplate::new(200).set_body_json(PullChangesResponse {
                    changes,
                    conflicts: pending_conflicts,
                    next_seq,
                })
            }
            "/v1/sync/ack" => {
                let body: AckRequest = req.body_json().unwrap();
                let entry = state.checkpoints.entry(body.device_id).or_insert(0);
                *entry = (*entry).max(body.ack_seq.max(0));
                ResponseTemplate::new(200).set_body_json(AckResponse {
                    device_id: body.device_id,
                    last_acked_seq: *entry,
                })
            }
            "/v1/sync/conflicts/resolve" => {
                let body: ResolveConflictRequest = req.body_json().unwrap();
                state.resolved_payloads.push(body.clone());
                if let Some(conflict) = state
                    .conflicts
                    .iter_mut()
                    .find(|c| c.id == body.conflict_id)
                {
                    conflict.status = body.resolution.as_conflict_status();
                    conflict.resolved_at = Some(Utc::now());
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true }))
                } else {
                    ResponseTemplate::new(404)
                        .set_body_json(serde_json::json!({ "error": "conflict not found" }))
                }
            }
            p if p.starts_with("/v1/sync/status/") => {
                let device_id = Uuid::parse_str(p.trim_start_matches("/v1/sync/status/"))
                    .expect("valid device uuid");
                let last_acked_seq = *state.checkpoints.get(&device_id).unwrap_or(&0);
                let pending_conflicts = state
                    .conflicts
                    .iter()
                    .filter(|c| c.status == ConflictStatus::Pending)
                    .count() as i64;
                let synced_documents = state.heads.len() as i64;
                ResponseTemplate::new(200).set_body_json(RemoteSyncStatusResponse {
                    device_id,
                    last_acked_seq,
                    pending_conflicts,
                    synced_documents,
                    server_high_watermark_seq: state.next_seq,
                })
            }
            _ => ResponseTemplate::new(404),
        }
    }
}

async fn mount_mock_sync_server() -> (MockServer, Arc<StdMutex<MockSyncServerState>>) {
    let server = MockServer::start().await;
    let state = Arc::new(StdMutex::new(MockSyncServerState::default()));
    Mock::given(method("GET"))
        .and(path("/healthz"))
        .respond_with(SyncServerResponder {
            state: state.clone(),
            expected_token: TEST_TOKEN.to_string(),
        })
        .mount(&server)
        .await;
    Mock::given(path_regex("^/v1/sync/.*"))
        .respond_with(SyncServerResponder {
            state: state.clone(),
            expected_token: TEST_TOKEN.to_string(),
        })
        .mount(&server)
        .await;
    (server, state)
}

async fn make_device(
    server_url: &str,
    device_name: &str,
) -> (SyncService, Arc<SqliteSyncStateStore>) {
    let db = setup_sync_test_database().await;
    let store = Arc::new(SqliteSyncStateStore::new(db));
    let crypto = Arc::new(AeadSyncCrypto::new(SyncArgon2Params::for_tests()));
    let transport = Arc::new(HttpSyncTransport::new());
    let credentials = Arc::new(InMemoryCredentials::default());
    let service = SyncService::new(crypto, transport, store.clone(), credentials);
    service
        .configure(ConfigureSyncInput {
            server_url: server_url.to_string(),
            device_name: device_name.to_string(),
            bearer_token: Some(TEST_TOKEN.to_string()),
            passphrase: Some(TEST_PASSPHRASE.to_string()),
        })
        .await
        .expect("configure device");
    (service, store)
}

#[tokio::test]
async fn end_to_end_multi_device_e2ee_push_pull_ack_and_conflict_resolution() {
    let (server, server_state) = mount_mock_sync_server().await;
    let (device_a, store_a) = make_device(&server.uri(), "MacBook Pro").await;
    let (device_b, store_b) = make_device(&server.uri(), "Linux Workstation").await;

    // Device A writes a confidential note and syncs.
    store_a
        .apply_workspace_note_change(
            "notes/secret-plan",
            SyncAction::Create,
            Some("Launch Roadmap"),
            Some("Zero-knowledge sync payload"),
        )
        .await
        .unwrap();

    let run_a1 = device_a.sync_now().await.expect("device A initial sync");
    assert_eq!(run_a1.pushed_count, 1);
    assert_eq!(run_a1.pulled_count, 0);
    assert_eq!(run_a1.conflicts_detected, 0);

    // Verify the server NEVER saw plaintext title or content!
    {
        let guard = server_state.lock().unwrap();
        assert_eq!(guard.observed_wire_payloads.len(), 1);
        let wire = &guard.observed_wire_payloads[0];
        assert_eq!(wire.title, None);
        let wire_content = wire.content.as_deref().expect("ciphertext envelope");
        assert!(!wire_content.contains("Launch Roadmap"));
        assert!(!wire_content.contains("Zero-knowledge sync payload"));
    }

    // Device B syncs and receives the decrypted note transparently.
    let run_b1 = device_b.sync_now().await.expect("device B pull");
    assert_eq!(run_b1.pulled_count, 1);
    assert_eq!(run_b1.last_acked_seq, 1);
    let doc_b = store_b
        .get_document("notes/secret-plan")
        .await
        .unwrap()
        .expect("synced doc on B");
    assert_eq!(doc_b.title.as_deref(), Some("Launch Roadmap"));
    assert_eq!(
        doc_b.content.as_deref(),
        Some("Zero-knowledge sync payload")
    );
    assert_eq!(doc_b.version, 1);

    // Concurrent conflicting edit: Device A pushes v2 while Device B edits based on v1.
    store_a
        .apply_workspace_note_change(
            "notes/secret-plan",
            SyncAction::Update,
            Some("Launch Roadmap v2"),
            Some("Device A revision"),
        )
        .await
        .unwrap();
    let run_a2 = device_a.sync_now().await.expect("device A push v2");
    assert_eq!(run_a2.pushed_count, 1);

    store_b
        .apply_workspace_note_change(
            "notes/secret-plan",
            SyncAction::Update,
            Some("Launch Roadmap B-fork"),
            Some("Device B conflicting revision"),
        )
        .await
        .unwrap();
    let run_b2 = device_b.sync_now().await.expect("device B conflict sync");
    assert_eq!(run_b2.conflicts_detected, 1);

    let conflicts_b = device_b.list_conflicts(false).await.unwrap();
    assert_eq!(conflicts_b.len(), 1);
    let conflict = &conflicts_b[0];
    assert_eq!(conflict.path, "notes/secret-plan");
    assert_eq!(conflict.server_version, Some(2));
    assert_eq!(conflict.incoming_base_version, Some(1));
    assert_eq!(
        conflict.local_content.as_deref(),
        Some("Device B conflicting revision")
    );

    // Resolve conflict via merge; verify merged_content sent to server is encrypted!
    let resolved = device_b
        .resolve_conflict(
            conflict.id,
            ConflictResolution::ResolvedMerge,
            Some("Launch Roadmap Merged".to_string()),
            Some("Combined A + B insights".to_string()),
        )
        .await
        .expect("resolve conflict");
    assert_eq!(resolved.status, ConflictStatus::ResolvedMerge);
    assert!(device_b.list_conflicts(false).await.unwrap().is_empty());

    {
        let guard = server_state.lock().unwrap();
        assert_eq!(guard.resolved_payloads.len(), 1);
        let merged_wire = guard.resolved_payloads[0]
            .merged_content
            .as_deref()
            .expect("encrypted merge envelope");
        assert!(!merged_wire.contains("Combined A + B insights"));
    }

    // Device B syncs the resolved merge to server and Device A pulls it.
    let run_b3 = device_b.sync_now().await.expect("device B push merge");
    assert_eq!(run_b3.pushed_count, 1);

    let run_a3 = device_a.sync_now().await.expect("device A pull merge");
    assert_eq!(run_a3.pulled_count, 1);
    let doc_a = store_a
        .get_document("notes/secret-plan")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(doc_a.title.as_deref(), Some("Launch Roadmap Merged"));
    assert_eq!(doc_a.content.as_deref(), Some("Combined A + B insights"));

    // Live remote status check works cleanly.
    let status_a = device_a.get_status(true).await.unwrap();
    assert!(status_a.configured);
    assert!(status_a.registered);
    assert_eq!(status_a.remote_reachable, Some(true));
    assert_eq!(status_a.pending_conflicts_count, 0);

    // Disconnect wipes credentials and local sync config cleanly.
    let after_disconnect = device_a.disconnect().await.unwrap();
    assert!(!after_disconnect.configured);
    assert!(!after_disconnect.has_bearer_token);
    assert!(!after_disconnect.has_passphrase);
    assert!(after_disconnect.server_url.is_none());
}

#[tokio::test]
async fn push_batches_over_1000_ops_into_multiple_server_requests() {
    let (server, server_state) = mount_mock_sync_server().await;
    let (device, _store) = make_device(&server.uri(), "Batch Tester").await;

    for idx in 0..1005 {
        device
            .enqueue_change(NewOutboxOp {
                client_op_id: Uuid::new_v4(),
                action: SyncAction::Create,
                path: format!("batch/doc-{idx}"),
                title: Some(format!("Doc {idx}")),
                content: Some(format!("Body {idx}")),
                base_version: Some(0),
            })
            .await
            .unwrap();
    }

    let summary = device.sync_now().await.expect("batched sync");
    assert_eq!(summary.pushed_count, 1005);
    assert_eq!(
        server_state.lock().unwrap().observed_wire_payloads.len(),
        1005
    );
}
