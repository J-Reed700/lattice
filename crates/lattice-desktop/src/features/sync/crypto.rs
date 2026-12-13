//! Client-side AEAD envelope encryption for E2EE multi-device sync.
//!
//! # Construction
//! - **Master KEK derivation**: Argon2id (`Version::V0x13`) over `(passphrase, kdf_salt)`
//!   producing a 32-byte master key (`Zeroizing<[u8; 32]>`).
//! - **Per-envelope key derivation**: HKDF-SHA256 over `(master_key, msg_salt, INFO_MSG_KEY)`
//!   producing a unique 32-byte ChaCha20-Poly1305 key per encrypted document.
//! - **Authenticated encryption**: ChaCha20-Poly1305 with a fresh 96-bit `OsRng` nonce
//!   and AAD bound to `lattice-sync-v1:<path>`, preventing cross-path ciphertext swapping
//!   by an untrusted server.
//! - **Multi-device interoperability**: The public `kdf_salt` and Argon2id parameters
//!   travel inside each envelope, so any device configured with the same passphrase
//!   can decrypt envelopes written by any other device. Master keys are cached in memory
//!   per `(passphrase_commitment, kdf_salt, params)` using `Zeroizing` buffers and
//!   cleared on passphrase rotation or disconnect.

use std::collections::HashMap;
use std::sync::Mutex;

use argon2::{Algorithm, Argon2, Version};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use hkdf::Hkdf;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256 as Sha256Digest};
use sha2_v011::Sha256 as HkdfSha256;
use zeroize::Zeroizing;

use lattice_core::shared::error::{AppError, Result};

use super::types::{SyncCrypto, SyncPlaintextPayload};

const ENVELOPE_VERSION: u8 = 1;
const ENVELOPE_ALG: &str = "chacha20poly1305";
const ENVELOPE_KDF: &str = "argon2id-hkdf-sha256";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const INFO_MSG_KEY: &[u8] = b"lattice-sync-v1-msg-key";
const AAD_PREFIX: &str = "lattice-sync-v1:";

/// Safety bounds on server-supplied Argon2id parameters when decrypting envelopes
/// so a malicious sync server cannot trigger a memory or CPU denial-of-service.
const MIN_M_COST_KIB: u32 = 32;
const MAX_M_COST_KIB: u32 = 256 * 1024; // 256 MiB
const MIN_T_COST: u32 = 1;
const MAX_T_COST: u32 = 10;
const MIN_P_COST: u32 = 1;
const MAX_P_COST: u32 = 4;

/// Maximum number of derived master keys retained in the in-memory cache.
const MAX_CACHE_ENTRIES: usize = 16;

/// Argon2id cost parameters for deriving the E2EE master key from the user passphrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SyncArgon2Params {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for SyncArgon2Params {
    /// Production defaults: 64 MiB memory, 3 iterations, 1 lane.
    fn default() -> Self {
        Self {
            m_cost_kib: 64 * 1024,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

impl SyncArgon2Params {
    /// Lightweight parameters for fast deterministic unit and integration tests.
    #[cfg(test)]
    pub fn for_tests() -> Self {
        Self {
            m_cost_kib: 64,
            t_cost: 1,
            p_cost: 1,
        }
    }

    fn validate(self) -> Result<()> {
        if !(MIN_M_COST_KIB..=MAX_M_COST_KIB).contains(&self.m_cost_kib) {
            return Err(AppError::InvalidData(format!(
                "sync envelope Argon2id m_cost out of safe bounds: {}",
                self.m_cost_kib
            )));
        }
        if !(MIN_T_COST..=MAX_T_COST).contains(&self.t_cost) {
            return Err(AppError::InvalidData(format!(
                "sync envelope Argon2id t_cost out of safe bounds: {}",
                self.t_cost
            )));
        }
        if !(MIN_P_COST..=MAX_P_COST).contains(&self.p_cost) {
            return Err(AppError::InvalidData(format!(
                "sync envelope Argon2id p_cost out of safe bounds: {}",
                self.p_cost
            )));
        }
        Ok(())
    }
}

/// Serialized opaque E2EE envelope stored in `lattice-sync`'s `content` column.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncEnvelope {
    v: u8,
    alg: String,
    kdf: String,
    m: u32,
    t: u32,
    p: u32,
    kdf_salt: String,
    msg_salt: String,
    nonce: String,
    ct: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CacheKey {
    passphrase_hash: [u8; 32],
    kdf_salt: [u8; SALT_LEN],
    params: SyncArgon2Params,
}

/// Concrete `SyncCrypto` using Argon2id + HKDF-SHA256 + ChaCha20-Poly1305.
pub struct AeadSyncCrypto {
    params: SyncArgon2Params,
    kek_cache: Mutex<HashMap<CacheKey, Zeroizing<[u8; 32]>>>,
}

impl std::fmt::Debug for AeadSyncCrypto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AeadSyncCrypto")
            .field("params", &self.params)
            .field("kek_cache", &"<redacted>")
            .finish()
    }
}

