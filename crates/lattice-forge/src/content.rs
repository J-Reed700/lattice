//! File content from a forge as a repository would give it.
//!
//! A forge hands over bytes; Review wants what the git adapter gives for a
//! blob: text with a BOM stripped, a flag when it wasn't UTF-8, the line
//! ending it uses, a binary or too-large marker instead of text, and git's
//! blob id for it. The rules are the git adapter's (design §6.6, §11.4), so
//! a file reads the same wherever it comes from, and a viewed mark, a cached
//! diff or an anchor made on one source holds on the other.
//!
//! [`read_text`] is the one read both adapters make: the cache first, then
//! the forge's content endpoint under the size limit, then decoding.

use std::sync::Arc;

use lattice_core::application::ports::git_repository::{FileText, LineEnding, ReadLimits};
use lattice_core::domain::git_review::{line_count, BlobId, ObjectFormat};
use lattice_core::shared::error::{AppError, Result};
use reqwest::Url;

use crate::cache::{ContentCache, ContentKey};
use crate::client::ApiClient;

/// How much of a file is looked at for a NUL byte, as git does.
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// `bytes` as a file's text under `limits`, with the `id` of what was read.
///
/// `bytes` may be the start of a longer file, cut one byte past the limit;
/// `total` is the file's true size when the forge said it. Past the limit
/// there is no text, and `size` is the true size if known, else at least how
/// much was read.
pub(crate) fn decode(
    bytes: &[u8],
    total: Option<u64>,
    limits: &ReadLimits,
    id: BlobId,
) -> FileText {
    let read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let size = total.unwrap_or(read).max(read);
    let sniffed = bytes.get(..BINARY_SNIFF_BYTES).unwrap_or(bytes);
    let binary = sniffed.contains(&0);
    if size > limits.max_bytes || binary {
        return FileText {
            text: None,
            binary,
            too_large: size > limits.max_bytes,
            lossy: false,
            line_ending: LineEnding::default(),
            line_count: 0,
            size,
            id,
        };
    }
    let body = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let (text, lossy) = match std::str::from_utf8(body) {
        Ok(text) => (text.to_owned(), false),
        Err(_) => (String::from_utf8_lossy(body).into_owned(), true),
    };
    FileText {
        line_ending: line_ending_of(&text),
        line_count: line_count(&text),
        text: Some(text),
        binary: false,
        too_large: false,
        lossy,
        size,
        id,
    }
}

/// One file as text: from the cache if it holds it, else from `url` with
/// `accept`, read up to one byte past the limit so that a file over it is
/// known to be.
///
/// The file is asked of this forge only if `key` names its host: a read of
/// another host's project is refused, not sent here and cached under a name
/// that isn't this host's. What was read is kept when all of it was read and
/// it fits the limit.
///
/// `id` on the result is git's blob id of the whole file when the whole file
/// was read. A file only partly read (it is over the limit) has no id
/// Lattice could compute, so it gets [`unread_id`]: stable for that file at
/// that commit and different from every object id.
pub(crate) async fn read_text(
    client: &ApiClient,
    cache: &Arc<ContentCache>,
    key: ContentKey,
    url: Url,
    accept: &str,
    limits: &ReadLimits,
) -> Result<FileText> {
    if key.host != client.host().as_str() {
        return Err(AppError::InvalidInput(format!(
            "That project is on {}, not {}",
            key.host,
            client.host()
        )));
    }
    let format = key.commit.format();
    let limits = *limits;
    if let Some(bytes) = cache.get(key.clone()).await {
        return decoded(move || {
            let id = git_blob_id(&bytes, format)?;
            Ok(decode(&bytes, None, &limits, id))
        })
        .await;
    }
    let read = client
        .get_capped(url, accept, limits.max_bytes.saturating_add(1))
        .await?;
    if !read.complete {
        let size = read.declared.unwrap_or(0);
        let id = unread_id(&key, size)?;
        return Ok(decode(&read.bytes, read.declared, &limits, id));
    }
    let (text, id, bytes) = decoded(move || {
        let id = git_blob_id(&read.bytes, format)?;
        let text = decode(&read.bytes, read.declared, &limits, id.clone());
        Ok((text, id, read.bytes))
    })
    .await?;
    if !text.too_large {
        cache.put(key, id, bytes).await;
    }
    Ok(text)
}

/// Runs `work`, which hashes and decodes a file of up to megabytes, on the
/// blocking pool: it is no work for an async worker, which a slow read would
/// hold up for every other request.
async fn decoded<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::InternalError(format!("Reading a file stopped: {error}")))?
}

/// Which line ending a text uses: `\n` (or no line break at all), `\r\n` for
/// every break, or a mixture.
fn line_ending_of(text: &str) -> LineEnding {
    let (mut breaks, mut crlf, mut previous) = (0usize, 0usize, 0u8);
    for byte in text.bytes() {
        if byte == b'\n' {
            breaks += 1;
            if previous == b'\r' {
                crlf += 1;
            }
        }
        previous = byte;
    }
    if crlf == 0 {
        LineEnding::Lf
    } else if crlf == breaks {
        LineEnding::CrLf
    } else {
        LineEnding::Mixed
    }
}

/// The id git gives `bytes` as a blob: the hash of `blob <len>\0` and the
/// bytes, in the repository's object format.
pub(crate) fn git_blob_id(bytes: &[u8], format: ObjectFormat) -> Result<BlobId> {
    let header = format!("blob {}\0", bytes.len());
    hash_to_id(format, &[header.as_bytes(), bytes])
}

/// The id of a file that was only partly read, so git's hash of it can't be
/// had: a hash of where it is and how big the forge said it was, in the
/// repository's object format. Its preimage is not a git object (git hashes a
/// `blob <len>\0` header first, this starts with a tag), so it never equals
/// the id of any real file, and it is the same each time for the same file.
pub(crate) fn unread_id(key: &ContentKey, size: u64) -> Result<BlobId> {
    let place = format!(
        "{}\0{}\0{}\0{}\0{size}",
        key.host, key.project, key.commit, key.path
    );
    hash_to_id(
        key.commit.format(),
        &[b"lattice-forge unread file\0", place.as_bytes()],
    )
}

fn hash_to_id(format: ObjectFormat, parts: &[&[u8]]) -> Result<BlobId> {
    let hex = match format {
        ObjectFormat::Sha1 => {
            let mut hasher = sha1_smol::Sha1::new();
            for part in parts {
                hasher.update(part);
            }
            hasher.digest().to_string()
        }
        ObjectFormat::Sha256 => {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            for part in parts {
                hasher.update(part);
            }
            hex::encode(hasher.finalize())
        }
    };
    BlobId::parse(&hex).map_err(|error| AppError::InternalError(error.to_string()))
}

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
