use lattice_core::application::ports::forge::ForgeUser;
use lattice_core::domain::git_review::forge::{ChangeRequestState, ReviewerVerdict};
use serde_json::{json, Value};

use super::wire::{state_after, state_of, verdict_of, CommitItem, Pull, Review};
use super::*;

#[test]
fn a_pull_requests_state_comes_from_merged_closed_and_draft() {
    assert_eq!(state_of("open", false, false), ChangeRequestState::Open);
    assert_eq!(state_of("open", true, false), ChangeRequestState::Draft);
    assert_eq!(state_of("closed", false, false), ChangeRequestState::Closed);
    assert_eq!(state_of("closed", true, true), ChangeRequestState::Merged);
    assert_eq!(
        state_after("convert_to_draft"),
        Some(ChangeRequestState::Draft)
    );
    assert_eq!(
        state_after("ready_for_review"),
        Some(ChangeRequestState::Open)
    );
    assert_eq!(state_after("labeled"), None);
}

#[test]
fn only_decisive_and_comment_reviews_are_verdicts() {
    assert_eq!(verdict_of("APPROVED"), Some(ReviewerVerdict::Approved));
    assert_eq!(
        verdict_of("CHANGES_REQUESTED"),
        Some(ReviewerVerdict::ChangesRequested)
    );
    assert_eq!(verdict_of("COMMENTED"), Some(ReviewerVerdict::Commented));
    assert_eq!(verdict_of("DISMISSED"), None);
    assert_eq!(verdict_of("PENDING"), None);
}

fn pull(requested: Value) -> Pull {
    serde_json::from_value(json!({
        "number": 12, "title": "t", "state": "open",
        "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-01T00:00:00Z",
        "html_url": "https://github.com/o/r/pull/12",
        "head": { "ref": "feat", "sha": "c".repeat(40) },
        "base": { "ref": "main", "sha": "b".repeat(40) },
        "requested_reviewers": requested,
    }))
    .unwrap()
}

fn pull_by(author: &str, requested: Value) -> Pull {
    serde_json::from_value(json!({
        "number": 12, "title": "t", "state": "open", "user": { "login": author },
        "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-01T00:00:00Z",
        "html_url": "https://github.com/o/r/pull/12",
        "head": { "ref": "feat", "sha": "c".repeat(40) },
        "base": { "ref": "main", "sha": "b".repeat(40) },
        "requested_reviewers": requested,
    }))
    .unwrap()
}

fn review(login: &str, state: &str) -> Review {
    serde_json::from_value(json!({
        "id": 1, "user": { "login": login }, "state": state, "body": "",
    }))
    .unwrap()
}

#[test]
fn reviewers_are_their_latest_decisive_review_or_still_requested() {
    let reviews = [
        review("ana", "APPROVED"),
        review("bo", "CHANGES_REQUESTED"),
        review("ana", "COMMENTED"),
        review("cy", "DISMISSED"),
        review("bo", "APPROVED"),
    ];
    let statuses = reviewers_of(
        &reviews,
        &pull(json!([{ "login": "di" }, { "login": "bo" }])),
    );
    let by_login: Vec<(&str, ReviewerVerdict)> = statuses
        .iter()
        .map(|status| (status.user.login.as_str(), status.verdict))
        .collect();
    assert_eq!(
        by_login,
        vec![
            ("ana", ReviewerVerdict::Approved),
            ("bo", ReviewerVerdict::Requested),
            ("di", ReviewerVerdict::Requested),
        ]
    );
}

fn logins(statuses: &[lattice_core::application::ports::forge::ReviewerStatus]) -> Vec<&str> {
    statuses
        .iter()
        .map(|status| status.user.login.as_str())
        .collect()
}

#[test]
fn the_author_is_no_reviewer_for_commenting_on_their_own_pull_request() {
    // GitHub files each of the author's replies as a "commented" review.
    let reviews = [
        review("ana", "COMMENTED"),
        review("bo", "COMMENTED"),
        review("ana", "COMMENTED"),
    ];
    let statuses = reviewers_of(&reviews, &pull_by("ana", json!([])));
    assert_eq!(logins(&statuses), ["bo"]);
}

#[test]
fn only_the_authors_comments_are_skipped_not_a_verdict_nor_a_request() {
    let reviews = [review("ana", "COMMENTED"), review("ana", "APPROVED")];
    let statuses = reviewers_of(&reviews, &pull_by("ana", json!([{ "login": "ana" }])));
    assert_eq!(logins(&statuses), ["ana"]);
    assert_eq!(statuses[0].verdict, ReviewerVerdict::Requested);
    // Somebody else's comment is a reviewer, whoever the author is.
    let others = reviewers_of(&[review("bo", "COMMENTED")], &pull_by("ana", json!([])));
    assert_eq!(logins(&others), ["bo"]);
    // And a pull request whose author is gone skips nobody.
    let ghosted = reviewers_of(&[review("bo", "COMMENTED")], &pull(json!([])));
    assert_eq!(logins(&ghosted), ["bo"]);
}