impl Default for AeadSyncCrypto {
    fn default() -> Self {
        Self::new(SyncArgon2Params::default())
    }
}

impl AeadSyncCrypto {
    pub fn new(params: SyncArgon2Params) -> Self {
        Self {
            params,
            kek_cache: Mutex::new(HashMap::new()),
        }
    }

    fn derive_master_key(
        &self,
        passphrase: &str,
        kdf_salt: &[u8; SALT_LEN],
        params: SyncArgon2Params,
    ) -> Result<Zeroizing<[u8; 32]>> {
        if passphrase.is_empty() {
            return Err(AppError::InvalidInput(
                "E2EE sync passphrase cannot be empty".to_string(),
            ));
        }
        params.validate()?;

        // Commit to passphrase + salt for cache lookup without storing the plaintext passphrase.
        let mut hasher = Sha256Digest::new();
        hasher.update(b"lattice-sync-cache-v1:");
        hasher.update(kdf_salt);
        hasher.update(passphrase.as_bytes());
        let passphrase_hash: [u8; 32] = hasher.finalize().into();

        let cache_key = CacheKey {
            passphrase_hash,
            kdf_salt: *kdf_salt,
            params,
        };

        {
            let guard = self
                .kek_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cached) = guard.get(&cache_key) {
                return Ok(Zeroizing::new(**cached));
            }
        }

        let argon_params =
            argon2::Params::new(params.m_cost_kib, params.t_cost, params.p_cost, Some(32))
                .map_err(|e| AppError::internal(&format!("Invalid Argon2id parameters: {e}")))?;
        let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params);
        let mut master_key = Zeroizing::new([0u8; 32]);
        argon
            .hash_password_into(passphrase.as_bytes(), kdf_salt, master_key.as_mut())
            .map_err(|e| AppError::internal(&format!("Argon2id key derivation failed: {e}")))?;

        let mut guard = self
            .kek_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= MAX_CACHE_ENTRIES {
            guard.clear();
        }
        guard.insert(cache_key, Zeroizing::new(*master_key));

        Ok(master_key)
    }

    fn derive_message_key(
        master_key: &[u8; 32],
        msg_salt: &[u8; SALT_LEN],
    ) -> Result<Zeroizing<[u8; 32]>> {
        let mut msg_key = Zeroizing::new([0u8; 32]);
        Hkdf::<HkdfSha256>::new(Some(msg_salt), master_key)
            .expand(INFO_MSG_KEY, msg_key.as_mut())
            .map_err(|_| AppError::internal("HKDF message key derivation failed"))?;
        Ok(msg_key)
    }

    fn build_aad(path: &str) -> Vec<u8> {
        let mut aad = Vec::with_capacity(AAD_PREFIX.len() + path.len());
        aad.extend_from_slice(AAD_PREFIX.as_bytes());
        aad.extend_from_slice(path.as_bytes());
        aad
    }

    fn decode_fixed<const N: usize>(encoded: &str, field: &str) -> Result<[u8; N]> {
        let decoded = BASE64.decode(encoded.trim()).map_err(|_| {
            AppError::InvalidData(format!("Invalid base64 in sync envelope field `{field}`"))
        })?;
        decoded.try_into().map_err(|_| {
            AppError::InvalidData(format!(
                "Invalid byte length in sync envelope field `{field}`"
            ))
        })
    }
}

