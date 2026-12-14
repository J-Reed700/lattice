//! The change request's page: its description, state, checks and
//! conversation, and the pictures the page shows with them (design §11.10,
//! §12.11, §13).
//!
//! The overview is read from what the last sync kept, so it opens at once and
//! works offline; the conversation is asked of the host each time, since it
//! isn't kept. Nothing here gives the page an address to load: every picture
//! is a data URL the backend fetched, or absent.

use super::avatars::encode;
use crate::features::git_review::repository::{self, ReviewSummary};
use crate::features::git_review::service::GitReviewService;
use lattice_core::application::contracts::git_review::{
    ChangeRequestDto, ChangeRequestSummaryDto, DiscussionDto, ForgeUserDto, GitReviewDto,
    ReviewSourceDto, TimelineDto, TimelineItemDto,
};
use lattice_core::application::ports::forge::{
    token_service, ForgeImagePort, ForgePort, ForgeUser, TimelineItem,
};
use lattice_core::domain::git_review::forge::{ForgeCapabilities, ForgeKind};
use lattice_core::domain::git_review::{ComparisonSpec, ForgeHost, ReviewId};
use lattice_core::shared::Result;
use std::collections::HashMap;
use std::sync::Arc;

/// The largest picture the page may ask for in a description: 5 MiB.
const IMAGE_LIMIT: u64 = 5 * 1024 * 1024;

/// Maximum concurrent avatar requests in flight against a forge host.
const AVATAR_FETCH_CONCURRENCY: usize = 8;

impl GitReviewService {
    /// The change request as the last sync read it, with what it lets a
    /// review do on its host.
    pub async fn change_request(&self, id: &ReviewId) -> Result<ChangeRequestDto> {
        let linked = self.linked_review(id).await?;
        let host = repository::find_host(&self.database, &linked.cr.host).await?;
        let forge = self.reachable_forge(&linked.cr.host).await?;
        let kind = host
            .map(|host| host.kind)
            .or_else(|| forge.as_ref().map(|forge| forge.kind()))
            .ok_or_else(super::refusals::not_linked)?;
        let capabilities = forge.as_ref().map_or_else(
            || ForgeCapabilities::default().on_host(true),
            |forge| forge.capabilities(),
        );
        let request = &linked.link.last_seen;
        let mut dto = ChangeRequestDto::new(request, kind, capabilities);
        if let Some(forge) = &forge {
            let mut people: Vec<&ForgeUser> = vec![&request.summary.author];
            people.extend(request.reviewers.iter().map(|reviewer| &reviewer.user));
            let pictures = self
                .pictures(forge.as_ref(), forge.kind(), &linked.cr.host, &people)
                .await;
            dto.author = user_dto(&request.summary.author, &pictures);
            for (shown, reviewer) in dto.reviewers.iter_mut().zip(&request.reviewers) {
                shown.user = user_dto(&reviewer.user, &pictures);
            }
        }
        Ok(dto)
    }

    /// The conversation, oldest first, as the host holds it now.
    pub async fn timeline(&self, id: &ReviewId) -> Result<TimelineDto> {
        let linked = self.linked_review(id).await?;
        let forge = self.forge_for(&linked.cr.host).await?;
        let listing = forge.timeline(&linked.cr).await?;
        let people: Vec<&ForgeUser> = listing.items.iter().filter_map(person_of).collect();
        let pictures = self
            .pictures(forge.as_ref(), forge.kind(), &linked.cr.host, &people)
            .await;
        let items = listing
            .items
            .iter()
            .map(|item| with_pictures(item, &pictures))
            .collect();
        Ok(TimelineDto {
            items,
            truncated: listing.truncated,
        })
    }

    /// A picture a description points at, fetched by the backend so the page
    /// contacts nobody, as a data URL. Asked for by a person ("Load images").
    pub async fn load_remote_image(&self, id: &ReviewId, url: &str) -> Result<String> {
        let linked = self.linked_review(id).await?;
        let forge = self.forge_for(&linked.cr.host).await?;
        Ok(encode(&forge.fetch_image(url, IMAGE_LIMIT).await?))
    }

