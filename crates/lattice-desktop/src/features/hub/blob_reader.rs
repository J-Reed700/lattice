//! Hub `BlobReader` adapter streaming scoped library files directly from disk.
//!
//! Hardened against symlink swapping and arbitrary file disclosure:
//! - Rejects symlinks (on all platforms via `symlink_metadata` plus `O_NOFOLLOW |
//!   O_NONBLOCK` on Unix via [`open_regular_file_nofollow`]).
//! - Verifies paths are either CAS-owned (`ContentAddressedStoragePort::owns`) or
//!   inside an allowed root (`FileAccessConfig::validate_path`), and enforces
//!   [`reject_sensitive_path`] against system/credential dirs and `data_dir`.

use crate::features::hub::repository::manifest_repo;
use crate::infrastructure::security::FileAccessConfig;
use async_trait::async_trait;
use lattice_core::application::ports::ContentAddressedStoragePort;
use lattice_core::shared::fs::confinement::{open_regular_file_nofollow, reject_sensitive_path};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{ContentDigest, HubError, HubResult, Sensitivity};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{BlobDownload, BlobReader};
use std::path::PathBuf;
use std::sync::Arc;

/// Opens readable document blobs under `EffectiveScope`, returning
/// [`HubError::NotFound`] whenever the digest is absent, out of scope, a
/// symlink, sensitive, or outside CAS / allowed roots.
pub struct CasBlobReader {
    database: Database,
    default_sensitivity: Sensitivity,
    data_dir: Option<PathBuf>,
    content_storage: Option<Arc<dyn ContentAddressedStoragePort>>,
    file_access: Option<Arc<FileAccessConfig>>,
}

impl CasBlobReader {
    pub fn new(database: Database, default_sensitivity: Sensitivity) -> Self {
        Self {
            database,
            default_sensitivity,
            data_dir: None,
            content_storage: None,
            file_access: None,
        }
    }

    pub fn with_data_dir(mut self, data_dir: PathBuf) -> Self {
        self.data_dir = Some(data_dir);
        self
    }

    pub fn with_content_storage(
        mut self,
        content_storage: Arc<dyn ContentAddressedStoragePort>,
    ) -> Self {
        self.content_storage = Some(content_storage);
        self
    }

    pub fn with_file_access(mut self, file_access: Arc<FileAccessConfig>) -> Self {
        self.file_access = Some(file_access);
        self
    }
}

#[async_trait]
impl BlobReader for CasBlobReader {
    async fn open_blob(
        &self,
        sha256: &ContentDigest,
        scope: &EffectiveScope,
    ) -> HubResult<BlobDownload> {
        let Some((file_path, mime_type)) = manifest_repo::resolve_readable_blob_path(
            &self.database,
            sha256,
            scope,
            self.default_sensitivity,
        )
        .await?
        else {
            return Err(HubError::NotFound);
        };

        let path = PathBuf::from(file_path);
        let data_dir = self.data_dir.clone();
        let content_storage = self.content_storage.clone();
        let file_access = self.file_access.clone();

        let (std_file, size_bytes) = tokio::task::spawn_blocking(move || -> HubResult<_> {
            // Reject final symlinks on all platforms (including Windows where
            // `O_NOFOLLOW` is unavailable) before canonicalizing.
            let link_meta = std::fs::symlink_metadata(&path).map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    HubError::NotFound
                } else {
                    HubError::Internal(format!("failed to stat blob path: {err}"))
                }
            })?;
            if link_meta.file_type().is_symlink() || !link_meta.file_type().is_file() {
                return Err(HubError::NotFound);
            }