impl SyncCrypto for AeadSyncCrypto {
    fn generate_kdf_salt_b64(&self) -> String {
        let mut salt = [0u8; SALT_LEN];
        rand::rngs::OsRng.fill_bytes(&mut salt);
        BASE64.encode(salt)
    }

    fn encrypt(
        &self,
        passphrase: &str,
        kdf_salt_b64: &str,
        payload: &SyncPlaintextPayload,
    ) -> Result<String> {
        if payload.path.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Sync payload path cannot be empty".to_string(),
            ));
        }
        let kdf_salt = Self::decode_fixed::<SALT_LEN>(kdf_salt_b64, "kdf_salt")?;
        let master_key = self.derive_master_key(passphrase, &kdf_salt, self.params)?;

        let mut msg_salt = [0u8; SALT_LEN];
        let mut nonce = [0u8; NONCE_LEN];
        rand::rngs::OsRng.fill_bytes(&mut msg_salt);
        rand::rngs::OsRng.fill_bytes(&mut nonce);

        let msg_key = Self::derive_message_key(&master_key, &msg_salt)?;
        let plaintext = Zeroizing::new(serde_json::to_vec(payload).map_err(|e| {
            AppError::Serialization(format!("Failed to serialize sync payload: {e}"))
        })?);

        let aad = Self::build_aad(&payload.path);
        let cipher = ChaCha20Poly1305::new(&chacha20poly1305::Key::from(*msg_key));
        let ciphertext = cipher
            .encrypt(
                &chacha20poly1305::Nonce::from(nonce),
                Payload {
                    msg: plaintext.as_slice(),
                    aad: aad.as_slice(),
                },
            )
            .map_err(|_| AppError::internal("Failed to encrypt sync envelope"))?;

        let envelope = SyncEnvelope {
            v: ENVELOPE_VERSION,
            alg: ENVELOPE_ALG.to_string(),
            kdf: ENVELOPE_KDF.to_string(),
            m: self.params.m_cost_kib,
            t: self.params.t_cost,
            p: self.params.p_cost,
            kdf_salt: BASE64.encode(kdf_salt),
            msg_salt: BASE64.encode(msg_salt),
            nonce: BASE64.encode(nonce),
            ct: BASE64.encode(ciphertext),
        };

        serde_json::to_string(&envelope)
            .map_err(|e| AppError::Serialization(format!("Failed to serialize sync envelope: {e}")))
    }

    fn decrypt(
        &self,
        passphrase: &str,
        expected_path: &str,
        envelope_str: &str,
    ) -> Result<SyncPlaintextPayload> {
        let envelope: SyncEnvelope = serde_json::from_str(envelope_str)
            .map_err(|e| AppError::InvalidData(format!("Malformed sync envelope JSON: {e}")))?;

        if envelope.v != ENVELOPE_VERSION {
            return Err(AppError::InvalidData(format!(
                "Unsupported sync envelope version: {}",
                envelope.v
            )));
        }
        if envelope.alg != ENVELOPE_ALG {
            return Err(AppError::InvalidData(format!(
                "Unsupported sync envelope cipher: {}",
                envelope.alg
            )));
        }
        if envelope.kdf != ENVELOPE_KDF {
            return Err(AppError::InvalidData(format!(
                "Unsupported sync envelope KDF: {}",
                envelope.kdf
            )));
        }

        let params = SyncArgon2Params {
            m_cost_kib: envelope.m,
            t_cost: envelope.t,
            p_cost: envelope.p,
        };
        let kdf_salt = Self::decode_fixed::<SALT_LEN>(&envelope.kdf_salt, "kdf_salt")?;
        let msg_salt = Self::decode_fixed::<SALT_LEN>(&envelope.msg_salt, "msg_salt")?;
        let nonce = Self::decode_fixed::<NONCE_LEN>(&envelope.nonce, "nonce")?;
        let ciphertext = BASE64
            .decode(envelope.ct.trim())
            .map_err(|_| AppError::InvalidData("Invalid base64 in sync ciphertext".to_string()))?;

        let master_key = self.derive_master_key(passphrase, &kdf_salt, params)?;
        let msg_key = Self::derive_message_key(&master_key, &msg_salt)?;
        let aad = Self::build_aad(expected_path);

        let cipher = ChaCha20Poly1305::new(&chacha20poly1305::Key::from(*msg_key));
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    &chacha20poly1305::Nonce::from(nonce),
                    Payload {
                        msg: ciphertext.as_slice(),
                        aad: aad.as_slice(),
                    },
                )
                .map_err(|_| {
                    AppError::InvalidData(
                        "Failed to decrypt sync envelope: wrong passphrase or tampered data"
                            .to_string(),
                    )
                })?,
        );

        let payload: SyncPlaintextPayload = serde_json::from_slice(plaintext.as_slice())
            .map_err(|e| AppError::InvalidData(format!("Corrupt decrypted sync payload: {e}")))?;

        if payload.path != expected_path {
            return Err(AppError::InvalidData(
                "Decrypted sync payload path does not match envelope path".to_string(),
            ));
        }

        Ok(payload)
    }

    fn clear_cache(&self) {
        let mut guard = self
            .kek_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clear();
    }
}

