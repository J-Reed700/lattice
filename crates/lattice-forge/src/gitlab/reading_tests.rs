use lattice_core::domain::git_review::forge::{ChangeRequestState, ChecksState, ReviewerVerdict};
use lattice_core::domain::git_review::{ChangeStatus, FileMode, ForgeHost, ProjectPath};
use serde_json::{json, Value};

use super::*;

fn cr() -> ChangeRequestRef {
    ChangeRequestRef::new(
        ForgeHost::parse("gitlab.example.com").unwrap(),
        ProjectPath::parse("group/sub/project").unwrap(),
        12,
    )
    .unwrap()
}

fn user(name: &str, id: u64) -> Value {
    json!({
        "id": id,
        "username": name,
        "name": format!("{name} Person"),
        "avatar_url": format!("https://gitlab.example.com/uploads/{name}.png"),
        "web_url": format!("https://gitlab.example.com/{name}"),
    })
}

const MR_URL: &str = "https://gitlab.example.com/group/sub/project/-/merge_requests/12";

fn mr_json() -> Value {
    json!({
        "iid": 12,
        "title": "Add column strip",
        "description": "Longer words.",
        "state": "opened",
        "draft": false,
        "created_at": "2026-12-01T09:00:00.000Z",
        "updated_at": "2026-12-02T10:30:00.000Z",
        "author": user("alice", 1),
        "source_branch": "feature",
        "target_branch": "main",
        "web_url": MR_URL,
        "labels": ["bug", "ui"],
        "reviewers": [user("bob", 2), user("carol", 3)],
        "sha": "c".repeat(40),
        "diff_refs": {
            "base_sha": "a".repeat(40),
            "start_sha": "b".repeat(40),
            "head_sha": "c".repeat(40),
        },
        "head_pipeline": {
            "id": 99,
            "status": "running",
            "web_url": "https://gitlab.example.com/group/sub/project/-/pipelines/99",
        },
    })
}

fn parsed(value: Value) -> MergeRequest {
    serde_json::from_value(value).unwrap()
}

fn with(changes: Value) -> MergeRequest {
    let mut value = mr_json();
    for (key, field) in changes.as_object().unwrap() {
        value[key] = field.clone();
    }
    parsed(value)
}

fn people(names: &[(&str, u64)]) -> Vec<User> {
    names
        .iter()
        .map(|(name, id)| serde_json::from_value(user(name, *id)).unwrap())
        .collect()
}

fn around(me: &str) -> Around<'_> {
    Around {
        me,
        approvers: Vec::new(),
        commits: 3,
        checks: None,
        web_url: "https://fallback.example.com/mr".to_owned(),
    }
}

// --- A merge request as a change request ------------------------------------

#[test]
fn a_merge_request_maps_onto_a_change_request() {
    let request = change_request_of(&cr(), parsed(mr_json()), around("bob")).unwrap();
    assert_eq!(request.summary.cr, cr());
    assert_eq!(request.summary.title, "Add column strip");
    assert_eq!(request.summary.author.login, "alice");
    assert_eq!(request.summary.state, ChangeRequestState::Open);
    assert_eq!(
        request.summary.updated_at,
        millis(Some("2026-12-02T10:30:00.000Z"))
    );
    assert_eq!(request.created_at, millis(Some("2026-12-01T09:00:00.000Z")));
    assert_eq!(request.description_md, "Longer words.");
    assert_eq!(request.source_branch, "feature");
    assert_eq!(request.target_branch, "main");
    assert_eq!(request.web_url, MR_URL);
    assert_eq!(request.labels, ["bug", "ui"]);
    assert_eq!(request.commits, 3);
    assert_eq!(request.checks, None);
}

#[test]
fn the_revisions_are_diff_refs_with_the_merge_base_as_base() {
    let request = change_request_of(&cr(), parsed(mr_json()), around("bob")).unwrap();
    assert_eq!(request.revisions.base.as_str(), "a".repeat(40));
    assert_eq!(request.revisions.start.as_str(), "b".repeat(40));
    assert_eq!(request.revisions.head.as_str(), "c".repeat(40));
}

