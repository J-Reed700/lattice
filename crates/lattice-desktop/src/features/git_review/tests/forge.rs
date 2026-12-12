//! Reviews of pull and merge requests, read (design §11): the hosts and their
//! tokens, opening a change request through the host or a clone, reading its
//! files, importing its threads, syncing, refreshing, and its overview.
//!
//! They run the feature end to end over a real (migrated) database, with the
//! code host in memory (`forge_support`).

use super::forge_support::{commit, path, said, thread_at, ForgeHarness, BASE_A, HEAD_A, TOKEN};
use super::support::{all_files, ids};
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::forge::OpenTarget;
use crate::features::git_review::repository;
use crate::features::git_review::service::blocking;
use lattice_core::application::contracts::git_review::{
    AnchorDto, AnchorStatusDto, AuthorDto, ComparisonSpecDto, DiscussionDto, DiscussionStateDto,
    GitReviewDto, OriginDto, ReviewSourceDto, SideDto, TimelineItemDto,
};
use lattice_core::application::ports::forge::TimelineItem;
use lattice_core::application::ports::git_repository::ReadLimits;
use lattice_core::domain::git_review::forge::{
    ChangeRequestState, ForgeCapabilities, ReviewerVerdict,
};
use lattice_core::domain::git_review::forge_position::DiffPosition;
use lattice_core::domain::git_review::{
    CommentBody, CommentId, CommentKind, DiffOptions, ForgeKind, RevSpec,
};
use lattice_core::shared::AppError;

const ADDRESS: &str = "https://github.com/o/r/pull/128";

async fn open(t: &ForgeHarness) -> GitReviewDto {
    t.h.service
        .open_change_request(OpenTarget::Url(ADDRESS.to_owned()), None)
        .await
        .unwrap()
}

async fn discussions(t: &ForgeHarness, review: &GitReviewDto) -> Vec<DiscussionDto> {
    let (id, _) = ids(review);
    t.h.service.discussions(&id, None).await.unwrap()
}

// ---- hosts and tokens ------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn github_and_gitlab_are_listed_ready_to_connect_and_a_saved_token_is_only_in_the_keychain() {
    let t = ForgeHarness::new().await;
    let hosts = t.h.service.forge_hosts().await.unwrap();
    let names: Vec<&str> = hosts.iter().map(|host| host.host.as_str()).collect();
    assert_eq!(names, ["github.com", "gitlab.com"]);
    assert!(hosts[0].has_token, "github.com was given a token");
    assert!(!hosts[1].has_token, "gitlab.com is only offered");
    assert_eq!(hosts[1].api_base, "https://gitlab.com/api/v4");

    assert!(t.keychain.holds("git-review:forge:github.com"));
    // Nothing the database keeps for the host, or anywhere the page reads
    // from, holds the token.
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT host || kind || api_base || web_base || aliases_json || COALESCE(username, '')
         FROM git_review_forge_hosts",
    )
    .fetch_all(&t.h.pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].0.contains(TOKEN));
    assert!(!serde_json::to_string(&hosts).unwrap().contains(TOKEN));
}

#[tokio::test]
async fn a_token_with_a_space_is_refused_without_saying_it_back() {
    let t = ForgeHarness::new().await;
    let secret = "ghp_part one";
    let error =
        t.h.service
            .save_forge_host(
                "ghe.example.com",
                ForgeKind::GitHub,
                None,
                Vec::new(),
                Some(secret.to_owned()),
                None,
            )
            .await
            .unwrap_err();
    assert!(matches!(error, AppError::InvalidInput(_)));
    assert!(!error.to_string().contains("ghp_part"));
    assert!(!t.keychain.holds("git-review:forge:ghe.example.com"));
    let hosts = t.h.service.forge_hosts().await.unwrap();
    assert!(hosts.iter().all(|host| host.host != "ghe.example.com"));
}

#[tokio::test]
async fn a_host_the_registry_cannot_use_is_not_saved() {
    let t = ForgeHarness::new().await;
    let error =
        t.h.service
            .save_forge_host(
                "git.example.com",
                ForgeKind::GitLab,
                Some("http://git.example.com/api/v4".to_owned()),
                Vec::new(),
                Some("glpat-abc".to_owned()),
                None,
            )
            .await
            .unwrap_err();
    assert!(matches!(error, AppError::InvalidInput(_)));
    assert!(!t.keychain.holds("git-review:forge:git.example.com"));
    assert!(repository::list_hosts(&t.h.database)
        .await
        .unwrap()
        .iter()
        .all(|host| host.host.as_str() != "git.example.com"));
}

