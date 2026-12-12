use lattice_core::domain::git_review::{ForgeHost, ForgeKind};

use super::*;

fn hosts() -> Vec<HostRule> {
    vec![
        HostRule {
            host: ForgeHost::parse("github.com").unwrap(),
            kind: ForgeKind::GitHub,
            aliases: vec!["github-work".into(), "gh".into()],
        },
        HostRule {
            host: ForgeHost::parse("gitlab.com").unwrap(),
            kind: ForgeKind::GitLab,
            aliases: vec![],
        },
        HostRule {
            host: ForgeHost::parse("gitlab.example.com:8443").unwrap(),
            kind: ForgeKind::GitLab,
            aliases: vec!["corp-gitlab".into()],
        },
    ]
}

/// `(host, project, number)` of what `url` names, if anything.
fn found(url: &str) -> Option<(String, String, Option<u64>)> {
    locate(url, &hosts()).map(|location| {
        (
            location.host.to_string(),
            location.project.to_string(),
            location.number,
        )
    })
}

fn project(host: &str, path: &str) -> Option<(String, String, Option<u64>)> {
    Some((host.into(), path.into(), None))
}

#[test]
fn https_remotes_with_and_without_a_git_suffix() {
    assert_eq!(
        found("https://github.com/owner/repo.git"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("https://github.com/owner/repo"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("https://github.com/owner/repo/"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("  https://github.com/owner/repo.git\n"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("HTTPS://GitHub.COM/Owner/Repo.git"),
        project("github.com", "Owner/Repo")
    );
}

#[test]
fn credentials_in_a_remote_are_ignored() {
    assert_eq!(
        found("https://user:ghp_secret@github.com/owner/repo.git"),
        project("github.com", "owner/repo")
    );
}

#[test]
fn ssh_remotes_in_both_spellings() {
    assert_eq!(
        found("ssh://git@github.com/owner/repo.git"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("ssh://git@github.com:22/owner/repo.git"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("git@github.com:owner/repo.git"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("github.com:owner/repo"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("git://github.com/owner/repo.git"),
        project("github.com", "owner/repo")
    );
}

#[test]
fn an_ssh_config_alias_stands_for_its_host() {
    assert_eq!(
        found("git@github-work:owner/repo.git"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("ssh://git@gh/owner/repo.git"),
        project("github.com", "owner/repo")
    );
    assert_eq!(found("git@github-other:owner/repo.git"), None);
}

#[test]
fn gitlab_groups_nest() {
    assert_eq!(
        found("https://gitlab.com/group/sub/deeper/project.git"),
        project("gitlab.com", "group/sub/deeper/project")
    );
    assert_eq!(
        found("git@gitlab.com:group/sub/project.git"),
        project("gitlab.com", "group/sub/project")
    );
    assert_eq!(found("https://gitlab.com/project-only"), None);
}

#[test]
fn a_github_pull_request_address() {
    let pull = |url: &str| found(url).and_then(|(_, _, number)| number);
    assert_eq!(pull("https://github.com/owner/repo/pull/12"), Some(12));
    assert_eq!(
        pull("https://github.com/owner/repo/pull/12/files"),
        Some(12)
    );
    assert_eq!(
        pull("https://github.com/owner/repo/pull/12#discussion_r99"),
        Some(12)
    );
    assert_eq!(
        pull("https://github.com/owner/repo/pull/12?diff=split"),
        Some(12)
    );
    assert_eq!(
        pull("https://github.com/owner/repo/pull/12/commits/abc"),
        Some(12)
    );
    assert_eq!(
        found("https://github.com/owner/repo/pull/12"),
        Some(("github.com".into(), "owner/repo".into(), Some(12)))
    );
}

#[test]
fn a_gitlab_merge_request_address() {
    assert_eq!(
        found("https://gitlab.com/group/sub/project/-/merge_requests/7"),
        Some(("gitlab.com".into(), "group/sub/project".into(), Some(7)))
    );
    assert_eq!(
        found("https://gitlab.com/group/project/-/merge_requests/7/diffs#note_1"),
        Some(("gitlab.com".into(), "group/project".into(), Some(7)))
    );
    // Before GitLab 11 the address had no `/-/`.
    assert_eq!(
        found("https://gitlab.com/group/project/merge_requests/7"),
        Some(("gitlab.com".into(), "group/project".into(), Some(7)))
    );
}

#[test]
fn other_pages_of_a_project_name_only_the_project() {
    assert_eq!(
        found("https://github.com/owner/repo/tree/main/src"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("https://github.com/owner/repo/issues/3"),
        project("github.com", "owner/repo")
    );
    assert_eq!(
        found("https://gitlab.com/group/project/-/issues/3"),
        project("gitlab.com", "group/project")
    );
    assert_eq!(
        found("https://gitlab.com/group/project/-/merge_requests/new"),
        project("gitlab.com", "group/project")
    );
    assert_eq!(
        found("https://github.com/owner/repo/pull/abc"),
        project("github.com", "owner/repo")
    );
}

#[test]
fn a_number_of_zero_names_no_change_request() {
    assert_eq!(
        found("https://github.com/owner/repo/pull/0"),
        project("github.com", "owner/repo")
    );
}

#[test]
fn a_web_url_must_agree_on_the_port_and_an_ssh_one_need_not() {
    assert_eq!(
        found("https://gitlab.example.com:8443/team/app.git"),
        project("gitlab.example.com:8443", "team/app")
    );
    assert_eq!(found("https://gitlab.example.com/team/app.git"), None);
    assert_eq!(found("https://gitlab.example.com:9000/team/app.git"), None);
    // The same machine over SSH has no web port to name.
    assert_eq!(
        found("git@gitlab.example.com:team/app.git"),
        project("gitlab.example.com:8443", "team/app")
    );
    assert_eq!(
        found("ssh://git@gitlab.example.com:2222/team/app.git"),
        project("gitlab.example.com:8443", "team/app")
    );
    assert_eq!(
        found("git@corp-gitlab:team/app.git"),
        project("gitlab.example.com:8443", "team/app")
    );
    // A default port is no port.
    assert_eq!(
        found("https://github.com:443/owner/repo.git"),
        project("github.com", "owner/repo")
    );
}

#[test]
fn what_is_not_a_remote_names_nothing() {
    for not in [
        "",
        "   ",
        "not a url",
        "/home/me/code/repo",
        "../repo",
        "./repo",
        "C:\\Users\\me\\repo",
        "C:/Users/me/repo",
        "file:///home/me/repo",
        "ftp://github.com/owner/repo",
        "https://example.org/owner/repo.git",
        "https://github.com/",
        "https://github.com/owner",
        "https://github.com/owner/my%20repo",
        "https://github.com/../etc",
        "git@github.com:",
        "https://github.com/owner/repo\nhttps://github.com/x/y",
    ] {
        assert_eq!(found(not), None, "{not:?}");
    }
}

#[test]
fn a_location_names_its_change_request_only_with_a_number() {
    let with = locate("https://github.com/owner/repo/pull/12", &hosts()).unwrap();
    let cr = with.change_request().unwrap();
    assert_eq!((cr.project.as_str(), cr.number), ("owner/repo", 12));
    let without = locate("https://github.com/owner/repo", &hosts()).unwrap();
    assert_eq!(without.change_request(), None);
}
