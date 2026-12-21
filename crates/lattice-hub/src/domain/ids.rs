//! Strongly typed identifiers and redacted/content credential digests.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Error returned when an identifier string is blank or has surrounding whitespace.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{kind} cannot be empty or have leading/trailing whitespace")]
pub struct InvalidId {
    kind: &'static str,
}

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident, $label:literal) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Wraps a non-blank identifier string with no leading or trailing whitespace.
            pub fn new(value: impl Into<String>) -> Result<Self, InvalidId> {
                let value = value.into();
                if value.trim().is_empty() || value.trim() != value {
                    return Err(InvalidId { kind: $label });
                }
                Ok(Self(value))
            }

            /// Formats raw 16-byte UUID entropy as a lowercase hyphenated
            /// identifier without importing `uuid` into `domain/`.
            #[allow(dead_code)]
            pub(crate) fn from_uuid_bytes(bytes: [u8; 16]) -> Self {
                let [b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15] = bytes;
                Self(format!(
                    "{}-{}-{}-{}-{}",
                    hex::encode([b0, b1, b2, b3]),
                    hex::encode([b4, b5]),
                    hex::encode([b6, b7]),
                    hex::encode([b8, b9]),
                    hex::encode([b10, b11, b12, b13, b14, b15]),
                ))
            }

            /// Borrows the underlying identifier string.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Consumes the wrapper and returns the inner string.
            pub fn into_inner(self) -> String {
                self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.0).finish()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidId;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl FromStr for $name {
            type Err = InvalidId;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::new(s)
            }
        }
    };
}

string_id!(
    /// Identifier of an authenticated external agent or spoke client.
    ClientId,
    "client id"
);
string_id!(
    /// Stable identifier generated once per Lattice installation.
    InstanceId,
    "instance id"
);
string_id!(
    /// Identifier of a vault (backed by a Lattice space).
    VaultId,
    "vault id"
);
string_id!(
    /// Stable identifier of a retrievable chunk/passage within a document.
    PassageId,
    "passage id"
);
string_id!(
    /// Stable identifier of a remembered fact in the memory ledger.
    MemoryId,
    "memory id"
);
string_id!(
    /// Stable identifier of a queued memory proposal awaiting owner review.
    ProposalId,
    "proposal id"
);

/// Maximum UTF-8 byte length of a client idempotency [`OperationId`].
///
/// Bound dictated by the `UNIQUE(client_id, operation_id)` SQLite index key
/// size and HTTP/JSON-RPC protocol hygiene.
pub const MAX_OPERATION_ID_BYTES: usize = 128;

/// Error returned when validating an [`OperationId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidOperationId {
    /// Identifier was blank or had leading/trailing whitespace.
    #[error("operation id cannot be empty or have leading/trailing whitespace")]
    EmptyOrWhitespace,
    /// Identifier exceeded [`MAX_OPERATION_ID_BYTES`].
    #[error("operation id exceeds maximum length of {MAX_OPERATION_ID_BYTES} bytes")]
    TooLong,
}

/// Client-supplied idempotency key scoping a proposal retry on
/// `(client_id, operation_id)`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OperationId(String);

impl OperationId {
    /// Wraps a non-blank idempotency key up to [`MAX_OPERATION_ID_BYTES`].
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidOperationId> {
        let value = value.into();
        if value.trim().is_empty() || value.trim() != value {
            return Err(InvalidOperationId::EmptyOrWhitespace);
        }
        if value.len() > MAX_OPERATION_ID_BYTES {
            return Err(InvalidOperationId::TooLong);
        }
        Ok(Self(value))
    }