#[test]
fn how_a_path_changed_is_told_from_its_status_and_what_it_is_on_each_side() {
    use FileMode::{Regular, Submodule, Symlink};
    assert_eq!(
        status_of("added", 3, None, Some(Regular)),
        ChangeStatus::Added
    );
    assert_eq!(
        status_of("added", 0, None, Some(Symlink)),
        ChangeStatus::Added
    );
    assert_eq!(
        status_of("removed", 1, Some(Regular), None),
        ChangeStatus::Deleted
    );
    assert_eq!(
        status_of("modified", 2, Some(Regular), Some(Regular)),
        ChangeStatus::Modified
    );
    // A submodule on either side is a submodule change, added or not.
    assert_eq!(
        status_of("added", 1, None, Some(Submodule)),
        ChangeStatus::Submodule
    );
    assert_eq!(
        status_of("modified", 1, Some(Submodule), Some(Submodule)),
        ChangeStatus::Submodule
    );
    assert_eq!(
        status_of("removed", 1, Some(Submodule), None),
        ChangeStatus::Submodule
    );
    // A file that became a symlink, whatever GitHub calls it.
    assert_eq!(
        status_of("changed", 0, Some(Regular), Some(Symlink)),
        ChangeStatus::TypeChanged
    );
    assert_eq!(
        status_of("modified", 1, Some(Symlink), Some(Regular)),
        ChangeStatus::TypeChanged
    );
    // Renames and copies carry the least similarity git would call one.
    assert_eq!(
        status_of("renamed", 0, Some(Regular), Some(Regular)),
        ChangeStatus::Renamed { similarity: 100 }
    );
    assert_eq!(
        status_of("renamed", 5, Some(Regular), Some(Regular)),
        ChangeStatus::Renamed { similarity: 50 }
    );
    assert_eq!(
        status_of("copied", 5, Some(Regular), Some(Regular)),
        ChangeStatus::Copied { similarity: 50 }
    );
}

#[test]
fn a_listing_entry_says_what_a_file_is() {
    let entry = |kind: &str| -> super::super::wire::ContentEntry {
        serde_json::from_value(json!({ "name": "x", "type": kind, "sha": "a".repeat(40) })).unwrap()
    };
    assert_eq!(mode_of(&entry("file")), FileMode::Regular);
    assert_eq!(mode_of(&entry("symlink")), FileMode::Symlink);
    assert_eq!(mode_of(&entry("submodule")), FileMode::Submodule);
}

#[test]
fn search_text_cannot_smuggle_in_a_qualifier() {
    assert_eq!(plain_words("fix the bug"), "fix the bug");
    assert_eq!(
        plain_words("repo:other/x fix \"quoted\" label:bug"),
        "fix quoted"
    );
    assert_eq!(plain_words("  author:me  "), "");
}

#[test]
fn a_files_directory_and_base_path() {
    assert_eq!(parent_of("src/a/b.rs"), "src/a");
    assert_eq!(parent_of("Cargo.toml"), "");
    let renamed: super::super::wire::PullFile = serde_json::from_value(json!({
        "filename": "src/new.rs", "status": "renamed", "previous_filename": "lib/old.rs", "changes": 0,
    }))
    .unwrap();
    assert_eq!(base_path_of(&renamed), "lib/old.rs");
    let plain: super::super::wire::PullFile =
        serde_json::from_value(json!({ "filename": "src/a.rs", "status": "modified" })).unwrap();
    assert_eq!(base_path_of(&plain), "src/a.rs");
}

#[test]
fn a_commit_becomes_a_summary_with_its_subject_and_author() {
    let item: CommitItem = serde_json::from_value(json!({
        "sha": "a".repeat(40),
        "commit": {
            "message": "Add the strip\n\nLonger story.",
            "author": { "name": "Alice", "email": "alice@example.test", "date": "2026-12-01T10:00:00Z" },
        },
        "parents": [{ "sha": "b".repeat(40) }],
    }))
    .unwrap();
    let summary = commit_summary(item).unwrap();
    assert_eq!(summary.subject, "Add the strip");
    assert_eq!(summary.author.name, "Alice");
    assert_eq!(summary.author.email, "alice@example.test");
    assert_eq!(summary.parents.len(), 1);
    assert_ne!(summary.author.at, 0);
}

#[test]
fn an_entry_becomes_a_blob_with_its_kind_as_mode() {
    let entry = |kind: &str| -> super::super::wire::ContentEntry {
        serde_json::from_value(
            json!({ "name": "x", "type": kind, "sha": "a".repeat(40), "size": 12 }),
        )
        .unwrap()
    };
    assert_eq!(blob_ref(&entry("file")).unwrap().mode, FileMode::Regular);
    assert_eq!(blob_ref(&entry("symlink")).unwrap().mode, FileMode::Symlink);
    assert_eq!(
        blob_ref(&entry("submodule")).unwrap().mode,
        FileMode::Submodule
    );
    assert_eq!(blob_ref(&entry("file")).unwrap().size, Some(12));
    let bad: super::super::wire::ContentEntry =
        serde_json::from_value(json!({ "name": "x", "type": "file", "sha": "nope" })).unwrap();
    assert!(blob_ref(&bad).is_err());
}