#[tokio::test]
async fn testing_a_token_keeps_who_it_is_and_saving_another_forgets_it() {
    let t = ForgeHarness::new().await;
    let user = t.h.service.test_forge_host("github.com").await.unwrap();
    assert_eq!(user.login, "me");
    assert!(
        user.avatar
            .as_deref()
            .is_some_and(|data| data.starts_with("data:image/png;base64,")),
        "the picture is a data URL the backend fetched"
    );
    let hosts = t.h.service.forge_hosts().await.unwrap();
    assert_eq!(hosts[0].username.as_deref(), Some("me"));
    assert!(hosts[0].verified_at.is_some());

    let again =
        t.h.service
            .save_forge_host(
                "github.com",
                ForgeKind::GitHub,
                None,
                Vec::new(),
                Some("ghp_another_token".to_owned()),
                None,
            )
            .await
            .unwrap();
    assert_eq!(again.username, None, "a new token is no one yet");
    assert_eq!(again.verified_at, None);
}

#[tokio::test]
async fn removing_a_host_deletes_its_token_and_the_host_is_no_longer_reachable() {
    let t = ForgeHarness::new().await;
    t.h.service.remove_forge_host("github.com").await.unwrap();
    assert!(!t.keychain.holds("git-review:forge:github.com"));
    assert!(t.keychain.secrets().is_empty());
    let error = t.h.service.test_forge_host("github.com").await.unwrap_err();
    assert!(
        error.to_string().contains("github.com") && error.to_string().contains("Settings"),
        "{error}"
    );
}

#[tokio::test]
async fn a_repository_names_the_projects_its_remotes_have_on_hosts_that_were_added() {
    let t = ForgeHarness::new().await;
    t.h.repo.add_remote("origin", "git@github.com:o/r.git");
    t.h.repo.add_remote("upstream", "https://github.com/o/r");
    t.h.repo
        .add_remote("elsewhere", "https://git.example.org/x/y.git");
    let projects = t.h.service.forge_projects(&t.h.root).await.unwrap();
    assert_eq!(
        projects.len(),
        1,
        "one project, once, on a host that was added"
    );
    assert_eq!(projects[0].host, "github.com");
    assert_eq!(projects[0].path, "o/r");
    assert_eq!(projects[0].web_url, "https://github.com/o/r");
}

// ---- opening ---------------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_pull_request_opens_from_its_address_and_is_read_through_the_host() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;

    assert_eq!(review.root, None, "no clone, no folder");
    assert_eq!(review.title, "Add column strip");
    assert_eq!(
        review.comparison,
        ComparisonSpecDto::ChangeRequest {
            host: "github.com".to_owned(),
            project: "o/r".to_owned(),
            number: 128
        }
    );
    assert_eq!(review.source, ReviewSourceDto::Forge);
    assert_eq!(
        review.snapshot.head_commit,
        Some(commit(2).as_str().to_owned())
    );
    assert_eq!(
        review.snapshot.merge_base,
        Some(commit(1).as_str().to_owned())
    );
    assert_eq!(review.files_changed, 2);
    let linked = review.change_request.as_ref().unwrap();
    assert_eq!(linked.reference, "#128");
    assert_eq!(linked.title, "Add column strip");
    assert_eq!(linked.author.login, "alice");

    let files = all_files(&t.h, &review).await;
    let paths: Vec<&str> = files.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, ["src/a.rs", "src/c.rs"]);
    assert_eq!(t.forge.called("files"), 1);
    assert_eq!(
        t.forge.reads(),
        0,
        "nothing is read until a column is opened"
    );
}

