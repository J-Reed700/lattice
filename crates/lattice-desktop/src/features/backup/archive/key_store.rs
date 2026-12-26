//! Where the long-lived backup master key lives on this device.
//!
//! The OS keyring is the primary home (macOS Keychain, Windows Credential
//! Manager, Linux Secret Service). Headless Linux boxes, locked keyrings and
//! CI containers do not have one, and a backup feature that refuses to run
//! there is a backup feature that silently protects nobody — so there is a
//! `0600` file fallback at `<app_data_dir>/backup/master.key`.
//!
//! Losing this key is survivable: every archive header carries the wrapped
//! key, so the passphrase or the 24-word recovery code can always get it back.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

use base64::prelude::{Engine as _, BASE64_STANDARD};
use zeroize::Zeroize;

use super::crypto::MasterKey;
use super::format::ArchiveError;
use lattice_core::shared::error::AppError;
use lattice_core::shared::runtime::lock_unpoisoned;

/// Keyring service name. Distinct from the credentials adapter's service so
/// "forget my API keys" can never take the backup key with it.
pub const KEYRING_SERVICE: &str = "tech.lattice.app";
/// Keyring account/user name.
pub const KEYRING_USER: &str = "backup-master-key";
/// File fallback name under `<app_data_dir>/backup/`.
pub const KEY_FILE_NAME: &str = "master.key";

// global-state: the warning is about this machine's keyring, so it is said
// once per process however many key stores are built.
static FALLBACK_WARNED: Once = Once::new();

fn warn_fallback_once(reason: &str) {
    FALLBACK_WARNED.call_once(|| {
        tracing::warn!(
            reason,
            "OS keyring unavailable; the backup master key will be stored in a 0600 file \
             under the app data directory instead"
        );
    });
}

fn clone_master_key(key: &MasterKey) -> MasterKey {
    MasterKey::from_bytes(*key.as_bytes())
}

/// Internal abstraction over the OS keyring so split-brain and fallback
/// transitions can be exhaustively tested without touching the host keychain.
trait KeyringBackend: Send + Sync {
    fn get(&self) -> Result<Option<String>, keyring::Error>;
    fn set(&self, value: &str) -> Result<(), keyring::Error>;
    fn delete(&self) -> Result<(), keyring::Error>;
}

struct OsKeyringBackend {
    service: String,
}

impl KeyringBackend for OsKeyringBackend {
    fn get(&self) -> Result<Option<String>, keyring::Error> {
        let entry = keyring::Entry::new(&self.service, KEYRING_USER)?;
        match entry.get_password() {
            Ok(encoded) => Ok(Some(encoded)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn set(&self, value: &str) -> Result<(), keyring::Error> {
        let entry = keyring::Entry::new(&self.service, KEYRING_USER)?;
        entry.set_password(value)
    }

    fn delete(&self) -> Result<(), keyring::Error> {
        let entry = keyring::Entry::new(&self.service, KEYRING_USER)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err),
        }
    }
}

/// Loads, stores and clears the backup master key. Deliberately not a trait:
/// there is exactly one implementation and the fallback is part of it.
pub struct MasterKeyStore {
    app_data_dir: PathBuf,
    /// Tests force the file fallback by clearing this.
    use_keyring: bool,
    keyring: Option<Box<dyn KeyringBackend>>,
    /// Per-instance session cache: `None` = uncached, `Some(None)` = confirmed absent,
    /// `Some(Some(key))` = cached key.
    cached: Mutex<Option<Option<MasterKey>>>,
}

impl MasterKeyStore {
    pub fn new(app_data_dir: PathBuf) -> Self {
        let use_keyring =
            !crate::infrastructure::security::keyring_storage::should_isolate_os_keyring();
        Self::with_service(KEYRING_SERVICE.to_string(), app_data_dir, use_keyring)
    }

