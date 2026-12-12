//! The one HTTP client, for both forges.
//!
//! Everything a request needs besides its path lives here, so the two
//! adapters differ only in what they ask for:
//!
//! - **Authentication.** The token comes from the [`TokenSource`] on every
//!   request, goes into one header (`Authorization: Bearer` for GitHub,
//!   `PRIVATE-TOKEN` for GitLab) marked sensitive, and is never put in a URL,
//!   a log line, an error or a `Debug` text. Redirects are followed by hand,
//!   only for reads and only within the API's own origin, so a token is
//!   never sent anywhere else.
//! - **Pagination.** GitHub's `Link: rel="next"` and GitLab's `X-Next-Page`
//!   both reduce to a next page number, which is sent back to the same URL.
//! - **Conditional requests.** `If-None-Match` with a stored ETag, and a 304
//!   as a value rather than an error.
//! - **Rate limits.** `Retry-After`, GitHub's `x-ratelimit-*` headers and
//!   its secondary-limit replies are all one thing: a wait. A short wait is
//!   waited out and the request sent again; a long one is an error that
//!   says how long, and the host is held back until it passes.
//! - **Writes.** One at a time per host, with a gap after each (design §13).
//!   A write is sent again only when the forge said it didn't take it
//!   (a rate-limit reply). A timeout or a 5xx may have landed, so it is
//!   reported as unknown, never retried.
//! - **Errors.** Every failure becomes an `AppError` written for a person,
//!   with what the forge said about it, trimmed, and nothing else of the
//!   request.
//! - **Pictures.** An address from a description is none of the forge's
//!   business, so it is read with no token at all and no call to the token
//!   source (`bare`'s `fetch_unauthenticated`). Its redirects may leave
//!   the API's origin, since nothing secret goes with them, and every address,
//!   the first and each hop's, is vetted by the caller.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use lattice_core::application::ports::forge::RateLimited;
use lattice_core::domain::git_review::{ForgeHost, ForgeKind};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::http::public_only::PublicOnlyResolver;
use lattice_core::shared::http::{
    auth_header_map, loopback_client_builder, reqwest_client_builder,
};
use parking_lot::Mutex;
use reqwest::header::{HeaderMap, ACCEPT, CONTENT_TYPE, ETAG, IF_NONE_MATCH, LOCATION};
use reqwest::{Method, Response, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::time::{sleep_until, Instant};

use crate::failures::{self, clean, rate_limit_wait, server_message, DEFAULT_RATE_LIMIT_WAIT};
use crate::TokenSource;

/// How a forge's JSON is asked for.
pub(crate) const JSON: &str = "application/json";
/// GitHub's media type for JSON.
pub(crate) const GITHUB_JSON: &str = "application/vnd.github+json";

const GITHUB_API_VERSION: &str = "2022-11-28";
const USER_AGENT: &str = concat!("Lattice-Review/", env!("CARGO_PKG_VERSION"));

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// How much of an error's body is read to find what the forge said.
const ERROR_BODY_LIMIT: u64 = 16 * 1024;
/// The most JSON read for one answer.
const JSON_BODY_LIMIT: u64 = 64 * 1024 * 1024;
/// The most JSON read across the pages of one list. A list is held whole, so
/// a limit a page at a time (dozens of pages of up to 64 MiB) would be
/// gigabytes: past this a list stops after the page that took it there, and
/// says it has more, as it does at its page limit.
const PAGES_BODY_LIMIT: u64 = 64 * 1024 * 1024;
/// How many redirects a read follows.
pub(crate) const MAX_REDIRECTS: u32 = 3;
/// How many times a request goes again after a rate-limit reply.
const MAX_RATE_LIMIT_RETRIES: u32 = 2;
/// How the client paces itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pacing {
    /// The pause after one write to a host before the next goes out.
    pub write_gap: Duration,
    /// The longest rate-limit wait to wait out; longer ones are an error.
    pub max_wait: Duration,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            write_gap: Duration::from_secs(1),
            max_wait: Duration::from_secs(30),
        }
    }
}

/// The answer to a request that carried an ETag.
#[derive(Debug)]
pub(crate) enum Conditional<T> {
    NotModified,
    Modified { value: T, etag: Option<String> },
}

