//! The behavioural suite: one set of scenarios, run against the GitHub adapter
//! and the GitLab adapter over recorded HTTP.
//!
//! Each scenario states what a person asked for and what must have happened,
//! in forge-neutral terms; a few scenarios also check the wire, where the
//! forges differ on purpose. Where the two forges' fixtures describe the same
//! change request, the adapters must produce equal domain values
//! (`equivalent_fixtures_give_equal_values`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::unwrap_in_result
)]

mod support;

use std::time::{Duration, Instant};

use lattice_core::application::ports::forge::{
    ChangeRequest, ChangeRequestQuery, CrRevisions, Fetched, ForgeThread, OutgoingTarget,
    TimelineItem, Validators,
};
use lattice_core::application::ports::git_repository::{LineEnding, ReadLimits};
use lattice_core::domain::git_review::forge::{ChangeRequestState, ChecksState, ReviewerVerdict};
use lattice_core::domain::git_review::forge_position::{LinePoint, PositionTarget};
use lattice_core::domain::git_review::{BlobId, ChangeStatus, FileMode, Side};
use lattice_core::shared::error::AppError;
use serde_json::{json, Value};
use support::{
    commit, fast, path, Flaky, Recorder, Rig, Which, HEAD, MERGE_BASE, OLD_HEAD, START, TOKEN,
};
use wiremock::matchers::{method, path as at_path};
use wiremock::{Mock, ResponseTemplate};

/// Runs a scenario once against each forge, as two tests.
macro_rules! scenario {
    ($name:ident) => {
        mod $name {
            use super::*;

            #[tokio::test]
            async fn github() {
                super::$name(Which::GitHub).await
            }

            #[tokio::test]
            async fn gitlab() {
                super::$name(Which::GitLab).await
            }
        }
    };
}

fn revisions() -> CrRevisions {
    CrRevisions {
        base: commit(MERGE_BASE),
        start: commit(START),
        head: commit(HEAD),
    }
}

fn blob(digit: char) -> BlobId {
    BlobId::parse(&digit.to_string().repeat(40)).unwrap()
}

fn on_head(line: u32) -> LinePoint {
    LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    }
}

// --- Opening a change request ----------------------------------------------

async fn opens_a_change_request(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_change_request().await;
    let Fetched::Fresh(request, validators) =
        rig.forge.get(&rig.cr, &Validators::new()).await.unwrap()
    else {
        panic!("a first read is always fresh");
    };
    assert_eq!(request.summary.cr, rig.cr);
    assert_eq!(request.summary.title, "Add column strip");
    assert_eq!(request.summary.author.login, "alice");
    assert_eq!(
        request.summary.author.name.as_deref(),
        Some("Alice Example")
    );
    assert_eq!(request.summary.state, ChangeRequestState::Open);
    assert!(
        !request.summary.review_requested,
        "alice wrote it; carol was asked"
    );
    assert_eq!(
        request.description_md,
        "Adds the column strip.\n\n- columns scroll sideways"
    );
    assert_eq!(
        (
            request.source_branch.as_str(),
            request.target_branch.as_str()
        ),
        ("feat/strip", "main")
    );
    assert_eq!(request.revisions, revisions());
    assert_eq!(request.labels, ["ui", "review"]);
    assert_eq!(request.commits, 3);
    let reviewers: Vec<(&str, ReviewerVerdict)> = request
        .reviewers
        .iter()
        .map(|status| (status.user.login.as_str(), status.verdict))
        .collect();
    assert_eq!(
        reviewers,
        [
            ("bob", ReviewerVerdict::Approved),
            ("carol", ReviewerVerdict::Requested)
        ]
    );
    let checks = request.checks.expect("the pipeline's checks");
    assert_eq!(
        (checks.state, checks.passed, checks.failed, checks.pending),
        (ChecksState::Failed, 2, 1, 0)
    );
    assert!(request.created_at > 0 && request.summary.updated_at >= request.created_at);
    assert!(!validators.is_empty());
}
scenario!(opens_a_change_request);

async fn asks_whether_anything_changed_before_reading_it_all_again(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_change_request().await;
    let Fetched::Fresh(_, validators) = rig.forge.get(&rig.cr, &Validators::new()).await.unwrap()
    else {
        panic!("a first read is always fresh");
    };
    let before = rig.sent().await.len();
    let again = rig.forge.get(&rig.cr, &validators).await.unwrap();
    assert!(matches!(again, Fetched::NotModified));
    if which == Which::GitHub {
        // The pull request, its reviews, its check runs and its commit
        // statuses, each a 304: nothing else was asked for.
        let asked = rig.sent().await.split_off(before);
        assert_eq!(asked.len(), 4, "{asked:?}");
        assert!(asked.iter().all(|(method, _, _)| method == "GET"));
    }
}
scenario!(asks_whether_anything_changed_before_reading_it_all_again);

