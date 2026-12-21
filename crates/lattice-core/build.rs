//! Keeps `test-support` builds in sync with desktop SQLite migrations without
//! rebuilding non-test `lattice-core` builds when migrations change.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_TEST_SUPPORT").is_some() {
        println!("cargo::rerun-if-changed=../lattice-desktop/migrations");
    }
}
