//! Shared security primitives used across local server launchers and services.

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
}