async fn lists_change_requests_and_who_is_asked_to_review(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_list().await;
    let query = ChangeRequestQuery {
        open: true,
        ..ChangeRequestQuery::default()
    };
    let found = rig.forge.list(&rig.project, &query).await.unwrap();
    let summary: Vec<(u64, &str, ChangeRequestState, bool, &str)> = found
        .iter()
        .map(|item| {
            (
                item.cr.number,
                item.title.as_str(),
                item.state,
                item.review_requested,
                item.author.login.as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                12,
                "Add column strip",
                ChangeRequestState::Open,
                true,
                "alice"
            ),
            (9, "Fix the rail", ChangeRequestState::Merged, false, "bob"),
        ]
    );
}
scenario!(lists_change_requests_and_who_is_asked_to_review);

// --- Files -------------------------------------------------------------------

/// What a file's record says, without what only one forge knows (sizes).
fn describe(record: &lattice_core::application::ports::git_repository::FileChangeRecord) -> String {
    let side = |blob: &Option<lattice_core::domain::git_review::BlobRef>| {
        blob.as_ref().map(|blob| (blob.id.to_string(), blob.mode))
    };
    format!(
        "{} from {:?}: {:?} old={:?} new={:?}",
        record.path,
        record.old_path.as_ref().map(ToString::to_string),
        record.status,
        side(&record.old),
        side(&record.new)
    )
}

async fn lists_files_across_pages_with_each_sides_blob(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_files().await;
    let set = rig.forge.files(&rig.cr, &revisions()).await.unwrap();
    assert!(!set.truncated && !set.untracked_truncated);
    let paths: Vec<String> = set.files.iter().map(|file| file.path.to_string()).collect();
    assert_eq!(paths, ["src/a.rs", "docs/new.md", "lib/renamed.rs"]);

    let [modified, added, renamed] = &set.files[..] else {
        panic!("three files");
    };
    assert_eq!(modified.status, ChangeStatus::Modified);
    assert_eq!(modified.old.as_ref().unwrap().id, blob('a'));
    assert_eq!(modified.new.as_ref().unwrap().id, blob('b'));
    assert_eq!(added.status, ChangeStatus::Added);
    assert!(added.old.is_none());
    assert_eq!(added.new.as_ref().unwrap().id, blob('c'));
    // Forges report no similarity; git's own floor for a rename is 50.
    assert_eq!(renamed.status, ChangeStatus::Renamed { similarity: 50 });
    assert_eq!(
        renamed
            .old_path
            .as_ref()
            .map(ToString::to_string)
            .as_deref(),
        Some("lib/old.rs")
    );
    assert_eq!(renamed.old.as_ref().unwrap().id, blob('d'));
    assert_eq!(renamed.new.as_ref().unwrap().id, blob('e'));
    for record in &set.files {
        for side in [&record.old, &record.new].into_iter().flatten() {
            assert_eq!(side.mode, FileMode::Regular);
        }
    }
}
scenario!(lists_files_across_pages_with_each_sides_blob);

async fn says_when_the_forges_list_of_files_was_cut_short(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_many_files().await;
    let set = rig.forge.files(&rig.cr, &revisions()).await.unwrap();
    assert!(
        set.truncated,
        "a list that never ends is cut at the forge's cap"
    );
    assert!(set.files.len() >= 3_000, "{} files", set.files.len());
}
scenario!(says_when_the_forges_list_of_files_was_cut_short);

// --- File text ---------------------------------------------------------------

async fn reads_text_the_way_a_repository_does(which: Which) {
    let rig = Rig::new(which).await;
    let limits = ReadLimits { max_bytes: 1_024 };
    let read = |file: &'static str| {
        let forge = rig.forge.clone();
        let project = rig.project.clone();
        async move {
            forge
                .read(&project, &commit(HEAD), &path(file), &limits)
                .await
        }
    };

    rig.mount_file_text("src/a.rs", HEAD, b"line one\nline two\nline three\n")
        .await;
    let plain = read("src/a.rs").await.unwrap();
    assert_eq!(
        plain.text.as_deref(),
        Some("line one\nline two\nline three\n")
    );
    assert_eq!(
        (plain.line_count, plain.size, plain.line_ending),
        (3, 29, LineEnding::Lf)
    );
    assert!(!plain.binary && !plain.too_large && !plain.lossy);

    // A second read of the same file asks nobody.
    let before = rig.sent().await.len();
    assert_eq!(read("src/a.rs").await.unwrap(), plain);
    assert_eq!(rig.sent().await.len(), before, "served from the cache");

    rig.mount_file_text("docs/new.md", HEAD, b"\xEF\xBB\xBFa\r\nb\r\n")
        .await;
    let windows = read("docs/new.md").await.unwrap();
    assert_eq!(
        windows.text.as_deref(),
        Some("a\r\nb\r\n"),
        "the byte order mark is gone"
    );
    assert_eq!(
        (windows.line_count, windows.line_ending, windows.size),
        (2, LineEnding::CrLf, 9)
    );

    rig.mount_file_text("lib/odd.txt", HEAD, b"caf\xE9\n").await;
    let lossy = read("lib/odd.txt").await.unwrap();
    assert!(lossy.lossy);
    assert_eq!(lossy.text.as_deref(), Some("caf\u{FFFD}\n"));

    rig.mount_file_text("lib/pic.bin", HEAD, b"PNG\0\x01\x02")
        .await;
    let binary = read("lib/pic.bin").await.unwrap();
    assert!(binary.binary && binary.text.is_none());

    rig.mount_file_text("lib/big.txt", HEAD, &vec![b'x'; 2_000])
        .await;
    let big = read("lib/big.txt").await.unwrap();
    assert!(big.too_large && big.text.is_none());
    // Loading it anyway, with a bigger limit, reads it.
    let anyway = rig
        .forge
        .read(
            &rig.project,
            &commit(HEAD),
            &path("lib/big.txt"),
            &ReadLimits { max_bytes: 8_192 },
        )
        .await
        .unwrap();
    assert!(!anyway.too_large);
    assert_eq!(anyway.text.as_deref().map(str::len), Some(2_000));

    rig.mount_missing_file("lib/gone.rs", HEAD).await;
    let error = read("lib/gone.rs").await.unwrap_err();
    assert!(
        matches!(error, AppError::HttpStatus { status: 404, .. }),
        "{error}"
    );
}
scenario!(reads_text_the_way_a_repository_does);