#[tokio::test]
async fn opening_the_same_request_again_opens_the_review_it_has() {
    let t = ForgeHarness::new().await;
    let first = open(&t).await;
    let second =
        t.h.service
            .open_change_request(OpenTarget::Ref(super::forge_support::cr_ref()), None)
            .await
            .unwrap();
    assert_eq!(first.id, second.id);
    assert_eq!(t.forge.called("get"), 1, "the host is not asked again");
    assert_eq!(t.h.service.list(None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_address_that_names_no_request_on_a_host_that_was_added_is_refused() {
    let t = ForgeHarness::new().await;
    for address in [
        "https://github.com/o/r",
        "https://elsewhere.example/o/r/pull/1",
        "not an address",
    ] {
        let error =
            t.h.service
                .open_change_request(OpenTarget::Url(address.to_owned()), None)
                .await
                .unwrap_err();
        assert!(
            matches!(error, AppError::InvalidInput(_)),
            "{address}: {error}"
        );
    }
    assert!(t.h.service.list(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_host_that_is_not_added_is_refused_in_words_that_say_what_to_do() {
    let t = ForgeHarness::new().await;
    t.h.service.remove_forge_host("github.com").await.unwrap();
    let error =
        t.h.service
            .open_change_request(OpenTarget::Ref(super::forge_support::cr_ref()), None)
            .await
            .unwrap_err();
    let said = error.to_string();
    assert!(
        said.contains("github.com") && said.contains("Settings"),
        "{said}"
    );
}

#[tokio::test]
async fn a_host_that_refuses_the_token_leaves_no_review_and_its_words_reach_the_person() {
    let t = ForgeHarness::new().await;
    t.forge.fail_get(
        403,
        "That token can't read this project. It needs Pull requests: read.",
    );
    let error =
        t.h.service
            .open_change_request(OpenTarget::Url(ADDRESS.to_owned()), None)
            .await
            .unwrap_err();
    assert!(
        matches!(&error, AppError::HttpStatus { status: 403, message } if message.contains("Pull requests")),
        "{error}"
    );
    assert!(t.h.service.list(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_clone_that_has_both_commits_is_read_instead_of_the_host() {
    let t = ForgeHarness::new().await;
    let base =
        t.h.repo
            .add_commit(None, &[("src/a.rs", BASE_A), ("src/b.rs", "b1\n")]);
    let head = t.h.repo.add_commit(
        Some(&base),
        &[
            ("src/a.rs", HEAD_A),
            ("src/b.rs", "b1\n"),
            ("src/c.rs", "new\n"),
        ],
    );
    t.forge.set_commits(base, head);
    t.h.repo.add_remote("origin", "https://github.com/o/r.git");

    let review =
        t.h.service
            .open_change_request(OpenTarget::Url(ADDRESS.to_owned()), Some(&t.h.root))
            .await
            .unwrap();
    assert_eq!(review.root.as_deref(), Some(t.h.root.as_str()));
    assert_eq!(review.source, ReviewSourceDto::Local);
    assert_eq!(review.files_changed, 2);
    assert_eq!(t.forge.called("files"), 0);

    let (id, snapshot) = ids(&review);
    let diff =
        t.h.service
            .file_diff(
                &id,
                &snapshot,
                &path("src/a.rs"),
                DiffOptions::default(),
                false,
            )
            .await
            .unwrap();
    assert_eq!(diff.head.unwrap().text.as_deref(), Some(HEAD_A));
    assert_eq!(t.forge.reads(), 0, "the host was not asked for a file");
}

#[tokio::test]
async fn a_clone_that_lacks_the_commits_reads_the_rest_from_the_host() {
    let t = ForgeHarness::new().await;
    t.h.repo.add_remote("origin", "git@github.com:o/r.git");
    let review =
        t.h.service
            .open_change_request(OpenTarget::Url(ADDRESS.to_owned()), Some(&t.h.root))
            .await
            .unwrap();
    assert_eq!(
        review.root.as_deref(),
        Some(t.h.root.as_str()),
        "its folder is the clone"
    );
    assert_eq!(review.source, ReviewSourceDto::Forge);
    assert_eq!(t.forge.called("files"), 1);
    let (id, snapshot) = ids(&review);
    let diff =
        t.h.service
            .file_diff(
                &id,
                &snapshot,
                &path("src/a.rs"),
                DiffOptions::default(),
                false,
            )
            .await
            .unwrap();
    assert_eq!(diff.base.unwrap().text.as_deref(), Some(BASE_A));
    assert_eq!(t.forge.reads(), 2);
}

#[tokio::test]
async fn a_folder_that_is_not_a_clone_of_the_project_is_not_the_reviews_folder() {
    let t = ForgeHarness::new().await;
    t.h.repo
        .add_remote("origin", "https://github.com/other/thing.git");
    let review =
        t.h.service
            .open_change_request(OpenTarget::Url(ADDRESS.to_owned()), Some(&t.h.root))
            .await
            .unwrap();
    assert_eq!(review.root, None);
}

#[tokio::test]
async fn a_review_made_without_a_folder_gets_the_folder_of_a_clone_it_is_opened_from_later() {
    let t = ForgeHarness::new().await;
    let first = open(&t).await;
    assert_eq!(first.root, None);
    // Two chats about the review: one made without a folder, and one the
    // person had already pointed at another folder.
    for (chat, root) in [
        ("chat-bare", None),
        ("chat-pointed", Some("/work/elsewhere")),
    ] {
        sqlx::query(
            "INSERT INTO conversations (id, title, explorer_root, review_id) VALUES (?, 'chat', ?, ?)",
        )
        .bind(chat)
        .bind(root)
        .bind(&first.id)
        .execute(&t.h.pool)
        .await
        .unwrap();
    }
    t.h.repo.add_remote("origin", "https://github.com/o/r.git");
    let again =
        t.h.service
            .open_change_request(OpenTarget::Url(ADDRESS.to_owned()), Some(&t.h.root))
            .await
            .unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(again.root.as_deref(), Some(t.h.root.as_str()));
    // The folder's tools and code tangents follow the chat's own folder, so
    // the chat made without one gets the review's, in the same unit of work.
    let chats: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT id, explorer_root FROM conversations WHERE review_id = ? ORDER BY id",
    )
    .bind(&first.id)
    .fetch_all(&t.h.pool)
    .await
    .unwrap();
    assert_eq!(
        chats,
        [
            ("chat-bare".to_owned(), Some(t.h.root.clone())),
            (
                "chat-pointed".to_owned(),
                Some("/work/elsewhere".to_owned())
            ),
        ]
    );
}

#[tokio::test]
async fn a_file_of_the_round_is_diffed_from_what_the_host_sent_and_read_once() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, snapshot) = ids(&review);
    let diff =
        t.h.service
            .file_diff(
                &id,
                &snapshot,
                &path("src/a.rs"),
                DiffOptions::default(),
                false,
            )
            .await
            .unwrap();
    assert_eq!(diff.base.as_ref().unwrap().text.as_deref(), Some(BASE_A));
    assert_eq!(diff.head.as_ref().unwrap().text.as_deref(), Some(HEAD_A));
    assert_eq!(t.forge.reads(), 2);
    t.h.service
        .file_diff(
            &id,
            &snapshot,
            &path("src/a.rs"),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        t.forge.reads(),
        2,
        "the diff is kept: the commits can't change"
    );
    // An added file has no base to ask for.
    t.h.service
        .file_diff(
            &id,
            &snapshot,
            &path("src/c.rs"),
            DiffOptions::default(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(t.forge.reads(), 3);
}

// ---- a review with no folder -----------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_review_with_no_folder_reads_a_commit_from_the_host_by_its_full_id() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let base = RevSpec::parse(commit(1).as_str()).unwrap();
    let side =
        t.h.service
            .file_at(&id, path("src/a.rs"), base)
            .await
            .unwrap();
    assert_eq!(side.text.as_deref(), Some(BASE_A));
    // A branch, or a short id, is the repository's to resolve, and there is none.
    for spec in ["main", "abc1234"] {
        let refused =
            t.h.service
                .file_at(&id, path("src/a.rs"), RevSpec::parse(spec).unwrap())
                .await
                .unwrap_err();
        assert!(
            matches!(refused, AppError::InvalidInput(_)),
            "{spec}: {refused}"
        );
    }
}

#[tokio::test]
async fn a_review_with_no_folder_has_nothing_to_watch() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    t.h.service.watch(&id).await.unwrap();
    assert_eq!(t.h.service.watches.holders(&id), 1);
    assert_eq!(
        t.h.service.watches.looks(&id),
        None,
        "no watch was armed, not even on the folder the app was started in"
    );
    t.h.service.unwatch(&id);
    assert_eq!(t.h.service.watches.holders(&id), 0);
}

#[tokio::test]
async fn what_changed_in_a_file_between_two_rounds_is_read_from_the_host_without_a_folder() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let pushed = format!("zero\n{HEAD_A}");
    t.forge.move_head(
        commit(7),
        &[
            ("src/a.rs", pushed.as_str()),
            ("src/b.rs", "b1\n"),
            ("src/c.rs", "new\n"),
        ],
    );
    t.h.service
        .refresh_change_request(&id)
        .await
        .unwrap()
        .unwrap();

    let between =
        t.h.service
            .interdiff(&id, &path("src/a.rs"), 1, DiffOptions::default(), false)
            .await
            .unwrap();
    assert_eq!(between.base.unwrap().text.as_deref(), Some(HEAD_A));
    assert_eq!(between.head.unwrap().text.as_deref(), Some(pushed.as_str()));
}

#[tokio::test]
async fn a_version_is_found_by_its_blob_through_the_host_only_where_the_commit_and_path_say_it_was()
{
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let record = repository::review_record(&t.h.service.database, &id)
        .await
        .unwrap()
        .unwrap();
    let session = t.h.service.session_for(&record).await.unwrap();
    // The session waits on the host, which it does on the blocking pool.
    let (alone, there, elsewhere) = blocking(move || {
        let (text, _) = session
            .file_at(&commit(2), &path("src/a.rs"), &ReadLimits::DEFAULT)?
            .unwrap();
        Ok((
            session.blob_text(&text.id, None),
            session.blob_text(&text.id, Some((&commit(2), &path("src/a.rs")))),
            session.blob_text(&text.id, Some((&commit(1), &path("src/a.rs")))),
        ))
    })
    .await
    .unwrap();
    assert_eq!(alone, None, "a host is asked for a file by commit and path");
    assert_eq!(there.as_deref(), Some(HEAD_A));
    assert_eq!(elsewhere, None, "what it gave there is another blob");
}

// ---- imported threads ------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn threads_import_read_only_at_their_lines_with_who_wrote_them() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    t.forge.set_threads(vec![thread_at(
        "T1",
        3,
        vec![
            said("c1", "bob", "Should this clamp?", 10),
            said("c2", "alice", "Yes", 20),
        ],
    )]);
    let (id, _) = ids(&review);
    let outcome = t.h.service.sync_forge(&id).await.unwrap();
    assert!(outcome.changed);
    assert_eq!(
        (
            outcome.new_threads,
            outcome.updated_threads,
            outcome.removed_threads
        ),
        (1, 0, 0)
    );
    assert!(!outcome.head_moved);

    let found = discussions(&t, &review).await;
    assert_eq!(found.len(), 1);
    let thread = &found[0];
    assert_eq!(thread.origin, OriginDto::Forge);
    assert_eq!(
        thread.forge_url.as_deref(),
        Some("https://github.com/o/r/pull/128#tT1")
    );
    assert_eq!(thread.state, DiscussionStateDto::Open);
    assert_eq!(thread.anchor.path, "src/a.rs");
    assert_eq!(thread.anchor.side, SideDto::Head);
    assert_eq!((thread.anchor.start_line, thread.anchor.line_count), (3, 1));
    assert_eq!(thread.anchor_status, AnchorStatusDto::Current);
    assert_eq!(thread.quoted, ["THREE"]);
    assert_eq!(thread.comments.len(), 2);
    assert_eq!(thread.comments[0].author, AuthorDto::Forge);
    assert_eq!(
        thread.comments[0].forge_author.as_ref().unwrap().login,
        "bob"
    );
    assert_eq!(
        thread.comments[1].forge_author.as_ref().unwrap().login,
        "alice"
    );
    assert_eq!(
        thread.comments[0].forge_url.as_deref(),
        Some("https://github.com/o/r/pull/128#cc1")
    );
    assert_eq!(thread.comments[0].body, "Should this clamp?");
    assert!(
        !serde_json::to_string(&found)
            .unwrap()
            .contains("avatars.example"),
        "no address the page could load"
    );
    // A thread from the host is the host's: the person's own edits are refused.
    let comment = CommentId::parse(&thread.comments[0].id).unwrap();
    assert!(t
        .h
        .service
        .edit_comment(
            &comment,
            None,
            Some(CommentBody::parse("mine now").unwrap()),
            None
        )
        .await
        .is_err());
    assert!(t.h.service.delete_comment(&comment).await.is_err());
}

#[tokio::test]
async fn resolved_outdated_and_file_level_threads_all_import() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let mut resolved = thread_at("T1", 3, vec![said("c1", "bob", "Fixed?", 10)]);
    resolved.resolved = true;
    let mut outdated = thread_at("T2", 2, vec![said("c2", "carol", "Why TWO?", 11)]);
    outdated.outdated = true;
    outdated.commit = Some(commit(9));
    t.forge
        .keep_file_at(commit(9), "src/a.rs", "one\nTWO\nthree\nfour\nfive\n");
    let mut file_level = thread_at(
        "T3",
        1,
        vec![said("c3", "dave", "Name this file better", 12)],
    );
    file_level.position = DiffPosition::file(path("src/c.rs"), None);
    t.forge.set_threads(vec![resolved, outdated, file_level]);

    let (id, _) = ids(&review);
    assert_eq!(t.h.service.sync_forge(&id).await.unwrap().new_threads, 3);
    let found = discussions(&t, &review).await;
    assert_eq!(found.len(), 3);

    let by_comment = |body: &str| {
        found
            .iter()
            .find(|found| found.comments.iter().any(|comment| comment.body == body))
            .unwrap()
    };
    assert_eq!(by_comment("Fixed?").state, DiscussionStateDto::Resolved);

    let old = by_comment("Why TWO?");
    assert_eq!(
        old.anchor_status,
        AnchorStatusDto::Outdated,
        "the host's word wins"
    );
    assert_eq!(old.quoted, ["TWO"], "what was commented on, as it was");

    let whole = by_comment("Name this file better");
    assert_eq!(whole.anchor.path, "src/c.rs");
    assert_eq!((whole.anchor.start_line, whole.anchor.line_count), (1, 1));
    assert_eq!(whole.anchor_status, AnchorStatusDto::Current);
}

