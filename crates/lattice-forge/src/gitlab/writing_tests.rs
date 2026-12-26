use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use lattice_core::application::ports::forge::{ForgeReadPort, OutgoingTarget};
use lattice_core::domain::git_review::forge_position::{LinePoint, PositionTarget};
use lattice_core::domain::git_review::{ForgeHost, ForgeKind, RepoPath, Side};
use serde_json::json;

use super::*;
use crate::cache::ContentCache;
use crate::client::ApiClient;
use crate::{Pacing, TokenSource};

struct NoTokens;

#[async_trait]
impl TokenSource for NoTokens {
    async fn token(&self, _host: &ForgeHost) -> Result<Option<String>> {
        Ok(None)
    }
}

fn forge(read_only: bool) -> GitlabForge {
    let client = ApiClient::new(
        ForgeHost::parse("gitlab.example.com").unwrap(),
        ForgeKind::GitLab,
        "https://gitlab.example.com/api/v4",
        read_only,
        Arc::new(NoTokens),
        Pacing::default(),
    )
    .unwrap();
    let cache = ContentCache::new(std::env::temp_dir().join("lattice-forge-unit-tests"), 1024);
    GitlabForge::new(
        Arc::new(client),
        Arc::new(cache),
        "https://gitlab.example.com".to_owned(),
    )
}

fn commit(digit: char) -> CommitId {
    CommitId::parse(&digit.to_string().repeat(40)).unwrap()
}

fn refs() -> CrRevisions {
    CrRevisions {
        base: commit('a'),
        start: commit('b'),
        head: commit('c'),
    }
}

fn point(line: u32) -> LinePoint {
    LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    }
}

fn lines(first: u32, last: u32) -> DiffPosition {
    DiffPosition {
        path: RepoPath::parse("src/a.rs").unwrap(),
        old_path: None,
        target: PositionTarget::Lines {
            start: point(first),
            end: point(last),
        },
    }
}

fn comment(target: OutgoingTarget, body: &str, suggestion: Option<&str>) -> OutgoingComment {
    OutgoingComment {
        local_id: "local-1".into(),
        body: body.into(),
        suggestion: suggestion.map(str::to_owned),
        target,
        forge_id: None,
    }
}

fn on(position: DiffPosition) -> OutgoingTarget {
    OutgoingTarget::Thread {
        position,
        head: commit('c'),
    }
}

fn refusal(status: u16) -> AppError {
    AppError::HttpStatus {
        status,
        message: "GitLab rejected the request.".into(),
    }
}

// --- Drafts the review doesn't own ---------------------------------------------

#[test]
fn drafts_that_are_all_the_reviews_are_not_foreign() {
    let held = vec!["11".to_owned(), "12".to_owned()];
    assert!(!holds_foreign_draft(&held, &["11", "12", "13"]));
    assert!(!holds_foreign_draft(&held, &["12", "11"]));
    assert!(!holds_foreign_draft(&[], &[]));
    assert!(!holds_foreign_draft(&[], &["11"]));
}

#[test]
fn a_draft_the_review_didnt_make_is_foreign() {
    let held = vec!["11".to_owned(), "99".to_owned()];
    assert!(holds_foreign_draft(&held, &["11", "12"]));
    assert!(holds_foreign_draft(&held, &[]));
    // An id is the whole text, not a prefix of another.
    assert!(holds_foreign_draft(&["1".to_owned()], &["11"]));
}

// --- Drafts somebody discarded on GitLab (FG-F3) ------------------------------