// --- Commits and the conversation -------------------------------------------

async fn lists_commits_newest_first(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_commits().await;
    let listing = rig.forge.commits(&rig.cr).await.unwrap();
    assert!(!listing.truncated, "three commits are all of them");
    let commits = listing.items;
    let subjects: Vec<&str> = commits
        .iter()
        .map(|commit| commit.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        [
            "Scroll the strip sideways",
            "Draw the strip",
            "Add the strip model"
        ]
    );
    assert_eq!(commits[0].id, commit(HEAD));
    assert_eq!(commits[0].parents, [commit(&"6".repeat(40))]);
    assert_eq!(commits[2].parents, [commit(MERGE_BASE)]);
    assert_eq!(commits[0].author.name, "Alice Example");
    assert_eq!(commits[0].author.email, "alice@example.test");
    assert!(commits[0].author.at > commits[2].author.at);
}
scenario!(lists_commits_newest_first);

async fn tells_the_conversation_in_order(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_timeline().await;
    let timeline = rig.forge.timeline(&rig.cr).await.unwrap();
    assert!(!timeline.truncated, "the whole conversation was read");
    let items = timeline.items;
    let story: Vec<String> = items
        .iter()
        .map(|item| match item {
            TimelineItem::Commits { count, .. } => format!("{count} commits"),
            TimelineItem::State { state, .. } => format!("state {}", state.as_str()),
            TimelineItem::Comment {
                author, body_md, ..
            } => format!("{} said {body_md}", author.login),
            TimelineItem::Review {
                author, verdict, ..
            } => format!("{} {}", author.login, verdict.as_str()),
        })
        .collect();
    assert_eq!(
        story,
        [
            "2 commits",
            "state open",
            "bob said Can we also handle RTL?",
            "bob approved",
            "1 commits",
        ]
    );
}
scenario!(tells_the_conversation_in_order);

// --- Threads -------------------------------------------------------------------

fn thread_of<'a>(threads: &'a [ForgeThread], first_comment: &str) -> &'a ForgeThread {
    threads
        .iter()
        .find(|thread| {
            thread
                .comments
                .first()
                .is_some_and(|comment| comment.id == first_comment)
        })
        .unwrap_or_else(|| panic!("no thread starts with comment {first_comment}"))
}

fn lines_of(thread: &ForgeThread) -> (LinePoint, LinePoint) {
    match thread.position.target {
        PositionTarget::Lines { start, end } => (start, end),
        PositionTarget::File => panic!("{thread:?} is on a file"),
    }
}

async fn imports_threads_with_their_state_and_suggestions(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_threads().await;
    let Fetched::Fresh(listing, validators) = rig
        .forge
        .threads(&rig.cr, &Validators::new())
        .await
        .unwrap()
    else {
        panic!("a first read is always fresh");
    };
    assert!(!listing.truncated, "every thread there is was read");
    let threads = listing.items;
    assert_eq!(threads.len(), 5);

    let open = thread_of(&threads, "101");
    assert!(!open.resolved && !open.outdated);
    assert_eq!(open.position.path.as_str(), "src/a.rs");
    assert_eq!(lines_of(open), (on_head(7), on_head(7)));
    assert_eq!(open.commit, Some(commit(HEAD)));
    let said: Vec<(&str, &str)> = open
        .comments
        .iter()
        .map(|comment| (comment.author.login.as_str(), comment.body.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            ("bob", "Why this?"),
            ("alice", "Because the strip needs it.")
        ]
    );
    assert_eq!(open.comments[0].author.name.as_deref(), Some("Bob Builder"));
    assert!(
        open.comments[0].created_at > 0
            && open.comments[1].created_at > open.comments[0].created_at
    );
    assert!(open.url.is_some());

    let resolved = thread_of(&threads, "103");
    assert!(resolved.resolved);
    assert_eq!(resolved.comments[0].body, "Prefer this.");
    assert_eq!(
        resolved.comments[0].suggestion.as_deref(),
        Some("let n = 2;\n")
    );
    assert_eq!(lines_of(resolved), (on_head(12), on_head(12)));

    let range = thread_of(&threads, "104");
    assert_eq!(lines_of(range), (on_head(20), on_head(22)));
    assert_eq!(range.comments[0].suggestion, None);

    let file = thread_of(&threads, "106");
    assert_eq!(file.position.path.as_str(), "docs/new.md");
    assert_eq!(file.position.target, PositionTarget::File);

    // A thread made on an older head keeps where and on what it was made.
    let older = thread_of(&threads, "105");
    assert_eq!(older.commit, Some(commit(OLD_HEAD)));
    assert_eq!(lines_of(older), (on_head(5), on_head(5)));
    assert_eq!(
        older.outdated,
        which == Which::GitHub,
        "only GitHub says outdated"
    );

    let again = rig.forge.threads(&rig.cr, &validators).await.unwrap();
    assert!(
        matches!(again, Fetched::NotModified),
        "the same threads are not news"
    );
}
scenario!(imports_threads_with_their_state_and_suggestions);