    /// Borrows the underlying idempotency key string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the wrapper and returns the inner string.
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Debug for OperationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OperationId").field(&self.0).finish()
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for OperationId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for OperationId {
    type Error = InvalidOperationId;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<OperationId> for String {
    fn from(value: OperationId) -> Self {
        value.0
    }
}

impl FromStr for OperationId {
    type Err = InvalidOperationId;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

/// Error returned when decoding a [`TokenDigest`] from hex fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidTokenDigest {
    /// Input was not valid hexadecimal.
    #[error("token digest must be valid hex")]
    InvalidHex,
    /// Decoded byte length was not 32 bytes (SHA-256).
    #[error("token digest must be 32 bytes (64 hex characters)")]
    WrongLength,
}

/// SHA-256 digest of a bearer token.
///
/// `Debug` is deliberately redacted so token digests never appear in logs or
/// panic/error formatting. Use [`TokenDigest::to_hex`] explicitly when
/// persisting to storage.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TokenDigest([u8; Self::LEN]);

impl TokenDigest {
    /// Byte length of a SHA-256 digest.
    pub const LEN: usize = 32;

    /// Wraps a raw 32-byte SHA-256 digest.
    pub const fn from_bytes(bytes: [u8; Self::LEN]) -> Self {
        Self(bytes)
    }

    /// Returns the raw digest bytes.
    pub const fn as_bytes(&self) -> &[u8; Self::LEN] {
        &self.0
    }

    /// Encodes the digest as lowercase hexadecimal for persistence.
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// Decodes a 64-character hexadecimal SHA-256 digest.
    pub fn from_hex(encoded: &str) -> Result<Self, InvalidTokenDigest> {
        let mut bytes = [0u8; Self::LEN];
        hex::decode_to_slice(encoded.trim(), &mut bytes).map_err(|err| match err {
            hex::FromHexError::InvalidStringLength | hex::FromHexError::OddLength => {
                InvalidTokenDigest::WrongLength
            }
            hex::FromHexError::InvalidHexCharacter { .. } => InvalidTokenDigest::InvalidHex,
        })?;
        Ok(Self(bytes))
    }
}

impl fmt::Debug for TokenDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenDigest([REDACTED])")
    }
}

/// Error returned when decoding a [`ContentDigest`] from lowercase hex fails.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidContentDigest {
    /// Input contained uppercase or non-hexadecimal characters.
    #[error("content digest must be lowercase hexadecimal")]
    InvalidHex,
    /// Input was not 64 hex characters (32-byte SHA-256).
    #[error("content digest must be 32 bytes (64 lowercase hex characters)")]
    WrongLength,
}

/// SHA-256 digest of a document/blob payload.
///
/// Unlike [`TokenDigest`], content digests are not secrets and may appear in
/// `Debug`, `Display`, logs, and JSON envelopes as canonical 64-character
/// lowercase hexadecimal.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ContentDigest([u8; Self::LEN]);

impl ContentDigest {
    /// Byte length of a SHA-256 digest.
    pub const LEN: usize = 32;

    /// Wraps a raw 32-byte SHA-256 digest.
    pub const fn from_bytes(bytes: [u8; Self::LEN]) -> Self {
        Self(bytes)
    }

    /// Returns the raw digest bytes.
    pub const fn as_bytes(&self) -> &[u8; Self::LEN] {
        &self.0
    }

    /// Encodes the digest as canonical 64-character lowercase hexadecimal.
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// Parses a strict 64-character lowercase hexadecimal SHA-256 digest.
    pub fn from_hex(encoded: &str) -> Result<Self, InvalidContentDigest> {
        if encoded.len() != Self::LEN * 2 {
            return Err(InvalidContentDigest::WrongLength);
        }
        if !encoded
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(InvalidContentDigest::InvalidHex);
        }
        let mut bytes = [0u8; Self::LEN];
        hex::decode_to_slice(encoded, &mut bytes).map_err(|err| match err {
            hex::FromHexError::InvalidStringLength | hex::FromHexError::OddLength => {
                InvalidContentDigest::WrongLength
            }
            hex::FromHexError::InvalidHexCharacter { .. } => InvalidContentDigest::InvalidHex,
        })?;
        Ok(Self(bytes))
    }
}

impl fmt::Debug for ContentDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentDigest({})", self.to_hex())
    }
}

impl fmt::Display for ContentDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl FromStr for ContentDigest {
    type Err = InvalidContentDigest;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_hex(s)
    }
}

impl TryFrom<String> for ContentDigest {
    type Error = InvalidContentDigest;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::from_hex(&value)
    }
}

impl From<ContentDigest> for String {
    fn from(value: ContentDigest) -> Self {
        value.to_hex()
    }
}
