//! What went wrong with a request, said for a person.
//!
//! A forge's refusal arrives as a status, some headers and a JSON body in
//! the forge's own words. This module reads the three: whether the reply
//! means "slow down" and for how long, what the forge said about it, and the
//! message Lattice shows. Nothing here sees a request, so no token can get
//! into what it makes.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lattice_core::domain::git_review::{ForgeHost, ForgeKind};
use lattice_core::shared::error::AppError;
use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::StatusCode;

/// What a rate limit with no stated wait is taken to mean (GitHub's own
/// advice for its secondary limits).
pub(crate) const DEFAULT_RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);
/// No wait a forge names is believed past a day.
const LONGEST_RATE_LIMIT_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// An error status as a message for the person. `said` is what the forge
/// said about it, already cleaned. A write that got a server error may
/// have landed, and the message says so.
pub(crate) fn status_error(
    kind: ForgeKind,
    host: &ForgeHost,
    status: StatusCode,
    said: Option<&str>,
    write: bool,
) -> AppError {
    let forge = kind.display_name();
    let because = said.map(|said| format!(": {said}")).unwrap_or_default();
    let code = status.as_u16();
    match code {
        401 => AppError::HttpStatus {
            status: code,
            message: format!(
                "{forge} didn't accept the access token for {host}. Replace it in Settings, Review, Code hosts."
            ),
        },
        403 => AppError::HttpStatus {
            status: code,
            message: format!(
                "{forge} says the token for {host} isn't allowed to do that{because}. Check its permissions in Settings, Review, Code hosts."
            ),
        },
        404 => AppError::HttpStatus {
            status: code,
            message: format!(
                "{forge} couldn't find that on {host}. It may not exist, or the token may not be able to see it."
            ),
        },
        409 => AppError::Conflict(format!(
            "{forge} says that conflicts with what is there now{because}"
        )),
        410 => AppError::HttpStatus {
            status: code,
            message: format!("{forge} says that has been removed from {host}."),
        },
        400 | 422 => AppError::HttpStatus {
            status: code,
            message: format!("{forge} rejected the request{because}."),
        },
        500..=599 if write => AppError::HttpStatus {
            status: code,
            message: format!(
                "{forge} had a problem on its side (HTTP {code}), so this may or may not have gone through. Refresh and check before posting it again."
            ),
        },
        500..=599 => AppError::HttpStatus {
            status: code,
            message: format!(
                "{forge} had a problem on its side (HTTP {code}). Try again in a moment."
            ),
        },
        _ => AppError::HttpStatus {
            status: code,
            message: format!("{forge} answered HTTP {code}{because}."),
        },
    }
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// The wait a rate-limit reply asks for, or `None` when `status` isn't one.
///
/// A 429 is. So is a 403 that carries a `Retry-After`, says its limit is used
/// up (`x-ratelimit-remaining: 0`), or names a rate limit or abuse
/// detection: GitHub answers its secondary limits that way. Any other 403
/// is a refusal, and says so. The wait is `Retry-After`, else the time until
/// `x-ratelimit-reset`, else a minute.
pub(crate) fn rate_limit_wait(
    status: StatusCode,
    headers: &HeaderMap,
    said: Option<&str>,
) -> Option<Duration> {
    let retry_after = header_text(headers, RETRY_AFTER.as_str())
        .and_then(|seconds| seconds.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    let exhausted =
        header_text(headers, "x-ratelimit-remaining").is_some_and(|left| left.trim() == "0");
    let names_a_limit = said.is_some_and(|said| {
        let said = said.to_ascii_lowercase();
        said.contains("rate limit") || said.contains("abuse")
    });
    let limited = status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN
            && (retry_after.is_some() || exhausted || names_a_limit));
    if !limited {
        return None;
    }
    let until_reset = || {
        let reset: u64 = header_text(headers, "x-ratelimit-reset")?
            .trim()
            .parse()
            .ok()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        Some(Duration::from_secs(
            reset.saturating_sub(now).saturating_add(1),
        ))
    };
    let wait = retry_after
        .or_else(|| if exhausted { until_reset() } else { None })
        .unwrap_or(DEFAULT_RATE_LIMIT_WAIT);
    Some(wait.min(LONGEST_RATE_LIMIT_WAIT))
}

/// What a forge said about an error, from its JSON body: `message`, `error`,
/// `error_description` and `errors`, gathered and cleaned. `None` when it
/// said nothing in words.
pub(crate) fn server_message(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let mut parts: Vec<String> = Vec::new();
    for key in ["message", "error", "error_description", "errors"] {
        if let Some(found) = value.get(key) {
            gather_text(&mut parts, found);
        }
    }
    parts.dedup();
    if parts.is_empty() {
        return None;
    }
    Some(clean(&parts.join("; ")))
}

fn gather_text(parts: &mut Vec<String>, value: &serde_json::Value) {
    match value {
        serde_json::Value::String(text) => parts.push(text.clone()),
        serde_json::Value::Array(items) => {
            for item in items {
                gather_text(parts, item);
            }
        }
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::String(message)) = fields.get("message") {
                parts.push(message.clone());
                return;
            }
            for (name, inner) in fields {
                let mut nested = Vec::new();
                gather_text(&mut nested, inner);
                parts.extend(nested.into_iter().map(|text| format!("{name} {text}")));
            }
        }
        _ => {}
    }
}

/// Text from a forge, safe to show: control characters gone, runs of
/// whitespace one space, at most 300 characters.
pub(crate) fn clean(text: &str) -> String {
    const LIMIT: usize = 300;
    let mut collapsed = String::new();
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()) {
        if word.is_empty() {
            continue;
        }
        if !collapsed.is_empty() {
            collapsed.push(' ');
        }
        collapsed.push_str(word);
    }
    if collapsed.chars().count() > LIMIT {
        let mut cut: String = collapsed.chars().take(LIMIT).collect();
        cut.push('…');
        return cut;
    }
    collapsed
}

#[cfg(test)]
#[path = "failures_tests.rs"]
mod tests;
