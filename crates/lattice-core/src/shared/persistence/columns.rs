//! Reading SQLite columns into the narrower types the records use.

use sqlx::{sqlite::SqliteRow, Row};

/// A counter column, which SQLite holds as a 64-bit integer, as a `u32`. A
/// value that does not fit, a negative one included, reads as `u32::MAX`.
pub fn count(row: &SqliteRow, column: &str) -> u32 {
    u32::try_from(row.get::<i64, _>(column)).unwrap_or(u32::MAX)
}