#[test]
fn a_merge_request_gitlab_is_still_preparing_says_so() {
    for diff_refs in [
        Value::Null,
        json!({ "base_sha": null, "start_sha": null, "head_sha": null }),
        json!({ "base_sha": "a".repeat(40), "start_sha": "b".repeat(40), "head_sha": "" }),
    ] {
        let error = change_request_of(
            &cr(),
            with(json!({ "diff_refs": diff_refs })),
            around("bob"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("still preparing"), "{error}");
    }
}

#[test]
fn a_commit_id_gitlab_sends_that_isnt_one_is_unusable_not_a_panic() {
    let refs = DiffRefs {
        base_sha: "nope".into(),
        start_sha: "b".repeat(40),
        head_sha: "c".repeat(40),
    };
    let error = revisions_of(Some(&refs)).unwrap_err();
    assert!(error.to_string().contains("a commit id"), "{error}");
}

#[test]
fn state_follows_the_state_and_the_draft_flag() {
    let state = |changes: Value| {
        change_request_of(&cr(), with(changes), around("x"))
            .unwrap()
            .summary
            .state
    };
    assert_eq!(state(json!({})), ChangeRequestState::Open);
    assert_eq!(state(json!({ "draft": true })), ChangeRequestState::Draft);
    assert_eq!(
        state(json!({ "draft": false, "work_in_progress": true })),
        ChangeRequestState::Draft
    );
    assert_eq!(
        state(json!({ "state": "merged" })),
        ChangeRequestState::Merged
    );
    assert_eq!(
        state(json!({ "state": "closed" })),
        ChangeRequestState::Closed
    );
    assert_eq!(
        state(json!({ "state": "locked" })),
        ChangeRequestState::Closed
    );
    assert_eq!(
        state(json!({ "state": "merged", "draft": true })),
        ChangeRequestState::Merged
    );
}

#[test]
fn a_review_is_requested_of_the_token_user_who_is_a_reviewer() {
    let requested = |me: &str| {
        change_request_of(&cr(), parsed(mr_json()), around(me))
            .unwrap()
            .summary
            .review_requested
    };
    assert!(requested("bob"));
    assert!(requested("carol"));
    assert!(!requested("alice"));
    assert!(!requested("dave"));
}

#[test]
fn a_missing_description_and_address_fall_back() {
    let mut value = mr_json();
    value["description"] = Value::Null;
    value["web_url"] = Value::Null;
    value["labels"] = Value::Null;
    let request = change_request_of(&cr(), parsed(value), around("x")).unwrap();
    assert_eq!(request.description_md, "");
    assert_eq!(request.web_url, "https://fallback.example.com/mr");
    assert!(request.labels.is_empty());
}

#[test]
fn a_missing_author_is_the_ghost() {
    let request = change_request_of(&cr(), with(json!({ "author": null })), around("x")).unwrap();
    assert_eq!(request.summary.author.login, "ghost");
}

// --- Reviewers ---------------------------------------------------------------

fn standing(statuses: &[ReviewerStatus]) -> Vec<(&str, ReviewerVerdict)> {
    statuses
        .iter()
        .map(|status| (status.user.login.as_str(), status.verdict))
        .collect()
}

#[test]
fn a_reviewer_who_approved_is_approved_and_the_rest_are_still_asked() {
    let reviewers = reviewers_of(&people(&[("bob", 2)]), &people(&[("bob", 2), ("carol", 3)]));
    assert_eq!(
        standing(&reviewers),
        [
            ("bob", ReviewerVerdict::Approved),
            ("carol", ReviewerVerdict::Requested)
        ]
    );
}

#[test]
fn an_approver_nobody_asked_still_shows_as_approved() {
    let reviewers = reviewers_of(&people(&[("dave", 4)]), &people(&[("carol", 3)]));
    assert_eq!(
        standing(&reviewers),
        [
            ("dave", ReviewerVerdict::Approved),
            ("carol", ReviewerVerdict::Requested)
        ]
    );
}

#[test]
fn with_no_approvals_every_reviewer_is_requested() {
    let reviewers = reviewers_of(&[], &people(&[("bob", 2), ("carol", 3)]));
    assert_eq!(
        standing(&reviewers),
        [
            ("bob", ReviewerVerdict::Requested),
            ("carol", ReviewerVerdict::Requested)
        ]
    );
    assert!(reviewers_of(&[], &[]).is_empty());
}

#[test]
fn approvals_reach_the_change_request_through_its_reviewers() {
    let mut context = around("bob");
    context.approvers = people(&[("carol", 3)]);
    let request = change_request_of(&cr(), parsed(mr_json()), context).unwrap();
    assert_eq!(
        standing(&request.reviewers),
        [
            ("carol", ReviewerVerdict::Approved),
            ("bob", ReviewerVerdict::Requested)
        ]
    );
}

// --- Checks ------------------------------------------------------------------

fn job(status: &str, allow_failure: bool) -> Job {
    serde_json::from_value(json!({ "status": status, "allow_failure": allow_failure })).unwrap()
}

fn counts(passed: u32, failed: u32, pending: u32) -> Counts {
    Counts {
        passed,
        failed,
        pending,
    }
}

#[test]
fn jobs_are_counted_by_how_they_stand() {
    let jobs = [
        job("success", false),
        job("skipped", false),
        job("failed", false),
        job("canceled", false),
        job("running", false),
        job("pending", false),
        job("created", false),
    ];
    assert_eq!(counts_from_jobs(&jobs), counts(2, 2, 3));
}

#[test]
fn a_job_that_may_fail_doesnt_make_the_checks_fail() {
    assert_eq!(counts_from_jobs(&[job("failed", true)]), counts(1, 0, 0));
    assert_eq!(counts_from_jobs(&[job("failed", false)]), counts(0, 1, 0));
}

#[test]
fn a_manual_job_nobody_needs_to_start_isnt_pending_but_a_blocking_one_is() {
    assert_eq!(counts_from_jobs(&[job("manual", true)]), Counts::default());
    assert_eq!(counts_from_jobs(&[job("manual", false)]), counts(0, 0, 1));
}

#[test]
fn a_pipeline_stands_in_as_one_check() {
    for status in ["success", "skipped"] {
        assert_eq!(counts_from_pipeline(status), counts(1, 0, 0), "{status}");
    }
    for status in ["failed", "canceled"] {
        assert_eq!(counts_from_pipeline(status), counts(0, 1, 0), "{status}");
    }
    for status in [
        "created",
        "pending",
        "running",
        "waiting_for_resource",
        "preparing",
        "scheduled",
        "manual",
        "a_status_gitlab_adds_later",
    ] {
        assert_eq!(counts_from_pipeline(status), counts(0, 0, 1), "{status}");
    }
    assert_eq!(counts_from_pipeline(""), Counts::default());
}

#[test]
fn counts_become_a_state_the_way_the_domain_adds_them_up() {
    let url = Some("https://gitlab.example.com/p/-/pipelines/1".to_owned());
    let summary = |counts| checks_of(counts, "running", url.clone()).unwrap();
    assert_eq!(summary(counts(5, 1, 2)).state, ChecksState::Failed);
    assert_eq!(summary(counts(5, 0, 2)).state, ChecksState::Pending);
    assert_eq!(summary(counts(5, 0, 0)).state, ChecksState::Passed);
    let whole = summary(counts(5, 1, 2));
    assert_eq!((whole.passed, whole.failed, whole.pending), (5, 1, 2));
    assert_eq!(whole.web_url, url);
    assert_eq!(checks_of(Counts::default(), "running", url), None);
}

#[test]
fn a_failed_or_canceled_pipeline_is_failed_whatever_its_jobs_count_to() {
    // Every counted job passed (a failed one was retried, or was allowed to
    // fail), yet the pipeline is not a pass.
    let passed = counts(5, 0, 0);
    for status in ["failed", "canceled", "canceling"] {
        let summary = checks_of(passed, status, None).unwrap();
        assert_eq!(summary.state, ChecksState::Failed, "{status}");
        assert_eq!(
            (summary.passed, summary.failed),
            (5, 0),
            "the jobs are still counted"
        );
    }
    for status in ["success", "running", "pending", "manual", "skipped"] {
        let summary = checks_of(passed, status, None).unwrap();
        assert_eq!(summary.state, ChecksState::Passed, "{status}");
    }
    assert_eq!(checks_of(Counts::default(), "failed", None), None);
}

// --- Files -------------------------------------------------------------------

fn entry(changes: Value) -> DiffEntry {
    let mut value = json!({
        "old_path": "src/a.rs",
        "new_path": "src/a.rs",
        "a_mode": "100644",
        "b_mode": "100644",
        "new_file": false,
        "renamed_file": false,
        "deleted_file": false,
        "diff": "@@ -1 +1 @@\n-a\n+b\n",
    });
    for (key, field) in changes.as_object().unwrap() {
        value[key] = field.clone();
    }
    serde_json::from_value(value).unwrap()
}

fn status(entry: &DiffEntry) -> ChangeStatus {
    status_of(
        entry,
        mode_of(entry.a_mode.as_deref()),
        mode_of(entry.b_mode.as_deref()),
    )
}

#[test]
fn flags_say_added_deleted_and_modified() {
    assert_eq!(status(&entry(json!({}))), ChangeStatus::Modified);
    assert_eq!(
        status(&entry(json!({ "new_file": true, "a_mode": "0" }))),
        ChangeStatus::Added
    );
    assert_eq!(
        status(&entry(json!({ "deleted_file": true, "b_mode": "0" }))),
        ChangeStatus::Deleted
    );
}

#[test]
fn a_rename_is_exactly_alike_when_its_diff_is_empty_and_at_least_half_otherwise() {
    let renamed = |changes: Value| {
        let mut all =
            json!({ "renamed_file": true, "old_path": "src/old.rs", "new_path": "src/new.rs" });
        for (key, field) in changes.as_object().unwrap() {
            all[key] = field.clone();
        }
        status(&entry(all))
    };
    assert_eq!(
        renamed(json!({ "diff": "" })),
        ChangeStatus::Renamed { similarity: 100 }
    );
    assert_eq!(renamed(json!({})), ChangeStatus::Renamed { similarity: 50 });
    // A diff GitLab left out for size says nothing about the content.
    assert_eq!(
        renamed(json!({ "diff": "", "collapsed": true })),
        ChangeStatus::Renamed { similarity: 50 }
    );
    assert_eq!(
        renamed(json!({ "diff": "", "too_large": true })),
        ChangeStatus::Renamed { similarity: 50 }
    );
}

#[test]
fn a_submodule_is_a_submodule_whatever_else_changed() {
    let modes = json!({ "a_mode": "160000", "b_mode": "160000" });
    assert_eq!(status(&entry(modes)), ChangeStatus::Submodule);
    let added = json!({ "new_file": true, "a_mode": "0", "b_mode": "160000" });
    assert_eq!(status(&entry(added)), ChangeStatus::Submodule);
    let removed = json!({ "deleted_file": true, "a_mode": "160000", "b_mode": "0" });
    assert_eq!(status(&entry(removed)), ChangeStatus::Submodule);
}

#[test]
fn a_file_that_becomes_a_link_or_back_is_a_type_change() {
    let to_link = json!({ "a_mode": "100644", "b_mode": "120000" });
    assert_eq!(status(&entry(to_link)), ChangeStatus::TypeChanged);
    let from_link = json!({ "a_mode": "120000", "b_mode": "100755" });
    assert_eq!(status(&entry(from_link)), ChangeStatus::TypeChanged);
}

#[test]
fn becoming_executable_or_staying_a_link_is_a_modification() {
    let executable = json!({ "a_mode": "100644", "b_mode": "100755" });
    assert_eq!(status(&entry(executable)), ChangeStatus::Modified);
    let link = json!({ "a_mode": "120000", "b_mode": "120000" });
    assert_eq!(status(&entry(link)), ChangeStatus::Modified);
}

#[test]
fn modes_come_from_octal_text_and_zero_means_no_such_side() {
    assert_eq!(mode_of(Some("100644")), Some(FileMode::Regular));
    assert_eq!(mode_of(Some("100755")), Some(FileMode::Executable));
    assert_eq!(mode_of(Some("120000")), Some(FileMode::Symlink));
    assert_eq!(mode_of(Some("160000")), Some(FileMode::Submodule));
    assert_eq!(mode_of(Some("0")), None);
    assert_eq!(mode_of(Some("")), None);
    assert_eq!(mode_of(Some("not a mode")), None);
    assert_eq!(mode_of(None), None);
}

#[test]
fn a_listing_entrys_mode_is_its_own_or_a_submodule_for_a_commit() {
    let tree = |kind: &str, mode: Value| -> TreeEntry {
        serde_json::from_value(
            json!({ "id": "a".repeat(40), "name": "x", "type": kind, "mode": mode }),
        )
        .unwrap()
    };
    assert_eq!(
        tree_mode(&tree("blob", json!("100755"))),
        Some(FileMode::Executable)
    );
    assert_eq!(
        tree_mode(&tree("commit", json!("160000"))),
        Some(FileMode::Submodule)
    );
    assert_eq!(
        tree_mode(&tree("commit", Value::Null)),
        Some(FileMode::Submodule)
    );
    assert_eq!(tree_mode(&tree("blob", Value::Null)), None);
}

#[test]
fn a_changed_file_is_at_its_new_path_and_came_from_its_old_one() {
    let renamed = entry(json!({ "old_path": "src/old.rs", "new_path": "lib/new.rs" }));
    assert_eq!(paths_of(&renamed), ("lib/new.rs", "src/old.rs"));
    // Either name missing is taken from the other.
    assert_eq!(
        paths_of(&entry(json!({ "old_path": "" }))),
        ("src/a.rs", "src/a.rs")
    );
    assert_eq!(
        paths_of(&entry(json!({ "new_path": "" }))),
        ("src/a.rs", "src/a.rs")
    );
}

#[test]
fn the_directory_of_a_path_is_all_but_its_last_segment() {
    assert_eq!(parent_of("src/a/b.rs"), "src/a");
    assert_eq!(parent_of("src/b.rs"), "src");
    assert_eq!(parent_of("b.rs"), "");
}

// --- Commits -----------------------------------------------------------------

fn commit_item(changes: Value) -> CommitItem {
    let mut value = json!({
        "id": "a".repeat(40),
        "parent_ids": ["b".repeat(40), "c".repeat(40)],
        "title": "Fix the strip",
        "message": "Fix the strip\n\nIt was one column too wide.",
        "author_name": "Alice Person",
        "author_email": "alice@example.com",
        "authored_date": "2026-12-01T09:00:00.000+01:00",
        "committed_date": "2026-12-01T09:05:00.000+01:00",
    });
    for (key, field) in changes.as_object().unwrap() {
        value[key] = field.clone();
    }
    serde_json::from_value(value).unwrap()
}

#[test]
fn a_commit_is_its_title_its_parents_in_order_and_its_author() {
    let summary = commit_summary(commit_item(json!({}))).unwrap();
    assert_eq!(summary.id.as_str(), "a".repeat(40));
    assert_eq!(
        summary
            .parents
            .iter()
            .map(|parent| parent.as_str().to_owned())
            .collect::<Vec<_>>(),
        ["b".repeat(40), "c".repeat(40)]
    );
    assert_eq!(summary.subject, "Fix the strip");
    assert_eq!(summary.author.name, "Alice Person");
    assert_eq!(summary.author.email, "alice@example.com");
    assert_eq!(summary.author.at, millis(Some("2026-12-01T08:00:00.000Z")));
}

#[test]
fn a_commit_without_a_title_has_its_messages_first_line_as_subject() {
    let summary = commit_summary(commit_item(json!({ "title": null }))).unwrap();
    assert_eq!(summary.subject, "Fix the strip");
    let blank = commit_summary(commit_item(
        json!({ "title": "  ", "message": "Second try\nmore" }),
    ))
    .unwrap();
    assert_eq!(blank.subject, "Second try");
}

#[test]
fn a_commit_id_gitlab_sends_that_isnt_one_is_unusable() {
    assert!(commit_summary(commit_item(json!({ "id": "short" }))).is_err());
    assert!(commit_summary(commit_item(json!({ "parent_ids": ["short"] }))).is_err());
}

#[tokio::test]
async fn list_requests_paginates_up_to_rate_limit_page_budget() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(user("bob", 2)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/acme%2Fwidgets/merge_requests"))
        .respond_with(|request: &Request| {
            let page: u64 = request
                .url
                .query_pairs()
                .find(|(name, _)| name == "page")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(1);
            let mut mr = mr_json();
            mr["iid"] = json!(page);
            mr["title"] = json!(format!("MR {page}"));
            let mut response = ResponseTemplate::new(200).set_body_json(json!([mr]));
            if page < 4 {
                response = response.insert_header("x-next-page", (page + 1).to_string().as_str());
            }
            response
        })
        .mount(&server)
        .await;

    let (forge, _dir) = crate::test_support::gitlab_for(&server);
    let project = ForgeProject {
        host: ForgeHost::parse("gitlab.test").unwrap(),
        kind: ForgeKind::GitLab,
        path: ProjectPath::parse("acme/widgets").unwrap(),
        web_url: "https://gitlab.test/acme/widgets".to_owned(),
    };
    let listed = forge
        .list_requests(&project, &ChangeRequestQuery::default())
        .await
        .unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(
        listed.iter().map(|s| s.cr.number).collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[tokio::test]
async fn me_refreshes_automatically_when_token_rotates() {
    use std::sync::Arc;

    use async_trait::async_trait;
    use parking_lot::Mutex;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    struct SwappableToken(Mutex<String>);

    #[async_trait]
    impl crate::TokenSource for SwappableToken {
        async fn token(&self, _host: &ForgeHost) -> Result<Option<String>> {
            Ok(Some(self.0.lock().clone()))
        }
    }

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .and(header("private-token", "glpat-alice"))
        .respond_with(ResponseTemplate::new(200).set_body_json(user("alice", 1)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .and(header("private-token", "glpat-bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(user("bob", 2)))
        .mount(&server)
        .await;

    let tokens = Arc::new(SwappableToken(Mutex::new("glpat-alice".to_owned())));
    let client = Arc::new(
        crate::client::ApiClient::new(
            ForgeHost::parse("gitlab.test").unwrap(),
            ForgeKind::GitLab,
            &format!("{}/api/v4", server.uri()),
            false,
            Arc::clone(&tokens) as Arc<dyn crate::TokenSource>,
            crate::test_support::quick(),
        )
        .unwrap(),
    );
    let (cache, _dir) = crate::test_support::cache();
    let forge = GitlabForge::new(client, cache, "https://gitlab.test".to_owned());

    assert_eq!(forge.me().await.unwrap().user.login, "alice");
    assert_eq!(forge.me().await.unwrap().user.login, "alice");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    *tokens.0.lock() = "glpat-bob".to_owned();
    let rotated = forge.me().await.unwrap();
    assert_eq!((rotated.id, rotated.user.login.as_str()), (2, "bob"));
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}
