//! Adding, testing and removing a code host and its token (design §11.8).
//!
//! Nothing reaches a host until the person has added it and its token. The
//! token is pasted once, goes to the keychain under the host's own name and
//! is never read back by this feature: a request reads it through the
//! adapter, and the page learns only whether one is saved. It is not kept in
//! `lattice.db`, put in a prompt, a log line or an error message, and
//! removing the host deletes it.

use super::hub::settings_of;
use super::overview::user_dto;
use crate::features::git_review::repository::{self, HostRecord, HostRemoval};
use crate::features::git_review::service::GitReviewService;
use lattice_core::application::contracts::git_review::{ForgeHostDto, ForgeUserDto};
use lattice_core::application::ports::forge::token_service;
use lattice_core::domain::git_review::{ForgeHost, ForgeKind};
use lattice_core::shared::{AppError, Result};
use url::Url;

/// The hosts every person is offered, ready to connect.
const KNOWN: [(&str, ForgeKind); 2] = [
    ("github.com", ForgeKind::GitHub),
    ("gitlab.com", ForgeKind::GitLab),
];

impl GitReviewService {
    /// Every host the person added, and github.com and gitlab.com when they
    /// haven't: those two are always listed, ready to connect.
    pub async fn forge_hosts(&self) -> Result<Vec<ForgeHostDto>> {
        let hub = self.forge_hub()?;
        let mut records = repository::list_hosts(&self.database).await?;
        for (name, kind) in KNOWN {
            if records.iter().all(|record| record.host.as_str() != name) {
                let host = ForgeHost::parse(name)?;
                let (api_base, web_base) = addresses(&host, kind, None)?;
                records.push(HostRecord {
                    host,
                    kind,
                    api_base,
                    web_base,
                    aliases: Vec::new(),
                    username: None,
                    read_only: false,
                    added_at: 0,
                    verified_at: None,
                });
            }
        }
        // The two it always offers come first, in its order; the rest by when
        // they were added.
        records.sort_by_key(|record| {
            let place = KNOWN
                .iter()
                .position(|(name, _)| *name == record.host.as_str())
                .unwrap_or(KNOWN.len());
            (place, record.added_at)
        });
        let mut hosts = Vec::with_capacity(records.len());
        for record in &records {
            let has_token = hub
                .credentials()
                .has_api_key(&token_service(&record.host))
                .await
                .unwrap_or(false);
            hosts.push(host_dto(record, has_token));
        }
        Ok(hosts)
    }

    /// Saves a host, and its token when one is given. A host with no
    /// `api_base` is at the address its kind has by default. `read_only` left
    /// out keeps what the host had.
    pub async fn save_forge_host(
        &self,
        host: &str,
        kind: ForgeKind,
        api_base: Option<String>,
        aliases: Vec<String>,
        token: Option<String>,
        read_only: Option<bool>,
    ) -> Result<ForgeHostDto> {
        let hub = self.forge_hub()?;
        let host = ForgeHost::parse(host)?;
        let (api_base, web_base) = addresses(&host, kind, api_base.as_deref())?;
        let token = token
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty());
        if token.as_deref().is_some_and(has_stray_characters) {
            return Err(AppError::InvalidInput(
                "That doesn't look like an access token: it has a space or a line break in it."
                    .to_owned(),
            ));
        }
        let existing = repository::find_host(&self.database, &host).await?;
        // Who the token belongs to is known only until it, or where it is
        // used, changes.
        let same_place = token.is_none()
            && existing
                .as_ref()
                .is_some_and(|saved| saved.kind == kind && saved.api_base == api_base);
        let record = HostRecord {
            host: host.clone(),
            kind,
            api_base,
            web_base,
            aliases: aliases_of(aliases),
            username: existing
                .as_ref()
                .filter(|_| same_place)
                .and_then(|saved| saved.username.clone()),
            read_only: read_only
                .or_else(|| existing.as_ref().map(|saved| saved.read_only))
                .unwrap_or(false),
            added_at: existing
                .as_ref()
                .map_or_else(|| self.now(), |saved| saved.added_at),
            verified_at: existing
                .as_ref()
                .filter(|_| same_place)
                .and_then(|saved| saved.verified_at),
        };
        hub.validate(&settings_of(&record))?;
        let token_key = token_service(&host);
        let had_token = hub
            .credentials()
            .has_api_key(&token_key)
            .await
            .unwrap_or(false);
        let destination_changed = existing
            .as_ref()
            .is_some_and(|saved| saved.kind != kind || saved.api_base != record.api_base);
        // Never replay an existing keychain PAT to a different API base URL or forge kind.
        if destination_changed && token.is_none() && had_token {
            hub.credentials().delete_api_key(&token_key).await?;
        }
        if let Some(token) = &token {
            hub.credentials().set_api_key(&token_key, token).await?;
        }
        if let Err(err) = repository::save_host(&self.database, &record).await {
            if token.is_some() && !had_token {
                let _ = hub.credentials().delete_api_key(&token_key).await;
            }
            return Err(err);
        }
        hub.rebuild(&self.database).await?;
        let has_token = hub
            .credentials()
            .has_api_key(&token_key)
            .await
            .unwrap_or(false);
        Ok(host_dto(&record, has_token))
    }

    /// Removes a host and deletes its token. Reviews of its change requests
    /// stay readable from what they stored; the host's row stays for them,
    /// without who it was verified as.
    pub async fn remove_forge_host(&self, host: &str) -> Result<()> {
        let hub = self.forge_hub()?;
        let host = ForgeHost::parse(host)?;
        let service = token_service(&host);
        if hub
            .credentials()
            .has_api_key(&service)
            .await
            .unwrap_or(false)
        {
            hub.credentials().delete_api_key(&service).await?;
        }
        if let HostRemoval::Kept { reviews } =
            repository::remove_host(&self.database, &host).await?
        {
            tracing::debug!(reviews, "A host stays for the reviews linked through it");
        }
        hub.rebuild(&self.database).await
    }

    /// Asks the host who its token belongs to, and keeps the answer: the way
    /// to know a token that was just pasted works.
    pub async fn test_forge_host(&self, host: &str) -> Result<ForgeUserDto> {
        let host = ForgeHost::parse(host)?;
        let forge = self.forge_for(&host).await?;
        let now = self.now();
        match forge.whoami().await {
            Ok(user) => {
                repository::record_verified(&self.database, &host, Some(&user.login), now).await?;
                let pictures = self
                    .pictures(forge.as_ref(), forge.kind(), &host, &[&user])
                    .await;
                Ok(user_dto(&user, &pictures))
            }
            Err(refused) => {
                if let Err(error) =
                    repository::record_verified(&self.database, &host, None, now).await
                {
                    tracing::debug!(%error, "Could not note that a token failed its test");
                }
                Err(refused)
            }
        }
    }
}