/// Items from consecutive pages.
#[derive(Debug)]
pub(crate) struct Pages<T> {
    pub items: Vec<T>,
    /// The forge had another page past the limit asked for.
    pub more: bool,
    /// How many items the forge says the list holds in all, when it says
    /// (GitLab's `X-Total`; it leaves it out for very long lists).
    pub total: Option<u64>,
}

/// A body read up to a limit.
#[derive(Debug)]
pub(crate) struct Capped {
    pub bytes: Vec<u8>,
    /// The whole body fit under the limit.
    pub complete: bool,
    /// The size the forge declared, when it did.
    pub declared: Option<u64>,
}

struct Call<'a> {
    method: Method,
    url: Url,
    accept: &'a str,
    body: Option<Vec<u8>>,
    if_none_match: Option<&'a str>,
    write: bool,
}

pub(crate) struct ApiClient {
    host: ForgeHost,
    kind: ForgeKind,
    api_base: Url,
    read_only: bool,
    http: reqwest::Client,
    /// What `bare` reads a picture's address with: no token, and a resolver
    /// that refuses a name resolving to this machine or the person's network.
    pub(crate) pictures: reqwest::Client,
    tokens: Arc<dyn TokenSource>,
    pacing: Pacing,
    /// When the last write finished. Held across a write, so writes to this
    /// host go one at a time.
    writes: tokio::sync::Mutex<Option<Instant>>,
    /// Requests wait until this passes after the forge asked us to slow down.
    blocked_until: Mutex<Option<Instant>>,
    /// A picture may be served from this machine: only for a test, whose
    /// forge is here too (see [`Self::with_pictures_here`]).
    pictures_here: bool,
}

