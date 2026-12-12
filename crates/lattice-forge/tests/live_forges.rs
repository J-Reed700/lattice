//! Reads from the real github.com and gitlab.com. Ignored by default: they
//! need the network and a token (`LATTICE_GITHUB_TOKEN`, `LATTICE_GITLAB_TOKEN`)
//! with read access, and they write nothing. Run them with
//! `cargo test -p lattice-forge --test live_forges -- --ignored`.
//!
//! GitLab's `line_code` is checked against gitlab.com in the crate's own tests
//! (`positions_tests.rs`), which can reach the function.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::unwrap_in_result
)]

use std::sync::Arc;

use async_trait::async_trait;
use lattice_core::application::ports::forge::{
    ChangeRequestQuery, CrRevisions, Fetched, ForgePort, ForgeProject, ForgeRegistryPort,
    Validators,
};
use lattice_core::domain::git_review::{ChangeRequestRef, ForgeHost, ForgeKind, ProjectPath};
use lattice_core::shared::error::Result;
use lattice_forge::{ForgeHostConfig, ForgeRegistry, TokenSource};

struct EnvToken(&'static str);

#[async_trait]
impl TokenSource for EnvToken {
    async fn token(&self, _host: &ForgeHost) -> Result<Option<String>> {
        Ok(std::env::var(self.0).ok())
    }
}

fn forge(
    kind: ForgeKind,
    host: &str,
    api_base: &str,
    token_variable: &'static str,
) -> (Arc<dyn ForgePort>, tempfile::TempDir) {
    let cache = tempfile::tempdir().unwrap();
    let registry = ForgeRegistry::new(
        vec![ForgeHostConfig {
            host: ForgeHost::parse(host).unwrap(),
            kind,
            api_base: api_base.to_owned(),
            web_base: format!("https://{host}"),
            aliases: vec![],
            read_only: true,
        }],
        Arc::new(EnvToken(token_variable)),
        cache.path().join("forge-cache"),
    );
    (registry.forge(host).unwrap(), cache)
}

/// Opens a change request every way a review does, and checks that what comes
/// back is shaped like what was asked for.
async fn read_everything(
    forge: &Arc<dyn ForgePort>,
    cr: &ChangeRequestRef,
    project: &ForgeProject,
) {
    let Fetched::Fresh(request, validators) = forge.get(cr, &Validators::new()).await.unwrap()
    else {
        panic!("a first read is fresh");
    };
    assert!(!request.summary.title.is_empty());
    assert_eq!(request.summary.cr, *cr);
    let revisions: &CrRevisions = &request.revisions;
    let files = forge.files(cr, revisions).await.unwrap();
    assert!(
        !files.files.is_empty(),
        "a change request changes something"
    );
    let commits = forge.commits(cr).await.unwrap();
    assert!(!commits.items.is_empty());
    let Fetched::Fresh(threads, _) = forge.threads(cr, &Validators::new()).await.unwrap() else {
        panic!("a first read is fresh");
    };
    for thread in &threads.items {
        assert!(!thread.comments.is_empty());
    }
    let _ = forge.timeline(cr).await.unwrap();
    if let Some(file) = files.files.iter().find(|file| file.new.is_some()) {
        let text = forge
            .read(
                project,
                &revisions.head,
                &file.path,
                &lattice_core::application::ports::git_repository::ReadLimits::DEFAULT,
            )
            .await
            .unwrap();
        assert!(text.text.is_some() || text.binary || text.too_large);
    }
    // Asking again with what it handed back is not news.
    assert!(matches!(
        forge.get(cr, &validators).await.unwrap(),
        Fetched::NotModified | Fetched::Fresh(..)
    ));
}

#[tokio::test]
#[ignore = "network: needs LATTICE_GITHUB_TOKEN / LATTICE_GITLAB_TOKEN"]
async fn github_com_opens_a_public_pull_request() {
    let (forge, _cache) = forge(
        ForgeKind::GitHub,
        "github.com",
        "https://api.github.com",
        "LATTICE_GITHUB_TOKEN",
    );
    let me = forge.whoami().await.unwrap();
    assert!(!me.login.is_empty());
    let host = ForgeHost::parse("github.com").unwrap();
    let path = ProjectPath::parse("octocat/Hello-World").unwrap();
    let project = ForgeProject {
        host: host.clone(),
        kind: ForgeKind::GitHub,
        path: path.clone(),
        web_url: "https://github.com/octocat/Hello-World".to_owned(),
    };
    let listed = forge
        .list(&project, &ChangeRequestQuery::default())
        .await
        .unwrap();
    assert!(!listed.is_empty());
    read_everything(
        &forge,
        &ChangeRequestRef::new(host, path, 1).unwrap(),
        &project,
    )
    .await;
}

#[tokio::test]
#[ignore = "network: needs LATTICE_GITHUB_TOKEN / LATTICE_GITLAB_TOKEN"]
async fn gitlab_com_opens_a_public_merge_request() {
    let (forge, _cache) = forge(
        ForgeKind::GitLab,
        "gitlab.com",
        "https://gitlab.com/api/v4",
        "LATTICE_GITLAB_TOKEN",
    );
    let me = forge.whoami().await.unwrap();
    assert!(!me.login.is_empty());
    let host = ForgeHost::parse("gitlab.com").unwrap();
    let path = ProjectPath::parse("gitlab-org/gitlab").unwrap();
    let project = ForgeProject {
        host: host.clone(),
        kind: ForgeKind::GitLab,
        path: path.clone(),
        web_url: "https://gitlab.com/gitlab-org/gitlab".to_owned(),
    };
    let query = ChangeRequestQuery {
        open: true,
        ..ChangeRequestQuery::default()
    };
    let listed = forge.list(&project, &query).await.unwrap();
    let newest = listed.first().expect("an open merge request");
    read_everything(&forge, &newest.cr, &project).await;
}