#[tokio::test]
async fn a_thread_made_on_an_earlier_head_follows_its_lines_to_the_round() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    // On the earlier head the file had a line more at the top, so "four" was
    // line 5; in the round it is line 4.
    t.forge
        .keep_file_at(commit(5), "src/a.rs", &format!("zero\n{BASE_A}"));
    let mut earlier = thread_at("T1", 5, vec![said("c1", "bob", "Four?", 10)]);
    earlier.commit = Some(commit(5));
    t.forge.set_threads(vec![earlier]);
    let (id, _) = ids(&review);
    t.h.service.sync_forge(&id).await.unwrap();

    let found = discussions(&t, &review).await;
    assert_eq!(
        (found[0].anchor.start_line, found[0].anchor.line_count),
        (4, 1)
    );
    assert_eq!(found[0].anchor_status, AnchorStatusDto::Moved);
    assert_eq!(found[0].quoted, ["four"]);
}

#[tokio::test]
async fn a_second_sync_that_finds_nothing_new_changes_nothing() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    t.forge
        .set_threads(vec![thread_at("T1", 3, vec![said("c1", "bob", "Hi", 10)])]);
    let (id, _) = ids(&review);
    t.h.service.sync_forge(&id).await.unwrap();
    let before = discussions(&t, &review).await;

    let outcome = t.h.service.sync_forge(&id).await.unwrap();
    assert!(!outcome.changed);
    assert_eq!(
        (
            outcome.new_threads,
            outcome.updated_threads,
            outcome.removed_threads
        ),
        (0, 0, 0)
    );
    assert_eq!(discussions(&t, &review).await, before);
}

