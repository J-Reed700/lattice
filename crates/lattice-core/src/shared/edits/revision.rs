//! SHA-256 content revision hashes over canonical JSON.

use serde_json::Value;

pub use crate::shared::canonical_json;
use crate::shared::hash::sha256_hex;

pub fn revision_of(document: &Value) -> String {
    sha256_hex(canonical_json(document))
}
