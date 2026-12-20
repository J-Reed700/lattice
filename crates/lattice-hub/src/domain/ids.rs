//! Strongly typed identifiers and redacted credential digests.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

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

            /// Generates a fresh random UUID v4 identifier.
            pub fn generate() -> Self {
                Self(Uuid::new_v4().to_string())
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
