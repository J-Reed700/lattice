//! Hub `BlobReader` adapter streaming scoped library files directly from disk.

use crate::features::hub::repository::manifest_repo;
use async_trait::async_trait;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{ContentDigest, HubError, HubResult, Sensitivity};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::{BlobDownload, BlobReader};
use std::path::PathBuf;

/// Opens readable document blobs under `EffectiveScope`, returning
/// [`HubError::NotFound`] whenever the digest is absent or out of scope.
pub struct CasBlobReader {
    database: Database,
    default_sensitivity: Sensitivity,
}

impl CasBlobReader {
    pub fn new(database: Database, default_sensitivity: Sensitivity) -> Self {
        Self {
            database,
            default_sensitivity,
        }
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
        let file = tokio::fs::File::open(&path).await.map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                HubError::NotFound
            } else {
                HubError::Internal(format!("failed to open blob file: {err}"))
            }
        })?;
        let metadata = file
            .metadata()
            .await
            .map_err(|err| HubError::Internal(format!("failed to stat blob file: {err}")))?;
        if !metadata.is_file() {
            return Err(HubError::NotFound);
        }

        Ok(BlobDownload {
            sha256: *sha256,
            size_bytes: metadata.len(),
            mime_type,
            stream: Box::new(file),
        })
    }
}
