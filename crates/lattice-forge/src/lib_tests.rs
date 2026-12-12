use lattice_core::application::ports::forge::ForgeRegistryPort;
use lattice_core::domain::git_review::forge::ReviewVerdict;

use super::*;

struct NoTokens;

#[async_trait]
impl TokenSource for NoTokens {
    async fn token(&self, _host: &ForgeHost) -> Result<Option<String>> {
        Ok(None)
    }
}

fn config(
    host: &str,
    kind: ForgeKind,
    api_base: &str,
    aliases: &[&str],
    read_only: bool,
) -> ForgeHostConfig {
    ForgeHostConfig {
        host: ForgeHost::parse(host).unwrap(),
        kind,
        api_base: api_base.to_owned(),
        web_base: format!("https://{host}"),
        aliases: aliases.iter().map(|alias| (*alias).to_owned()).collect(),
        read_only,
    }
}

fn registry(hosts: Vec<ForgeHostConfig>) -> ForgeRegistry {
    let dir = tempfile::tempdir().unwrap();
    ForgeRegistry::new(hosts, Arc::new(NoTokens), dir.path().join("forge-cache"))
}

fn standard() -> ForgeRegistry {
    registry(vec![
        config(
            "github.com",
            ForgeKind::GitHub,
            "https://api.github.com",
            &["github-work"],
            false,
        ),
        config(
            "gitlab.example.com",
            ForgeKind::GitLab,
            "https://gitlab.example.com/api/v4",
            &[],
            false,
        ),
    ])
}

#[test]
fn a_url_resolves_to_the_configured_host_that_serves_it() {
    let registry = standard();
    let pull = registry
        .resolve_url("https://github.com/owner/repo/pull/12")
        .unwrap();
    assert_eq!(pull.host.as_str(), "github.com");
    assert_eq!(pull.kind, ForgeKind::GitHub);
    assert_eq!(
        (pull.project.as_str(), pull.number),
        ("owner/repo", Some(12))
    );

    let merge = registry
        .resolve_url("git@gitlab.example.com:group/sub/project.git")
        .unwrap();
    assert_eq!(
        (merge.kind, merge.project.as_str(), merge.number),
        (ForgeKind::GitLab, "group/sub/project", None)
    );

    let aliased = registry
        .resolve_url("git@github-work:owner/repo.git")
        .unwrap();
    assert_eq!(aliased.host.as_str(), "github.com");

    assert_eq!(
        registry.resolve_url("https://bitbucket.org/owner/repo"),
        None
    );
    assert_eq!(registry.resolve_url("not a url"), None);
}

#[test]
fn a_forge_is_found_by_its_host_name() {
    let registry = standard();
    assert_eq!(
        registry.forge("github.com").unwrap().kind(),
        ForgeKind::GitHub
    );
    assert_eq!(
        registry.forge(" GitHub.COM ").unwrap().kind(),
        ForgeKind::GitHub
    );
    assert_eq!(
        registry.forge("gitlab.example.com").unwrap().kind(),
        ForgeKind::GitLab
    );
    assert!(registry.forge("bitbucket.org").is_none());
    // An alias names a host in a remote URL; it isn't a host of its own.
    assert!(registry.forge("github-work").is_none());
}

#[test]
fn a_host_that_cannot_be_used_is_left_out_without_costing_the_others() {
    let registry = registry(vec![
        config(
            "plain.example.com",
            ForgeKind::GitHub,
            "http://plain.example.com/api",
            &[],
            false,
        ),
        config(
            "github.com",
            ForgeKind::GitHub,
            "https://api.github.com",
            &[],
            false,
        ),
        config(
            "creds.example.com",
            ForgeKind::GitLab,
            "https://user:hunter2@creds.example.com/api/v4",
            &[],
            false,
        ),
    ]);
    assert!(registry.forge("github.com").is_some());
    assert!(registry.forge("plain.example.com").is_none());
    assert!(registry.forge("creds.example.com").is_none());
    assert_eq!(registry.resolve_url("https://plain.example.com/o/r"), None);
    assert!(registry.resolve_url("https://github.com/o/r").is_some());
}

