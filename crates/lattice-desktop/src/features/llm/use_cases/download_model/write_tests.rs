//! A model's rows land together: its file rows with it, its failure with its files.

use super::*;
use crate::features::llm::engine::HardcodedModelCatalog;
use crate::infrastructure::adapters::fs::{TokioChecksumAdapter, TokioFileSystemAdapter};
use crate::infrastructure::file_system::FileSystemAdapter;
use crate::infrastructure::persistence::repositories::downloaded_models::DownloadedModelRepository;
use async_trait::async_trait;
use lattice_core::application::ports::download_manager::DownloadEvent;
use lattice_core::domain::download::{DownloadError, DownloadSession};
use lattice_core::domain::models::metadata::ModelFileMetadata;
use lattice_core::domain::models::selection::{
    ModelCategory, ModelFormat, ModelMetadata, PerformanceTier,
};
use lattice_core::shared::persistence::Database;
use sqlx::SqlitePool;
use tokio::sync::{mpsc, RwLock};

/// A download manager that refuses every start.
struct RefusingDownloads;

#[async_trait]
impl DownloadManager for RefusingDownloads {
    async fn start_download(&self, _request: DownloadRequest) -> Result<String, DownloadError> {
        Err(DownloadError::InvalidUrl("refused".into()))
    }
    async fn enqueue_download(&self, _request: DownloadRequest) -> Result<String, DownloadError> {
        Err(DownloadError::InvalidUrl("refused".into()))
    }
    async fn start_download_batch(
        &self,
        _items: Vec<DownloadBatchItem>,
    ) -> Result<Vec<String>, DownloadError> {
        Err(DownloadError::InvalidUrl("refused".into()))
    }
    async fn pause_download(&self, _id: &str) -> Result<(), DownloadError> {
        Ok(())
    }
    async fn resume_download(&self, _id: &str) -> Result<(), DownloadError> {
        Ok(())
    }
    async fn cancel_download(&self, _id: &str) -> Result<(), DownloadError> {
        Ok(())
    }
    async fn get_download_status(
        &self,
        _id: &str,
    ) -> Result<Option<DownloadSession>, DownloadError> {
        Ok(None)
    }
    async fn list_downloads(&self) -> Result<Vec<DownloadSession>, DownloadError> {
        Ok(Vec::new())
    }
    async fn list_active_downloads(&self) -> Result<Vec<DownloadSession>, DownloadError> {
        Ok(Vec::new())
    }
    async fn retry_download(&self, _id: &str) -> Result<(), DownloadError> {
        Ok(())
    }
    async fn delete_download(&self, _id: &str) -> Result<(), DownloadError> {
        Ok(())
    }
    async fn clear_completed_downloads(&self) -> Result<usize, DownloadError> {
        Ok(0)
    }
    async fn delete_pending_by_model(&self, _model_id: &str) -> Result<u64, DownloadError> {
        Ok(0)
    }
    async fn process_pending_queue(&self) -> Result<(), DownloadError> {
        Ok(())
    }
    fn subscribe_to_events(&self) -> Arc<RwLock<Option<mpsc::Receiver<DownloadEvent>>>> {
        let (_tx, rx) = mpsc::channel(1);
        Arc::new(RwLock::new(Some(rx)))
    }
}

/// A keychain with nothing in it.
struct EmptyKeychain;