#[tokio::test]
async fn an_author_the_host_renamed_is_kept_so_the_next_sync_finds_nothing_new() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    t.forge
        .set_threads(vec![thread_at("T1", 3, vec![said("c1", "bob", "Hi", 10)])]);
    t.h.service.sync_forge(&id).await.unwrap();

    let mut renamed = said("c1", "bob", "Hi", 10);
    renamed.author.name = Some("Robert B.".to_owned());
    t.forge
        .set_threads(vec![thread_at("T1", 3, vec![renamed.clone()])]);
    assert_eq!(
        t.h.service.sync_forge(&id).await.unwrap().updated_threads,
        1
    );

    // The host says the same again: what was written is what it says.
    t.forge.set_threads(vec![thread_at("T1", 3, vec![renamed])]);
    let again = t.h.service.sync_forge(&id).await.unwrap();
    assert!(!again.changed);
    assert_eq!(again.updated_threads, 0);
    let author = discussions(&t, &review).await[0].comments[0]
        .forge_author
        .clone()
        .unwrap();
    assert_eq!(author.name.as_deref(), Some("Robert B."));
}

#[tokio::test]
async fn a_reply_a_resolution_and_a_deleted_comment_on_the_host_reach_the_next_sync() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    t.forge.set_threads(vec![thread_at(
        "T1",
        3,
        vec![said("c1", "bob", "Hi", 10), said("c2", "bob", "Oops", 11)],
    )]);
    let (id, _) = ids(&review);
    t.h.service.sync_forge(&id).await.unwrap();

    let mut now = thread_at(
        "T1",
        3,
        vec![
            said("c1", "bob", "Hi", 10),
            said("c3", "alice", "Hello", 30),
        ],
    );
    now.resolved = true;
    t.forge.set_threads(vec![now]);
    let outcome = t.h.service.sync_forge(&id).await.unwrap();
    assert_eq!(outcome.updated_threads, 1);
    let found = discussions(&t, &review).await;
    assert_eq!(found[0].state, DiscussionStateDto::Resolved);
    let bodies: Vec<&str> = found[0].comments.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(bodies, ["Hi", "Hello"], "c2 is gone from the host");
}