#[test]
fn saving_a_host_says_why_it_cannot_be_used() {
    let good = config(
        "github.com",
        ForgeKind::GitHub,
        "https://api.github.com",
        &[],
        false,
    );
    assert!(good.validate().is_ok());
    let plain = config(
        "a.example.com",
        ForgeKind::GitHub,
        "http://a.example.com/api",
        &[],
        false,
    );
    assert!(plain
        .validate()
        .unwrap_err()
        .to_string()
        .contains("https://"));
    let credentials = config(
        "b.example.com",
        ForgeKind::GitLab,
        "https://u:hunter2@b.example.com/api/v4",
        &[],
        false,
    );
    let shown = credentials.validate().unwrap_err().to_string();
    assert!(
        shown.contains("user name or password") && !shown.contains("hunter2"),
        "{shown}"
    );
    let mut bad_web = good.clone();
    bad_web.web_base = "not a url".into();
    assert!(bad_web.validate().is_err());
}

#[test]
fn what_each_forge_can_do_is_in_its_capabilities() {
    let registry = registry(vec![
        config(
            "github.com",
            ForgeKind::GitHub,
            "https://api.github.com",
            &[],
            false,
        ),
        config(
            "gitlab.com",
            ForgeKind::GitLab,
            "https://gitlab.com/api/v4",
            &[],
            false,
        ),
        config(
            "ro.example.com",
            ForgeKind::GitHub,
            "https://ro.example.com/api/v3",
            &[],
            true,
        ),
    ]);
    let github = registry.forge("github.com").unwrap().capabilities();
    assert!(github.allows(ReviewVerdict::Approve) && github.allows(ReviewVerdict::RequestChanges));
    assert!(
        github.resolve_threads && github.multi_line && github.suggestions && github.pending_reviews
    );

    let gitlab = registry.forge("gitlab.com").unwrap().capabilities();
    assert!(gitlab.allows(ReviewVerdict::Approve));
    assert!(
        !gitlab.allows(ReviewVerdict::RequestChanges),
        "GitLab's API has no request changes"
    );
    assert!(gitlab.resolve_threads && gitlab.multi_line && gitlab.file_comments);

    let read_only = registry.forge("ro.example.com").unwrap().capabilities();
    assert!(read_only.read_only);
    assert!(!read_only.can_publish());
    assert!(!read_only.allows(ReviewVerdict::Comment));
    assert!(!read_only.resolve_threads && !read_only.suggestions);
}

#[test]
fn the_registry_is_a_port_and_prints_only_its_hosts() {
    let registry = standard();
    let shown = format!("{registry:?}");
    assert!(shown.contains("github.com") && shown.contains("gitlab.example.com"));
    let adapter = format!("{:?}", registry.forge("github.com").unwrap());
    assert!(adapter.contains("github.com"));
    let port: Arc<dyn ForgeRegistryPort> = Arc::new(registry);
    assert!(port.forge("github.com").is_some());
}

#[test]
fn a_registry_built_again_keeps_the_client_of_a_host_that_did_not_change() {
    let dir = tempfile::tempdir().unwrap();
    let builder = ForgeRegistryBuilder::new(Arc::new(NoTokens), dir.path().join("forge-cache"));
    let github = config(
        "github.com",
        ForgeKind::GitHub,
        "https://api.github.com",
        &[],
        false,
    );
    let gitlab = config(
        "gitlab.example.com",
        ForgeKind::GitLab,
        "https://gitlab.example.com/api/v4",
        &[],
        false,
    );
    builder.build(vec![github.clone()]);
    let first = builder.client_of("github.com").unwrap();

    // Another host is added: GitHub's client, which holds the wait GitHub
    // asked for, carries over.
    let registry = builder.build(vec![github.clone(), gitlab]);
    assert!(Arc::ptr_eq(
        &first,
        &builder.client_of("github.com").unwrap()
    ));
    assert!(registry.forge("gitlab.example.com").is_some());

    // The same host at another address is another client; a host that was
    // removed is forgotten.
    let mut moved = github;
    moved.api_base = "https://ghe.example.com/api/v3".to_owned();
    builder.build(vec![moved]);
    assert!(!Arc::ptr_eq(
        &first,
        &builder.client_of("github.com").unwrap()
    ));
    assert!(builder.client_of("gitlab.example.com").is_none());
}

#[test]
fn a_host_whose_address_cannot_be_used_is_left_out_whether_or_not_its_client_was_kept() {
    let dir = tempfile::tempdir().unwrap();
    let builder = ForgeRegistryBuilder::new(Arc::new(NoTokens), dir.path().join("forge-cache"));
    let mut github = config(
        "github.com",
        ForgeKind::GitHub,
        "https://api.github.com",
        &[],
        false,
    );
    assert!(builder
        .build(vec![github.clone()])
        .forge("github.com")
        .is_some());
    // Only its website address changed, and it is not one.
    github.web_base = "not an address".to_owned();
    assert!(builder.build(vec![github]).forge("github.com").is_none());
}