            // Canonicalize before ownership/confinement checks so intermediate
            // directory symlinks (e.g. `<cas_root>/evil -> <data_dir>`) cannot
            // satisfy lexical prefix matching in `OwnedFolder::holds` or escape
            // `FileAccessConfig` roots.
            let canonical = std::fs::canonicalize(&path).map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound
                    || err.kind() == std::io::ErrorKind::InvalidInput
                    || err.kind() == std::io::ErrorKind::PermissionDenied
                    || is_symlink_loop_error(&err)
                {
                    HubError::NotFound
                } else {
                    HubError::Internal(format!("failed to canonicalize blob path: {err}"))
                }
            })?;

            let cas_owned = content_storage
                .as_ref()
                .is_some_and(|cas| cas.owns(&canonical));
            if cas_owned {
                // CAS blobs may sit under `<data_dir>/files` in headless `--data-dir`
                // mode, so `cas.owns(&canonical)` already confines them away from
                // `lattice.db` / `settings.json` / `master.key`; still enforce
                // OS/credential blocks.
                if reject_sensitive_path(&canonical, None).is_err() {
                    return Err(HubError::NotFound);
                }
            } else {
                if reject_sensitive_path(&canonical, data_dir.as_deref()).is_err() {
                    return Err(HubError::NotFound);
                }
                if content_storage.is_some() || file_access.is_some() {
                    let in_allowed_root = file_access
                        .as_ref()
                        .is_some_and(|cfg| cfg.validate_path(&canonical).is_ok());
                    if !in_allowed_root {
                        return Err(HubError::NotFound);
                    }
                }
            }

            let file = open_regular_file_nofollow(&canonical).map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound
                    || err.kind() == std::io::ErrorKind::InvalidInput
                    || err.kind() == std::io::ErrorKind::PermissionDenied
                    || is_symlink_loop_error(&err)
                {
                    HubError::NotFound
                } else {
                    HubError::Internal(format!("failed to open blob file: {err}"))
                }
            })?;
            let meta = file
                .metadata()
                .map_err(|err| HubError::Internal(format!("failed to stat blob file: {err}")))?;
            if !meta.is_file() {
                return Err(HubError::NotFound);
            }
            Ok((file, meta.len()))
        })
        .await
        .map_err(|err| HubError::Internal(format!("blob open task failed: {err}")))??;

        let file = tokio::fs::File::from_std(std_file);

        Ok(BlobDownload {
            sha256: *sha256,
            size_bytes,
            mime_type,
            stream: Box::new(file),
        })
    }
}