fn host_dto(record: &HostRecord, has_token: bool) -> ForgeHostDto {
    ForgeHostDto {
        host: record.host.as_str().to_owned(),
        kind: record.kind.into(),
        api_base: record.api_base.clone(),
        web_base: record.web_base.clone(),
        aliases: record.aliases.clone(),
        username: record.username.clone(),
        read_only: record.read_only,
        has_token,
        verified_at: record.verified_at,
    }
}

/// A token is one word: no space, no line break, no control character.
fn has_stray_characters(token: &str) -> bool {
    token
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
}

/// The API's and the website's addresses of `host`: what the person gave
/// (the website is that address's own origin), else the defaults of its kind.
fn addresses(
    host: &ForgeHost,
    kind: ForgeKind,
    api_base: Option<&str>,
) -> Result<(String, String)> {
    if let Some(given) = api_base.map(str::trim).filter(|given| !given.is_empty()) {
        let cannot = || AppError::InvalidInput("That API address can't be used.".to_owned());
        let parsed = Url::parse(given).map_err(|_| cannot())?;
        let origin = parsed.origin();
        if !origin.is_tuple() {
            return Err(cannot());
        }
        return Ok((
            given.trim_end_matches('/').to_owned(),
            origin.ascii_serialization(),
        ));
    }
    Ok(match (kind, host.as_str()) {
        (ForgeKind::GitHub, "github.com") => (
            "https://api.github.com".to_owned(),
            "https://github.com".to_owned(),
        ),
        (ForgeKind::GitHub, other) => (
            format!("https://{other}/api/v3"),
            format!("https://{other}"),
        ),
        (ForgeKind::GitLab, other) => (
            format!("https://{other}/api/v4"),
            format!("https://{other}"),
        ),
    })
}

/// The names a host goes by besides its own: lowercase, one word each, each
/// once.
fn aliases_of(aliases: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for alias in aliases {
        let alias = alias.trim().to_ascii_lowercase();
        let usable = !alias.is_empty()
            && alias.len() <= 253
            && !alias
                .chars()
                .any(|character| character.is_whitespace() || character == '/');
        if usable && !kept.contains(&alias) {
            kept.push(alias);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str) -> ForgeHost {
        ForgeHost::parse(name).unwrap()
    }

    #[test]
    fn a_host_is_at_its_kinds_default_addresses_unless_given_one() {
        assert_eq!(
            addresses(&host("github.com"), ForgeKind::GitHub, None).unwrap(),
            (
                "https://api.github.com".to_owned(),
                "https://github.com".to_owned()
            )
        );
        assert_eq!(
            addresses(&host("ghe.example.com"), ForgeKind::GitHub, None).unwrap(),
            (
                "https://ghe.example.com/api/v3".to_owned(),
                "https://ghe.example.com".to_owned()
            )
        );
        assert_eq!(
            addresses(&host("gitlab.example.com:8443"), ForgeKind::GitLab, None).unwrap(),
            (
                "https://gitlab.example.com:8443/api/v4".to_owned(),
                "https://gitlab.example.com:8443".to_owned()
            )
        );
        assert_eq!(
            addresses(
                &host("git.example.com"),
                ForgeKind::GitLab,
                Some(" https://git.example.com/gitlab/api/v4/ ")
            )
            .unwrap(),
            (
                "https://git.example.com/gitlab/api/v4".to_owned(),
                "https://git.example.com".to_owned()
            ),
            "the website is where the API's origin is"
        );
    }

    #[test]
    fn an_api_address_that_is_not_one_is_refused() {
        for bad in ["not a url", "mailto:a@b.example", "file:///tmp/x"] {
            assert!(
                matches!(
                    addresses(&host("git.example.com"), ForgeKind::GitLab, Some(bad)),
                    Err(AppError::InvalidInput(_))
                ),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn aliases_are_lowercase_single_words_once_each_without_truncation() {
        let many: Vec<String> = (0..40).map(|number| format!("alias-{number}")).collect();
        assert_eq!(
            aliases_of(vec![
                " GitHub-Work ".to_owned(),
                "github-work".to_owned(),
                "has space".to_owned(),
                "a/b".to_owned(),
                String::new(),
            ]),
            vec!["github-work".to_owned()]
        );
        assert_eq!(aliases_of(many).len(), 40);
    }

    #[test]
    fn a_token_is_one_word() {
        assert!(!has_stray_characters("ghp_abc123"));
        for bad in ["a b", "a\nb", "a\tb", "a\u{7}b"] {
            assert!(has_stray_characters(bad), "{bad:?}");
        }
    }
}