// --- Equal values from equivalent fixtures ------------------------------------

/// What an adapter made of a forge's change request, in words, leaving out
/// what only one forge has (its addresses, ids and sizes).
async fn projection(which: Which) -> Vec<String> {
    let rig = Rig::new(which).await;
    rig.mount_change_request().await;
    rig.mount_files().await;
    rig.mount_commits().await;
    rig.mount_threads().await;
    let mut out = Vec::new();

    let Fetched::Fresh(request, _): Fetched<ChangeRequest> =
        rig.forge.get(&rig.cr, &Validators::new()).await.unwrap()
    else {
        panic!("fresh");
    };
    out.push(format!(
        "request {} by {} ({:?}) {:?} {}->{} labels={:?} commits={} created={} updated={}",
        request.summary.title,
        request.summary.author.login,
        request.summary.author.name,
        request.summary.state,
        request.source_branch,
        request.target_branch,
        request.labels,
        request.commits,
        request.created_at,
        request.summary.updated_at
    ));
    out.push(request.description_md.clone());
    out.push(format!("{:?}", request.revisions));
    out.push(format!(
        "{:?}",
        request
            .reviewers
            .iter()
            .map(|status| (&status.user.login, status.verdict))
            .collect::<Vec<_>>()
    ));
    out.push(format!(
        "{:?}",
        request.checks.as_ref().map(|checks| (
            checks.state,
            checks.passed,
            checks.failed,
            checks.pending
        ))
    ));

    for record in rig.forge.files(&rig.cr, &revisions()).await.unwrap().files {
        out.push(describe(&record));
    }
    for commit in rig.forge.commits(&rig.cr).await.unwrap().items {
        out.push(format!(
            "commit {} {:?} {} {} <{}> {}",
            commit.id,
            commit.parents,
            commit.subject,
            commit.author.name,
            commit.author.email,
            commit.author.at
        ));
    }
    let Fetched::Fresh(threads, _) = rig
        .forge
        .threads(&rig.cr, &Validators::new())
        .await
        .unwrap()
    else {
        panic!("fresh");
    };
    for thread in threads.items {
        let comments: Vec<_> = thread
            .comments
            .iter()
            .map(|comment| {
                (
                    comment.id.as_str(),
                    comment.author.login.as_str(),
                    comment.body.as_str(),
                    comment.suggestion.as_deref(),
                    comment.created_at,
                    comment.updated_at,
                )
            })
            .collect();
        out.push(format!(
            "thread {:?} resolved={} commit={:?} {:?}",
            thread.position, thread.resolved, thread.commit, comments
        ));
    }
    out
}

#[tokio::test]
async fn equivalent_fixtures_give_equal_values() {
    let github = projection(Which::GitHub).await;
    let gitlab = projection(Which::GitLab).await;
    assert_eq!(github.len(), gitlab.len());
    for (from_github, from_gitlab) in github.iter().zip(&gitlab) {
        assert_eq!(from_github, from_gitlab);
    }
}

// --- Publishing -----------------------------------------------------------------

async fn publishes_a_review_with_new_threads_and_replies(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_publishing(Flaky::Never).await;
    let review = rig.standard_review();
    let progress = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &review, &progress)
        .await
        .unwrap();

    assert_eq!(outcome.published, 4);
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert!(outcome.verdict_applied && outcome.verdict_error.is_none());
    let mut landed = progress.landed_ids();
    landed.sort();
    assert_eq!(landed, ["c1", "c2", "c3", "c4"]);
    assert!(
        progress.summary_forge_id().is_some(),
        "the summary is told apart from the comments"
    );
    assert_eq!(outcome.summary_error, None);
    assert!(progress.failed_ids().is_empty());

    for text in [
        "Thread comment A",
        "Thread comment B",
        "Reply one",
        "File comment C",
        "Overall: good.",
    ] {
        assert_eq!(rig.times_sent_as_json(text).await, 1, "{text}");
    }
    assert_eq!(rig.reviews_published().await, 1);
    assert_eq!(
        rig.times_sent_as_json("```suggestion\nlet n = 2;\n```")
            .await,
        1,
        "the suggestion's own fence"
    );

    match which {
        Which::GitHub => assert_github_wire(&rig).await,
        Which::GitLab => assert_gitlab_wire(&rig).await,
    }
}
scenario!(publishes_a_review_with_new_threads_and_replies);