/// Computes a SHA-256 hex digest of an opaque string (used for ciphertext hashing
/// on the wire and plaintext change detection locally).
pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256Digest::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn sample_payload(path: &str) -> SyncPlaintextPayload {
        SyncPlaintextPayload {
            path: path.to_string(),
            title: Some("Confidential Research Notes".to_string()),
            content: "Top-secret theorem proof: 2 + 2 = 4".to_string(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn round_trip_encrypt_and_decrypt_hides_plaintext() {
        let crypto = AeadSyncCrypto::new(SyncArgon2Params::for_tests());
        let salt = crypto.generate_kdf_salt_b64();
        let payload = sample_payload("notes/note-1");

        let envelope = crypto
            .encrypt("correct horse battery staple", &salt, &payload)
            .expect("encrypt");

        // Server must never see plaintext title or content inside the envelope.
        assert!(!envelope.contains("Confidential Research Notes"));
        assert!(!envelope.contains("Top-secret theorem proof"));

        let decrypted = crypto
            .decrypt("correct horse battery staple", "notes/note-1", &envelope)
            .expect("decrypt");
        assert_eq!(decrypted, payload);
    }

    #[test]
    fn cross_device_decrypt_works_with_different_local_salt() {
        let device_a = AeadSyncCrypto::new(SyncArgon2Params::for_tests());
        let device_b = AeadSyncCrypto::new(SyncArgon2Params::for_tests());
        let salt_a = device_a.generate_kdf_salt_b64();
        let passphrase = "shared-multi-device-passphrase";
        let payload = sample_payload("notes/shared-42");

        let envelope = device_a
            .encrypt(passphrase, &salt_a, &payload)
            .expect("device A encrypt");

        // Device B has never seen salt_a locally; it reads it from the envelope.
        let decrypted = device_b
            .decrypt(passphrase, "notes/shared-42", &envelope)
            .expect("device B decrypt");
        assert_eq!(decrypted, payload);
    }

    #[test]
    fn repeated_encryptions_produce_distinct_ciphertexts_and_nonces() {
        let crypto = AeadSyncCrypto::new(SyncArgon2Params::for_tests());
        let salt = crypto.generate_kdf_salt_b64();
        let payload = sample_payload("notes/nonce-check");

        let e1 = crypto.encrypt("passphrase-123", &salt, &payload).unwrap();
        let e2 = crypto.encrypt("passphrase-123", &salt, &payload).unwrap();
        assert_ne!(e1, e2);

        let parsed1: SyncEnvelope = serde_json::from_str(&e1).unwrap();
        let parsed2: SyncEnvelope = serde_json::from_str(&e2).unwrap();
        assert_ne!(parsed1.nonce, parsed2.nonce);
        assert_ne!(parsed1.msg_salt, parsed2.msg_salt);
        assert_ne!(parsed1.ct, parsed2.ct);
    }

    #[test]
    fn wrong_passphrase_is_rejected() {
        let crypto = AeadSyncCrypto::new(SyncArgon2Params::for_tests());
        let salt = crypto.generate_kdf_salt_b64();
        let payload = sample_payload("notes/secret");

        let envelope = crypto.encrypt("right-passphrase", &salt, &payload).unwrap();
        let err = crypto
            .decrypt("wrong-passphrase", "notes/secret", &envelope)
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidData(_)));
    }

    #[test]
    fn path_swap_attack_fails_aad_verification() {
        let crypto = AeadSyncCrypto::new(SyncArgon2Params::for_tests());
        let salt = crypto.generate_kdf_salt_b64();
        let payload = sample_payload("notes/original");

        let envelope = crypto.encrypt("passphrase-123", &salt, &payload).unwrap();
        let err = crypto
            .decrypt("passphrase-123", "notes/substituted", &envelope)
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidData(_)));
    }

    #[test]
    fn tampered_ciphertext_nonce_or_salt_fails_authentication() {
        let crypto = AeadSyncCrypto::new(SyncArgon2Params::for_tests());
        let salt = crypto.generate_kdf_salt_b64();
        let payload = sample_payload("notes/tamper");
        let envelope_str = crypto.encrypt("passphrase-123", &salt, &payload).unwrap();

        // Tamper ciphertext byte
        let mut tampered_ct: SyncEnvelope = serde_json::from_str(&envelope_str).unwrap();
        let mut ct_bytes = BASE64.decode(&tampered_ct.ct).unwrap();
        ct_bytes[0] ^= 0x01;
        tampered_ct.ct = BASE64.encode(ct_bytes);
        assert!(crypto
            .decrypt(
                "passphrase-123",
                "notes/tamper",
                &serde_json::to_string(&tampered_ct).unwrap()
            )
            .is_err());

        // Tamper nonce byte
        let mut tampered_nonce: SyncEnvelope = serde_json::from_str(&envelope_str).unwrap();
        let mut nonce_bytes = BASE64.decode(&tampered_nonce.nonce).unwrap();
        nonce_bytes[0] ^= 0x80;
        tampered_nonce.nonce = BASE64.encode(nonce_bytes);
        assert!(crypto
            .decrypt(
                "passphrase-123",
                "notes/tamper",
                &serde_json::to_string(&tampered_nonce).unwrap()
            )
            .is_err());

        // Tamper msg_salt byte
        let mut tampered_msg_salt: SyncEnvelope = serde_json::from_str(&envelope_str).unwrap();
        let mut ms_bytes = BASE64.decode(&tampered_msg_salt.msg_salt).unwrap();
        ms_bytes[0] ^= 0x40;
        tampered_msg_salt.msg_salt = BASE64.encode(ms_bytes);
        assert!(crypto
            .decrypt(
                "passphrase-123",
                "notes/tamper",
                &serde_json::to_string(&tampered_msg_salt).unwrap()
            )
            .is_err());
    }

    #[test]
    fn rejects_out_of_bounds_argon2_dos_parameters() {
        let crypto = AeadSyncCrypto::new(SyncArgon2Params::for_tests());
        let salt = crypto.generate_kdf_salt_b64();
        let payload = sample_payload("notes/dos");
        let envelope_str = crypto.encrypt("passphrase-123", &salt, &payload).unwrap();

        let mut crafted: SyncEnvelope = serde_json::from_str(&envelope_str).unwrap();
        crafted.m = 10 * 1024 * 1024; // 10 GiB DoS attempt
        let err = crypto
            .decrypt(
                "passphrase-123",
                "notes/dos",
                &serde_json::to_string(&crafted).unwrap(),
            )
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidData(_)));
    }
}