fn held(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

#[test]
fn drafts_missing_while_others_remain_were_discarded_not_published() {
    // A publish takes every draft, so a review whose draft 12 is gone while
    // 11 and 13 are still there lost 12 to a discard.
    assert_eq!(
        discarded_drafts(&["11", "12", "13"], &held(&["11", "13"])),
        ["12"]
    );
    assert_eq!(
        discarded_drafts(&["11", "12", "13"], &held(&["13"])),
        ["11", "12"]
    );
    // A draft that is not the review's is no sign of the review's own.
    assert_eq!(
        discarded_drafts(&["11", "12"], &held(&["11", "99"])),
        ["12"]
    );
}

#[test]
fn drafts_that_are_all_present_or_all_gone_are_none_of_them_discarded() {
    assert!(discarded_drafts(&["11", "12"], &held(&["11", "12"])).is_empty());
    // All gone: published by an earlier try whose answer was lost.
    assert!(discarded_drafts(&["11", "12"], &held(&[])).is_empty());
    assert!(discarded_drafts(&["11", "12"], &held(&["99"])).is_empty());
    assert!(discarded_drafts(&[], &held(&["11"])).is_empty());
}

// --- Drafts an earlier try made whose answer was lost -------------------------------

fn review_of(comments: Vec<OutgoingComment>) -> OutgoingReview {
    OutgoingReview {
        submission: "submission-1".into(),
        head: commit('c'),
        body: "Overall: fine.".into(),
        body_forge_id: None,
        verdict: ReviewVerdict::Comment,
        comments,
    }
}

fn drafts(items: &[(&str, &str)]) -> Drafts {
    Drafts {
        ids: items.iter().map(|(id, _)| (*id).to_owned()).collect(),
        notes: items.iter().map(|(_, note)| (*note).to_owned()).collect(),
        more: false,
    }
}

fn named(local_id: &str) -> OutgoingComment {
    OutgoingComment {
        local_id: local_id.into(),
        ..comment(on(lines(5, 5)), "Why?", None)
    }
}

#[test]
fn a_draft_with_the_mark_of_a_comment_or_the_submission_is_the_reviews_own() {
    let review = review_of(vec![named("c1"), named("c10")]);
    let held = drafts(&[
        ("7", &with_marker("Why?", &comment_marker("c10"))),
        (
            "8",
            &with_marker("Overall: fine.", &review_marker("submission-1")),
        ),
        ("9", "Somebody else's draft"),
    ]);
    assert_eq!(
        made_earlier(&review, &held, &[]),
        Adopted {
            summary: Some("8".to_owned()),
            comments: vec![("c10".to_owned(), "7".to_owned())],
        },
        "c1 is not c10, and an unmarked draft is nobody's"
    );
    assert!(holds_foreign_draft(&held.ids, &["7", "8"]));
}

#[test]
fn a_draft_the_review_knows_or_another_submission_made_is_not_taken() {
    let review = review_of(vec![named("c1")]);
    let held = drafts(&[
        ("7", &with_marker("Why?", &comment_marker("c1"))),
        (
            "8",
            &with_marker("Overall: fine.", &review_marker("submission-2")),
        ),
    ]);
    assert_eq!(made_earlier(&review, &held, &["7"]), Adopted::default());
    // Two drafts for one comment: the second stays unknown.
    let twice = drafts(&[
        ("7", &with_marker("Why?", &comment_marker("c1"))),
        ("8", &with_marker("Why?", &comment_marker("c1"))),
    ]);
    assert_eq!(
        made_earlier(&review, &twice, &[]),
        Adopted {
            summary: None,
            comments: vec![("c1".to_owned(), "7".to_owned())],
        }
    );
}

// --- A comment that can't be sent as written -------------------------------------------

#[test]
fn a_comment_is_checked_as_it_will_be_sent() {
    assert!(check_draft(&comment(on(lines(5, 7)), "Why?", None), &refs()).is_ok());
    let reply_target = OutgoingTarget::Reply {
        thread: ForgeThreadId::new("abc"),
        resolve_thread: false,
    };
    assert!(check_draft(&comment(reply_target, "Done.", Some("x\n")), &refs()).is_err());
    let on_file = DiffPosition::file(RepoPath::parse("src/a.rs").unwrap(), None);
    assert!(check_draft(&comment(on(on_file), "Whole.", Some("x\n")), &refs()).is_err());
}

// --- Which refusals mean "not the range" ----------------------------------------

#[test]
fn only_a_400_or_a_422_is_taken_for_a_refused_range() {
    assert!(is_range_refusal(&refusal(400)));
    assert!(is_range_refusal(&refusal(422)));
    for status in [401, 403, 404, 409, 500, 502] {
        assert!(!is_range_refusal(&refusal(status)), "{status}");
    }
    assert!(!is_range_refusal(&AppError::Conflict("x".into())));
    assert!(!is_range_refusal(&AppError::Network("x".into())));
}

// --- A comment's text ---------------------------------------------------------------

#[test]
fn a_comment_is_its_body_when_it_has_no_suggestion() {
    let plain = comment(on(lines(5, 7)), "Why?", None);
    assert_eq!(text_of(&plain, Some(&lines(5, 7))).unwrap(), "Why?");
}

#[test]
fn a_suggestion_is_appended_in_gitlabs_fence_counting_the_lines_above() {
    let one = comment(on(lines(5, 5)), "Use two.", Some("let a = 2;\n"));
    assert_eq!(
        text_of(&one, Some(&lines(5, 5))).unwrap(),
        "Use two.\n\n```suggestion\nlet a = 2;\n```"
    );
    let three = comment(on(lines(5, 7)), "Tidy.", Some("a\nb\nc\n"));
    assert_eq!(
        text_of(&three, Some(&lines(5, 7))).unwrap(),
        "Tidy.\n\n```suggestion:-2+0\na\nb\nc\n```"
    );
}

#[test]
fn a_reply_a_file_comment_and_a_removed_line_cant_carry_a_suggestion() {
    let reply_target = OutgoingTarget::Reply {
        thread: ForgeThreadId::new("abc"),
        resolve_thread: false,
    };
    let reply = comment(reply_target, "Done.", Some("x\n"));
    assert!(text_of(&reply, None).is_err());

    let on_file = DiffPosition::file(RepoPath::parse("src/a.rs").unwrap(), None);
    let file = comment(on(on_file.clone()), "Whole file.", Some("x\n"));
    assert!(text_of(&file, Some(&on_file)).is_err());

    let gone = DiffPosition {
        path: RepoPath::parse("src/a.rs").unwrap(),
        old_path: None,
        target: PositionTarget::Lines {
            start: LinePoint {
                side: Side::Base,
                old_line: Some(3),
                new_line: None,
            },
            end: LinePoint {
                side: Side::Base,
                old_line: Some(3),
                new_line: None,
            },
        },
    };
    let removed = comment(on(gone.clone()), "Restore.", Some("x\n"));
    assert!(text_of(&removed, Some(&gone)).is_err());
}

// --- The degraded comment ----------------------------------------------------------------

#[test]
fn a_range_degrades_to_its_last_line_with_the_span_said_above_the_text() {
    let placement = Placement::single_line(&lines(5, 7), "Why this?");
    assert_eq!(placement.text, "On lines 5 to 7:\n\nWhy this?");
    assert_eq!(
        placement.position.target,
        PositionTarget::Lines {
            start: point(7),
            end: point(7)
        }
    );
    assert_eq!(placement.position.path.as_str(), "src/a.rs");
}

#[test]
fn a_comment_on_one_line_is_unchanged_by_degrading() {
    let placement = Placement::single_line(&lines(5, 5), "Why this?");
    assert_eq!(placement.text, "Why this?");
    assert_eq!(placement.position, lines(5, 5));
}

// --- Request bodies -----------------------------------------------------------------------------

#[test]
fn a_new_thread_body_is_the_text_and_a_position_on_the_three_commits() {
    let placement = Placement {
        position: lines(5, 5),
        text: "Why?".into(),
    };
    let body = thread_body("body", &placement, &refs()).unwrap();
    assert_eq!(body["body"], "Why?");
    assert!(body.get("note").is_none());
    assert_eq!(body["position"]["base_sha"], "a".repeat(40));
    assert_eq!(body["position"]["start_sha"], "b".repeat(40));
    assert_eq!(body["position"]["head_sha"], "c".repeat(40));
    assert_eq!(body["position"]["new_path"], "src/a.rs");
    assert_eq!(body["position"]["new_line"], 5);
    assert_eq!(body["position"]["position_type"], "text");
}

#[test]
fn a_draft_note_names_its_text_note() {
    let placement = Placement {
        position: DiffPosition::file(RepoPath::parse("src/a.rs").unwrap(), None),
        text: "Whole file.".into(),
    };
    let body = thread_body("note", &placement, &refs()).unwrap();
    assert_eq!(body["note"], "Whole file.");
    assert!(body.get("body").is_none());
    assert_eq!(body["position"]["position_type"], "file");
}

#[test]
fn a_position_with_no_line_number_is_refused_not_sent() {
    let nowhere = DiffPosition {
        path: RepoPath::parse("src/a.rs").unwrap(),
        old_path: None,
        target: PositionTarget::Lines {
            start: LinePoint {
                side: Side::Head,
                old_line: None,
                new_line: None,
            },
            end: point(3),
        },
    };
    let placement = Placement {
        position: nowhere,
        text: "x".into(),
    };
    assert!(thread_body("note", &placement, &refs()).is_err());
}

#[test]
fn a_reply_draft_names_its_thread_and_whether_to_resolve_it() {
    let thread = ForgeThreadId::new("0123abcd");
    assert_eq!(
        reply_draft_body("Done.", &thread, true),
        json!({
            "note": "Done.",
            "in_reply_to_discussion_id": "0123abcd",
            "resolve_discussion": true,
        })
    );
    assert_eq!(
        reply_draft_body("Done.", &thread, false)["resolve_discussion"],
        false
    );
}

// --- What GitLab answers a new thread with ---------------------------------------------------------

fn answer(notes: serde_json::Value) -> Discussion {
    serde_json::from_value(json!({ "id": "fedcba", "individual_note": false, "notes": notes }))
        .unwrap()
}

#[test]
fn a_new_thread_answers_with_its_first_comment_and_the_threads_id() {
    let discussion = answer(json!([{
        "id": 41,
        "body": "Why?\n\n```suggestion:-1+0\nb\nc\n```",
        "author": { "id": 1, "username": "alice" },
        "created_at": "2026-12-01T10:00:00.000Z",
        "updated_at": "2026-12-01T10:00:00.000Z",
        "system": false,
        "resolvable": true,
        "resolved": false,
    }]));
    let posted = posted_from(
        &discussion,
        "https://gitlab.example.com/g/p/-/merge_requests/3",
    )
    .unwrap();
    assert_eq!(posted.thread, Some(ForgeThreadId::new("fedcba")));
    assert_eq!(posted.resolve_error, None);
    assert_eq!(posted.comment.id, "41");
    assert_eq!(posted.comment.body, "Why?");
    assert_eq!(posted.comment.suggestion.as_deref(), Some("b\nc\n"));
    assert_eq!(
        posted.comment.url.as_deref(),
        Some("https://gitlab.example.com/g/p/-/merge_requests/3#note_41")
    );
}

#[test]
fn a_discussion_with_no_notes_is_unusable_not_a_panic() {
    let error = posted_from(
        &answer(json!([])),
        "https://gitlab.example.com/g/p/-/merge_requests/3",
    )
    .unwrap_err();
    assert!(error.to_string().contains("no comments"), "{error}");
}

// --- Failures are reported as they happen -------------------------------------------------------------

#[derive(Default)]
struct Recorder {
    failed: Mutex<Vec<(String, String)>>,
}

impl PublishProgress for Recorder {
    fn landed(&self, _local_comment_id: &str, _forge_id: &str) {}

    fn summary_landed(&self, _forge_id: &str) {}

    fn failed(&self, local_comment_id: &str, error: &str) {
        self.failed
            .lock()
            .unwrap()
            .push((local_comment_id.to_owned(), error.to_owned()));
    }
}

#[test]
fn a_failed_comment_is_told_to_the_caller_and_kept_in_the_list() {
    let recorder = Recorder::default();
    let mut failed = Vec::new();
    record_failure("local-9", &refusal(422), &recorder, &mut failed);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].local_id, "local-9");
    assert_eq!(failed[0].error, "GitLab rejected the request.");
    assert_eq!(
        *recorder.failed.lock().unwrap(),
        [(
            "local-9".to_owned(),
            "GitLab rejected the request.".to_owned()
        )]
    );
}

