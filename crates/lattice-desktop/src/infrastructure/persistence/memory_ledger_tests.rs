use super::MEMORY_POOL_SHARED_KINDS_SQL;
use lattice_core::domain::conversation::memory::SHARED_POOL_MEMORY_KINDS;

#[test]
fn shared_kinds_sql_matches_domain_constant() {
    let expected = SHARED_POOL_MEMORY_KINDS
        .iter()
        .map(|kind| format!("'{kind}'"))
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(MEMORY_POOL_SHARED_KINDS_SQL, expected);
}