#[async_trait]
impl CredentialsPort for EmptyKeychain {
    async fn set_api_key(&self, _service: &str, _key: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn get_api_key(&self, _service: &str) -> Result<Option<String>, AppError> {
        Ok(None)
    }
    async fn delete_api_key(&self, _service: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn has_api_key(&self, _service: &str) -> Result<bool, AppError> {
        Ok(false)
    }
    async fn clear_all_credentials(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn set_custom_endpoint(&self, _endpoint: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn get_custom_endpoint(&self) -> Result<Option<String>, AppError> {
        Ok(None)
    }
}

async fn use_case() -> (DownloadModelUseCase, SqlitePool) {
    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool.clone());
    let use_case = DownloadModelUseCase::new(
        Arc::new(HardcodedModelCatalog::new()),
        Arc::new(DownloadedModelRepository::new(db.clone())),
        Arc::new(RefusingDownloads),
        Arc::new(FileSystemAdapter::new()),
        Arc::new(EmptyKeychain),
        Arc::new(TokioChecksumAdapter),
        Arc::new(TokioFileSystemAdapter),
        db,
    );
    (use_case, pool)
}

fn curated(files: Vec<ModelFileMetadata>) -> ModelMetadata {
    ModelMetadata {
        id: "write-test".into(),
        name: "Write Test".into(),
        category: ModelCategory::Embedding,
        description: "a synthetic model".into(),
        size_gb: 0.0,
        context_length: 512,
        performance_tier: PerformanceTier::Balanced,
        supported_quantizations: vec![],
        capabilities: vec![],
        download_url: Some("https://example.com/write-test".into()),
        license: "unknown".into(),
        requires_auth: false,
        model_id: None,
        default_filename: Some("weights.bin".into()),
        files,
        total_size_bytes: 10,
        embedding_dimensions: None,
        embedding_compatibility: None,
        format: ModelFormat::Gguf,
    }
}

/// No GGUF file: a GGUF is read over the network before anything is written.
fn two_files() -> Vec<ModelFileMetadata> {
    vec![
        ModelFileMetadata::new(
            "model.safetensors".into(),
            "https://example.com/w".into(),
            8,
        ),
        ModelFileMetadata::new("tokenizer.json".into(), "https://example.com/t".into(), 2),
    ]
}

/// Rows of this model only: the init migration seeds a bundled model of its own.
async fn models_with_id(pool: &SqlitePool, model_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM models WHERE model_id = ?")
        .bind(model_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn refuse_file_rows(pool: &SqlitePool) {
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_file_rows BEFORE INSERT ON model_files
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn refuse_failed_files(pool: &SqlitePool) {
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_failed_files BEFORE UPDATE OF status ON model_files
         WHEN NEW.status = 'failed'
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn model_status(pool: &SqlitePool, model_id: &str) -> String {
    sqlx::query_scalar("SELECT status FROM models WHERE model_id = ?")
        .bind(model_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_single_file_model_row_does_not_land_without_its_file_row() {
    let (use_case, pool) = use_case().await;
    refuse_file_rows(&pool).await;
    let id = "write-test-single-pending";
    let paths = ModelPaths::new(id).unwrap();

    let meta = curated(vec![]);
    let plan = planned_files(id, &meta).unwrap();

    let result = use_case
        .download_planned(id, &meta, paths.unified_path(), &paths, &plan)
        .await;

    assert!(result.is_err_and(|error| error.to_string().contains("injected")));
    assert_eq!(models_with_id(&pool, id).await, 0);
}

#[tokio::test]
async fn a_single_file_model_that_cannot_start_is_failed_with_its_file_or_not_at_all() {
    let (use_case, pool) = use_case().await;
    let id = "write-test-single-failed";
    let paths = ModelPaths::new(id).unwrap();
    refuse_failed_files(&pool).await;
    let meta = curated(vec![]);
    let plan = planned_files(id, &meta).unwrap();

    let result = use_case
        .download_planned(id, &meta, paths.unified_path(), &paths, &plan)
        .await;

    assert!(result.is_err());
    assert_eq!(model_status(&pool, id).await, "pending");
}

#[tokio::test]
async fn a_multi_file_model_row_does_not_land_without_its_file_rows() {
    let (use_case, pool) = use_case().await;
    refuse_file_rows(&pool).await;
    let id = "write-test-multi-pending";
    let paths = ModelPaths::new(id).unwrap();

    let meta = curated(two_files());
    let plan = planned_files(id, &meta).unwrap();

    let result = use_case
        .download_planned(id, &meta, paths.unified_path(), &paths, &plan)
        .await;

    assert!(result.is_err_and(|error| error.to_string().contains("injected")));
    assert_eq!(models_with_id(&pool, id).await, 0);
}

#[tokio::test]
async fn a_multi_file_model_that_cannot_start_is_failed_with_its_files_or_not_at_all() {
    let (use_case, pool) = use_case().await;
    let id = "write-test-multi-failed";
    let paths = ModelPaths::new(id).unwrap();
    refuse_failed_files(&pool).await;
    let meta = curated(two_files());
    let plan = planned_files(id, &meta).unwrap();

    let result = use_case
        .download_planned(id, &meta, paths.unified_path(), &paths, &plan)
        .await;

    assert!(result.is_err());
    assert_eq!(model_status(&pool, id).await, "pending");
}

#[tokio::test]
async fn huggingface_token_is_loaded_for_hf_urls_even_when_requires_auth_is_false() {
    use lattice_core::application::services::credentials::{
        memory::InMemoryCredentials, CredentialKey,
    };

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let credentials = Arc::new(InMemoryCredentials::default());
    credentials
        .set_api_key(CredentialKey::HuggingFaceToken.as_str(), "hf_token_123")
        .await
        .unwrap();

    let use_case = DownloadModelUseCase::new(
        Arc::new(HardcodedModelCatalog::new()),
        Arc::new(DownloadedModelRepository::new(db.clone())),
        Arc::new(RefusingDownloads),
        Arc::new(FileSystemAdapter::new()),
        credentials,
        Arc::new(TokioChecksumAdapter),
        Arc::new(TokioFileSystemAdapter),
        db,
    );

    let mut meta = curated(vec![]);
    meta.requires_auth = false;
    let hf_plan = vec![PlannedFile {
        filename: "model.gguf".into(),
        url: "https://huggingface.co/org/gated-repo/resolve/main/model.gguf".into(),
        size_bytes: 100,
        expected_size: Some(100),
        checksum: None,
    }];
    assert_eq!(
        use_case
            .huggingface_token("hf.test", &meta, &hf_plan)
            .await
            .unwrap(),
        Some("hf_token_123".to_string())
    );

    // When requires_auth is true and keychain is empty, return InvalidInput.
    let (empty_use_case, _) = use_case_with_empty_keychain().await;
    meta.requires_auth = true;
    assert!(matches!(
        empty_use_case
            .huggingface_token("hf.test", &meta, &hf_plan)
            .await,
        Err(AppError::InvalidInput(_))
    ));
}

async fn use_case_with_empty_keychain() -> (DownloadModelUseCase, SqlitePool) {
    use_case().await
}

#[tokio::test]
async fn download_planned_forwards_planned_expected_size_to_download_requests() {
    struct CapturingDownloads(Arc<std::sync::Mutex<Vec<DownloadRequest>>>);

    #[async_trait]
    impl DownloadManager for CapturingDownloads {
        async fn start_download(&self, _request: DownloadRequest) -> Result<String, DownloadError> {
            Ok("id".into())
        }
        async fn enqueue_download(
            &self,
            _request: DownloadRequest,
        ) -> Result<String, DownloadError> {
            Ok("id".into())
        }
        async fn start_download_batch(
            &self,
            items: Vec<DownloadBatchItem>,
        ) -> Result<Vec<String>, DownloadError> {
            let mut guard = self.0.lock().unwrap();
            let mut ids = Vec::new();
            for item in items {
                for req in item.requests {
                    guard.push(req);
                    ids.push(format!("dl-{}", guard.len()));
                }
            }
            Ok(ids)
        }
        async fn pause_download(&self, _id: &str) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn resume_download(&self, _id: &str) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn cancel_download(&self, _id: &str) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn get_download_status(
            &self,
            _id: &str,
        ) -> Result<Option<DownloadSession>, DownloadError> {
            Ok(None)
        }
        async fn list_downloads(&self) -> Result<Vec<DownloadSession>, DownloadError> {
            Ok(Vec::new())
        }
        async fn list_active_downloads(&self) -> Result<Vec<DownloadSession>, DownloadError> {
            Ok(Vec::new())
        }
        async fn retry_download(&self, _id: &str) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn delete_download(&self, _id: &str) -> Result<(), DownloadError> {
            Ok(())
        }
        async fn clear_completed_downloads(&self) -> Result<usize, DownloadError> {
            Ok(0)
        }
        async fn delete_pending_by_model(&self, _model_id: &str) -> Result<u64, DownloadError> {
            Ok(0)
        }
        async fn process_pending_queue(&self) -> Result<(), DownloadError> {
            Ok(())
        }
        fn subscribe_to_events(&self) -> Arc<RwLock<Option<mpsc::Receiver<DownloadEvent>>>> {
            let (_tx, rx) = mpsc::channel(1);
            Arc::new(RwLock::new(Some(rx)))
        }
    }

    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let db = Database::new(pool);
    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let use_case = DownloadModelUseCase::new(
        Arc::new(HardcodedModelCatalog::new()),
        Arc::new(DownloadedModelRepository::new(db.clone())),
        Arc::new(CapturingDownloads(Arc::clone(&captured))),
        Arc::new(FileSystemAdapter::new()),
        Arc::new(EmptyKeychain),
        Arc::new(TokioChecksumAdapter),
        Arc::new(TokioFileSystemAdapter),
        db,
    );

    let id = "expected-size-forwarding";
    let paths = ModelPaths::new(id).unwrap();
    let files = vec![
        ModelFileMetadata::new(
            "model.safetensors".into(),
            "https://example.com/w".into(),
            1234,
        ),
        ModelFileMetadata::new("tokenizer.json".into(), "https://example.com/t".into(), 0),
    ];
    let meta = curated(files);
    let plan = planned_files(id, &meta).unwrap();

    use_case
        .download_planned(id, &meta, paths.unified_path(), &paths, &plan)
        .await
        .unwrap();

    let requests = captured.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].expected_bytes, Some(1234));
    assert_eq!(requests[1].expected_bytes, None);
}