    /// The review with the change request it is of, when it is of one.
    pub(in crate::features::git_review) async fn with_change_request(
        &self,
        summary: &ReviewSummary,
        dto: GitReviewDto,
    ) -> Result<GitReviewDto> {
        let ComparisonSpec::ChangeRequest(cr) = &summary.review.comparison else {
            return Ok(dto);
        };
        let Some(link) = repository::link(&self.database, &summary.review.id, cr).await? else {
            return Ok(dto);
        };
        let Some(host) = repository::find_host(&self.database, &cr.host).await? else {
            return Ok(dto);
        };
        let source = match repository::latest_source(&self.database, &summary.review.id).await? {
            repository::SnapshotSource::Local => ReviewSourceDto::Local,
            repository::SnapshotSource::Forge => ReviewSourceDto::Forge,
        };
        Ok(dto.linked(
            ChangeRequestSummaryDto::new(&link.last_seen.summary, host.kind),
            source,
        ))
    }

    /// Gives the people on a review's imported comments their pictures. A
    /// picture that can't be had is left out.
    pub(in crate::features::git_review) async fn with_avatars(
        &self,
        review: &ReviewId,
        discussions: &mut [DiscussionDto],
    ) {
        if !discussions.iter().any(|found| {
            found
                .comments
                .iter()
                .any(|comment| comment.forge_author.is_some())
        }) {
            return;
        }
        let Some((host, forge)) = self.forge_of_review(review).await else {
            return;
        };
        let authors = match repository::comment_authors(&self.database, review).await {
            Ok(authors) => authors,
            Err(error) => {
                tracing::debug!(%error, "Could not read who wrote a review's comments");
                return;
            }
        };
        let people: Vec<ForgeUser> = authors
            .into_iter()
            .map(|author| ForgeUser {
                login: author.login,
                name: author.name,
                avatar_url: author.avatar_url,
                web_url: author.web_url,
            })
            .collect();
        let refs: Vec<&ForgeUser> = people.iter().collect();
        let pictures = self
            .pictures(forge.as_ref(), forge.kind(), &host, &refs)
            .await;
        for comment in discussions
            .iter_mut()
            .flat_map(|found| found.comments.iter_mut())
        {
            let Some(author) = comment.forge_author.as_mut() else {
                continue;
            };
            author.avatar = people
                .iter()
                .find(|person| person.login == author.login)
                .and_then(|person| person.avatar_url.as_ref())
                .and_then(|url| pictures.get(url))
                .cloned();
        }
    }

    /// The host and forge of a review of a change request, when both are
    /// there and the host's token is.
    async fn forge_of_review(&self, review: &ReviewId) -> Option<(ForgeHost, Arc<dyn ForgePort>)> {
        let linked = self.linked_review(review).await.ok()?;
        let forge = self.reachable_forge(&linked.cr.host).await.ok()??;
        Some((linked.cr.host, forge))
    }

    /// The forge of `host`, unless it has no token. A host without one is not
    /// reached, not even for a picture (a host that was removed keeps its row
    /// for the reviews linked through it, and loses its token), and nothing
    /// can be published to it.
    async fn reachable_forge(&self, host: &ForgeHost) -> Result<Option<Arc<dyn ForgePort>>> {
        let has_token = self
            .forge_hub()?
            .credentials()
            .has_api_key(&token_service(host))
            .await
            .unwrap_or(false);
        Ok(if has_token {
            self.forge_for(host).await.ok()
        } else {
            None
        })
    }

    /// The pictures of `people` by the address each is served from, as data
    /// URLs, fetched with bounded concurrency across all distinct addresses.
    pub(super) async fn pictures(
        &self,
        forge: &dyn ForgeImagePort,
        kind: ForgeKind,
        host: &ForgeHost,
        people: &[&ForgeUser],
    ) -> HashMap<String, String> {
        use futures::stream::{self, StreamExt};

        let Ok(hub) = self.forge_hub() else {
            return HashMap::new();
        };
        let mut urls: Vec<String> = Vec::new();
        for url in people
            .iter()
            .filter_map(|person| person.avatar_url.as_deref())
        {
            if !urls.iter().any(|seen| seen == url) {
                urls.push(url.to_owned());
            }
        }
        stream::iter(urls)
            .map(|url| {
                let hub = Arc::clone(&hub);
                async move {
                    hub.avatars()
                        .data_url(forge, kind, host, &url)
                        .await
                        .map(|data| (url, data))
                }
            })
            .buffer_unordered(AVATAR_FETCH_CONCURRENCY)
            .filter_map(|item| async move { item })
            .collect()
            .await
    }
}