/// GitHub: replies and the file comment first, then one review whose
/// comments carry `path`, `line`, `side`, and a range's `start_line`.
async fn assert_github_wire(rig: &Rig) {
    let reviews = rig.bodies_to("/pulls/12/reviews").await;
    assert_eq!(reviews.len(), 1);
    let review = &reviews[0];
    assert_eq!(review["commit_id"], HEAD);
    assert_eq!(review["event"], "APPROVE");
    let body = review["body"].as_str().unwrap();
    assert!(
        body.starts_with("Overall: good.\n\n<!-- lattice-review:") && body.ends_with(" -->"),
        "{body}"
    );
    assert_eq!(
        review["comments"],
        json!([
            { "path": "src/a.rs", "line": 7, "side": "RIGHT", "body": "Thread comment A\n\n```suggestion\nlet n = 2;\n```" },
            { "path": "src/a.rs", "line": 22, "side": "RIGHT", "start_line": 20, "start_side": "RIGHT", "body": "Thread comment B" },
        ])
    );
    // A reply and a comment on a file are public the moment they land, so
    // each carries a hidden mark by which a retry finds it again.
    assert_eq!(
        rig.bodies_to("/comments/101/replies").await,
        [json!({ "body": "Reply one\n\n<!-- lattice-comment:c3 -->" })]
    );
    let file_comments: Vec<Value> = rig
        .bodies_to("/pulls/12/comments")
        .await
        .into_iter()
        .filter(|body| body.get("subject_type").is_some())
        .collect();
    assert_eq!(
        file_comments,
        [
            json!({ "body": "File comment C\n\n<!-- lattice-comment:c4 -->", "commit_id": HEAD, "path": "docs/new.md", "subject_type": "file" })
        ]
    );
}

/// GitLab: a draft note for the summary and each comment, one publish of
/// them all, then the approval with the head as its `sha`.
async fn assert_gitlab_wire(rig: &Rig) {
    let mut drafts = rig.bodies_to("/draft_notes").await;
    // The publish that follows them carries no note.
    drafts.retain(|draft| draft.get("note").is_some());
    assert_eq!(drafts.len(), 5, "the summary and four comments: {drafts:?}");
    let note = |text: &str| -> &Value {
        drafts
            .iter()
            .find(|draft| {
                draft["note"]
                    .as_str()
                    .is_some_and(|note| note.contains(text))
            })
            .unwrap_or_else(|| panic!("no draft note says {text}"))
    };
    let single = &note("Thread comment A")["position"];
    assert_eq!(single["position_type"], "text");
    assert_eq!(single["new_line"], 7);
    assert_eq!(
        (
            single["base_sha"].as_str(),
            single["start_sha"].as_str(),
            single["head_sha"].as_str()
        ),
        (Some(MERGE_BASE), Some(START), Some(HEAD))
    );
    assert!(single.get("line_range").is_none());
    assert!(note("Thread comment A")["note"]
        .as_str()
        .unwrap()
        .contains("```suggestion\nlet n = 2;\n```"));
    let range = &note("Thread comment B")["position"];
    assert_eq!(range["new_line"], 22);
    assert_eq!(range["line_range"]["start"]["new_line"], 20);
    assert_eq!(range["line_range"]["end"]["new_line"], 22);
    assert_eq!(
        note("Reply one")["in_reply_to_discussion_id"],
        support::gitlab::THREAD_ID
    );
    assert_eq!(note("File comment C")["position"]["position_type"], "file");
    assert_eq!(rig.count("POST", "/approve").await, 1);
    assert_eq!(rig.bodies_to("/approve").await, [json!({ "sha": HEAD })]);
}

async fn finishes_a_partly_failed_review_without_posting_anything_twice(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_publishing(Flaky::ReplyOnce).await;
    let review = rig.standard_review();

    let first = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &review, &first)
        .await
        .unwrap();
    assert_eq!(first.failed_ids(), ["c3"]);
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].local_id, "c3");
    assert!(!outcome.verdict_applied);
    assert_eq!(
        rig.reviews_published().await,
        0,
        "an incomplete review is not published"
    );

    // The retry carries every id that landed, so only what is missing goes.
    let mut retry = review.clone();
    for comment in &mut retry.comments {
        comment.forge_id = first.forge_id_of(&comment.local_id);
    }
    retry.body_forge_id = first.summary_forge_id();
    assert!(
        retry
            .comments
            .iter()
            .any(|comment| comment.forge_id.is_some()),
        "something landed the first time"
    );
    let second = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &retry, &second)
        .await
        .unwrap();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert_eq!(outcome.published, 4);
    assert!(outcome.verdict_applied);
    assert_eq!(rig.reviews_published().await, 1);

    // The reply was sent twice, since its first try was refused. Nothing else was.
    assert_eq!(rig.times_sent_as_json("Reply one").await, 2);
    for text in [
        "Thread comment A",
        "Thread comment B",
        "File comment C",
        "Overall: good.",
    ] {
        assert_eq!(rig.times_sent_as_json(text).await, 1, "{text}");
    }
    // Only what was still missing was reported this time.
    for local in second.landed_ids() {
        assert!(retry_needed(&retry, &local), "{local} had landed already");
    }
}
scenario!(finishes_a_partly_failed_review_without_posting_anything_twice);

