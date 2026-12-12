use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::time::Duration;

use super::*;

#[test]
fn what_counts_as_a_rate_limit_and_how_long_to_wait() {
    let headers = |pairs: &[(&str, &str)]| {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    };
    let wait = |status: u16, pairs: &[(&str, &str)], said: Option<&str>| {
        rate_limit_wait(StatusCode::from_u16(status).unwrap(), &headers(pairs), said)
    };
    let secs = |n: u64| Some(Duration::from_secs(n));
    // A 429 is always one; its wait is Retry-After, else a minute.
    assert_eq!(wait(429, &[("retry-after", "7")], None), secs(7));
    assert_eq!(wait(429, &[], None), secs(60));
    // A 403 is one only when it says so.
    assert_eq!(wait(403, &[("retry-after", "3")], None), secs(3));
    assert_eq!(
        wait(403, &[], Some("You have exceeded a secondary rate limit.")),
        secs(60)
    );
    assert_eq!(wait(403, &[], Some("Abuse detection mechanism")), secs(60));
    assert_eq!(wait(403, &[("x-ratelimit-remaining", "0")], None), secs(60));
    assert_eq!(
        wait(
            403,
            &[],
            Some("Resource not accessible by personal access token")
        ),
        None
    );
    assert_eq!(wait(403, &[], None), None);
    // Other statuses are not.
    assert_eq!(wait(500, &[("retry-after", "3")], None), None);
    assert_eq!(wait(404, &[], Some("rate limit")), None);
    // No wait is believed past a day.
    assert_eq!(
        wait(429, &[("retry-after", "99999999999")], None),
        secs(86_400)
    );
    // A used-up limit waits until its reset.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let reset = (now + 100).to_string();
    let until_reset = wait(
        403,
        &[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", reset.as_str()),
        ],
        None,
    )
    .unwrap();
    assert!(
        until_reset >= Duration::from_secs(99) && until_reset <= Duration::from_secs(102),
        "{until_reset:?}"
    );
}

#[test]
fn what_a_forge_says_is_gathered_and_cleaned() {
    let said = |body: Value| server_message(body.to_string().as_bytes());
    assert_eq!(
        said(json!({ "message": "Not Found" })).as_deref(),
        Some("Not Found")
    );
    assert_eq!(
        said(json!({ "message": "Validation Failed", "errors": [{ "message": "bad line" }, "plain"] })).as_deref(),
        Some("Validation Failed; bad line; plain")
    );
    assert_eq!(
        said(json!({ "message": { "base": ["is invalid"] } })).as_deref(),
        Some("base is invalid")
    );
    assert_eq!(
        said(json!({ "error": "invalid_token", "error_description": "Token expired" })).as_deref(),
        Some("invalid_token; Token expired")
    );
    assert_eq!(said(json!({ "status": 1 })), None);
    assert_eq!(server_message(b"<html>"), None);
    assert_eq!(server_message(b""), None);

    assert_eq!(clean("  a \n\t b\u{0007}c  "), "a b c");
    let long = "x".repeat(400);
    let cut = clean(&long);
    assert_eq!(cut.chars().count(), 301);
    assert!(cut.ends_with('…'));
}
