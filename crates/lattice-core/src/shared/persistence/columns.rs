//! Reading SQLite columns into the narrower types the records use.

use sqlx::{sqlite::SqliteRow, Row};

/// A counter column, which SQLite holds as a 64-bit integer, as a `u32`.
/// Negative values clamp to `0` and values above `u32::MAX` saturate at
/// `u32::MAX`.
pub fn count(row: &SqliteRow, column: &str) -> u32 {
    clamp_count(row.get::<i64, _>(column))
}

fn clamp_count(value: i64) -> u32 {
    value.clamp(0, i64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::clamp_count;

    #[test]
    fn clamp_count_bounds_negative_and_oversized_values() {
        assert_eq!(clamp_count(i64::MIN), 0);
        assert_eq!(clamp_count(-1), 0);
        assert_eq!(clamp_count(0), 0);
        assert_eq!(clamp_count(42), 42);
        assert_eq!(clamp_count(i64::from(u32::MAX)), u32::MAX);
        assert_eq!(clamp_count(i64::from(u32::MAX) + 1), u32::MAX);
        assert_eq!(clamp_count(i64::MAX), u32::MAX);
    }
}