/// Whether the retry still had to send a comment: it had no forge id.
fn retry_needed(
    retry: &lattice_core::application::ports::forge::OutgoingReview,
    local: &str,
) -> bool {
    retry
        .comments
        .iter()
        .any(|comment| comment.local_id == local && comment.forge_id.is_none())
}

async fn does_not_post_a_review_again_when_the_answer_was_lost(which: Which) {
    // The first try gets through; the person never hears of it.
    let first = Rig::new(which).await;
    first.mount_publishing(Flaky::Never).await;
    let review = first.standard_review();
    let progress = Recorder::default();
    first
        .forge
        .submit_review(&first.cr, &review, &progress)
        .await
        .unwrap();
    let sent = match which {
        Which::GitHub => first.bodies_to("/pulls/12/reviews").await[0]["body"]
            .as_str()
            .unwrap()
            .to_owned(),
        Which::GitLab => String::new(),
    };

    // The retry knows only what was reported before the answer was lost.
    let rig = Rig::new(which).await;
    rig.mount_published_already(&sent).await;
    let mut retry = review.clone();
    for comment in &mut retry.comments {
        if matches!(comment.target, OutgoingTarget::Reply { .. })
            || comment.local_id == "c4"
            || which == Which::GitLab
        {
            comment.forge_id = progress.forge_id_of(&comment.local_id);
        }
    }
    retry.body_forge_id = progress
        .summary_forge_id()
        .filter(|_| which == Which::GitLab);
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &retry, &Recorder::default())
        .await
        .unwrap();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert!(outcome.verdict_applied);
    assert_eq!(outcome.published, 4);
    assert_eq!(
        rig.reviews_published().await,
        0,
        "the review was already there"
    );
    assert_eq!(rig.writes().await, 0, "and nothing else was sent either");
}
scenario!(does_not_post_a_review_again_when_the_answer_was_lost);

async fn refuses_to_publish_when_the_head_moved(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_head(OLD_HEAD).await;
    let review = rig.standard_review();
    let progress = Recorder::default();
    let error = rig
        .forge
        .submit_review(&rig.cr, &review, &progress)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AppError::Conflict(message) if message == "New commits since this round · Refresh, then submit"),
        "{error:?}"
    );
    assert_eq!(
        rig.writes().await,
        0,
        "nothing is posted against the wrong lines"
    );
    assert!(progress.landed_ids().is_empty() && progress.failed_ids().is_empty());

    // The same for a single comment on lines.
    let comment = review.comments[0].clone();
    let error = rig.forge.comment_now(&rig.cr, &comment).await.unwrap_err();
    assert!(matches!(error, AppError::Conflict(_)), "{error:?}");
    assert_eq!(rig.writes().await, 0);
}
scenario!(refuses_to_publish_when_the_head_moved);

async fn posts_one_comment_now(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_comment_now().await;
    let review = rig.standard_review();
    let posted = rig
        .forge
        .comment_now(&rig.cr, &review.comments[0])
        .await
        .unwrap();
    assert_eq!(posted.comment.body, "Thread comment A");
    assert_eq!(posted.comment.suggestion.as_deref(), Some("let n = 2;\n"));
    assert!(posted.thread.is_some(), "the thread it opened");
    assert_eq!(rig.times_sent_as_json("Thread comment A").await, 1);

    // A comment that already has its id is not sent again.
    let mut sent = review.comments[0].clone();
    sent.forge_id = Some(posted.comment.id.clone());
    let error = rig.forge.comment_now(&rig.cr, &sent).await.unwrap_err();
    assert!(matches!(error, AppError::InvalidState(_)), "{error:?}");
    assert_eq!(rig.times_sent_as_json("Thread comment A").await, 1);

    // A reply goes to its thread.
    let reply = rig
        .forge
        .reply_now(&rig.cr, &rig.thread_id(), "Reply one")
        .await
        .unwrap();
    assert_eq!(reply.comment.body, "Reply one");
    assert_eq!(reply.thread, Some(rig.thread_id()));
}
scenario!(posts_one_comment_now);

async fn resolves_and_reopens_a_thread(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_resolution().await;
    rig.forge
        .set_resolved(&rig.cr, &rig.thread_id(), true)
        .await
        .unwrap();
    rig.forge
        .set_resolved(&rig.cr, &rig.thread_id(), false)
        .await
        .unwrap();
    assert_eq!(rig.writes().await, 2);
}
scenario!(resolves_and_reopens_a_thread);

async fn comments_on_the_conversation(which: Which) {
    let rig = Rig::new(which).await;
    rig.mount_conversation_comment().await;
    let item = rig
        .forge
        .post_timeline_comment(&rig.cr, "Thanks, merging soon.")
        .await
        .unwrap();
    match item {
        TimelineItem::Comment {
            author,
            body_md,
            at,
            ..
        } => {
            assert_eq!(
                (author.login.as_str(), body_md.as_str()),
                ("alice", "Thanks, merging soon.")
            );
            assert!(at > 0);
        }
        other => panic!("a comment, not {other:?}"),
    }
    assert_eq!(rig.times_sent_as_json("Thanks, merging soon.").await, 1);
}
scenario!(comments_on_the_conversation);

