use proptest::prelude::*;

use super::parse_ms;

#[test]
fn reads_the_epoch_and_known_instants() {
    assert_eq!(parse_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_ms("2000-03-01T00:00:00Z"), Some(951_868_800_000));
    assert_eq!(parse_ms("2018-01-01T00:00:00Z"), Some(1_514_764_800_000));
    assert_eq!(parse_ms("2024-01-01T00:00:00Z"), Some(1_704_067_200_000));
    assert_eq!(parse_ms("2024-02-29T12:00:00Z"), Some(1_709_208_000_000));
    assert_eq!(parse_ms("1969-12-31T23:59:59Z"), Some(-1_000));
}

#[test]
fn keeps_milliseconds_and_truncates_finer_digits() {
    assert_eq!(
        parse_ms("2018-03-03T21:54:39.668Z"),
        Some(1_520_114_079_668)
    );
    assert_eq!(parse_ms("2018-03-03T21:54:39.5Z"), Some(1_520_114_079_500));
    assert_eq!(parse_ms("2018-03-03T21:54:39.50Z"), Some(1_520_114_079_500));
    assert_eq!(
        parse_ms("2018-03-03T21:54:39.668999Z"),
        Some(1_520_114_079_668)
    );
}

#[test]
fn applies_the_zone_offset() {
    let midnight = Some(1_704_067_200_000);
    assert_eq!(parse_ms("2024-01-01T01:00:00+01:00"), midnight);
    assert_eq!(parse_ms("2024-01-01T01:00:00+0100"), midnight);
    assert_eq!(parse_ms("2023-12-31T19:00:00-05:00"), midnight);
    assert_eq!(parse_ms("2023-12-31T18:30:00-05:30"), midnight);
    assert_eq!(parse_ms("2024-01-01T00:00:00.000+00:00"), midnight);
    // No zone at all is read as UTC.
    assert_eq!(parse_ms("2024-01-01T00:00:00"), midnight);
    assert_eq!(parse_ms("  2024-01-01T00:00:00z "), midnight);
}

#[test]
fn refuses_what_is_not_a_timestamp() {
    for bad in [
        "",
        "garbage",
        "2024-01-01",
        "2024-13-01T00:00:00Z",
        "2024-00-10T00:00:00Z",
        "2023-02-29T00:00:00Z",
        "2024-04-31T00:00:00Z",
        "2024-01-01T24:00:00Z",
        "2024-01-01T00:60:00Z",
        "2024-01-01T00:00:00+25:00",
        "2024-01-01T00:00:00+1",
        "2024-01-01T00:00:00.xZ",
        "2024-01-01-01T00:00:00Z",
        "2024-01-01T00:00:00:00Z",
    ] {
        assert_eq!(parse_ms(bad), None, "{bad:?}");
    }
}

#[test]
fn an_absurd_year_is_no_timestamp_and_never_overflows() {
    for absurd in [
        "99999999999999-01-01T00:00:00Z",
        "9223372036854775807-12-31T23:59:59Z",
        "10000-01-01T00:00:00Z",
        "-1-01-01T00:00:00Z",
        "92233720368547758070-01-01T00:00:00Z",
    ] {
        assert_eq!(parse_ms(absurd), None, "{absurd}");
    }
    // The ends of what is read.
    assert_eq!(parse_ms("0000-01-01T00:00:00Z"), Some(-62_167_219_200_000));
    assert_eq!(parse_ms("9999-12-31T23:59:59Z"), Some(253_402_300_799_000));
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days since 1970-01-01 by counting them one year and one month at a time.
fn counted_days(year: i64, month: i64, day: i64) -> i64 {
    let mut days = 0;
    for y in 1970..year {
        days += if is_leap(y) { 366 } else { 365 };
    }
    for m in 1..month {
        days += match m {
            2 if is_leap(year) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
    }
    days + day - 1
}

proptest! {
    #[test]
    fn no_year_a_forge_could_send_makes_it_panic(
        year in any::<i64>(),
        month in 0i64..20,
        day in 0i64..40,
    ) {
        let _ = parse_ms(&format!("{year}-{month:02}-{day:02}T00:00:00Z"));
    }

    #[test]
    fn every_date_from_1970_to_2100_matches_counting_the_days(
        year in 1970i64..2100,
        month in 1i64..=12,
        day in 1i64..=28,
        second in 0i64..86_400,
    ) {
        let text = format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            second / 3_600,
            second % 3_600 / 60,
            second % 60
        );
        let expected = (counted_days(year, month, day) * 86_400 + second) * 1_000;
        prop_assert_eq!(parse_ms(&text), Some(expected));
    }
}