impl fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiClient")
            .field("host", &self.host.as_str())
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl ApiClient {
    /// A client for the forge at `api_base`, for this crate's own tests, which
    /// may have a picture served from this machine; the app never does (see
    /// [`Self::with_pictures_here`]).
    #[cfg(test)]
    pub(crate) fn new(
        host: ForgeHost,
        kind: ForgeKind,
        api_base: &str,
        read_only: bool,
        tokens: Arc<dyn TokenSource>,
        pacing: Pacing,
    ) -> Result<Self> {
        Self::with_pictures_here(host, kind, api_base, read_only, tokens, pacing, true)
    }

    /// [`Self::new`], saying whether a picture may come from this machine
    /// when the forge's API is on it: a stranger's picture address is never
    /// let reach the person's own machine or network, except for a test that
    /// serves its pictures from the mock forge.
    pub(crate) fn with_pictures_here(
        host: ForgeHost,
        kind: ForgeKind,
        api_base: &str,
        read_only: bool,
        tokens: Arc<dyn TokenSource>,
        pacing: Pacing,
        pictures_here: bool,
    ) -> Result<Self> {
        let api_base = parse_api_base(&host, api_base)?;
        let here = is_loopback(&api_base);
        let builder = || {
            let base = if here {
                loopback_client_builder()
            } else {
                reqwest_client_builder()
            };
            base.user_agent(USER_AGENT)
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
                // Redirects are followed by hand (see `redirect_target`).
                .redirect(reqwest::redirect::Policy::none())
        };
        let unbuilt =
            |_| AppError::InternalError(format!("Lattice couldn't set up a connection to {host}"));
        let http = builder().build().map_err(unbuilt)?;
        // A self-hosted forge may be on the person's own network, but a
        // picture's host is a stranger's choice, even when the forge is on
        // this machine: a public-looking name that resolves to a private
        // address is refused, and no proxy is used, since a proxy is given
        // the name and resolves it itself, where the resolver never sees it.
        // Only a test, whose forge is on this machine, serves its pictures
        // from here too.
        let pictures_here = pictures_here && here;
        let pictures = if pictures_here {
            builder()
        } else {
            builder()
                .no_proxy()
                .dns_resolver(Arc::new(PublicOnlyResolver))
        };
        let pictures = pictures.build().map_err(unbuilt)?;
        Ok(Self {
            host,
            kind,
            api_base,
            read_only,
            http,
            pictures,
            tokens,
            pacing,
            writes: tokio::sync::Mutex::new(None),
            blocked_until: Mutex::new(None),
            pictures_here,
        })
    }

    pub(crate) fn host(&self) -> &ForgeHost {
        &self.host
    }

    pub(crate) fn read_only(&self) -> bool {
        self.read_only
    }

    /// Whether a picture may be served from this machine: only for a test,
    /// whose forge is here too. In the app, whatever the forge's own address
    /// is, a picture's never may be: its address is a stranger's.
    pub(crate) fn is_on_this_machine(&self) -> bool {
        self.pictures_here
    }

    // --- URLs ---------------------------------------------------------

    /// The API's URL for a path given as segments. Each segment is encoded
    /// whole, so a project's `group/project` becomes `group%2Fproject` and
    /// a file name can't climb out of its place; `.` and `..` are dropped.
    pub(crate) fn url(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.api_base.clone();
        url.path_segments_mut()
            .map_err(|()| self.bad_address())?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    /// [`Self::url`] with a query string.
    pub(crate) fn url_with(&self, segments: &[&str], query: &[(&str, &str)]) -> Result<Url> {
        let mut url = self.url(segments)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    /// GitHub's GraphQL endpoint: `/graphql` beside the REST root, or
    /// `/api/graphql` for an Enterprise server whose REST root is
    /// `/api/v3`.
    pub(crate) fn graphql_url(&self) -> Result<Url> {
        let mut url = self.api_base.clone();
        let path = url.path().trim_end_matches('/').to_owned();
        let root = path
            .strip_suffix("/api/v3")
            .map(|root| format!("{root}/api"));
        url.set_path(&format!("{}/graphql", root.as_deref().unwrap_or(&path)));
        Ok(url)
    }

    fn bad_address(&self) -> AppError {
        AppError::InvalidConfig(format!(
            "The API address saved for {} can't be used",
            self.host
        ))
    }

    // --- Reads --------------------------------------------------------

    pub(crate) async fn get_json<T: DeserializeOwned>(&self, url: Url) -> Result<T> {
        let response = self
            .execute(&self.get_call(url, self.accept(), None))
            .await?;
        self.read_json(response).await
    }

    /// A read that sends `seen` as `If-None-Match`.
    pub(crate) async fn get_json_etag<T: DeserializeOwned>(
        &self,
        url: Url,
        seen: Option<&str>,
    ) -> Result<Conditional<T>> {
        let response = self
            .execute(&self.get_call(url, self.accept(), seen))
            .await?;
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(Conditional::NotModified);
        }
        let etag = etag_of(&response);
        let value = self.read_json(response).await?;
        Ok(Conditional::Modified { value, etag })
    }

    /// Every item of a paginated list, up to `max_pages` pages.
    pub(crate) async fn get_pages<T: DeserializeOwned>(
        &self,
        url: Url,
        max_pages: u32,
    ) -> Result<Pages<T>> {
        match self.get_pages_etag(url, None, max_pages).await? {
            Conditional::Modified { value, .. } => Ok(value),
            Conditional::NotModified => Err(AppError::InternalError(
                "A forge answered 'not modified' to a request that asked nothing of the kind"
                    .into(),
            )),
        }
    }

    /// [`Self::get_pages`], with `seen` sent for the first page. A 304 there
    /// means nothing changed, and no other page is asked for; otherwise the
    /// ETag returned is the first page's.
    pub(crate) async fn get_pages_etag<T: DeserializeOwned>(
        &self,
        url: Url,
        seen: Option<&str>,
        max_pages: u32,
    ) -> Result<Conditional<Pages<T>>> {
        self.get_pages_within(url, seen, max_pages, PAGES_BODY_LIMIT)
            .await
    }

    /// [`Self::get_pages_etag`] reading at most `body_limit` bytes of JSON in
    /// all, give or take the page that crosses it.
    async fn get_pages_within<T: DeserializeOwned>(
        &self,
        url: Url,
        seen: Option<&str>,
        max_pages: u32,
        body_limit: u64,
    ) -> Result<Conditional<Pages<T>>> {
        let mut items: Vec<T> = Vec::new();
        let mut read = 0u64;
        let mut etag = None;
        let mut total = None;
        let mut fetched = 0u32;
        let mut page_url = url.clone();
        loop {
            let first = fetched == 0;
            let call = self.get_call(
                page_url.clone(),
                self.accept(),
                if first { seen } else { None },
            );
            let response = self.execute(&call).await?;
            if response.status() == StatusCode::NOT_MODIFIED {
                return Ok(Conditional::NotModified);
            }
            if first {
                etag = etag_of(&response);
                total = response
                    .headers()
                    .get("x-total")
                    .and_then(|total| total.to_str().ok())
                    .and_then(|total| total.trim().parse::<u64>().ok());
            }
            let next = self.next_page(response.headers());
            let (mut batch, size): (Vec<T>, u64) = self.read_json_counted(response).await?;
            items.append(&mut batch);
            read = read.saturating_add(size);
            fetched += 1;
            let Some(next) = next else {
                return Ok(Conditional::Modified {
                    value: Pages {
                        items,
                        more: false,
                        total,
                    },
                    etag,
                });
            };
            if fetched >= max_pages || read >= body_limit {
                return Ok(Conditional::Modified {
                    value: Pages {
                        items,
                        more: true,
                        total,
                    },
                    etag,
                });
            }
            page_url = with_page(&url, next);
        }
    }

    /// A body, read up to `max_bytes`.
    pub(crate) async fn get_capped(
        &self,
        url: Url,
        accept: &str,
        max_bytes: u64,
    ) -> Result<Capped> {
        let response = self.execute(&self.get_call(url, accept, None)).await?;
        let declared = response.content_length();
        let (bytes, complete) = read_capped(response, max_bytes)
            .await
            .map_err(|error| self.transport_error(&error))?;
        Ok(Capped {
            bytes,
            complete,
            declared,
        })
    }

    /// The headers of a `HEAD` request.
    pub(crate) async fn head(&self, url: Url) -> Result<HeaderMap> {
        let call = Call {
            method: Method::HEAD,
            url,
            accept: JSON,
            body: None,
            if_none_match: None,
            write: false,
        };
        Ok(self.execute(&call).await?.headers().clone())
    }

    fn get_call<'a>(&self, url: Url, accept: &'a str, seen: Option<&'a str>) -> Call<'a> {
        Call {
            method: Method::GET,
            url,
            accept,
            body: None,
            if_none_match: seen,
            write: false,
        }
    }

    fn accept(&self) -> &'static str {
        match self.kind {
            ForgeKind::GitHub => GITHUB_JSON,
            ForgeKind::GitLab => JSON,
        }
    }

    // --- Writes -------------------------------------------------------

    /// Sends `body` as JSON with `method` and reads the JSON answer.
    pub(crate) async fn send_json<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        method: Method,
        url: Url,
        body: &B,
    ) -> Result<T> {
        let response = self.execute(&self.write_call(method, url, body)?).await?;
        self.read_json(response).await
    }

    /// Sends `body` as JSON with `method` and ignores any answer's content.
    pub(crate) async fn send_json_ignoring_reply<B: Serialize + ?Sized>(
        &self,
        method: Method,
        url: Url,
        body: &B,
    ) -> Result<()> {
        self.execute(&self.write_call(method, url, body)?).await?;
        Ok(())
    }

    fn write_call<B: Serialize + ?Sized>(
        &self,
        method: Method,
        url: Url,
        body: &B,
    ) -> Result<Call<'static>> {
        let body = serde_json::to_vec(body).map_err(|error| {
            AppError::InternalError(format!("A request body could not be written: {error}"))
        })?;
        Ok(Call {
            method,
            url,
            accept: self.accept(),
            body: Some(body),
            if_none_match: None,
            write: true,
        })
    }

    /// A GraphQL query. Reads go straight out; see [`Self::graphql_mutation`].
    pub(crate) async fn graphql_query<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
    ) -> Result<T> {
        self.graphql(query, variables, false).await
    }

    /// A GraphQL mutation, which is a write: one at a time, with the gap.
    pub(crate) async fn graphql_mutation<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
    ) -> Result<T> {
        self.graphql(query, variables, true).await
    }

    async fn graphql<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: &serde_json::Value,
        write: bool,
    ) -> Result<T> {
        let url = self.graphql_url()?;
        let body = serde_json::json!({ "query": query, "variables": variables });
        let mut limited = 0u32;
        loop {
            let mut call = self.write_call(Method::POST, url.clone(), &body)?;
            call.write = write;
            let response = self.execute(&call).await?;
            let headers = response.headers().clone();
            let envelope: GraphqlEnvelope<T> = self.read_json(response).await?;
            if let Some(error) = envelope.errors.first() {
                if error.kind.as_deref() == Some("RATE_LIMITED") {
                    // GraphQL says it with a 200 and an error, but sends the
                    // same headers a 429 would, so the wait is read the same
                    // way. Nothing was done, so a short wait is waited out and
                    // the request goes again, even a mutation.
                    let wait = rate_limit_wait(
                        StatusCode::TOO_MANY_REQUESTS,
                        &headers,
                        Some(error.message.as_str()),
                    )
                    .unwrap_or(DEFAULT_RATE_LIMIT_WAIT);
                    self.block_for(wait);
                    if limited < MAX_RATE_LIMIT_RETRIES && wait <= self.pacing.max_wait {
                        limited += 1;
                        continue;
                    }
                    return Err(RateLimited {
                        kind: self.kind,
                        retry_after: Some(wait),
                    }
                    .into());
                }
                return Err(self.graphql_error(error));
            }
            return envelope.data.ok_or_else(|| {
                AppError::Parsing(format!(
                    "{} answered without the data Lattice asked for",
                    self.kind.display_name()
                ))
            });
        }
    }

    fn graphql_error(&self, error: &GraphqlError) -> AppError {
        let said = clean(&error.message);
        match error.kind.as_deref() {
            Some("NOT_FOUND") => self.status_error(StatusCode::NOT_FOUND, Some(&said), false),
            Some("FORBIDDEN" | "INSUFFICIENT_SCOPES") => {
                self.status_error(StatusCode::FORBIDDEN, Some(&said), false)
            }
            _ => AppError::Other(format!(
                "{} couldn't do that: {said}",
                self.kind.display_name()
            )),
        }
    }

    // --- The one place a request goes out -----------------------------

    async fn execute(&self, call: &Call<'_>) -> Result<Response> {
        if !call.write {
            return self.dispatch(call).await;
        }
        if self.read_only {
            return Err(AppError::HttpStatus {
                status: 403,
                message: format!(
                    "{} is set to read-only in Settings, so Lattice won't publish to it.",
                    self.host
                ),
            });
        }
        // One write at a time, and a gap after it. The lock is held until the
        // write is over, and the gap is measured from when it ended.
        let mut last_write = self.writes.lock().await;
        if let Some(finished) = *last_write {
            sleep_until(finished + self.pacing.write_gap).await;
        }
        let outcome = self.dispatch(call).await;
        *last_write = Some(Instant::now());
        outcome
    }

    /// Sends the call, waiting out a rate limit that is short enough.
    async fn dispatch(&self, call: &Call<'_>) -> Result<Response> {
        let mut url = call.url.clone();
        let mut limited = 0u32;
        let mut redirected = 0u32;
        loop {
            self.wait_out_block().await?;
            let response = self.send_once(call, &url).await?;
            let status = response.status();
            if status.is_success() || status == StatusCode::NOT_MODIFIED {
                return Ok(response);
            }
            if status.is_redirection() {
                url = self.redirect_target(call, &url, &response, redirected)?;
                redirected += 1;
                continue;
            }
            let headers = response.headers().clone();
            let body = read_capped(response, ERROR_BODY_LIMIT)
                .await
                .map(|(body, _)| body)
                .unwrap_or_default();
            let said = server_message(&body);
            if let Some(wait) = rate_limit_wait(status, &headers, said.as_deref()) {
                self.block_for(wait);
                if limited < MAX_RATE_LIMIT_RETRIES && wait <= self.pacing.max_wait {
                    limited += 1;
                    continue;
                }
                return Err(RateLimited {
                    kind: self.kind,
                    retry_after: Some(wait),
                }
                .into());
            }
            return Err(self.status_error(status, said.as_deref(), call.write));
        }
    }

    async fn send_once(&self, call: &Call<'_>, url: &Url) -> Result<Response> {
        let mut request = self
            .http
            .request(call.method.clone(), url.clone())
            .headers(self.auth_headers().await?)
            .header(ACCEPT, call.accept);
        if self.kind == ForgeKind::GitHub {
            request = request.header("X-GitHub-Api-Version", GITHUB_API_VERSION);
        }
        if let Some(seen) = call.if_none_match {
            request = request.header(IF_NONE_MATCH, seen);
        }
        if let Some(body) = &call.body {
            request = request.header(CONTENT_TYPE, JSON).body(body.clone());
        }
        tracing::debug!(
            host = %self.host,
            method = %call.method,
            path = %url.path(),
            "forge request"
        );
        let response = request
            .send()
            .await
            .map_err(|error| self.transport_error(&error))?;
        tracing::debug!(host = %self.host, status = response.status().as_u16(), "forge response");
        Ok(response)
    }

    /// The header that carries the token, built fresh from the token source.
    /// The value is marked sensitive, and nothing here echoes it.
    async fn auth_headers(&self) -> Result<HeaderMap> {
        let token = self
            .tokens
            .token(&self.host)
            .await?
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty())
            .ok_or_else(|| AppError::HttpStatus {
                status: 401,
                message: format!(
                    "Add an access token for {} in Settings, Review, Code hosts to use it.",
                    self.host
                ),
            })?;
        let (name, value) = match self.kind {
            ForgeKind::GitHub => ("Authorization", format!("Bearer {token}")),
            ForgeKind::GitLab => ("PRIVATE-TOKEN", token),
        };
        auth_header_map(name, &value).map_err(|_| AppError::HttpStatus {
            status: 401,
            message: format!(
                "The access token saved for {} has a character a token can't have. Paste it again in Settings.",
                self.host
            ),
        })
    }

    /// Where a redirect goes, if a read may follow it: three hops at most, and
    /// only to the API's own origin. A write never follows one, since a
    /// redirected `POST` may be turned into a `GET`.
    fn redirect_target(
        &self,
        call: &Call<'_>,
        from: &Url,
        response: &Response,
        done: u32,
    ) -> Result<Url> {
        let moved = || {
            AppError::HttpStatus {
            status: response.status().as_u16(),
            message: format!(
                "{} sent Lattice to another address. Check the API address saved for {} in Settings.",
                self.kind.display_name(),
                self.host
            ),
        }
        };
        if call.write || done >= MAX_REDIRECTS {
            return Err(moved());
        }
        let target = response
            .headers()
            .get(LOCATION)
            .and_then(|location| location.to_str().ok())
            .and_then(|location| from.join(location).ok())
            .ok_or_else(moved)?;
        if target.origin() != self.api_base.origin() {
            return Err(moved());
        }
        Ok(target)
    }

    // --- Rate limits --------------------------------------------------

    /// Holds a request back while the host is asking us to slow down, or
    /// refuses it when the wait is longer than is worth waiting.
    async fn wait_out_block(&self) -> Result<()> {
        let blocked = *self.blocked_until.lock();
        let Some(until) = blocked else {
            return Ok(());
        };
        let now = Instant::now();
        if until <= now {
            return Ok(());
        }
        let remaining = until - now;
        if remaining > self.pacing.max_wait {
            return Err(RateLimited {
                kind: self.kind,
                retry_after: Some(remaining),
            }
            .into());
        }
        sleep_until(until).await;
        Ok(())
    }

    fn block_for(&self, wait: Duration) {
        let until = Instant::now() + wait;
        let mut slot = self.blocked_until.lock();
        if (*slot).is_none_or(|current| until > current) {
            *slot = Some(until);
        }
    }

    // --- Reading answers ----------------------------------------------

    async fn read_json<T: DeserializeOwned>(&self, response: Response) -> Result<T> {
        self.read_json_counted(response)
            .await
            .map(|(value, _)| value)
    }

    /// [`Self::read_json`], with how many bytes the answer was.
    async fn read_json_counted<T: DeserializeOwned>(&self, response: Response) -> Result<(T, u64)> {
        let (body, complete) = read_capped(response, JSON_BODY_LIMIT)
            .await
            .map_err(|error| self.transport_error(&error))?;
        if !complete {
            return Err(AppError::Parsing(format!(
                "{} answered with more than Lattice can read at once",
                self.kind.display_name()
            )));
        }
        let size = u64::try_from(body.len()).unwrap_or(u64::MAX);
        let value = serde_json::from_slice(&body).map_err(|error| {
            tracing::debug!(%error, "a forge answer could not be read");
            AppError::Parsing(format!(
                "{} sent an answer Lattice couldn't read",
                self.kind.display_name()
            ))
        })?;
        Ok((value, size))
    }

    /// The page after this one, from whichever header the forge uses.
    fn next_page(&self, headers: &HeaderMap) -> Option<u32> {
        match self.kind {
            ForgeKind::GitHub => headers
                .get("link")
                .and_then(|link| link.to_str().ok())
                .and_then(next_page_from_link),
            ForgeKind::GitLab => headers
                .get("x-next-page")
                .and_then(|page| page.to_str().ok())
                .and_then(|page| page.trim().parse().ok()),
        }
    }

    // --- Errors -------------------------------------------------------

    /// What a failure to reach the forge, or to finish reading from it, means
    /// to the person. Never the URL, never a header.
    fn transport_error(&self, error: &reqwest::Error) -> AppError {
        let forge = self.kind.display_name();
        if error.is_timeout() {
            AppError::Network(format!(
                "{forge} didn't answer in time. If this was a post, check whether it went through before trying again"
            ))
        } else if error.is_connect() {
            AppError::Network(format!(
                "Lattice couldn't reach {}. Check the connection and the host's address in Settings",
                self.host
            ))
        } else {
            AppError::Network(format!(
                "The connection to {} broke. If this was a post, check whether it went through before trying again",
                self.host
            ))
        }
    }

    /// An error status as a message for the person (see
    /// [`failures::status_error`]).
    pub(crate) fn status_error(
        &self,
        status: StatusCode,
        said: Option<&str>,
        write: bool,
    ) -> AppError {
        failures::status_error(self.kind, &self.host, status, said, write)
    }
}

