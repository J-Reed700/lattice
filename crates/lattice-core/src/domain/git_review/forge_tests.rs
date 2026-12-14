use super::*;

#[test]
fn hosts_are_lowercase_names_with_an_optional_port() {
    assert_eq!(
        ForgeHost::parse("GitHub.com").unwrap().as_str(),
        "github.com"
    );
    assert!(ForgeHost::parse("gitlab.example.com:8443").is_ok());
    for bad in [
        "",
        "-a.com",
        "a..com",
        "a.com:",
        "a.com:123456",
        "a b.com",
        "https://a.com",
    ] {
        assert!(ForgeHost::parse(bad).is_err(), "{bad:?} must be refused");
    }
}

#[test]
fn a_host_port_is_a_port_that_exists() {
    for ok in ["a.com:1", "a.com:80", "a.com:8443", "a.com:65535"] {
        assert!(ForgeHost::parse(ok).is_ok(), "{ok:?} is a host");
    }
    for bad in [
        "a.com:0",
        "a.com:00",
        "a.com:65536",
        "a.com:99999",
        "a.com:100000",
        "a.com:+80",
        "a.com:-1",
        "a.com: 80",
        "a.com:8 0",
        "a.com:0x50",
    ] {
        assert!(ForgeHost::parse(bad).is_err(), "{bad:?} must be refused");
    }
}

#[test]
fn a_host_has_one_spelling_whatever_its_port_is_written_like() {
    let plain = ForgeHost::parse("GitLab.Example.com:8443").unwrap();
    assert_eq!(plain.as_str(), "gitlab.example.com:8443");
    let padded = ForgeHost::parse("gitlab.example.com:08443").unwrap();
    assert_eq!(padded, plain);
    assert_eq!(padded.as_str(), "gitlab.example.com:8443");
}

#[test]
fn project_paths_differing_only_in_case_are_one_project() {
    use std::collections::{BTreeSet, HashSet};

    let typed = ProjectPath::parse("Owner/Repo").unwrap();
    let lower = ProjectPath::parse("owner/repo").unwrap();
    assert_eq!(typed, lower);
    assert_eq!(typed.cmp(&lower), std::cmp::Ordering::Equal);
    // The case a person typed is what is shown, and the key is one spelling.
    assert_eq!(typed.as_str(), "Owner/Repo");
    assert_eq!(typed.to_string(), "Owner/Repo");
    assert_eq!(typed.key(), "owner/repo");
    assert_eq!(lower.key(), typed.key());

    let set: HashSet<ProjectPath> = [typed.clone(), lower.clone()].into_iter().collect();
    assert_eq!(set.len(), 1, "one key in a hash map");
    let ordered: BTreeSet<ProjectPath> = [typed.clone(), lower].into_iter().collect();
    assert_eq!(ordered.len(), 1, "one key in a tree");

    // Different projects stay different, and order follows the lowercase text.
    let other = ProjectPath::parse("owner/other").unwrap();
    assert_ne!(typed, other);
    assert!(typed > other);
    let nested = ProjectPath::parse("Group/Sub/Project").unwrap();
    assert_eq!(nested, ProjectPath::parse("group/SUB/project").unwrap());
    assert_ne!(nested, ProjectPath::parse("group/sub/project2").unwrap());
}

#[test]
fn a_change_request_is_the_same_whatever_case_its_project_was_written_in() {
    use std::collections::HashSet;

    let host = ForgeHost::parse("github.com").unwrap();
    let typed =
        ChangeRequestRef::new(host.clone(), ProjectPath::parse("Owner/Repo").unwrap(), 12).unwrap();
    let lower =
        ChangeRequestRef::new(host.clone(), ProjectPath::parse("owner/repo").unwrap(), 12).unwrap();
    let other_number =
        ChangeRequestRef::new(host, ProjectPath::parse("owner/repo").unwrap(), 13).unwrap();
    assert_eq!(typed, lower);
    assert_ne!(typed, other_number);
    let reviews: HashSet<ChangeRequestRef> = [typed, lower, other_number].into_iter().collect();
    assert_eq!(reviews.len(), 2, "one review of Owner/Repo#12, not two");
}

#[test]
fn project_paths_allow_nested_groups() {
    assert_eq!(
        ProjectPath::parse("/owner/repo.git").unwrap().as_str(),
        "owner/repo"
    );
    assert!(ProjectPath::parse("group/sub/project").is_ok());
    assert!(ProjectPath::parse("repo").is_err());
    assert!(ProjectPath::parse("a/../b").is_err());
    assert!(ProjectPath::parse("a//b").is_err());
}