#[tokio::test]
async fn a_thread_the_host_dropped_is_deleted_unless_it_holds_a_reply_that_never_reached_it() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    t.forge.set_threads(vec![
        thread_at("T1", 3, vec![said("c1", "bob", "One", 10)]),
        thread_at("T2", 4, vec![said("c2", "bob", "Two", 11)]),
    ]);
    let (id, _) = ids(&review);
    t.h.service.sync_forge(&id).await.unwrap();
    let found = discussions(&t, &review).await;
    let two = found
        .iter()
        .find(|found| found.comments[0].body == "Two")
        .unwrap();
    t.h.service
        .add_comment(
            &lattice_core::domain::git_review::DiscussionId::parse(&two.id).unwrap(),
            CommentKind::Comment,
            CommentBody::parse("My reply").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();

    t.forge.set_threads(Vec::new());
    let outcome = t.h.service.sync_forge(&id).await.unwrap();
    assert_eq!(outcome.removed_threads, 2);
    let left = discussions(&t, &review).await;
    assert_eq!(left.len(), 1, "the one that held a reply stays");
    assert_eq!(left[0].origin, OriginDto::Local);
    assert_eq!(left[0].comments.len(), 1);
    assert_eq!(left[0].comments[0].body, "My reply");
}

#[tokio::test]
async fn a_sync_says_the_head_moved_and_makes_no_round_and_the_staleness_follows() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let (record, latest) = repository::review_with_latest(&t.h.database, &id)
        .await
        .unwrap()
        .unwrap();
    let lattice_core::domain::git_review::ComparisonSpec::ChangeRequest(cr) =
        record.comparison.clone()
    else {
        panic!("a change request review");
    };
    let fresh =
        t.h.service
            .change_request_staleness(&record, &latest, &cr)
            .await
            .unwrap();
    assert!(!fresh.stale);

    t.forge.move_head(commit(7), &[("src/a.rs", HEAD_A)]);
    let outcome = t.h.service.sync_forge(&id).await.unwrap();
    assert!(outcome.head_moved && outcome.changed);
    let after = t.h.service.get(&id).await.unwrap();
    assert_eq!(after.latest_sequence, 1, "a sync never makes a round");
    let stale =
        t.h.service
            .change_request_staleness(&record, &latest, &cr)
            .await
            .unwrap();
    assert!(stale.stale && stale.head_moved);
}

