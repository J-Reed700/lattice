use super::*;
use gix::sec::Trust;

#[test]
fn only_a_repository_with_full_trust_follows_config_includes() {
    assert!(reading_permissions(Trust::Full).config.includes);
    assert!(!reading_permissions(Trust::Reduced).config.includes);
}