#[test]
fn numbers_start_at_one() {
    let host = ForgeHost::parse("github.com").unwrap();
    let project = ProjectPath::parse("o/r").unwrap();
    assert!(ChangeRequestRef::new(host.clone(), project.clone(), 0).is_err());
    assert!(ChangeRequestRef::new(host, project, 12).is_ok());
}

#[test]
fn states_verdicts_and_kinds_round_trip_through_their_spellings() {
    for state in [
        ChangeRequestState::Open,
        ChangeRequestState::Draft,
        ChangeRequestState::Merged,
        ChangeRequestState::Closed,
    ] {
        assert_eq!(ChangeRequestState::parse(state.as_str()), Ok(state));
    }
    for verdict in [
        ReviewerVerdict::Approved,
        ReviewerVerdict::ChangesRequested,
        ReviewerVerdict::Commented,
        ReviewerVerdict::Requested,
    ] {
        assert_eq!(ReviewerVerdict::parse(verdict.as_str()), Ok(verdict));
    }
    for verdict in [
        ReviewVerdict::Comment,
        ReviewVerdict::Approve,
        ReviewVerdict::RequestChanges,
    ] {
        assert_eq!(ReviewVerdict::parse(verdict.as_str()), Ok(verdict));
    }
    for kind in [ForgeKind::GitHub, ForgeKind::GitLab] {
        assert_eq!(ForgeKind::parse(kind.as_str()), Ok(kind));
    }
    assert!(ChangeRequestState::parse("opened").is_err());
    assert!(ReviewerVerdict::parse("approve").is_err());
    assert!(ReviewVerdict::parse("approved").is_err());
    assert!(ForgeKind::parse("bitbucket").is_err());
}

#[test]
fn only_open_and_draft_requests_are_live() {
    assert!(ChangeRequestState::Open.is_live());
    assert!(ChangeRequestState::Draft.is_live());
    assert!(!ChangeRequestState::Merged.is_live());
    assert!(!ChangeRequestState::Closed.is_live());
}

#[test]
fn a_comment_never_takes_back_an_approval_or_a_request_for_changes() {
    use ReviewerVerdict::*;
    assert_eq!(ReviewerVerdict::after(None, Commented), Commented);
    assert_eq!(ReviewerVerdict::after(Some(Approved), Commented), Approved);
    assert_eq!(
        ReviewerVerdict::after(Some(ChangesRequested), Commented),
        ChangesRequested
    );
    assert_eq!(
        ReviewerVerdict::after(Some(Commented), Commented),
        Commented
    );
    // A decisive review replaces any earlier one, and a new request for a
    // review resets the reviewer to waiting.
    assert_eq!(
        ReviewerVerdict::after(Some(ChangesRequested), Approved),
        Approved
    );
    assert_eq!(
        ReviewerVerdict::after(Some(Approved), ChangesRequested),
        ChangesRequested
    );
    assert_eq!(ReviewerVerdict::after(Some(Approved), Requested), Requested);
    assert_eq!(ReviewerVerdict::after(Some(Commented), Approved), Approved);
}

#[test]
fn capabilities_default_to_nothing() {
    let none = ForgeCapabilities::default();
    assert!(none.can_publish());
    assert!(none.allows(ReviewVerdict::Comment));
    assert!(!none.allows(ReviewVerdict::Approve));
    assert!(!none.allows(ReviewVerdict::RequestChanges));
}

#[test]
fn a_verdict_needs_the_capability_for_it() {
    let github = ForgeCapabilities {
        approve: true,
        request_changes: true,
        resolve_threads: true,
        multi_line: true,
        file_comments: true,
        suggestions: true,
        pending_reviews: true,
        read_only: false,
    };
    assert!(github.allows(ReviewVerdict::Approve));
    assert!(github.allows(ReviewVerdict::RequestChanges));
    let gitlab = ForgeCapabilities {
        request_changes: false,
        ..github
    };
    assert!(gitlab.allows(ReviewVerdict::Approve));
    assert!(!gitlab.allows(ReviewVerdict::RequestChanges));
    assert!(gitlab.allows(ReviewVerdict::Comment));
}