// --- Free helpers -----------------------------------------------------

/// The API address of a host, checked: https (plain http only to this
/// machine), no user name or password, no query.
pub(crate) fn parse_api_base(host: &ForgeHost, api_base: &str) -> Result<Url> {
    let refuse = |why: &str| AppError::InvalidConfig(format!("The API address for {host} {why}"));
    let mut url = Url::parse(api_base.trim()).map_err(|_| refuse("isn't a web address"))?;
    if url.cannot_be_a_base() || url.host_str().is_none() {
        return Err(refuse("isn't a web address"));
    }
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        _ => return Err(refuse("must start with https://")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refuse("must not hold a user name or password"));
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// An address on this machine, which no proxy reaches.
pub(crate) fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn etag_of(response: &Response) -> Option<String> {
    response
        .headers()
        .get(ETAG)
        .and_then(|etag| etag.to_str().ok())
        .map(str::to_owned)
}

/// `url` with its `page` query parameter set to `page`.
pub(crate) fn with_page(url: &Url, page: u32) -> Url {
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "page")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let mut next = url.clone();
    next.set_query(None);
    {
        let mut pairs = next.query_pairs_mut();
        pairs.extend_pairs(
            kept.iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        );
        pairs.append_pair("page", &page.to_string());
    }
    next
}

