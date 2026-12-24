//! Store, repository, job and protocol tests (§12).

use lattice_core::shared::persistence::Database;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use sqlx::SqlitePool;
use tempfile::TempDir;

use super::protocol::{respond, route, Route, CSP};
use super::store::new_id;
use super::*;
use crate::features::web::mocks::MockPageCapture;
use crate::features::web::traits::page_snapshot::CaptureError;
use lattice_core::shared::error::Result;
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::runtime::jobs::JobHandler;

const CONVERSATION: &str = "conv-snap";
const URL: &str = "https://Example.com/article";

#[derive(Default)]
struct RecordingEvents(Mutex<Vec<(String, serde_json::Value)>>);

impl RecordingEvents {
    fn named(&self, name: &str) -> Vec<serde_json::Value> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(event, _)| event == name)
            .map(|(_, payload)| payload.clone())
            .collect()
    }
}

impl SnapshotEvents for RecordingEvents {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        self.0.lock().unwrap().push((event.to_string(), payload));
    }
}

struct Fixture {
    pool: SqlitePool,
    db: Database,
    dir: TempDir,
    capture: Arc<MockPageCapture>,
    events: Arc<RecordingEvents>,
    service: Arc<WebPageSnapshotService>,
}

async fn fixture() -> Fixture {
    fixture_with(true).await
}

/// The snapshot kind's handler is registered unless the test does it itself.
async fn fixture_with(register: bool) -> Fixture {
    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES (?, 'Snap', 'space_general', '2026-10-13T00:00:00Z', '2026-10-13T00:00:00Z')",
    )
    .bind(CONVERSATION)
    .execute(&pool)
    .await
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let capture = Arc::new(MockPageCapture::new());
    let events = Arc::new(RecordingEvents::default());
    let database = Database::new(pool.clone());
    let jobs = lattice_core::shared::runtime::jobs::JobRuntime::new(database.clone());
    let sweep_gate = Arc::new(lattice_core::shared::fs::SweepGate::default());
    sweep_gate.open();
    let service = Arc::new(WebPageSnapshotService::new(
        database.clone(),
        dir.path().join("web-snapshots"),
        capture.clone(),
        jobs.clone(),
        events.clone(),
        Arc::new(lattice_core::shared::runtime::background::BackgroundTasks::default()),
        sweep_gate,
        Arc::new(crate::features::web::di::DesktopFileIntentJournal::new(
            database.clone(),
        )),
    ));
    if register {
        let failures = jobs.register_all(vec![service.job_kind()]).await;
        assert!(failures.is_empty(), "{failures:?}");
    }
    Fixture {
        pool,
        db: database,
        dir,
        capture,
        events,
        service,
    }
}

impl Fixture {
    fn root(&self) -> std::path::PathBuf {
        self.dir.path().join("web-snapshots")
    }