#[test]
fn a_read_only_host_keeps_nothing_it_could_write_with() {
    let full = ForgeCapabilities {
        approve: true,
        request_changes: true,
        resolve_threads: true,
        multi_line: true,
        file_comments: true,
        suggestions: true,
        pending_reviews: true,
        read_only: false,
    };
    let read_only = full.on_host(true);
    assert_eq!(
        read_only,
        ForgeCapabilities {
            read_only: true,
            ..ForgeCapabilities::default()
        }
    );
    assert!(!read_only.can_publish());
    for verdict in [
        ReviewVerdict::Comment,
        ReviewVerdict::Approve,
        ReviewVerdict::RequestChanges,
    ] {
        assert!(!read_only.allows(verdict), "{verdict:?}");
    }
    // Writable hosts are left exactly as the adapter described them.
    assert_eq!(full.on_host(false), full);
    assert!(!read_only.on_host(false).read_only);
}

#[test]
fn checks_add_up_to_the_worst_state_among_them() {
    assert_eq!(ChecksState::of(0, 0, 0), None);
    assert_eq!(ChecksState::of(5, 0, 0), Some(ChecksState::Passed));
    assert_eq!(ChecksState::of(5, 0, 2), Some(ChecksState::Pending));
    assert_eq!(ChecksState::of(5, 1, 2), Some(ChecksState::Failed));
    assert_eq!(ChecksState::of(0, 1, 0), Some(ChecksState::Failed));
    for state in [
        ChecksState::Passed,
        ChecksState::Failed,
        ChecksState::Pending,
    ] {
        assert_eq!(ChecksState::parse(state.as_str()), Ok(state));
    }
    assert!(ChecksState::parse("success").is_err());
}

#[test]
fn forges_are_named_as_their_own_people_write_them() {
    assert_eq!(ForgeKind::GitHub.display_name(), "GitHub");
    assert_eq!(ForgeKind::GitLab.display_name(), "GitLab");
}

#[test]
fn references_use_each_forges_prefix() {
    assert_eq!(forge_reference(ForgeKind::GitHub, 12), "#12");
    assert_eq!(forge_reference(ForgeKind::GitLab, 12), "!12");
}

#[test]
fn a_person_on_the_host_has_a_login_and_only_web_addresses() {
    let person = ForgeAuthor::new(
        "  alice ",
        Some(" Alice A. "),
        Some("https://avatars.example/u/1?v=4"),
        Some("http://git.example/alice"),
    )
    .unwrap();
    assert_eq!(person.login, "alice");
    assert_eq!(person.name.as_deref(), Some("Alice A."));
    assert_eq!(person.display_name(), "Alice A.");
    assert_eq!(
        person.avatar_url.as_deref(),
        Some("https://avatars.example/u/1?v=4")
    );
    assert_eq!(person.web_url.as_deref(), Some("http://git.example/alice"));

    let plain = ForgeAuthor::new("bob", Some("  "), None, None).unwrap();
    assert_eq!(plain.name, None);
    assert_eq!(plain.display_name(), "bob");
    assert!(ForgeAuthor::new("  ", None, None, None).is_err());
}

#[test]
fn an_address_that_is_not_a_web_address_is_left_out() {
    for bad in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:image/png;base64,AAAA",
        "//avatars.example/u/1",
        "https://a.example/with space",
        "https://a.example/\u{7}bell",
        "",
    ] {
        let person = ForgeAuthor::new("alice", None, Some(bad), Some(bad)).unwrap();
        assert_eq!(person.avatar_url, None, "{bad:?}");
        assert_eq!(person.web_url, None, "{bad:?}");
    }
    let long = format!(
        "https://a.example/{}",
        "x".repeat(ForgeAuthor::MAX_URL_BYTES)
    );
    assert_eq!(
        ForgeAuthor::new("alice", None, Some(&long), None)
            .unwrap()
            .avatar_url,
        None
    );
}

#[test]
fn long_author_names_are_kept_in_full_while_control_characters_are_refused() {
    let person =
        ForgeAuthor::new(&"a".repeat(1_000), Some(&"b".repeat(1_000)), None, None).unwrap();
    assert_eq!(person.login.chars().count(), 1_000);
    assert_eq!(person.name.map(|name| name.chars().count()), Some(1_000));

    assert!(ForgeAuthor::new("alice\0bob", None, None, None).is_err());
    assert!(ForgeAuthor::new("alice\nbob", None, None, None).is_err());
    let bad_display = ForgeAuthor::new("alice", Some("Alice\0Bob"), None, None).unwrap();
    assert_eq!(bad_display.name, None);
}
