//! Pictures of the people on a code host, fetched by the backend (design
//! §13): the page never contacts a host, avatars included, so each picture
//! it shows is a data URL made here.
//!
//! Kept in memory only, a few at a time; a picture that can't be fetched is
//! left out, not retried until asked again, and never stops what it was shown
//! with.

use base64::Engine;
use lattice_core::application::ports::forge::{ForgeImagePort, RemoteImage};
use lattice_core::domain::git_review::{ForgeHost, ForgeKind};
use lru::LruCache;
use parking_lot::Mutex;
use std::num::NonZeroUsize;
use url::Url;

/// The largest avatar taken, in bytes. Asked at 64 pixels they are a few
/// kilobytes; this leaves room for a host that ignores the size.
const AVATAR_LIMIT: u64 = 256 * 1024;

/// The pictures kept at once.
const KEPT: usize = 128;

/// The size avatars are asked at, in pixels: they are drawn small.
const ASKED_PIXELS: &str = "64";

pub struct Avatars {
    kept: Mutex<LruCache<String, String>>,
}

impl Default for Avatars {
    fn default() -> Self {
        Self {
            kept: Mutex::new(LruCache::new(
                NonZeroUsize::new(KEPT).unwrap_or(NonZeroUsize::MIN),
            )),
        }
    }
}

impl Avatars {
    /// The picture at `url` as a data URL, from memory or fetched through
    /// `forge`; `None` when it can't be had.
    pub async fn data_url(
        &self,
        forge: &dyn ForgeImagePort,
        kind: ForgeKind,
        host: &ForgeHost,
        url: &str,
    ) -> Option<String> {
        let key = format!("{host}\u{0}{url}");
        if let Some(hit) = self.kept.lock().get(&key) {
            return Some(hit.clone());
        }
        let asked = sized(kind, url);
        let image = match forge.fetch_image(&asked, AVATAR_LIMIT).await {
            Ok(image) => image,
            Err(error) => {
                tracing::debug!(%error, %host, "An avatar could not be fetched");
                return None;
            }
        };
        let data = encode(&image);
        self.kept.lock().put(key, data.clone());
        Some(data)
    }
}

/// `image` as a data URL.
pub fn encode(image: &RemoteImage) -> String {
    format!(
        "data:{};base64,{}",
        image.media_type,
        base64::engine::general_purpose::STANDARD.encode(&image.bytes)
    )
}

/// `url` asking for a small picture, as each host's avatar addresses take
/// it. An address that can't be read is left as it is, and so is a signed
/// one: a host that signs the address (object storage behind a private
/// GitLab) signed it as it is, and one more parameter breaks the signature.
fn sized(kind: ForgeKind, url: &str) -> String {
    let Ok(mut parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let key = match kind {
        ForgeKind::GitHub => "s",
        ForgeKind::GitLab => "width",
    };
    if is_signed(&parsed) || parsed.query_pairs().any(|(name, _)| name == key) {
        return url.to_owned();
    }
    parsed.query_pairs_mut().append_pair(key, ASKED_PIXELS);
    parsed.into()
}

/// Whether the address carries what proves it was issued by the host: a
/// signature, a token or an expiry, under the names S3 (`X-Amz-Signature`),
/// Google (`X-Goog-Signature`), Azure (`sig`) and the like use.
fn is_signed(url: &Url) -> bool {
    url.query_pairs().any(|(name, _)| {
        let name = name.to_ascii_lowercase();
        name.contains("sig")
            || name.contains("token")
            || name.contains("expires")
            || name.starts_with("x-amz-")
            || name.starts_with("x-goog-")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_asked_at_the_size_each_host_takes() {
        assert_eq!(
            sized(ForgeKind::GitHub, "https://avatars.example/u/1?v=4"),
            "https://avatars.example/u/1?v=4&s=64"
        );
        assert_eq!(
            sized(ForgeKind::GitLab, "https://gitlab.example/uploads/a.png"),
            "https://gitlab.example/uploads/a.png?width=64"
        );
        assert_eq!(
            sized(ForgeKind::GitHub, "https://avatars.example/u/1?s=200"),
            "https://avatars.example/u/1?s=200",
            "a size the host already names stays"
        );
        assert_eq!(sized(ForgeKind::GitHub, "not a url"), "not a url");
    }

    #[test]
    fn a_signed_address_is_asked_for_exactly_as_it_was_given() {
        for signed in [
            "https://store.example/a.png?X-Amz-Signature=abc&X-Amz-Expires=60",
            "https://store.example/a.png?X-Goog-Algorithm=GOOG4&X-Goog-Credential=c",
            "https://store.example/a.png?sv=2024&sig=abc",
            "https://gitlab.example/uploads/a.png?token=abc",
            "https://cdn.example/a.png?Expires=1700000000&Key-Pair-Id=K",
        ] {
            assert_eq!(sized(ForgeKind::GitLab, signed), signed, "{signed}");
        }
    }

    #[test]
    fn a_picture_becomes_a_data_url_the_page_can_show_without_asking_anyone() {
        let image = RemoteImage {
            media_type: "image/png".to_owned(),
            bytes: vec![0x89, b'P', b'N', b'G'],
        };
        assert_eq!(encode(&image), "data:image/png;base64,iVBORw==");
    }
}