// --- Sending a range, and what happens when the host won't take it ---------------------------------------

/// Plays a host that answers a range with `refusal`, recording what it was
/// sent. A host that takes ranges is `None`.
struct Host {
    refuses_ranges_with: Option<u16>,
    refuses_everything_with: Option<u16>,
    sent: Mutex<Vec<String>>,
    calls: AtomicUsize,
}

impl Host {
    fn new(refuses_ranges_with: Option<u16>, refuses_everything_with: Option<u16>) -> Self {
        Self {
            refuses_ranges_with,
            refuses_everything_with,
            sent: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        }
    }

    fn receive(&self, placement: &Placement) -> Result<&'static str> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.sent.lock().unwrap().push(placement.text.clone());
        if let Some(status) = self.refuses_everything_with {
            return Err(refusal(status));
        }
        let is_range = quoted_span(&placement.position).is_some();
        match self.refuses_ranges_with {
            Some(status) if is_range => Err(refusal(status)),
            _ => Ok("posted"),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

async fn send(forge: &GitlabForge, position: &DiffPosition, host: &Host) -> Result<&'static str> {
    forge
        .send_placed(position, "Why?", |placement| {
            let outcome = host.receive(&placement);
            async move { outcome }
        })
        .await
}

#[tokio::test]
async fn a_host_that_takes_ranges_gets_the_range_once() {
    let forge = forge(false);
    let host = Host::new(None, None);
    assert_eq!(send(&forge, &lines(5, 7), &host).await.unwrap(), "posted");
    assert_eq!(host.calls(), 1);
    assert_eq!(*host.sent.lock().unwrap(), ["Why?"]);
    assert!(forge.capabilities().multi_line);
}

#[tokio::test]
async fn a_range_a_host_refuses_goes_once_more_on_its_last_line_with_the_span_quoted() {
    for status in [400, 422] {
        let forge = forge(false);
        let host = Host::new(Some(status), None);
        assert_eq!(
            send(&forge, &lines(5, 7), &host).await.unwrap(),
            "posted",
            "{status}"
        );
        assert_eq!(host.calls(), 2, "{status}");
        assert_eq!(
            *host.sent.lock().unwrap(),
            ["Why?", "On lines 5 to 7:\n\nWhy?"],
            "{status}"
        );
        assert!(
            !forge.capabilities().multi_line,
            "the host stops being offered ranges"
        );
    }
}

#[tokio::test]
async fn once_a_host_has_refused_a_range_the_next_goes_straight_to_its_last_line() {
    let forge = forge(false);
    let host = Host::new(Some(422), None);
    send(&forge, &lines(5, 7), &host).await.unwrap();
    let next = Host::new(Some(422), None);
    assert_eq!(send(&forge, &lines(2, 4), &next).await.unwrap(), "posted");
    assert_eq!(next.calls(), 1);
    assert_eq!(*next.sent.lock().unwrap(), ["On lines 2 to 4:\n\nWhy?"]);
}

#[tokio::test]
async fn a_refusal_that_the_last_line_shares_was_not_about_the_range() {
    let forge = forge(false);
    let host = Host::new(None, Some(422));
    let error = send(&forge, &lines(5, 7), &host).await.unwrap_err();
    assert!(is_range_refusal(&error));
    assert_eq!(
        host.calls(),
        2,
        "tried the range, then the last line, then stopped"
    );
    assert!(
        forge.capabilities().multi_line,
        "so the host keeps its ranges"
    );
}

#[tokio::test]
async fn a_single_line_the_host_refuses_is_not_tried_again() {
    let forge = forge(false);
    let host = Host::new(None, Some(422));
    assert!(send(&forge, &lines(5, 5), &host).await.is_err());
    assert_eq!(host.calls(), 1);
    assert!(forge.capabilities().multi_line);
}

#[tokio::test]
async fn a_refusal_that_isnt_a_400_or_422_is_not_tried_again() {
    for status in [401, 403, 404, 500] {
        let forge = forge(false);
        let host = Host::new(None, Some(status));
        assert!(send(&forge, &lines(5, 7), &host).await.is_err(), "{status}");
        assert_eq!(host.calls(), 1, "{status}");
        assert!(forge.capabilities().multi_line, "{status}");
    }
}

// --- What a host offers ----------------------------------------------------------------------------------------

#[test]
fn gitlab_offers_approval_and_threads_but_never_a_request_for_changes() {
    let capabilities = forge(false).capabilities();
    assert!(capabilities.approve && capabilities.resolve_threads);
    assert!(capabilities.multi_line && capabilities.file_comments);
    assert!(capabilities.suggestions && capabilities.pending_reviews);
    assert!(!capabilities.request_changes);
    assert!(!capabilities.read_only);
}

#[test]
fn a_read_only_host_offers_nothing_to_write() {
    let capabilities = forge(true).capabilities();
    assert!(capabilities.read_only);
    assert!(!capabilities.approve && !capabilities.resolve_threads);
    assert!(!capabilities.multi_line && !capabilities.pending_reviews);
}

#[test]
fn a_forge_prints_its_host_and_nothing_else() {
    let text = format!("{:?}", forge(false));
    assert!(text.contains("gitlab.example.com"), "{text}");
    assert!(!text.to_ascii_lowercase().contains("token"), "{text}");
}

#[test]
fn a_merge_request_s_page_is_under_its_project_with_a_dash() {
    let forge = forge(false);
    let cr = ChangeRequestRef::new(
        ForgeHost::parse("gitlab.example.com").unwrap(),
        lattice_core::domain::git_review::ProjectPath::parse("group/sub/project").unwrap(),
        12,
    )
    .unwrap();
    assert_eq!(
        forge.mr_url(&cr),
        "https://gitlab.example.com/group/sub/project/-/merge_requests/12"
    );
}

#[tokio::test]
async fn reply_in_thread_reports_resolve_error_when_gitlab_returns_unresolved_200() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let cr = ChangeRequestRef::new(
        ForgeHost::parse("gitlab.test").unwrap(),
        lattice_core::domain::git_review::ProjectPath::parse("acme/widgets").unwrap(),
        12,
    )
    .unwrap();
    let thread = ForgeThreadId::new("disc-1");
    Mock::given(method("GET"))
        .and(path(
            "/api/v4/projects/acme%2Fwidgets/merge_requests/12/discussions",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(
            "/api/v4/projects/acme%2Fwidgets/merge_requests/12/discussions/disc-1/notes",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 77,
            "body": "Done\n\n<!-- lattice-comment:local-1 -->",
            "author": { "id": 1, "username": "alice" },
            "created_at": "2026-12-01T10:00:00.000Z",
            "updated_at": "2026-12-01T10:00:00.000Z",
            "system": false,
            "resolvable": true,
            "resolved": false,
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(
            "/api/v4/projects/acme%2Fwidgets/merge_requests/12/discussions/disc-1",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "disc-1",
            "individual_note": false,
            "notes": [{
                "id": 77,
                "body": "Done",
                "resolvable": true,
                "resolved": false,
            }]
        })))
        .mount(&server)
        .await;