    async fn settled(&self, url: &str) -> WebPageSnapshotDto {
        for _ in 0..500 {
            let dto = self.service.get(CONVERSATION, url).await.unwrap().unwrap();
            if dto.status != WebPageSnapshotStatus::Pending {
                return dto;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the snapshot never settled");
    }

    /// The statuses of every changed event so far, once the last is `ready`.
    async fn statuses_until_ready(&self) -> Vec<String> {
        for _ in 0..500 {
            let statuses: Vec<String> = self
                .events
                .named(CHANGED_EVENT)
                .iter()
                .map(|event| event["snapshot"]["status"].as_str().unwrap().to_string())
                .collect();
            if statuses.last().map(String::as_str) == Some("ready") {
                return statuses;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the ready event never arrived");
    }

    async fn ready(&self) -> WebPageSnapshotDto {
        self.service
            .ensure_capture(CONVERSATION, URL, false)
            .await
            .unwrap();
        let dto = self.settled(URL).await;
        assert_eq!(dto.status, WebPageSnapshotStatus::Ready);
        dto
    }

    async fn serve(
        &self,
        label: &str,
        path: &str,
        query: Option<&str>,
    ) -> tauri::http::Response<Vec<u8>> {
        respond(&self.service, label, "GET", path, query).await
    }
}

// --- store / repository / job -------------------------------------------

#[tokio::test]
async fn capture_goes_pending_then_ready_with_hash() {
    let f = fixture().await;
    let first = f
        .service
        .ensure_capture(CONVERSATION, URL, false)
        .await
        .unwrap();
    assert_eq!(first.status, WebPageSnapshotStatus::Pending);
    assert_eq!(first.normalized_url, "https://example.com/article");
    assert_eq!(first.id.len(), 32);

    let ready = f.settled(URL).await;
    assert_eq!(ready.status, WebPageSnapshotStatus::Ready);
    let bytes = std::fs::read(f.root().join(format!("{}.html", ready.id))).unwrap();
    assert_eq!(ready.sha256.as_deref(), Some(sha256_hex(&bytes).as_str()));
    assert_eq!(ready.byte_size, Some(bytes.len() as u64));
    assert_eq!(ready.verified, Some(true));
    assert_eq!(ready.method.as_deref(), Some("http"));
    assert_eq!(ready.resource_count, 2);
    assert!(!f.root().join(format!("{}.html.part", ready.id)).exists());

    // The row turns ready before the job announces it, so wait for the event.
    let statuses = f.statuses_until_ready().await;
    assert_eq!(statuses.first().map(String::as_str), Some("pending"));
    assert_eq!(statuses.last().map(String::as_str), Some("ready"));
}

#[cfg(unix)]
#[tokio::test]
async fn snapshot_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture().await;
    let ready = f.ready().await;
    let mode = std::fs::metadata(f.root().join(format!("{}.html", ready.id)))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test]
async fn first_wins() {
    let f = fixture().await;
    let ready = f.ready().await;
    let again = f
        .service
        .ensure_capture(CONVERSATION, "https://example.com/article ", false)
        .await
        .unwrap();
    assert_eq!(again.id, ready.id);
    assert_eq!(again.status, WebPageSnapshotStatus::Ready);
    assert_eq!(f.capture.calls(), 1);
    assert_eq!(f.service.list(CONVERSATION).await.unwrap().len(), 1);
}

#[tokio::test]
async fn failed_row_is_retried_only_on_request_with_a_new_job() {
    let f = fixture().await;
    f.capture.push(Err(CaptureError::Blocked { status: 403 }));
    f.service
        .ensure_capture(CONVERSATION, URL, false)
        .await
        .unwrap();
    let failed = f.settled(URL).await;
    assert_eq!(failed.status, WebPageSnapshotStatus::Failed);
    assert_eq!(failed.error_code.as_deref(), Some("blocked"));
    let repository = repository::SnapshotRepository::new(f.db.clone());
    let first_job = repository.get(&failed.id).await.unwrap().unwrap().job_id;

    // An automatic ensure leaves a failed row alone.
    let untouched = f
        .service
        .ensure_capture(CONVERSATION, URL, false)
        .await
        .unwrap();
    assert_eq!(untouched.status, WebPageSnapshotStatus::Failed);
    assert_eq!(f.capture.calls(), 1);

    let retried = f
        .service
        .ensure_capture(CONVERSATION, URL, true)
        .await
        .unwrap();
    assert_eq!(retried.id, failed.id);
    let ready = f.settled(URL).await;
    assert_eq!(ready.status, WebPageSnapshotStatus::Ready);
    assert_eq!(ready.error_code, None);
    let second_job = repository.get(&failed.id).await.unwrap().unwrap().job_id;
    assert!(second_job.is_some());
    assert_ne!(first_job, second_job);
    assert_eq!(f.capture.calls(), 2);
}

/// Panics on its first run, as a capture that hit a bug would, then runs the
/// real job; the runtime's word that it failed the job goes to the real job.
struct PanicsOnce {
    real: job::WebPageSnapshotJob,
    panicked: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl JobHandler for PanicsOnce {
    async fn run(
        &self,
        context: &lattice_core::shared::runtime::jobs::JobContext,
    ) -> Result<lattice_core::shared::runtime::jobs::JobOutcome> {
        if !self
            .panicked
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            panic!("capture exploded");
        }
        self.real.run(context).await
    }

    async fn failed_by_runtime(
        &self,
        record: &lattice_core::shared::runtime::jobs::JobRecord,
        code: &str,
    ) {
        self.real.failed_by_runtime(record, code).await;
    }
}

#[tokio::test]
async fn a_panic_in_the_job_leaves_a_failed_row_that_can_be_retried() {
    use lattice_core::shared::runtime::jobs::JobKindRegistration;
    let f = fixture_with(false).await;
    let failures = f
        .service
        .jobs()
        .register_all(vec![JobKindRegistration {
            kind: job::KIND.into(),
            handler: Arc::new(PanicsOnce {
                real: f.service.new_job_handler(),
                panicked: std::sync::atomic::AtomicBool::new(false),
            }),
            config: job::job_config(),
        }])
        .await;
    assert!(failures.is_empty(), "{failures:?}");

    f.service
        .ensure_capture(CONVERSATION, URL, false)
        .await
        .unwrap();
    let failed = f.settled(URL).await;
    assert_eq!(failed.status, WebPageSnapshotStatus::Failed);

    f.service
        .ensure_capture(CONVERSATION, URL, true)
        .await
        .unwrap();
    assert_eq!(f.settled(URL).await.status, WebPageSnapshotStatus::Ready);
}

#[tokio::test]
async fn a_job_the_runtime_failed_for_stopping_the_app_leaves_a_failed_row_that_can_be_retried() {
    use lattice_core::shared::runtime::jobs::RecoveryPolicy;
    let f = fixture_with(false).await;
    // No handler is registered, so the queued job stays queued.
    let queued = f
        .service
        .ensure_capture(CONVERSATION, URL, false)
        .await
        .unwrap();
    let job_id = repository::SnapshotRepository::new(f.db.clone())
        .get(&queued.id)
        .await
        .unwrap()
        .unwrap()
        .job_id
        .expect("the row names its job");
    let store = f.service.jobs().store();
    store.claim(&job_id).await.unwrap().unwrap();
    store
        .recover(job::KIND, RecoveryPolicy::Requeue)
        .await
        .unwrap();
    store.claim(&job_id).await.unwrap().unwrap();

    let failures = f
        .service
        .jobs()
        .register_all(vec![f.service.job_kind()])
        .await;
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(
        f.service
            .jobs()
            .store()
            .get(&job_id)
            .await
            .unwrap()
            .error_code
            .as_deref(),
        Some("stopped_the_app")
    );
    let failed = f.settled(URL).await;
    assert_eq!(failed.status, WebPageSnapshotStatus::Failed);

    f.service
        .ensure_capture(CONVERSATION, URL, true)
        .await
        .unwrap();
    assert_eq!(f.settled(URL).await.status, WebPageSnapshotStatus::Ready);
}

#[tokio::test]
async fn non_web_urls_are_refused() {
    let f = fixture().await;
    assert!(f
        .service
        .ensure_capture(CONVERSATION, "file:///etc/passwd", false)
        .await
        .is_err());
}

/// The rows went with their conversation, but not through the app's delete:
/// nothing records the page as let go of, so the sweep keeps it.
#[tokio::test]
async fn a_page_whose_row_went_with_no_record_of_it_is_kept() {
    let f = fixture().await;
    let ready = f.ready().await;
    let file = f.root().join(format!("{}.html", ready.id));
    sqlx::query("DELETE FROM conversations WHERE id = ?")
        .bind(CONVERSATION)
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(f.service.list(CONVERSATION).await.unwrap().is_empty());
    let report = f.service.sweep().await.unwrap();
    assert_eq!(report.removed_orphans, 0);
    assert!(file.exists(), "a page no record names is kept");
}

#[tokio::test]
async fn deleting_its_conversation_lets_the_sweep_take_a_page() {
    let f = fixture().await;
    let ready = f.ready().await;
    let file = f.root().join(format!("{}.html", ready.id));
    crate::features::conversation::repository::ConversationRepository::new(f.db.clone())
        .delete(CONVERSATION)
        .await
        .unwrap();
    assert!(file.exists(), "the delete alone removes no file");

    let report = f.service.sweep().await.unwrap();

    assert_eq!(report.removed_orphans, 1);
    assert!(!file.exists());
    let records: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM file_intents")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(records, 0, "the record goes with its page");
}

#[tokio::test]
async fn sweep_removes_stale_parts_and_keeps_live_pages_and_pages_no_record_names() {
    let f = fixture().await;
    let ready = f.ready().await;
    let root = f.root();
    let live = root.join(format!("{}.html", ready.id));
    let unnamed = root.join(format!("{}.html", new_id()));
    let stale = root.join(format!("{}.html.part", new_id()));
    let fresh = root.join(format!("{}.html.part", new_id()));
    let unrelated = root.join("notes.txt");
    for path in [&unnamed, &stale, &fresh, &unrelated] {
        std::fs::write(path, b"x").unwrap();
    }
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
        .unwrap();

    let report = f.service.sweep().await.unwrap();
    assert_eq!(report.removed_orphans, 0);
    assert_eq!(report.removed_parts, 1);
    assert!(live.exists() && fresh.exists() && unrelated.exists());
    assert!(unnamed.exists(), "a page no record names is kept");
    assert!(!stale.exists());
}

// --- protocol ------------------------------------------------------------

#[test]
fn routes_parse_ids_links_and_refuse_everything_else() {
    let id = "0123456789abcdef0123456789abcdef";
    assert_eq!(
        route("GET", &format!("/{id}/index.html"), None),
        Route::Snapshot {
            id: id.into(),
            clean: false
        }
    );
    // convertFileSrc percent-encodes the whole path.
    assert_eq!(
        route("GET", &format!("/{id}%2Findex.html"), Some("clean=1")),
        Route::Snapshot {
            id: id.into(),
            clean: true
        }
    );
    for bad in [
        "/../etc/passwd".to_string(),
        "/%2E%2E%2Fetc%2Fpasswd".to_string(),
        format!("/{id}/../../x/index.html"),
        format!("/{}/index.html", id.to_uppercase()),
        format!("/{id}%252Findex.html"),
        format!("/{id}"),
        "/".to_string(),
    ] {
        assert_eq!(route("GET", &bad, None), Route::NotFound, "{bad}");
    }
    assert_eq!(
        route("POST", &format!("/{id}/index.html"), None),
        Route::NotFound
    );

    let link = format!(
        "u={}&s={id}",
        urlencoding::encode("https://example.com/a?b=c")
    );
    assert_eq!(
        route("GET", "/l", Some(&link)),
        Route::Link {
            url: "https://example.com/a?b=c".into(),
            id: id.into()
        }
    );
    let script = format!("u={}&s={id}", urlencoding::encode("javascript:alert(1)"));
    assert_eq!(route("GET", "/l", Some(&script)), Route::NotFound);
    let long = format!("u=https%3A%2F%2Fexample.com%2F{}&s={id}", "a".repeat(2100));
    assert_eq!(route("GET", "/l", Some(&long)), Route::NotFound);
    assert_eq!(
        route("GET", "/l", Some("u=https%3A%2F%2Fexample.com&s=nope")),
        Route::NotFound
    );
}

#[tokio::test]
async fn serves_a_ready_snapshot_with_locked_headers_only_to_main() {
    let f = fixture().await;
    let ready = f.ready().await;
    let path = format!("/{}%2Findex.html", ready.id);

    let ok = f.serve("main", &path, None).await;
    assert_eq!(ok.status(), 200);
    let headers = ok.headers();
    assert_eq!(headers["content-type"], "text/html; charset=utf-8");
    assert_eq!(headers["content-security-policy"], CSP);
    assert_eq!(headers["referrer-policy"], "no-referrer");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(headers["content-length"], ok.body().len().to_string());
    let on_disk = std::fs::read(f.root().join(format!("{}.html", ready.id))).unwrap();
    assert_eq!(ok.body(), &on_disk);

    let hidden = f.serve("page-reader-1", &path, None).await;
    assert_eq!(hidden.status(), 404);
    assert!(hidden.body().is_empty());
    assert_eq!(hidden.headers()["cache-control"], "no-store");
}

#[tokio::test]
async fn clean_layer_is_added_only_with_clean_1_and_never_written_to_disk() {
    let f = fixture().await;
    let ready = f.ready().await;
    let path = format!("/{}/index.html", ready.id);
    let plain = f.serve("main", &path, None).await;
    assert!(!String::from_utf8_lossy(plain.body()).contains("lattice-clean"));
    let clean = f.serve("main", &path, Some("clean=1")).await;
    let body = String::from_utf8_lossy(clean.body()).to_string();
    let style = body.find("<style id=\"lattice-clean\">").unwrap();
    assert!(style < body.find("</head>").unwrap());
    let on_disk = std::fs::read_to_string(f.root().join(format!("{}.html", ready.id))).unwrap();
    assert!(!on_disk.contains("lattice-clean"));
}

#[tokio::test]
async fn a_tampered_file_is_refused_with_409() {
    let f = fixture().await;
    let ready = f.ready().await;
    std::fs::write(
        f.root().join(format!("{}.html", ready.id)),
        b"<html><head></head><body>forged</body></html>",
    )
    .unwrap();
    let refused = f
        .serve("main", &format!("/{}/index.html", ready.id), None)
        .await;
    assert_eq!(refused.status(), 409);
    assert_eq!(refused.headers()["content-security-policy"], CSP);
    assert!(String::from_utf8_lossy(refused.body()).contains("no longer matches"));
    let dto = f.service.get(CONVERSATION, URL).await.unwrap().unwrap();
    assert_eq!(dto.verified, Some(false));
}

#[tokio::test]
async fn unknown_ids_are_404_and_pending_rows_are_425() {
    let f = fixture().await;
    let unknown = f
        .serve("main", &format!("/{}/index.html", new_id()), None)
        .await;
    assert_eq!(unknown.status(), 404);
    assert_eq!(unknown.headers()["content-security-policy"], CSP);

    let repository = repository::SnapshotRepository::new(f.db.clone());
    let (row, created) = repository
        .insert_or_get(
            &new_id(),
            CONVERSATION,
            "https://example.com/pending",
            "https://example.com/pending",
        )
        .await
        .unwrap();
    assert!(created);
    let pending = f
        .serve("main", &format!("/{}/index.html", row.id), None)
        .await;
    assert_eq!(pending.status(), 425);
}

#[tokio::test]
async fn link_clicks_answer_204_and_emit_the_link_event() {
    let f = fixture().await;
    let id = new_id();
    let query = format!(
        "u={}&s={id}",
        urlencoding::encode("https://example.org/next")
    );
    let answered = f.serve("main", "/l", Some(&query)).await;
    assert_eq!(answered.status(), 204);
    assert!(answered.body().is_empty());
    assert_eq!(
        f.events.named(LINK_EVENT),
        vec![serde_json::json!({ "snapshotId": id, "url": "https://example.org/next" })]
    );
    // Hidden windows never reach the event.
    assert_eq!(
        f.serve("page-reader-2", "/l", Some(&query)).await.status(),
        404
    );
    assert_eq!(f.events.named(LINK_EVENT).len(), 1);
}

#[tokio::test]
async fn viewer_resolves_snapshot_without_conversation_id() {
    let f = fixture().await;
    let ready = f.ready().await;
    assert_eq!(ready.status, WebPageSnapshotStatus::Ready);

    // get("", URL) finds the ready snapshot from CONVERSATION
    let resolved = f.service.get("", URL).await.unwrap();
    assert!(resolved.is_some());
    let found = resolved.unwrap();
    assert_eq!(found.id, ready.id);
    assert_eq!(found.conversation_id, CONVERSATION);

    // ensure_capture("", "https://example.com/standalone", false) succeeds when conversation_id is empty
    let standalone = f
        .service
        .ensure_capture("", "https://example.com/standalone", false)
        .await
        .unwrap();
    assert_eq!(standalone.status, WebPageSnapshotStatus::Pending);
    assert!(!standalone.conversation_id.is_empty());
}

#[tokio::test]
async fn dto_includes_reader_text_when_saved_in_conversation_sources() {
    let f = fixture().await;
    let _ready = f.ready().await;
    let normalized = lattice_core::shared::http::normalize_web_source_url(URL);
    sqlx::query(
        "INSERT INTO conversation_web_sources (id, conversation_id, url, normalized_url, title, content, added_at) \
         VALUES ('cws-1', ?, ?, ?, 'Article', 'Full saved page article text', '2026-10-15T00:00:00Z')",
    )
    .bind(CONVERSATION)
    .bind(URL)
    .bind(&normalized)
    .execute(&f.pool)
    .await
    .unwrap();

    let dto = f.service.get("", URL).await.unwrap().unwrap();
    assert_eq!(
        dto.reader_text.as_deref(),
        Some("Full saved page article text")
    );
}

#[tokio::test]
async fn retry_true_on_ready_row_recaptures_it() {
    let f = fixture().await;
    let ready = f.ready().await;
    assert_eq!(ready.status, WebPageSnapshotStatus::Ready);
    assert_eq!(f.capture.calls(), 1);

    // retry = false on ready row does nothing (returns existing row)
    let same = f
        .service
        .ensure_capture(CONVERSATION, URL, false)
        .await
        .unwrap();
    assert_eq!(same.status, WebPageSnapshotStatus::Ready);
    assert_eq!(f.capture.calls(), 1);

    // retry = true on ready row resets it to pending and triggers capture again
    let recaptured = f
        .service
        .ensure_capture(CONVERSATION, URL, true)
        .await
        .unwrap();
    assert_eq!(recaptured.id, ready.id);
    let ready_again = f.settled(URL).await;
    assert_eq!(ready_again.status, WebPageSnapshotStatus::Ready);
    assert_eq!(f.capture.calls(), 2);
}

#[tokio::test]
async fn failed_capture_with_saved_reader_text_falls_back_to_offline_archive() {
    let f = fixture().await;
    let normalized = lattice_core::shared::http::normalize_web_source_url(URL);
    sqlx::query(
        "INSERT INTO conversation_web_sources (id, conversation_id, url, normalized_url, title, content, added_at) \
         VALUES ('cws-fallback', ?, ?, ?, 'Saved Article Title', 'Archived article body content for fallback test', '2026-10-15T00:00:00Z')",
    )
    .bind(CONVERSATION)
    .bind(URL)
    .bind(&normalized)
    .execute(&f.pool)
    .await
    .unwrap();

    // Mock capture to return a blocked error
    f.capture.push(Err(CaptureError::Blocked { status: 403 }));

    let first = f
        .service
        .ensure_capture(CONVERSATION, URL, false)
        .await
        .unwrap();
    assert_eq!(first.status, WebPageSnapshotStatus::Pending);

    let settled = f.settled(URL).await;
    assert_eq!(settled.status, WebPageSnapshotStatus::Ready);
    assert!(settled.partial);
    assert!(settled
        .partial_reasons
        .contains(&"offline_archive".to_string()));
    assert_eq!(settled.title.as_deref(), Some("Saved Article Title"));

    // Check that the generated html on disk contains the archived content
    let html = std::fs::read_to_string(f.root().join(format!("{}.html", settled.id))).unwrap();
    assert!(html.contains("Archived article body content for fallback test"));
}

#[tokio::test]
async fn find_for_viewer_matches_requested_and_final_url() {
    let f = fixture().await;
    let ready = f.ready().await;
    assert_eq!(ready.status, WebPageSnapshotStatus::Ready);

    let found_by_requested = f.service.get("", URL).await.unwrap().unwrap();
    assert_eq!(found_by_requested.id, ready.id);

    sqlx::query("UPDATE web_page_snapshots SET final_url = 'https://example.com/article?resolved=1' WHERE id = ?")
        .bind(&ready.id)
        .execute(&f.pool)
        .await
        .unwrap();

    let found_by_final = f
        .service
        .get("", "https://example.com/article?resolved=1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found_by_final.id, ready.id);
}

#[tokio::test]
async fn standalone_capture_without_conversation_uses_library_bucket_not_most_recent_chat() {
    let f = fixture().await;

    let row = f.service.ensure_capture("", URL, false).await.unwrap();
    assert_eq!(
        row.conversation_id,
        repository::LIBRARY_CONVERSATION,
        "standalone /search or /references captures must never attach to an unrelated chat"
    );
    assert_ne!(row.conversation_id, CONVERSATION);
}