/// The `page` number of the `rel="next"` link in a `Link` header.
pub(crate) fn next_page_from_link(header: &str) -> Option<u32> {
    let mut rest = header;
    while let Some(start) = rest.find('<') {
        let after = rest.get(start + 1..)?;
        let end = after.find('>')?;
        let target = after.get(..end)?;
        let tail = after.get(end + 1..)?;
        let params_end = tail.find('<').unwrap_or(tail.len());
        let params = tail.get(..params_end)?.to_ascii_lowercase();
        if params.contains("rel=\"next\"") || params.contains("rel=next") {
            let target = Url::parse(target).ok()?;
            return target
                .query_pairs()
                .find(|(name, _)| name == "page")
                .and_then(|(_, page)| page.parse().ok());
        }
        rest = tail.get(params_end..)?;
    }
    None
}

/// The body of `response`, at most `limit` bytes of it, and whether it all
/// fit.
pub(crate) async fn read_capped(
    mut response: Response,
    limit: u64,
) -> std::result::Result<(Vec<u8>, bool), reqwest::Error> {
    let mut body: Vec<u8> = Vec::new();
    loop {
        let Some(chunk) = response.chunk().await? else {
            return Ok((body, true));
        };
        let held = u64::try_from(body.len()).unwrap_or(u64::MAX);
        let room = limit.saturating_sub(held);
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        if chunk.len() > room {
            body.extend_from_slice(chunk.get(..room).unwrap_or_default());
            return Ok((body, false));
        }
        body.extend_from_slice(&chunk);
    }
}

#[derive(Deserialize)]
struct GraphqlEnvelope<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Deserialize)]
struct GraphqlError {
    #[serde(default)]
    message: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