    /// Escape hatch for tests: a bogus service name, or the keyring disabled
    /// entirely, exercises the file fallback without touching the user's
    /// real keychain.
    pub fn with_service(service: String, app_data_dir: PathBuf, use_keyring: bool) -> Self {
        let keyring: Option<Box<dyn KeyringBackend>> = if use_keyring {
            Some(Box::new(OsKeyringBackend { service }))
        } else {
            None
        };
        Self {
            app_data_dir,
            use_keyring,
            keyring,
            cached: Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn with_backend(app_data_dir: PathBuf, backend: Box<dyn KeyringBackend>) -> Self {
        Self {
            app_data_dir,
            use_keyring: true,
            keyring: Some(backend),
            cached: Mutex::new(None),
        }
    }

    /// `<app_data_dir>/backup/master.key`.
    pub fn fallback_path(&self) -> PathBuf {
        self.app_data_dir
            .join(super::config::BACKUP_STATE_DIR)
            .join(KEY_FILE_NAME)
    }

    /// Keyring first, then the file (cached per `MasterKeyStore` instance).
    /// `Ok(None)` means this device has no key.
    pub fn load(&self) -> Result<Option<MasterKey>, ArchiveError> {
        {
            let guard = lock_unpoisoned(&self.cached);
            if let Some(cached) = guard.as_ref() {
                return Ok(cached.as_ref().map(clone_master_key));
            }
        }

        let loaded = self.load_uncached()?;
        *lock_unpoisoned(&self.cached) = Some(loaded.as_ref().map(clone_master_key));
        Ok(loaded)
    }

    fn load_uncached(&self) -> Result<Option<MasterKey>, ArchiveError> {
        if self.use_keyring {
            match self.load_from_keyring() {
                Ok(Some(key)) => return Ok(Some(key)),
                Ok(None) => {}
                Err(e) => warn_fallback_once(&e.to_string()),
            }
        }
        self.load_from_file()
    }

    /// Write to the keyring, removing any stale fallback file on success, and
    /// falling back to `master.key` only when doing so cannot leave a stale
    /// keyring entry behind to silently override it later.
    pub fn store(&self, key: &MasterKey) -> Result<(), ArchiveError> {
        let mut encoded = BASE64_STANDARD.encode(key.as_bytes());
        let result = if let Some(backend) = self.keyring.as_ref().filter(|_| self.use_keyring) {
            match backend.set(&encoded) {
                Ok(()) => {
                    // The keyring has already committed the new key and takes
                    // precedence on `load_uncached()`; warn without failing so
                    // cache and `archive-config.json` never diverge from it.
                    if let Err(err) = self.remove_fallback_file() {
                        tracing::warn!(
                            error = %err,
                            "stored backup key in OS keyring, but could not remove stale \
                             master.key fallback file"
                        );
                    }
                    Ok(())
                }
                Err(set_err) => {
                    self.store_fallback_without_split_brain(backend.as_ref(), &encoded, set_err)
                }
            }
        } else {
            self.store_in_file(&encoded)
        };
        encoded.zeroize();
        if result.is_ok() {
            *lock_unpoisoned(&self.cached) = Some(Some(clone_master_key(key)));
        }
        result
    }

    /// Remove the key from both homes. Missing entries are not an error.
    pub fn clear(&self) -> Result<(), ArchiveError> {
        let mut keyring_cleared = true;
        if let Some(backend) = self.keyring.as_ref().filter(|_| self.use_keyring) {
            match backend.delete() {
                Ok(()) => {}
                Err(err) if matches!(err, keyring::Error::NoStorageAccess(_)) => {
                    warn_fallback_once(&err.to_string());
                }
                Err(err) => {
                    keyring_cleared = false;
                    warn_fallback_once(&err.to_string());
                }
            }
        }
        let file_result = self.remove_fallback_file();
        if file_result.is_ok() {
            *lock_unpoisoned(&self.cached) = if keyring_cleared { Some(None) } else { None };
        }
        file_result
    }

    fn store_fallback_without_split_brain(
        &self,
        backend: &dyn KeyringBackend,
        encoded: &str,
        set_err: keyring::Error,
    ) -> Result<(), ArchiveError> {
        // Attempt to remove any existing keyring entry before writing `master.key`
        // because `load_uncached()` prefers the OS keyring over the file fallback.
        match backend.delete() {
            Ok(()) => {
                warn_fallback_once(&set_err.to_string());
                self.store_in_file(encoded)
            }
            Err(del_err) => {
                // Only fall back to `master.key` when the host has no keyring
                // storage daemon (`NoStorageAccess`) or the keyring is
                // confirmed empty (`Ok(None)`). Never fall back when a key is
                // present (`Ok(Some(_))`) or keyring state is unknown (e.g.
                // locked keychain `PlatformFailure`), even if a stale
                // `master.key` already exists on disk — unlocking the keychain
                // later would otherwise silently shadow `master.key`.
                let headless_no_keyring = matches!(set_err, keyring::Error::NoStorageAccess(_))
                    && matches!(del_err, keyring::Error::NoStorageAccess(_));
                if headless_no_keyring || matches!(backend.get(), Ok(None)) {
                    warn_fallback_once(&set_err.to_string());
                    self.store_in_file(encoded)
                } else {
                    Err(ArchiveError::Other(format!(
                        "could not store backup key in OS keyring ({set_err}) and could not \
                         confirm keyring is empty ({del_err}); refusing fallback write to prevent \
                         key split-brain"
                    )))
                }
            }
        }
    }

    fn remove_fallback_file(&self) -> Result<(), ArchiveError> {
        match std::fs::remove_file(self.fallback_path()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(ArchiveError::Io(e)),
        }
    }

    /// Any error here sends `load` to the file fallback; it is only logged.
    fn load_from_keyring(&self) -> Result<Option<MasterKey>, AppError> {
        let Some(backend) = self.keyring.as_ref() else {
            return Ok(None);
        };
        match backend.get().map_err(keyring_error)? {
            Some(mut encoded) => {
                let decoded = decode_key(&encoded)
                    .map(Some)
                    .map_err(|e| AppError::InvalidData(e.to_string()));
                encoded.zeroize();
                decoded
            }
            None => Ok(None),
        }
    }

    fn load_from_file(&self) -> Result<Option<MasterKey>, ArchiveError> {
        let path = self.fallback_path();
        // repository-barrier-allow: the key file itself is the resource.
        let mut encoded = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(ArchiveError::Io(e)),
        };
        let decoded = decode_key(encoded.trim()).map(Some);
        encoded.zeroize();
        decoded
    }

    fn store_in_file(&self, encoded: &str) -> Result<(), ArchiveError> {
        let path = self.fallback_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_secret_file_atomic(&path, encoded.as_bytes())?;
        Ok(())
    }
}

/// Atomically writes secret key bytes via a unique temp file, `sync_all`, and
/// rename on all platforms. On Unix the temp file is created with mode `0o600`
/// from birth (no world-readable window); Windows inherits the per-user ACL of
/// `app_data_dir`.
fn write_secret_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), ArchiveError> {
    use std::io::Write;

    let parent = path
        .parent()
        .ok_or_else(|| ArchiveError::Other("key store path has no parent directory".to_string()))?;
    let tmp_name = format!(".master.key.{}.tmp", uuid::Uuid::new_v4());
    let tmp_path = parent.join(tmp_name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp_path)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ArchiveError::Io(err));
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ArchiveError::Io(err));
    }
    #[cfg(unix)]
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn keyring_error(err: keyring::Error) -> AppError {
    AppError::KeyringError(err.to_string())
}

