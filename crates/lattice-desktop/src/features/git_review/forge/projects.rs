//! Which projects a repository's remotes name, and a project's change
//! requests (design §11.8).
//!
//! Every remote of a local repository is parsed (HTTPS, `ssh://` and scp-style,
//! nested groups, a host's other names) by the registry, which knows the
//! hosts the person added. A remote on a host that wasn't added resolves to
//! nothing: no request is made to a host the person hasn't chosen.

use crate::features::git_review::repository;
use crate::features::git_review::service::{blocking, GitReviewService};
use lattice_core::application::contracts::git_review::{
    ChangeRequestQueryDto, ChangeRequestSummaryDto, ForgeProjectDto,
};
use lattice_core::application::ports::forge::{ChangeRequestQuery, ForgeProject};
use lattice_core::domain::git_review::{ForgeHost, ProjectPath};
use lattice_core::shared::Result;

impl GitReviewService {
    /// One project per remote of the repository at `root` that a host the
    /// person added serves, each once.
    pub async fn forge_projects(&self, root: &str) -> Result<Vec<ForgeProjectDto>> {
        let Ok(hub) = self.forge_hub() else {
            return Ok(Vec::new());
        };
        let session = self.session(root).await?;
        let registry = hub.registry(&self.database).await?;
        let remotes = blocking(move || session.repository().remotes()).await?;
        let mut found: Vec<ForgeProjectDto> = Vec::new();
        for remote in &remotes {
            let Some(place) = registry.resolve_url(&remote.fetch_url) else {
                continue;
            };
            let Some(record) = repository::find_host(&self.database, &place.host).await? else {
                continue;
            };
            let project = ForgeProjectDto {
                host: place.host.as_str().to_owned(),
                kind: place.kind.into(),
                path: place.project.as_str().to_owned(),
                web_url: format!(
                    "{}/{}",
                    record.web_base.trim_end_matches('/'),
                    place.project.as_str()
                ),
            };
            if !found.iter().any(|known| {
                known.host == project.host && known.path.eq_ignore_ascii_case(&project.path)
            }) {
                found.push(project);
            }
        }
        Ok(found)
    }

    /// The change requests of `project` that satisfy `query`, newest activity
    /// first, as the host lists them.
    pub async fn list_change_requests(
        &self,
        project: &ForgeProjectDto,
        query: ChangeRequestQueryDto,
    ) -> Result<Vec<ChangeRequestSummaryDto>> {
        let host = ForgeHost::parse(&project.host)?;
        let path = ProjectPath::parse(&project.path)?;
        let forge = self.forge_for(&host).await?;
        let kind = forge.kind();
        let place = ForgeProject {
            host,
            kind,
            path,
            web_url: project.web_url.clone(),
        };
        let asked = ChangeRequestQuery {
            review_requested: query.review_requested,
            mine: query.mine,
            open: query.open,
            text: query
                .text
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty()),
        };
        let listed = forge.list(&place, &asked).await?;
        Ok(listed
            .iter()
            .map(|summary| ChangeRequestSummaryDto::new(summary, kind))
            .collect())
    }
}