    let (forge, _dir) = crate::test_support::gitlab_for(&server);
    let reply = comment(
        OutgoingTarget::Reply {
            thread: thread.clone(),
            resolve_thread: true,
        },
        "Done",
        None,
    );
    let posted = forge.post_comment(&cr, &reply).await.unwrap();
    assert_eq!(posted.comment.id, "77");
    assert_eq!(posted.comment.body, "Done");
    assert!(
        posted
            .resolve_error
            .as_deref()
            .is_some_and(|msg| msg.contains("didn't change the thread")),
        "expected resolve_error on HTTP 200 resolved:false, got {:?}",
        posted.resolve_error
    );
}

#[tokio::test]
async fn post_comment_deduplicates_already_landed_marker_without_posting_twice() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let cr = ChangeRequestRef::new(
        ForgeHost::parse("gitlab.test").unwrap(),
        lattice_core::domain::git_review::ProjectPath::parse("acme/widgets").unwrap(),
        12,
    )
    .unwrap();
    let head_sha = "c".repeat(40);
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/acme%2Fwidgets/merge_requests/12"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "diff_refs": {
                "base_sha": "a".repeat(40),
                "start_sha": "b".repeat(40),
                "head_sha": head_sha,
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/api/v4/projects/acme%2Fwidgets/merge_requests/12/discussions",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": "disc-existing",
            "individual_note": false,
            "notes": [{
                "id": 91,
                "body": "Why?\n\n<!-- lattice-comment:local-1 -->",
                "author": { "id": 1, "username": "alice" },
                "created_at": "2026-12-01T10:00:00.000Z",
                "updated_at": "2026-12-01T10:00:00.000Z",
                "system": false,
                "resolvable": true,
                "resolved": false,
            }]
        }])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(
            "/api/v4/projects/acme%2Fwidgets/merge_requests/12/discussions",
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;

    let (forge, _dir) = crate::test_support::gitlab_for(&server);
    let outgoing = comment(on(lines(5, 5)), "Why?", None);
    let posted = forge.post_comment(&cr, &outgoing).await.unwrap();
    assert_eq!(posted.comment.id, "91");
    assert_eq!(posted.comment.body, "Why?");
    assert_eq!(posted.thread, Some(ForgeThreadId::new("disc-existing")));
}