// --- Publishing: what a retry must and must not take for its own ----------------

#[tokio::test]
async fn a_new_submission_is_not_taken_for_an_earlier_review_that_looks_like_it() {
    let rig = Rig::new(Which::GitHub).await;
    // The same user's review, with the same words, is already on the pull
    // request: another submission's, so this one is sent.
    support::github::earlier_review(&rig.server, "<!-- lattice-review:0123456789abcdef -->").await;
    rig.mount_publishing(Flaky::Never).await;
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &rig.standard_review(), &Recorder::default())
        .await
        .unwrap();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert_eq!(rig.reviews_published().await, 1);
}

#[tokio::test]
async fn a_reply_whose_answer_was_lost_is_found_by_its_mark_and_not_posted_again() {
    let rig = Rig::new(Which::GitHub).await;
    support::github::reply_already_there(&rig.server, "c3").await;
    rig.mount_publishing(Flaky::Never).await;
    let progress = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &rig.standard_review(), &progress)
        .await
        .unwrap();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert_eq!(outcome.published, 4);
    assert_eq!(rig.count("POST", "/comments/101/replies").await, 0);
    assert_eq!(
        progress.forge_id_of("c3").as_deref(),
        Some("401"),
        "the comment that was already there is the reply"
    );
    assert_eq!(rig.times_sent_as_json("File comment C").await, 1);
}

#[tokio::test]
async fn a_review_with_a_comment_github_cannot_take_sends_nothing() {
    let rig = Rig::new(Which::GitHub).await;
    rig.mount_publishing(Flaky::Never).await;
    let mut review = rig.standard_review();
    // A suggestion on a whole file replaces no lines.
    review.comments[3].suggestion = Some("x\n".to_owned());
    let progress = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &review, &progress)
        .await
        .unwrap();
    assert_eq!(progress.failed_ids(), ["c4"]);
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(rig.writes().await, 0, "not even the reply went");
}

#[tokio::test]
async fn a_draft_discarded_on_gitlab_is_made_again_not_counted_as_published() {
    let rig = Rig::new(Which::GitLab).await;
    // The first try's second draft (the first comment's) is discarded on
    // GitLab afterwards; the summary is draft 801.
    support::gitlab::publishing_with(
        &rig.server,
        Flaky::ReplyOnce,
        support::gitlab::Quirk::Discarded(802),
    )
    .await;
    let review = rig.standard_review();
    let first = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &review, &first)
        .await
        .unwrap();
    assert_eq!(outcome.failed.len(), 1, "the reply was refused");
    assert_eq!(first.forge_id_of("c1").as_deref(), Some("802"));

    let mut retry = review.clone();
    for comment in &mut retry.comments {
        comment.forge_id = first.forge_id_of(&comment.local_id);
    }
    retry.body_forge_id = first.summary_forge_id();
    let second = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &retry, &second)
        .await
        .unwrap();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert_eq!(outcome.published, 4);
    assert_eq!(rig.reviews_published().await, 1);
    assert_eq!(
        rig.times_sent_as_json("Thread comment A").await,
        2,
        "the discarded draft was made again"
    );
    assert_eq!(rig.times_sent_as_json("Thread comment B").await, 1);
    assert!(
        second.landed_ids().contains(&"c1".to_owned()),
        "the new draft's id is reported: {:?}",
        second.landed_ids()
    );
}

#[tokio::test]
async fn a_summary_gitlab_refused_is_told_apart_from_the_comments_and_made_again_by_the_retry() {
    let rig = Rig::new(Which::GitLab).await;
    support::gitlab::publishing_with(
        &rig.server,
        Flaky::SummaryOnce,
        support::gitlab::Quirk::None,
    )
    .await;
    let review = rig.standard_review();
    let first = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &review, &first)
        .await
        .unwrap();
    assert!(
        outcome.failed.is_empty(),
        "no comment failed: {:?}",
        outcome.failed
    );
    assert!(outcome.summary_error.is_some());
    assert!(first.failed_ids().is_empty(), "the summary is no comment");
    assert_eq!(first.summary_forge_id(), None);
    assert!(!outcome.verdict_applied);
    assert_eq!(
        rig.reviews_published().await,
        0,
        "an incomplete review is not published"
    );

    let mut retry = review.clone();
    for comment in &mut retry.comments {
        comment.forge_id = first.forge_id_of(&comment.local_id);
    }
    let second = Recorder::default();
    let outcome = rig
        .forge
        .submit_review(&rig.cr, &retry, &second)
        .await
        .unwrap();
    assert_eq!(outcome.summary_error, None);
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert!(second.summary_forge_id().is_some());
    assert_eq!(rig.reviews_published().await, 1);
    assert_eq!(rig.times_sent_as_json("Overall: good.").await, 2);
    assert_eq!(
        rig.times_sent_as_json("Thread comment A").await,
        1,
        "what landed the first time was not made again"
    );
}

