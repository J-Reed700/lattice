use lattice_core::application::ports::forge::{ForgeUser, TimelineItem};
use lattice_core::application::ports::git_repository::{CommitSummary, Signature};
use lattice_core::domain::git_review::forge::ReviewerVerdict;
use lattice_core::domain::git_review::{
    ChangeRequestRef, CommitId, ForgeHost, ForgeKind, ProjectPath,
};

use super::*;

fn user(login: &str) -> ForgeUser {
    ForgeUser {
        login: login.into(),
        name: None,
        avatar_url: None,
        web_url: None,
    }
}

fn commit(digit: char, at: i64) -> CommitSummary {
    CommitSummary {
        id: CommitId::parse(&digit.to_string().repeat(40)).unwrap(),
        parents: vec![],
        subject: "s".into(),
        author: Signature {
            name: "n".into(),
            email: "e".into(),
            at,
        },
    }
}

const MINUTE: i64 = 60_000;

#[test]
fn commits_close_in_time_are_one_push_dated_by_the_newest() {
    let commits = [
        commit('a', 0),
        commit('b', 10 * MINUTE),
        commit('c', 20 * MINUTE),
        commit('d', 3 * 60 * MINUTE),
        commit('e', 3 * 60 * MINUTE + MINUTE),
    ];
    let items = pushes(&commits);
    assert_eq!(items.len(), 2);
    assert!(matches!(
        &items[0],
        TimelineItem::Commits { count: 3, head, at } if head.as_str() == "c".repeat(40) && *at == 20 * MINUTE
    ));
    assert!(matches!(
        &items[1],
        TimelineItem::Commits { count: 2, head, .. } if head.as_str() == "e".repeat(40)
    ));
}

#[test]
fn pushes_do_not_depend_on_the_order_commits_arrive_in() {
    let newest_first = [
        commit('c', 20 * MINUTE),
        commit('b', 10 * MINUTE),
        commit('a', 0),
    ];
    let oldest_first = [
        commit('a', 0),
        commit('b', 10 * MINUTE),
        commit('c', 20 * MINUTE),
    ];
    assert_eq!(pushes(&newest_first), pushes(&oldest_first));
    assert!(pushes(&[]).is_empty());
}

#[test]
fn a_comment_never_takes_back_a_verdict_and_a_new_request_resets_it() {
    let statuses = reviewer_statuses(
        [
            (user("ana"), ReviewerVerdict::Approved),
            (user("bo"), ReviewerVerdict::ChangesRequested),
            (user("ana"), ReviewerVerdict::Commented),
            (user("bo"), ReviewerVerdict::Approved),
            (user("cy"), ReviewerVerdict::Commented),
        ],
        [user("bo"), user("di")],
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
            ("cy", ReviewerVerdict::Commented),
            ("di", ReviewerVerdict::Requested),
        ]
    );
}

#[test]
fn a_digest_changes_when_the_value_does() {
    assert_eq!(digest_of(&("a", 1)), digest_of(&("a", 1)));
    assert_ne!(digest_of(&("a", 1)), digest_of(&("a", 2)));
    assert_eq!(digest_of(&"x").len(), 64);
}

#[test]
fn small_mappings() {
    assert_eq!(subject_of("Fix the bug\n\nLonger story"), "Fix the bug");
    assert_eq!(subject_of(""), "");
    assert_eq!(millis(Some("2024-01-01T00:00:00Z")), 1_704_067_200_000);
    assert_eq!(millis(Some("nonsense")), 0);
    assert_eq!(millis(None), 0);
    assert_eq!(ghost().login, "ghost");
    assert!(commit_id(ForgeKind::GitHub, "abc").is_err());
    assert!(commit_id(ForgeKind::GitHub, &"a".repeat(40)).is_ok());
    assert!(repo_path(ForgeKind::GitLab, "../x").is_err());
}

#[test]
fn a_change_request_must_be_on_the_adapters_host() {
    let host = ForgeHost::parse("github.com").unwrap();
    let here = ChangeRequestRef::new(host.clone(), ProjectPath::parse("o/r").unwrap(), 1).unwrap();
    assert!(same_host(&host, &here).is_ok());
    let elsewhere = ChangeRequestRef::new(
        ForgeHost::parse("ghe.example.com").unwrap(),
        ProjectPath::parse("o/r").unwrap(),
        1,
    )
    .unwrap();
    let error = same_host(&host, &elsewhere).unwrap_err();
    assert!(error.to_string().contains("ghe.example.com"));
}

// --- Addresses a host sends -------------------------------------------------------

#[test]
fn only_an_http_or_https_address_with_a_host_is_one_a_link_may_open() {
    for good in [
        "https://github.com/o/r/pull/1#issuecomment-2",
        "http://localhost:3000/x",
        "  https://a.example/b  ",
    ] {
        assert_eq!(web_address(good).as_deref(), Some(good.trim()), "{good}");
    }
    for bad in [
        "javascript:alert(1)",
        "JAVASCRIPT:alert(1)",
        "file:///etc/passwd",
        "data:text/html;base64,AA==",
        "asset://localhost/x",
        "//evil.example/x",
        "mailto:a@b.example",
        "https://",
        "not an address",
        "",
    ] {
        assert_eq!(web_address(bad), None, "{bad}");
    }
}

#[derive(serde::Deserialize)]
struct Linked {
    #[serde(default, deserialize_with = "web_address_field")]
    url: Option<String>,
}

#[test]
fn a_field_holding_an_address_reads_as_none_unless_it_is_a_web_address() {
    let read = |json: &str| serde_json::from_str::<Linked>(json).unwrap().url;
    assert_eq!(
        read(r#"{"url":"https://a.example/x"}"#).as_deref(),
        Some("https://a.example/x")
    );
    assert_eq!(read(r#"{"url":"javascript:alert(1)"}"#), None);
    assert_eq!(read(r#"{"url":null}"#), None);
    assert_eq!(read("{}"), None);
}