fn is_symlink_loop_error(err: &std::io::Error) -> bool {
    // On Unix `O_NOFOLLOW` fails with `ELOOP` (40 on Linux, 62 on macOS).
    matches!(err.raw_os_error(), Some(40 | 62))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::storage::content_addressed_storage::ContentAddressedStorage;
    use lattice_core::shared::testing::sqlite::migrated_in_memory;
    use lattice_hub::domain::{
        Capability, CapabilitySet, ClientId, Grant, GrantableSensitivity, Principal, VaultSelector,
    };
    use lattice_hub::policy::{Policy, Sync as SyncAction};
    use sha2::{Digest, Sha256};

    fn sync_scope() -> EffectiveScope {
        let grant = Grant::builder()
            .read_vaults(VaultSelector::all())
            .read_ceiling(Some(GrantableSensitivity::SENSITIVE))
            .capabilities(CapabilitySet::single(Capability::Sync))
            .build()
            .unwrap();
        let principal = Principal::from_authenticated(ClientId::new("sync-sec").unwrap(), grant);
        Policy::new()
            .permit::<SyncAction>(&principal, &VaultSelector::all())
            .unwrap()
            .scope()
            .clone()
    }

    async fn seed_doc(
        pool: &sqlx::SqlitePool,
        id: &str,
        path: &std::path::Path,
        bytes: &[u8],
    ) -> ContentDigest {
        let digest_bytes: [u8; 32] = Sha256::digest(bytes).into();
        let digest = ContentDigest::from_bytes(digest_bytes);
        sqlx::query(
            "INSERT INTO documents \
                (id, file_path, file_name, size_bytes, modified_at, checksum, status, owner_conversation_id) \
             VALUES (?, ?, 'doc.txt', ?, '2026-12-01T00:00:00Z', ?, 'indexed', NULL)",
        )
        .bind(id)
        .bind(path.to_string_lossy().as_ref())
        .bind(bytes.len() as i64)
        .bind(digest.to_hex())
        .execute(pool)
        .await
        .unwrap();
        digest
    }

    #[tokio::test]
    async fn blob_reader_rejects_symlinks_app_data_and_unallowed_roots() {
        let pool = migrated_in_memory().await.unwrap();
        let db = Database::new(pool.clone());
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("app-data");
        let cas_root = tmp.path().join("cas");
        let allowed_dir = tmp.path().join("vault");
        let outside_dir = tmp.path().join("outside");
        for d in [&data_dir, &cas_root, &allowed_dir, &outside_dir] {
            std::fs::create_dir_all(d).unwrap();
        }

        let cas: Arc<dyn ContentAddressedStoragePort> =
            Arc::new(ContentAddressedStorage::with_root(cas_root.clone()));
        let file_access = Arc::new(FileAccessConfig::new(vec![allowed_dir.clone()]));
        let reader = CasBlobReader::new(db, Sensitivity::Personal)
            .with_data_dir(data_dir.clone())
            .with_content_storage(Arc::clone(&cas))
            .with_file_access(file_access);
        let scope = sync_scope();

        // 1. Sensitive `data_dir` file (`lattice.db`) must be rejected.
        let secret_db = data_dir.join("lattice.db");
        std::fs::write(&secret_db, b"sqlite-secret-bytes").unwrap();
        let d_db = seed_doc(&pool, "doc_db", &secret_db, b"sqlite-secret-bytes").await;
        assert!(matches!(
            reader.open_blob(&d_db, &scope).await,
            Err(HubError::NotFound)
        ));

        // 2. Non-CAS file outside `allowed_roots` must be rejected.
        let outside_file = outside_dir.join("unallowed.txt");
        std::fs::write(&outside_file, b"outside-secret").unwrap();
        let d_out = seed_doc(&pool, "doc_out", &outside_file, b"outside-secret").await;
        assert!(matches!(
            reader.open_blob(&d_out, &scope).await,
            Err(HubError::NotFound)
        ));

        // 3. Symlink inside an allowed root pointing to a sensitive/outside file,
        //    and intermediate symlinked directories inside `cas_root` or `allowed_dir`
        //    pointing to `data_dir` or `outside_dir`, must all be rejected.
        #[cfg(unix)]
        {
            let link_path = allowed_dir.join("swapped.txt");
            std::os::unix::fs::symlink(&secret_db, &link_path).unwrap();
            let d_sym = seed_doc(&pool, "doc_sym", &link_path, b"sym-secret").await;
            assert!(matches!(
                reader.open_blob(&d_sym, &scope).await,
                Err(HubError::NotFound)
            ));

            let cas_link_data = cas_root.join("evil_data_dir");
            std::os::unix::fs::symlink(&data_dir, &cas_link_data).unwrap();
            let d_cas_escape_db = seed_doc(
                &pool,
                "doc_cas_escape_db",
                &cas_link_data.join("lattice.db"),
                b"cas-escape-db",
            )
            .await;
            assert!(matches!(
                reader.open_blob(&d_cas_escape_db, &scope).await,
                Err(HubError::NotFound)
            ));

            let cas_link_out = cas_root.join("evil_outside_dir");
            std::os::unix::fs::symlink(&outside_dir, &cas_link_out).unwrap();
            let d_cas_escape_out = seed_doc(
                &pool,
                "doc_cas_escape_out",
                &cas_link_out.join("unallowed.txt"),
                b"cas-escape-out",
            )
            .await;
            assert!(matches!(
                reader.open_blob(&d_cas_escape_out, &scope).await,
                Err(HubError::NotFound)
            ));

            let allowed_link_data = allowed_dir.join("evil_allowed_data");
            std::os::unix::fs::symlink(&data_dir, &allowed_link_data).unwrap();
            let d_allowed_escape = seed_doc(
                &pool,
                "doc_allowed_escape",
                &allowed_link_data.join("lattice.db"),
                b"allowed-escape-db",
            )
            .await;
            assert!(matches!(
                reader.open_blob(&d_allowed_escape, &scope).await,
                Err(HubError::NotFound)
            ));
        }

        // 4. Legitimate regular file inside an allowed root succeeds.
        let good_vault = allowed_dir.join("note.md");
        std::fs::write(&good_vault, b"hello vault").unwrap();
        let d_vault = seed_doc(&pool, "doc_vault", &good_vault, b"hello vault").await;
        let dl = reader.open_blob(&d_vault, &scope).await.unwrap();
        assert_eq!(dl.size_bytes, 11);

        // 5. Legitimate CAS-owned blob succeeds.
        let src = outside_dir.join("source.txt");
        std::fs::write(&src, b"cas-owned-body").unwrap();
        let imported = cas.import_file(&src).await.unwrap();
        let d_cas = seed_doc(&pool, "doc_cas", &imported.path, b"cas-owned-body").await;
        let dl_cas = reader.open_blob(&d_cas, &scope).await.unwrap();
        assert_eq!(dl_cas.size_bytes, 14);
    }
}
