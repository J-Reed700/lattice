//! Shared security primitives used across local server launchers and services.

use std::path::Path;

/// Mint a bearer token for one local server process.
///
/// 128 bits from the OS entropy source, hex-encoded so it can be spliced into
/// an `Authorization` header and an environment variable without escaping. A new
/// one per spawn means the window in which a leaked token is worth anything
/// closes when the process does.
pub fn new_api_token() -> String {
    use std::fmt::Write;

    let mut bytes = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut bytes);
    bytes.iter().fold(String::with_capacity(32), |mut out, b| {
        // Writing into a String cannot fail.
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn should_isolate_for(
    use_os_keyring_env: bool,
    cfg_test: bool,
    test_runner_env: bool,
    exe_path: Option<&Path>,
) -> bool {
    if use_os_keyring_env {
        return false;
    }
    if cfg_test || test_runner_env {
        return true;
    }
    exe_path
        .and_then(|exe| exe.parent())
        .and_then(|parent| parent.file_name())
        .is_some_and(|name| name == "deps")
}

/// Returns `true` when running inside a Cargo test binary so tests never
/// touch or prompt the user's real OS keyring unless `LATTICE_USE_OS_KEYRING`
/// is explicitly set.
pub fn should_isolate_os_keyring() -> bool {
    should_isolate_os_keyring_in_test(cfg!(test))
}

/// Same as [`should_isolate_os_keyring`], taking the caller's `cfg!(test)`
/// flag so downstream crates running their own unit tests still isolate when
/// `lattice-core` itself was compiled without `cfg(test)`.
pub fn should_isolate_os_keyring_in_test(cfg_test: bool) -> bool {
    let exe_path = std::env::current_exe().ok();
    should_isolate_for(
        std::env::var_os("LATTICE_USE_OS_KEYRING").is_some(),
        cfg_test,
        std::env::var_os("RUST_TEST_THREADS").is_some() || std::env::var_os("NEXTEST").is_some(),
        exe_path.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_tokens_are_unguessable_and_never_repeat() {
        let first = new_api_token();
        let second = new_api_token();

        assert_eq!(first.len(), 32, "128 bits of entropy, hex-encoded");
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second, "a token is minted per spawn");
    }

    #[test]
    fn should_isolate_os_keyring_in_cargo_test() {
        assert!(should_isolate_os_keyring());
        assert!(should_isolate_for(
            false,
            false,
            false,
            Some(Path::new("/repo/target/debug/deps/lattice-1234"))
        ));
        assert!(!should_isolate_for(
            false,
            false,
            false,
            Some(Path::new(
                "/Applications/Lattice.app/Contents/MacOS/lattice"
            ))
        ));
        assert!(should_isolate_for(false, false, true, None));
        assert!(!should_isolate_for(
            true,
            true,
            true,
            Some(Path::new("/repo/target/debug/deps/lattice-1234"))
        ));
    }
}