#[tokio::test]
async fn a_draft_that_is_not_the_reviews_turning_up_before_publishing_stops_it() {
    let rig = Rig::new(Which::GitLab).await;
    support::gitlab::publishing_with(
        &rig.server,
        Flaky::Never,
        support::gitlab::Quirk::ForeignDraftLate,
    )
    .await;
    let error = rig
        .forge
        .submit_review(&rig.cr, &rig.standard_review(), &Recorder::default())
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::Conflict(_)), "{error:?}");
    assert_eq!(
        rig.reviews_published().await,
        0,
        "somebody else's draft is not published for them"
    );
}

// --- Rate limits, tokens and read-only hosts -------------------------------------

async fn waits_out_a_short_retry_after(which: Which) {
    let rig = Rig::new(which).await;
    Mock::given(method("GET"))
        .and(at_path(rig.user_path()))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
        .up_to_n_times(1)
        .mount(&rig.server)
        .await;
    rig.mount_whoami().await;
    let started = Instant::now();
    let me = rig.forge.whoami().await.unwrap();
    assert_eq!(me.login, "alice");
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(rig.count("GET", rig.user_path()).await, 2);
}
scenario!(waits_out_a_short_retry_after);

async fn reports_a_long_retry_after_and_stops_asking(which: Which) {
    let rig = Rig::new(which).await;
    Mock::given(method("GET"))
        .and(at_path(rig.user_path()))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "120"))
        .mount(&rig.server)
        .await;
    let error = rig.forge.whoami().await.unwrap_err();
    assert!(
        matches!(&error, AppError::RateLimitExceeded(message) if message.contains("2 minutes")),
        "{error}"
    );
    let again = rig.forge.whoami().await.unwrap_err();
    assert!(matches!(again, AppError::RateLimitExceeded(_)));
    assert_eq!(
        rig.count("GET", rig.user_path()).await,
        1,
        "the host was left alone"
    );
}
scenario!(reports_a_long_retry_after_and_stops_asking);

async fn sends_nothing_without_a_token(which: Which) {
    let rig = Rig::with(which, None, fast()).await;
    rig.mount_whoami().await;
    let error = rig.forge.whoami().await.unwrap_err();
    assert!(
        matches!(error, AppError::HttpStatus { status: 401, .. }),
        "{error:?}"
    );
    assert!(rig.sent().await.is_empty());
}
scenario!(sends_nothing_without_a_token);

async fn never_shows_the_token(which: Which) {
    let rig = Rig::new(which).await;
    for status in [401u16, 403, 404, 500] {
        rig.server.reset().await;
        Mock::given(method("GET"))
            .and(at_path(rig.user_path()))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({ "message": "nope" })))
            .mount(&rig.server)
            .await;
        let error = rig.forge.whoami().await.unwrap_err();
        let shown = format!("{error} {error:?} {:?} {:?}", rig.forge, rig.registry);
        assert!(!shown.contains(TOKEN), "{status}: {shown}");
    }
}
scenario!(never_shows_the_token);

async fn fetches_a_picture_without_the_token(which: Which) {
    let rig = Rig::new(which).await;
    let mut picture = b"\x89PNG\r\n\x1a\n".to_vec();
    picture.extend_from_slice(b"\0\0\0\rIHDR and the rest of the picture");
    Mock::given(method("GET"))
        .and(at_path("/media/avatar.png"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(picture.clone(), "image/png"))
        .mount(&rig.server)
        .await;
    let address = format!("{}/media/avatar.png", rig.server.uri());

    let image = rig.forge.fetch_image(&address, 64 * 1024).await.unwrap();

    assert_eq!(image.media_type, "image/png");
    assert_eq!(image.bytes, picture);
    let requests = rig.server.received_requests().await.unwrap();
    let for_the_picture: Vec<_> = requests
        .iter()
        .filter(|request| request.url.path() == "/media/avatar.png")
        .collect();
    assert_eq!(for_the_picture.len(), 1);
    assert_eq!(requests.len(), 1, "nothing else was asked of the forge");
    for request in for_the_picture {
        assert!(!request.headers.contains_key("authorization"));
        assert!(!request.headers.contains_key("private-token"));
        assert!(!request.url.as_str().contains(TOKEN));
        for value in request.headers.values() {
            assert!(!String::from_utf8_lossy(value.as_bytes()).contains(TOKEN));
        }
    }
}
scenario!(fetches_a_picture_without_the_token);

async fn refuses_to_publish_to_a_read_only_host(which: Which) {
    let rig = Rig::read_only(which).await;
    let capabilities = rig.forge.capabilities();
    assert!(capabilities.read_only && !capabilities.can_publish());
    let error = rig
        .forge
        .post_timeline_comment(&rig.cr, "hello")
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AppError::HttpStatus { status: 403, message } if message.contains("read-only")),
        "{error:?}"
    );
    let error = rig
        .forge
        .set_resolved(&rig.cr, &rig.thread_id(), true)
        .await
        .unwrap_err();
    assert!(
        matches!(error, AppError::HttpStatus { status: 403, .. }),
        "{error:?}"
    );
    assert!(rig.sent().await.is_empty(), "nothing reached the forge");
}
scenario!(refuses_to_publish_to_a_read_only_host);