fn decode_key(encoded: &str) -> Result<MasterKey, ArchiveError> {
    let mut bytes = BASE64_STANDARD
        .decode(encoded.trim())
        .map_err(|e| ArchiveError::Other(format!("stored backup key is not valid base64: {e}")))?;
    let len = bytes.len();
    let array: [u8; 32] = match bytes.as_slice().try_into() {
        Ok(array) => array,
        Err(_) => {
            bytes.zeroize();
            return Err(ArchiveError::Other(format!(
                "stored backup key is {len} bytes, expected 32"
            )));
        }
    };
    bytes.zeroize();
    Ok(MasterKey::from_bytes(array))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_only_store(dir: &Path) -> MasterKeyStore {
        MasterKeyStore::with_service(
            "tech.lattice.test.invalid".to_string(),
            dir.to_path_buf(),
            false,
        )
    }

    #[test]
    fn file_fallback_round_trips_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_only_store(dir.path());

        assert!(store.load().unwrap().is_none());

        let key = MasterKey::from_bytes([7u8; 32]);
        store.store(&key).unwrap();

        assert!(store.fallback_path().exists());
        let loaded = store.load().unwrap().expect("key should be present");
        assert_eq!(loaded.as_bytes(), key.as_bytes());
    }

    #[test]
    fn file_fallback_is_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_only_store(dir.path());
        store.store(&MasterKey::from_bytes([1u8; 32])).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.fallback_path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "master.key must be 0600");
        }
    }

    #[test]
    fn clear_removes_the_file_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_only_store(dir.path());
        store.store(&MasterKey::from_bytes([2u8; 32])).unwrap();

        store.clear().unwrap();
        assert!(!store.fallback_path().exists());
        assert!(store.load().unwrap().is_none());
        store.clear().unwrap();
    }

    #[test]
    fn a_truncated_key_file_is_reported_not_silently_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_only_store(dir.path());
        std::fs::create_dir_all(store.fallback_path().parent().unwrap()).unwrap();
        std::fs::write(store.fallback_path(), BASE64_STANDARD.encode([9u8; 16])).unwrap();

        let err = store.load().unwrap_err().to_string();
        assert!(err.contains("expected 32"), "unexpected error: {err}");
    }

    #[test]
    fn a_non_base64_key_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_only_store(dir.path());
        std::fs::create_dir_all(store.fallback_path().parent().unwrap()).unwrap();
        std::fs::write(store.fallback_path(), "not base64 at all!!!").unwrap();

        assert!(store.load().is_err());
    }

    #[test]
    fn new_isolates_from_os_keyring_in_tests() {
        let dir = tempfile::tempdir().unwrap();
        let store = MasterKeyStore::new(dir.path().to_path_buf());
        assert!(!store.use_keyring);

        let key = MasterKey::from_bytes([5u8; 32]);
        store.store(&key).unwrap();
        assert!(store.fallback_path().exists());
        assert_eq!(store.load().unwrap().unwrap().as_bytes(), key.as_bytes());
    }

    #[test]
    fn load_caches_result_and_store_clear_update_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_only_store(dir.path());

        // Cache miss -> caches None.
        assert!(store.load().unwrap().is_none());

        // Write behind the cache's back; cached None is still returned without re-reading disk.
        std::fs::create_dir_all(store.fallback_path().parent().unwrap()).unwrap();
        std::fs::write(store.fallback_path(), BASE64_STANDARD.encode([3u8; 32])).unwrap();
        assert!(store.load().unwrap().is_none());

        // store() updates the cache immediately.
        let key = MasterKey::from_bytes([4u8; 32]);
        store.store(&key).unwrap();
        std::fs::remove_file(store.fallback_path()).unwrap();
        assert_eq!(store.load().unwrap().unwrap().as_bytes(), key.as_bytes());

        // clear() updates the cache to None immediately.
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
    }

    #[derive(Clone, Copy)]
    enum FailMode {
        None,
        Platform,
        NoStorageAccess,
    }

    struct MockKeyringState {
        value: Option<String>,
        fail_get: FailMode,
        fail_set: FailMode,
        fail_delete: FailMode,
    }

    struct MockKeyring {
        state: std::sync::Arc<Mutex<MockKeyringState>>,
    }

    impl MockKeyring {
        fn new(initial: Option<String>) -> (Self, std::sync::Arc<Mutex<MockKeyringState>>) {
            let state = std::sync::Arc::new(Mutex::new(MockKeyringState {
                value: initial,
                fail_get: FailMode::None,
                fail_set: FailMode::None,
                fail_delete: FailMode::None,
            }));
            (
                Self {
                    state: std::sync::Arc::clone(&state),
                },
                state,
            )
        }

        fn make_err(mode: FailMode, msg: &str) -> Option<keyring::Error> {
            match mode {
                FailMode::None => None,
                FailMode::Platform => Some(keyring::Error::PlatformFailure(
                    std::io::Error::other(msg).into(),
                )),
                FailMode::NoStorageAccess => Some(keyring::Error::NoStorageAccess(
                    std::io::Error::other(msg).into(),
                )),
            }
        }
    }

    impl KeyringBackend for MockKeyring {
        fn get(&self) -> Result<Option<String>, keyring::Error> {
            let guard = lock_unpoisoned(&self.state);
            if let Some(err) = Self::make_err(guard.fail_get, "mock get failed") {
                return Err(err);
            }
            Ok(guard.value.clone())
        }

        fn set(&self, value: &str) -> Result<(), keyring::Error> {
            let mut guard = lock_unpoisoned(&self.state);
            if let Some(err) = Self::make_err(guard.fail_set, "mock set failed") {
                return Err(err);
            }
            guard.value = Some(value.to_owned());
            Ok(())
        }

        fn delete(&self) -> Result<(), keyring::Error> {
            let mut guard = lock_unpoisoned(&self.state);
            if let Some(err) = Self::make_err(guard.fail_delete, "mock delete failed") {
                return Err(err);
            }
            guard.value = None;
            Ok(())
        }
    }

    #[test]
    fn keyring_store_removes_stale_fallback_file() {
        let dir = tempfile::tempdir().unwrap();
        let (backend, _state) = MockKeyring::new(None);
        let store = MasterKeyStore::with_backend(dir.path().to_path_buf(), Box::new(backend));

        // Pre-seed a stale `master.key` on disk.
        std::fs::create_dir_all(store.fallback_path().parent().unwrap()).unwrap();
        std::fs::write(store.fallback_path(), BASE64_STANDARD.encode([1u8; 32])).unwrap();
        assert!(store.fallback_path().exists());

        let k2 = MasterKey::from_bytes([2u8; 32]);
        store.store(&k2).unwrap();

        assert!(
            !store.fallback_path().exists(),
            "stale master.key must be removed after keyring write succeeds"
        );
        assert_eq!(store.load().unwrap().unwrap().as_bytes(), k2.as_bytes());
    }

    #[test]
    fn keyring_transient_failure_refuses_split_brain_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let k1 = MasterKey::from_bytes([1u8; 32]);
        let (backend, state) = MockKeyring::new(Some(BASE64_STANDARD.encode(k1.as_bytes())));
        {
            let mut guard = lock_unpoisoned(&state);
            guard.fail_get = FailMode::Platform;
            guard.fail_set = FailMode::Platform;
            guard.fail_delete = FailMode::Platform;
        }
        let store = MasterKeyStore::with_backend(dir.path().to_path_buf(), Box::new(backend));

        let k2 = MasterKey::from_bytes([2u8; 32]);
        assert!(
            store.store(&k2).is_err(),
            "transient keyring lock must not silently write a diverging fallback master.key"
        );
        assert!(!store.fallback_path().exists());

        // Once the keyring unlocks, the original key K1 is intact.
        {
            let mut guard = lock_unpoisoned(&state);
            guard.fail_get = FailMode::None;
        }
        assert_eq!(store.load().unwrap().unwrap().as_bytes(), k1.as_bytes());
    }

    #[test]
    fn keyring_set_failure_falls_back_when_delete_clears_stale_entry() {
        let dir = tempfile::tempdir().unwrap();
        let k1 = MasterKey::from_bytes([1u8; 32]);
        let (backend, state) = MockKeyring::new(Some(BASE64_STANDARD.encode(k1.as_bytes())));
        lock_unpoisoned(&state).fail_set = FailMode::Platform;
        let store = MasterKeyStore::with_backend(dir.path().to_path_buf(), Box::new(backend));

        let k2 = MasterKey::from_bytes([2u8; 32]);
        store.store(&k2).unwrap();

        assert!(lock_unpoisoned(&state).value.is_none());
        assert!(store.fallback_path().exists());
        assert_eq!(
            store.load_uncached().unwrap().unwrap().as_bytes(),
            k2.as_bytes()
        );
    }

    #[test]
    fn headless_no_storage_access_falls_back_cleanly_to_file() {
        let dir = tempfile::tempdir().unwrap();
        let (backend, state) = MockKeyring::new(None);
        {
            let mut guard = lock_unpoisoned(&state);
            guard.fail_get = FailMode::NoStorageAccess;
            guard.fail_set = FailMode::NoStorageAccess;
            guard.fail_delete = FailMode::NoStorageAccess;
        }
        let store = MasterKeyStore::with_backend(dir.path().to_path_buf(), Box::new(backend));

        let k1 = MasterKey::from_bytes([11u8; 32]);
        store.store(&k1).unwrap();
        assert_eq!(
            store.load_uncached().unwrap().unwrap().as_bytes(),
            k1.as_bytes()
        );

        let k2 = MasterKey::from_bytes([22u8; 32]);
        store.store(&k2).unwrap();
        assert_eq!(
            store.load_uncached().unwrap().unwrap().as_bytes(),
            k2.as_bytes()
        );
    }

    #[test]
    fn keyring_store_succeeds_and_updates_cache_when_fallback_removal_fails() {
        let dir = tempfile::tempdir().unwrap();
        let k1 = MasterKey::from_bytes([1u8; 32]);
        let (backend, _state) = MockKeyring::new(Some(BASE64_STANDARD.encode(k1.as_bytes())));
        let store = MasterKeyStore::with_backend(dir.path().to_path_buf(), Box::new(backend));

        // Prime cache with K1, then place a non-empty directory at `master.key`
        // so `remove_file` fails cross-platform even after `backend.set` succeeds.
        assert_eq!(store.load().unwrap().unwrap().as_bytes(), k1.as_bytes());
        let blocking_dir = store.fallback_path();
        std::fs::create_dir_all(&blocking_dir).unwrap();
        std::fs::write(blocking_dir.join("blocker"), b"x").unwrap();

        let k2 = MasterKey::from_bytes([2u8; 32]);
        store
            .store(&k2)
            .expect("committed keyring write must not fail when stale fallback unlink fails");
        assert_eq!(
            store.load().unwrap().unwrap().as_bytes(),
            k2.as_bytes(),
            "cached key must reflect committed keyring key K2"
        );
        assert_eq!(
            store.load_uncached().unwrap().unwrap().as_bytes(),
            k2.as_bytes()
        );
    }

    #[test]
    fn keyring_transient_failure_refuses_split_brain_even_with_stale_fallback_file() {
        let dir = tempfile::tempdir().unwrap();
        let k1 = MasterKey::from_bytes([1u8; 32]);
        let stale_encoded = BASE64_STANDARD.encode([9u8; 32]);
        let (backend, state) = MockKeyring::new(Some(BASE64_STANDARD.encode(k1.as_bytes())));
        {
            let mut guard = lock_unpoisoned(&state);
            guard.fail_get = FailMode::Platform;
            guard.fail_set = FailMode::Platform;
            guard.fail_delete = FailMode::Platform;
        }
        let store = MasterKeyStore::with_backend(dir.path().to_path_buf(), Box::new(backend));

        // Pre-seed a stale `master.key` on disk; unknown keyring state must
        // still refuse fallback rather than silently diverging from locked K1.
        std::fs::create_dir_all(store.fallback_path().parent().unwrap()).unwrap();
        std::fs::write(store.fallback_path(), &stale_encoded).unwrap();

        let k2 = MasterKey::from_bytes([2u8; 32]);
        assert!(
            store.store(&k2).is_err(),
            "unknown keyring state must refuse fallback even when stale master.key exists"
        );
        assert_eq!(
            std::fs::read_to_string(store.fallback_path()).unwrap(),
            stale_encoded,
            "refused fallback must not overwrite existing master.key"
        );

        // Once the keyring unlocks, K1 remains authoritative.
        lock_unpoisoned(&state).fail_get = FailMode::None;
        assert_eq!(
            store.load_uncached().unwrap().unwrap().as_bytes(),
            k1.as_bytes()
        );
    }

    #[test]
    fn keyring_set_and_delete_failure_falls_back_when_keyring_confirmed_empty() {
        let dir = tempfile::tempdir().unwrap();
        let (backend, state) = MockKeyring::new(None);
        {
            let mut guard = lock_unpoisoned(&state);
            guard.fail_set = FailMode::Platform;
            guard.fail_delete = FailMode::Platform;
            guard.fail_get = FailMode::None;
        }
        let store = MasterKeyStore::with_backend(dir.path().to_path_buf(), Box::new(backend));

        let k2 = MasterKey::from_bytes([42u8; 32]);
        store.store(&k2).unwrap();
        assert_eq!(
            store.load_uncached().unwrap().unwrap().as_bytes(),
            k2.as_bytes()
        );
    }
}
