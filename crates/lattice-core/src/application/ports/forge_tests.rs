use super::*;
use crate::shared::error::ErrorClass;

fn location(number: Option<u64>) -> ForgeLocation {
    ForgeLocation {
        host: ForgeHost::parse("github.com").unwrap(),
        kind: ForgeKind::GitHub,
        project: ProjectPath::parse("owner/repo").unwrap(),
        number,
    }
}

#[test]
fn a_location_names_a_change_request_only_when_it_has_a_number() {
    assert_eq!(location(None).change_request(), None);
    let cr = location(Some(12)).change_request().unwrap();
    assert_eq!(
        (cr.host.as_str(), cr.project.as_str(), cr.number),
        ("github.com", "owner/repo", 12)
    );
    // Numbers start at one, so a zero names nothing.
    assert_eq!(location(Some(0)).change_request(), None);
}

#[test]
fn validators_are_looked_up_by_endpoint() {
    let validators = Validators::new()
        .with("pull", "\"abc\"")
        .with("reviews", "\"def\"")
        .with("pull", "\"ghi\"");
    assert_eq!(validators.get("pull"), Some("\"ghi\""));
    assert_eq!(validators.get("reviews"), Some("\"def\""));
    assert_eq!(validators.get("checks"), None);
    assert!(!validators.is_empty());
    assert!(Validators::new().is_empty());
    let again = Validators::from_entries(
        validators
            .entries()
            .map(|(endpoint, validator)| (endpoint.to_owned(), validator.to_owned())),
    );
    assert_eq!(again, validators);
}

#[test]
fn waits_are_said_in_whole_seconds_then_minutes_and_never_as_zero() {
    for (wait, words) in [
        (Duration::ZERO, "1 second"),
        (Duration::from_millis(1), "1 second"),
        (Duration::from_secs(1), "1 second"),
        (Duration::from_millis(1_200), "2 seconds"),
        (Duration::from_secs(40), "40 seconds"),
        (Duration::from_secs(90), "90 seconds"),
        (Duration::from_secs(91), "2 minutes"),
        (Duration::from_secs(600), "10 minutes"),
    ] {
        assert_eq!(wait_in_words(wait), words, "{wait:?}");
    }
}

#[test]
fn a_rate_limit_is_an_outage_whose_message_says_how_long() {
    let limited = RateLimited {
        kind: ForgeKind::GitHub,
        retry_after: Some(Duration::from_secs(40)),
    };
    assert_eq!(
        limited.message(),
        "GitHub asked Lattice to slow down; try again in 40 seconds"
    );
    let error = AppError::from(limited);
    assert!(matches!(error, AppError::RateLimitExceeded(_)));
    assert!(error.to_string().contains("try again in 40 seconds"));
    assert!(ErrorClass::of(&error).is_temporary());

    let unsaid = RateLimited {
        kind: ForgeKind::GitLab,
        retry_after: None,
    };
    assert_eq!(
        unsaid.message(),
        "GitLab asked Lattice to slow down; try again in a minute"
    );
}

#[test]
fn a_listing_says_whether_it_is_all_there_is() {
    let all = Listing::complete(vec![1, 2, 3]);
    assert_eq!(all.items, [1, 2, 3]);
    assert!(!all.truncated);
    let cut = Listing {
        items: vec![1],
        truncated: true,
    };
    assert_ne!(all, cut);
    assert!(cut.truncated, "the caller is told the newest are missing");
}

#[test]
fn a_hosts_token_is_kept_in_the_keychain_under_the_hosts_own_name() {
    let host = ForgeHost::parse("GitLab.Example.com:8443").unwrap();
    assert_eq!(
        token_service(&host),
        "git-review:forge:gitlab.example.com:8443"
    );
    assert_ne!(
        token_service(&host),
        token_service(&ForgeHost::parse("github.com").unwrap())
    );
}
