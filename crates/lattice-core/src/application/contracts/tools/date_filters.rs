//! The date filters a model sends with a document search.

use crate::shared::persistence::timestamps::parse_db_timestamp;
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Map, Value};

/// Rewrites `date_from` and `date_to` as UTC RFC 3339, the form the search
/// contracts read. Models also send a bare date (`2026-01-31`, which as an end
/// covers that whole day), a time with no zone, and an empty text for no
/// filter. A value that is none of these is left for validation to refuse.
pub fn normalize_date_filters(arguments: &mut Map<String, Value>) {
    normalize(arguments, "date_from", (0, 0, 0));
    normalize(arguments, "date_to", (23, 59, 59));
}

fn normalize(arguments: &mut Map<String, Value>, key: &str, time_of_day: (u32, u32, u32)) {
    let Some(value) = arguments.get(key).and_then(Value::as_str).map(str::trim) else {
        return;
    };
    if value.is_empty() {
        arguments.remove(key);
        return;
    }
    let parsed = parse_db_timestamp(value).ok().or_else(|| {
        let (hour, minute, second) = time_of_day;
        NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(hour, minute, second)
            .map(|naive| DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc))
    });
    if let Some(parsed) = parsed {
        arguments.insert(key.to_owned(), Value::String(parsed.to_rfc3339()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn normalized(arguments: Value) -> Value {
        let Value::Object(mut arguments) = arguments else {
            panic!("arguments are an object");
        };
        normalize_date_filters(&mut arguments);
        Value::Object(arguments)
    }

    #[test]
    fn a_bare_date_covers_the_whole_day() {
        assert_eq!(
            normalized(json!({"query": "q", "date_from": "2026-01-01", "date_to": "2026-01-31"})),
            json!({
                "query": "q",
                "date_from": "2026-01-01T00:00:00+00:00",
                "date_to": "2026-01-31T23:59:59+00:00"
            })
        );
    }

    #[test]
    fn times_become_utc_blanks_go_and_nonsense_stays() {
        assert_eq!(
            normalized(json!({"date_from": "2026-01-01T07:00:00-05:00", "date_to": " "})),
            json!({"date_from": "2026-01-01T12:00:00+00:00"})
        );
        assert_eq!(
            normalized(json!({"date_from": "2026-01-01 07:00:00", "date_to": "yesterday"})),
            json!({"date_from": "2026-01-01T07:00:00+00:00", "date_to": "yesterday"})
        );
    }
}