#[test]
fn a_user_without_a_name_has_none_and_a_deleted_one_is_the_ghost() {
    let user: ForgeUser = serde_json::from_value::<super::super::wire::User>(
        json!({ "login": "ana", "name": "  ", "html_url": "https://github.com/ana" }),
    )
    .unwrap()
    .into();
    assert_eq!(user.name, None);
    assert_eq!(user.web_url.as_deref(), Some("https://github.com/ana"));
    assert_eq!(super::super::wire::author(None).login, "ghost");
}

#[tokio::test]
async fn list_requests_fetches_single_search_page_to_protect_github_rate_limit() {
    use lattice_core::domain::git_review::{ForgeHost, ProjectPath};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    let server = MockServer::start().await;
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .respond_with(move |request: &Request| {
            let page: u64 = request
                .url
                .query_pairs()
                .find(|(name, _)| name == "page")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(1);
            let items: Vec<Value> = (0..100u64)
                .map(|idx| {
                    let number = (page - 1) * 100 + idx + 1;
                    json!({
                        "number": number,
                        "title": format!("PR {number}"),
                        "state": "open",
                        "draft": false,
                        "updated_at": "2026-12-01T10:00:00Z",
                        "user": { "login": "alice" },
                        "pull_request": { "merged_at": null },
                    })
                })
                .collect();
            let mut response = ResponseTemplate::new(200).set_body_json(json!({
                "items": items,
            }));
            if page < 12 {
                response = response.insert_header(
                    "link",
                    format!(
                        "<{uri}/search/issues?per_page=100&page={}>; rel=\"next\"",
                        page + 1
                    )
                    .as_str(),
                );
            }
            response
        })
        .mount(&server)
        .await;

    let (forge, _dir) = crate::test_support::github_for(&server);
    let project = ForgeProject {
        host: ForgeHost::parse("github.test").unwrap(),
        kind: ForgeKind::GitHub,
        path: ProjectPath::parse("acme/widgets").unwrap(),
        web_url: "https://github.test/acme/widgets".to_owned(),
    };
    let query = ChangeRequestQuery {
        review_requested: true,
        open: true,
        ..ChangeRequestQuery::default()
    };
    let listed = forge.list_requests(&project, &query).await.unwrap();
    assert_eq!(listed.len(), 100);
    assert_eq!(listed[0].cr.number, 1);
    assert_eq!(listed[99].cr.number, 100);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn me_refreshes_automatically_when_token_rotates_and_multi_page_reviews_omit_etag() {
    use std::sync::Arc;

    use async_trait::async_trait;
    use lattice_core::domain::git_review::ForgeHost;
    use parking_lot::Mutex;
    use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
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
        .and(path("/user"))
        .and(header("authorization", "Bearer tok-alice"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "login": "alice" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer tok-bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "login": "bob" })))
        .mount(&server)
        .await;

    let tokens = Arc::new(SwappableToken(Mutex::new("tok-alice".to_owned())));
    let client = Arc::new(
        crate::client::ApiClient::new(
            ForgeHost::parse("github.test").unwrap(),
            ForgeKind::GitHub,
            &server.uri(),
            false,
            Arc::clone(&tokens) as Arc<dyn crate::TokenSource>,
            crate::test_support::quick(),
        )
        .unwrap(),
    );
    let (cache, _dir) = crate::test_support::cache();
    let forge = GithubForge::new(Arc::clone(&client), cache);

    assert_eq!(forge.me().await.unwrap().login, "alice");
    // Same token reuses cache (still 1 `/user` call).
    assert_eq!(forge.me().await.unwrap().login, "alice");
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // Token rotates dynamically: cached `self.me` must invalidate and re-fetch.
    *tokens.0.lock() = "tok-bob".to_owned();
    assert_eq!(forge.me().await.unwrap().login, "bob");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);

    // Multi-page `get_pages_etag` must omit page-1 ETag, whereas single-page preserves it.
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path("/multi"))
        .and(query_param_is_missing("page"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"p1\"")
                .insert_header(
                    "link",
                    format!("<{uri}/multi?page=2>; rel=\"next\"").as_str(),
                )
                .set_body_json(json!([1])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/multi"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([2])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/single"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"only\"")
                .set_body_json(json!([1])),
        )
        .mount(&server)
        .await;

    let multi = client
        .get_pages_etag::<u32>(client.url(&["multi"]).unwrap(), None, 10)
        .await
        .unwrap();
    match multi {
        Conditional::Modified { value, etag } => {
            assert_eq!(value.items, vec![1, 2]);
            assert_eq!(etag, None);
        }
        Conditional::NotModified => panic!("expected modified"),
    }
    let single = client
        .get_pages_etag::<u32>(client.url(&["single"]).unwrap(), None, 10)
        .await
        .unwrap();
    match single {
        Conditional::Modified { value, etag } => {
            assert_eq!(value.items, vec![1]);
            assert_eq!(etag.as_deref(), Some("\"only\""));
        }
        Conditional::NotModified => panic!("expected modified"),
    }
}
