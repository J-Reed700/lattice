//! Cryptographic hashing, constant-time comparisons, and wire encodings used
//! by zero-knowledge E2EE envelopes, content-addressed chunks, and per-device
//! bearer token authentication.

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::{AppError, AppResult};

/// Minimum bearer token length in bytes (256-bit entropy floor for hex/base64 tokens).
pub const MIN_BEARER_TOKEN_BYTES: usize = 32;

/// Computes the lowercase 64-character hexadecimal SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Returns `true` when `value` is a canonical 64-character lowercase hex SHA-256 digest.
pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// Compares two ASCII strings in constant time with respect to their contents
/// when lengths match (and fails closed when lengths differ).
pub fn constant_time_eq_str(left: &str, right: &str) -> bool {
    let left_bytes = left.as_bytes();
    let right_bytes = right.as_bytes();
    left_bytes.len() == right_bytes.len() && bool::from(left_bytes.ct_eq(right_bytes))
}

/// Validates a bearer token credential before hashing or accepting it.
pub fn validate_bearer_token(token: &str, label: &str) -> AppResult<()> {
    if token.len() < MIN_BEARER_TOKEN_BYTES {
        return Err(AppError::Validation(format!(
            "{label} must contain at least {MIN_BEARER_TOKEN_BYTES} bytes",
        )));
    }
    if token.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(AppError::Validation(format!(
            "{label} must not contain whitespace",
        )));
    }
    Ok(())
}

/// Serde adapter encoding `Vec<u8>` fields as standard base64 strings in JSON.
pub mod base64_bytes {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        STANDARD
            .decode(encoded.as_bytes())
            .map_err(|error| de::Error::custom(format!("invalid base64 payload: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_matches_known_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(
            sha256_hex("Observed three herons and an egret.".as_bytes()).len(),
            64
        );
    }

    #[test]
    fn sha256_hex_validation_accepts_only_canonical_lowercase_hex() {
        let valid = sha256_hex(b"chunk-payload");
        assert!(is_valid_sha256_hex(&valid));
        assert!(!is_valid_sha256_hex(&valid.to_ascii_uppercase()));
        assert!(!is_valid_sha256_hex("abc"));
        assert!(!is_valid_sha256_hex(&format!("{}g", "a".repeat(63))));
    }

    #[test]
    fn constant_time_eq_compares_exact_matches() {
        let hash = sha256_hex(b"secret-token");
        assert!(constant_time_eq_str(&hash, &hash));
        assert!(!constant_time_eq_str(&hash, &sha256_hex(b"other-token")));
        assert!(!constant_time_eq_str("short", "longer"));
    }

    #[test]
    fn bearer_token_validation_enforces_length_and_no_whitespace() {
        assert!(validate_bearer_token("short", "device_token").is_err());
        assert!(validate_bearer_token(&format!("{} ", "a".repeat(32)), "device_token").is_err());
        assert!(validate_bearer_token(&"a".repeat(32), "device_token").is_ok());
    }
}
