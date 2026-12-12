//! Pictures from outside hosts, for the page to show.
//!
//! A description or a comment may point at a picture on any host, and the
//! page never contacts an outside host itself (design §13), so the backend
//! fetches what it shows. That makes this the one place a stranger's address
//! is opened, so the address and the answer are both treated as hostile:
//!
//! - **The address** is `https`, with no user name or password, and names its
//!   host with a name that could be public: not a number, not `localhost`,
//!   not a name only a local network knows. Plain `http` and a number are
//!   allowed to this machine only in the crate's own tests, which serve a
//!   picture from a forge on this machine. A redirect's target is held to the
//!   same rules, and a name that resolves to this machine or the person's
//!   network is refused when it is looked up (`PublicOnlyResolver`), so a
//!   public-looking name can't rebind to one. No proxy is used, since a proxy
//!   resolves the name itself.
//! - **The request** carries no token (see
//!   [`ApiClient::fetch_unauthenticated`]), since a picture's host is not
//!   the forge.
//! - **The answer** must be a PNG, JPEG, GIF or WebP by its first bytes, and
//!   what its `Content-Type` says must not contradict that: an SVG can carry
//!   script, so it is not a picture here, and neither is a page of HTML that
//!   starts with picture-like bytes. The type returned is the one the bytes
//!   have, not the one the host claimed.
//! - **The size** has a limit the caller chooses. A longer picture is
//!   refused, never cut, since half a picture is not the picture.

use lattice_core::application::ports::forge::RemoteImage;
use lattice_core::shared::error::{AppError, Result};
use reqwest::Url;

use crate::client::{is_loopback, ApiClient};

/// What is asked for: the four kinds a picture is returned as.
const ACCEPT_PICTURES: &str = "image/png,image/jpeg,image/gif,image/webp";

/// How a name that only a local network knows ends.
const LOCAL_SUFFIXES: [&str; 4] = [".local", ".localhost", ".internal", ".lan"];

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG: &[u8] = b"\xFF\xD8\xFF";
const GIF_87A: &[u8] = b"GIF87a";
const GIF_89A: &[u8] = b"GIF89a";
const RIFF: &[u8] = b"RIFF";
const WEBP: &[u8] = b"WEBP";

/// The picture at `url`, at most `limit` bytes of it.
pub(crate) async fn fetch(client: &ApiClient, url: &str, limit: u64) -> Result<RemoteImage> {
    if limit == 0 {
        return Err(AppError::InvalidInput(
            "No room was allowed for that picture, so it wasn't loaded.".to_owned(),
        ));
    }
    let url = Url::parse(url).map_err(|_| refused_address())?;
    let on_this_machine = client.is_on_this_machine();
    // One byte past the limit, so that a picture over it is known to be.
    let (body, content_type) = client
        .fetch_unauthenticated(url, ACCEPT_PICTURES, limit.saturating_add(1), |address| {
            check_address(address, on_this_machine)
        })
        .await?;
    let read = u64::try_from(body.bytes.len()).unwrap_or(u64::MAX);
    if body.declared.is_some_and(|size| size > limit) || !body.complete || read > limit {
        return Err(too_large(limit));
    }
    if body.bytes.is_empty() || !leaves_room_for_a_picture(content_type.as_deref()) {
        return Err(not_a_picture());
    }
    let media_type = sniff(&body.bytes).ok_or_else(not_a_picture)?;
    Ok(RemoteImage {
        media_type: media_type.to_owned(),
        bytes: body.bytes,
    })
}

/// Whether a picture may be asked of `url`. `on_this_machine` is whether the
/// forge's own API is, which is what lets an address on this machine through.
fn check_address(url: &Url, on_this_machine: bool) -> Result<()> {
    let here = on_this_machine && is_loopback(url);
    let host_allowed = match url.host() {
        None => false,
        // `localhost` is a name for this machine, so it is a local name here
        // even when a number for this machine would pass.
        Some(url::Host::Domain(name)) => could_be_public(name),
        Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => here,
    };
    let scheme_allowed = match url.scheme() {
        "https" => true,
        "http" => here,
        _ => false,
    };
    let anonymous = url.username().is_empty() && url.password().is_none();
    if host_allowed && scheme_allowed && anonymous {
        Ok(())
    } else {
        Err(refused_address())
    }
}

/// Whether a host name could be one the whole internet knows. A single label
/// and the endings a local network uses are not: opening one would reach into
/// the person's own network.
fn could_be_public(name: &str) -> bool {
    // `printer.local.` is the same name as `printer.local`.
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    name.contains('.') && !LOCAL_SUFFIXES.iter().any(|ending| name.ends_with(ending))
}

/// Whether the `Content-Type` an answer carried allows a picture: none, a
/// stream of bytes (many hosts name nothing better), or an image type that
/// isn't SVG. The first bytes still decide which picture it is.
fn leaves_room_for_a_picture(content_type: Option<&str>) -> bool {
    let Some(content_type) = content_type else {
        return true;
    };
    // `image/png; charset=binary` is `image/png`.
    let media = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match media.as_str() {
        "" | "application/octet-stream" | "binary/octet-stream" => true,
        other => other.starts_with("image/") && !other.starts_with("image/svg"),
    }
}

/// The picture type a body's first bytes give it, if it is one of the four.
fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(PNG) {
        Some("image/png")
    } else if bytes.starts_with(JPEG) {
        Some("image/jpeg")
    } else if bytes.starts_with(GIF_87A) || bytes.starts_with(GIF_89A) {
        Some("image/gif")
    } else if bytes.starts_with(RIFF) && bytes.get(8..12) == Some(WEBP) {
        Some("image/webp")
    } else {
        None
    }
}

fn refused_address() -> AppError {
    AppError::InvalidInput("That image address can't be loaded.".to_owned())
}

fn not_a_picture() -> AppError {
    AppError::InvalidInput("That address isn't a picture Lattice can show.".to_owned())
}

fn too_large(limit: u64) -> AppError {
    // Rounded up, so a limit under a KiB doesn't read as none.
    AppError::InvalidInput(format!(
        "That picture is larger than the {} KiB Lattice will load.",
        limit.div_ceil(1024)
    ))
}

#[cfg(test)]
#[path = "images_tests.rs"]
mod tests;