// ---- refreshing ------------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_refresh_with_nothing_new_makes_no_round() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let outcome =
        t.h.service
            .refresh_change_request(&id)
            .await
            .unwrap()
            .expect("it is a review of a change request");
    assert_eq!(outcome.review.latest_sequence, 1);
    assert_eq!(
        (outcome.moved, outcome.outdated, outcome.file_gone),
        (0, 0, 0)
    );
    assert_eq!(t.forge.called("files"), 1);
}

#[tokio::test]
async fn a_review_that_is_not_of_a_change_request_is_left_to_the_ordinary_refresh() {
    let t = ForgeHarness::new().await;
    let commit_a = t.h.repo.add_commit(None, &[("a.txt", "x\n")]);
    t.h.repo.set_branch("main", &commit_a);
    t.h.repo.set_worktree(&[("a.txt", "y\n")]);
    let review =
        t.h.service
            .create(
                &t.h.root,
                lattice_core::domain::git_review::ComparisonSpec::Uncommitted { untracked: true },
                None,
            )
            .await
            .unwrap();
    let (id, _) = ids(&review);
    assert!(t
        .h
        .service
        .refresh_change_request(&id)
        .await
        .unwrap()
        .is_none());
    assert!(matches!(
        t.h.service.change_request(&id).await,
        Err(AppError::InvalidState(_))
    ));
}

#[tokio::test]
async fn a_refresh_after_new_commits_makes_the_next_round_and_moves_the_discussions() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, snapshot) = ids(&review);
    // The person comments on "four" (line 4 of the head).
    let anchor = AnchorDto {
        snapshot_id: snapshot.as_str().to_owned(),
        side: SideDto::Head,
        path: "src/a.rs".to_owned(),
        start_line: 4,
        line_count: 1,
    };
    t.h.service
        .add_discussion(
            &id,
            anchor,
            CommentKind::Comment,
            CommentBody::parse("Is four right?").unwrap(),
            None,
            Writer::User,
        )
        .await
        .unwrap();

    // The author pushes a line above it.
    let pushed = format!("zero\n{HEAD_A}");
    t.forge.move_head(
        commit(7),
        &[
            ("src/a.rs", pushed.as_str()),
            ("src/b.rs", "b1\n"),
            ("src/c.rs", "new\n"),
        ],
    );
    let outcome =
        t.h.service
            .refresh_change_request(&id)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(outcome.review.latest_sequence, 2);
    assert_eq!(outcome.moved, 1);
    assert_eq!(
        outcome.review.snapshot.head_commit,
        Some(commit(7).as_str().to_owned())
    );
    assert_eq!(t.forge.called("files"), 2);

    let found = t.h.service.discussions(&id, None).await.unwrap();
    assert_eq!(
        found[0].anchor.start_line, 5,
        "the comment followed its line"
    );
    assert_eq!(found[0].anchor_status, AnchorStatusDto::Moved);
    assert_eq!(found[0].quoted, ["four"]);
    assert_eq!(found[0].anchor.snapshot_id, outcome.review.snapshot.id);
}

