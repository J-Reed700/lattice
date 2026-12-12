//! A picture's address, read with no token (design §13).
//!
//! The one request this crate makes that is not the forge's: an address from
//! a description or an avatar, on any host. It carries no `Authorization`
//! and no `PRIVATE-TOKEN`, never asks the token source, and may follow a
//! redirect to another origin, since nothing secret goes with it. What the
//! address is allowed to be is the caller's to say (`images`): every address,
//! the first and each hop's, is vetted before it is asked for.
//!
//! Failures are worded for a person and never hold the address, which may
//! carry a signed query, nor the forge's name, since the picture is not the
//! forge's.

use lattice_core::shared::error::{AppError, Result};
use reqwest::header::{ACCEPT, CONTENT_TYPE, LOCATION};
use reqwest::{Response, StatusCode, Url};

use crate::client::{read_capped, ApiClient, Capped, MAX_REDIRECTS};

impl ApiClient {
    /// A body from an address the caller vets, read up to `max_bytes`, with
    /// no token: nothing here asks the token source, and the request carries
    /// no `Authorization` or `PRIVATE-TOKEN`, so no address is trusted with
    /// what only the API may see.
    ///
    /// `vet` is asked of `url` and of every redirect's target before it is
    /// asked for. Redirects may leave the API's origin, three hops at most. The
    /// answer is the body, read as [`Self::get_capped`] reads one (a declared
    /// size already over `max_bytes` is not read at all, and says so by not
    /// being complete), with the `Content-Type` the answer named, if it did.
    /// Failures are written for a person and never hold the address.
    pub(crate) async fn fetch_unauthenticated(
        &self,
        url: Url,
        accept: &str,
        max_bytes: u64,
        vet: impl Fn(&Url) -> Result<()>,
    ) -> Result<(Capped, Option<String>)> {
        let mut url = url;
        let mut redirected = 0u32;
        loop {
            vet(&url)?;
            // No address, and no query a signed address carries, goes into
            // the log: only that a request went and what it was answered.
            let response = self
                .pictures
                .get(url.clone())
                .header(ACCEPT, accept)
                .send()
                .await
                .map_err(|error| bare_transport_error(&error))?;
            let status = response.status();
            tracing::debug!(status = status.as_u16(), "unauthenticated request");
            if status.is_redirection() {
                url = bare_redirect_target(&url, &response, redirected)?;
                redirected += 1;
                continue;
            }
            if !status.is_success() {
                return Err(bare_status_error(status));
            }
            let content_type = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let declared = response.content_length();
            if declared.is_some_and(|size| size > max_bytes) {
                let unread = Capped {
                    bytes: Vec::new(),
                    complete: false,
                    declared,
                };
                return Ok((unread, content_type));
            }
            let (bytes, complete) = read_capped(response, max_bytes)
                .await
                .map_err(|error| bare_transport_error(&error))?;
            let read = Capped {
                bytes,
                complete,
                declared,
            };
            return Ok((read, content_type));
        }
    }
}

/// What a failure to reach the host of a picture means to the person. Never
/// the address, which may carry a signed query, and never the forge's name,
/// since the picture is not the forge's.
fn bare_transport_error(error: &reqwest::Error) -> AppError {
    let message = if error.is_timeout() {
        "The site holding that picture didn't answer in time."
    } else if error.is_connect() {
        "Lattice couldn't reach the site holding that picture."
    } else {
        "The connection to the site holding that picture broke."
    };
    AppError::Network(message.to_owned())
}

/// An error status from the host of a picture, said for a person with the
/// status and nothing of the address.
fn bare_status_error(status: StatusCode) -> AppError {
    let code = status.as_u16();
    let message = match code {
        401 | 403 => format!("That picture isn't public, so Lattice can't show it (HTTP {code})."),
        404 | 410 => format!("That picture isn't there any more (HTTP {code})."),
        429 => format!(
            "The site holding that picture is asking Lattice to slow down (HTTP {code}). Try again in a moment."
        ),
        500..=599 => format!(
            "The site holding that picture had a problem (HTTP {code}). Try again in a moment."
        ),
        _ => format!("That picture couldn't be loaded (HTTP {code})."),
    };
    AppError::HttpStatus {
        status: code,
        message,
    }
}

/// Where a redirect from a picture's address goes: three hops at most, to any
/// address the caller's vetting then allows.
fn bare_redirect_target(from: &Url, response: &Response, done: u32) -> Result<Url> {
    let moved = || AppError::HttpStatus {
        status: response.status().as_u16(),
        message: "That picture's address sent Lattice on to an address it can't follow.".to_owned(),
    };
    if done >= MAX_REDIRECTS {
        return Err(moved());
    }
    response
        .headers()
        .get(LOCATION)
        .and_then(|location| location.to_str().ok())
        .and_then(|location| from.join(location).ok())
        .ok_or_else(moved)
}