/// A person with the picture fetched for them, when there is one.
pub(super) fn user_dto(user: &ForgeUser, pictures: &HashMap<String, String>) -> ForgeUserDto {
    ForgeUserDto {
        avatar: user
            .avatar_url
            .as_ref()
            .and_then(|url| pictures.get(url))
            .cloned(),
        ..ForgeUserDto::from(user)
    }
}

/// The person an entry of the conversation is by or about, if any.
pub(super) fn person_of(item: &TimelineItem) -> Option<&ForgeUser> {
    match item {
        TimelineItem::Comment { author, .. } | TimelineItem::Review { author, .. } => Some(author),
        TimelineItem::State { by, .. } => by.as_ref(),
        TimelineItem::Commits { .. } => None,
    }
}

/// An entry of the conversation for the page, with its people's pictures.
pub(super) fn with_pictures(
    item: &TimelineItem,
    pictures: &HashMap<String, String>,
) -> TimelineItemDto {
    let mut dto = TimelineItemDto::from(item);
    match (&mut dto, item) {
        (TimelineItemDto::Comment { author, .. }, TimelineItem::Comment { author: user, .. })
        | (TimelineItemDto::Review { author, .. }, TimelineItem::Review { author: user, .. }) => {
            *author = user_dto(user, pictures);
        }
        (TimelineItemDto::State { by, .. }, TimelineItem::State { by: Some(user), .. }) => {
            *by = Some(user_dto(user, pictures));
        }
        _ => {}
    }
    dto
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::domain::git_review::forge::ReviewerVerdict;

    fn person(login: &str, avatar: Option<&str>) -> ForgeUser {
        ForgeUser {
            login: login.to_owned(),
            name: None,
            avatar_url: avatar.map(str::to_owned),
            web_url: None,
        }
    }

    #[test]
    fn a_person_gets_the_picture_fetched_for_their_address_and_never_the_address() {
        let pictures: HashMap<String, String> = [(
            "https://a.example/1".to_owned(),
            "data:image/png;base64,AA==".to_owned(),
        )]
        .into();
        let shown = user_dto(&person("alice", Some("https://a.example/1")), &pictures);
        assert_eq!(shown.avatar.as_deref(), Some("data:image/png;base64,AA=="));
        let unfetched = user_dto(&person("bob", Some("https://a.example/2")), &pictures);
        assert_eq!(unfetched.avatar, None, "an address is never passed on");
        assert_eq!(user_dto(&person("carol", None), &pictures).avatar, None);
    }

    #[test]
    fn every_entry_of_the_conversation_with_a_person_gets_their_picture() {
        let pictures: HashMap<String, String> = [(
            "https://a.example/1".to_owned(),
            "data:image/png;base64,AA==".to_owned(),
        )]
        .into();
        let alice = person("alice", Some("https://a.example/1"));
        let review = TimelineItem::Review {
            author: alice.clone(),
            verdict: ReviewerVerdict::Approved,
            body_md: String::new(),
            at: 1,
        };
        let TimelineItemDto::Review { author, .. } = with_pictures(&review, &pictures) else {
            panic!("a review stays a review");
        };
        assert!(author.avatar.is_some());
        let state = TimelineItem::State {
            state: lattice_core::domain::git_review::forge::ChangeRequestState::Merged,
            by: Some(alice),
            at: 2,
        };
        let TimelineItemDto::State { by, .. } = with_pictures(&state, &pictures) else {
            panic!("a state stays a state");
        };
        assert!(by.is_some_and(|by| by.avatar.is_some()));
    }
}