// ---- the overview ----------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_overview_is_what_the_last_sync_kept_with_pictures_the_backend_fetched() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let dto = t.h.service.change_request(&id).await.unwrap();
    assert_eq!(dto.reference, "#128");
    assert_eq!(dto.title, "Add column strip");
    assert_eq!(dto.head_sha, commit(2).as_str());
    assert_eq!(dto.base_sha, commit(1).as_str());
    assert_eq!(dto.start_sha, commit(3).as_str());
    assert_eq!(dto.source_branch, "feat/review");
    assert_eq!(dto.reviewers.len(), 1);
    assert!(dto.capabilities.request_changes && !dto.capabilities.read_only);
    assert!(dto
        .author
        .avatar
        .as_deref()
        .is_some_and(|a| a.starts_with("data:image/png")));
    assert!(dto.reviewers[0].user.avatar.is_some());
    let wire = serde_json::to_string(&dto).unwrap();
    assert!(!wire.contains("avatars.example"));
    assert_eq!(
        t.forge.called("get"),
        1,
        "reading the overview asks the host nothing"
    );
}

#[tokio::test]
async fn the_overview_of_a_host_that_can_no_longer_be_reached_is_read_only() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    t.h.service.remove_forge_host("github.com").await.unwrap();
    let dto = t.h.service.change_request(&id).await.unwrap();
    assert!(dto.capabilities.read_only);
    assert!(!dto.capabilities.approve);
    assert_eq!(dto.author.avatar, None);
}

#[tokio::test]
async fn the_conversation_is_asked_of_the_host_oldest_first_with_who_said_what() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    t.forge.set_timeline(vec![
        TimelineItem::Comment {
            id: "1".to_owned(),
            author: super::forge_support::person("alice"),
            body_md: "Ready for review".to_owned(),
            at: 1,
            url: None,
        },
        TimelineItem::Review {
            author: super::forge_support::person("bob"),
            verdict: ReviewerVerdict::Approved,
            body_md: String::new(),
            at: 2,
        },
        TimelineItem::State {
            state: ChangeRequestState::Merged,
            by: None,
            at: 3,
        },
    ]);
    let timeline = t.h.service.timeline(&id).await.unwrap();
    assert!(!timeline.truncated);
    assert_eq!(timeline.items.len(), 3);
    let TimelineItemDto::Comment {
        author, body_md, ..
    } = &timeline.items[0]
    else {
        panic!("the first entry is the comment");
    };
    assert_eq!(
        (author.login.as_str(), body_md.as_str()),
        ("alice", "Ready for review")
    );
    assert!(author.avatar.is_some());
}

#[tokio::test]
async fn a_picture_in_a_description_is_fetched_by_the_backend_and_only_where_the_host_allows() {
    let t = ForgeHarness::new().await;
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let data =
        t.h.service
            .load_remote_image(&id, "https://img.example/shot.png")
            .await
            .unwrap();
    assert!(data.starts_with("data:image/png;base64,"));
    assert!(matches!(
        t.h.service
            .load_remote_image(&id, "https://tracker.example/pixel.gif")
            .await,
        Err(AppError::InvalidInput(_))
    ));
}

#[tokio::test]
async fn a_read_only_host_loses_every_write_capability_but_keeps_reading() {
    let t = ForgeHarness::new().await;
    t.forge
        .set_capabilities(ForgeCapabilities::default().on_host(true));
    let review = open(&t).await;
    let (id, _) = ids(&review);
    let dto = t.h.service.change_request(&id).await.unwrap();
    assert!(dto.capabilities.read_only);
    assert!(!dto.capabilities.approve && !dto.capabilities.resolve_threads);
    assert_eq!(review.files_changed, 2);
}
