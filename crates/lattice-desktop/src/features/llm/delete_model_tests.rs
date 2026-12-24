#[cfg(test)]
mod tests {
    //! The use case is DB-as-SSOT: existence and freed size come from the
    //! `models` table, the filesystem is cleaned best-effort. Tests therefore
    //! seed an in-memory SQLite repository and use the storage mock only to
    //! observe filesystem-side effects.

    use crate::features::llm::dto::DeleteModelRequestDto;
    use crate::features::llm::use_cases::DeleteModelUseCase;
    use crate::infrastructure::persistence::repositories::downloaded_models::DownloadedModelRepository as ConcreteRepo;
    use chrono::Utc;
    use lattice_core::application::ports::model_storage::{
        DownloadedModel as StoredModel, MockModelStoragePort, ModelStoragePort,
    };
    use lattice_core::domain::models::downloaded::{DownloadedModel, ModelLocation};
    use lattice_core::domain::repositories::downloaded_model_repository::DownloadedModelRepository;
    use lattice_core::shared::error::AppError;
    use lattice_core::shared::persistence::Database;
    use std::path::PathBuf;
    use std::sync::Arc;

    async fn setup_repo() -> ConcreteRepo {
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .expect("run migrations");
        ConcreteRepo::new(Database::new(pool))
    }

    fn make_local_model(model_id: &str, size_bytes: i64) -> DownloadedModel {
        DownloadedModel::new(
            uuid::Uuid::new_v4().to_string(),
            format!("Test Model {}", model_id),
            model_id.to_string(),
            ModelLocation::LocalFile {
                path: std::path::PathBuf::from(format!("/tmp/{}.gguf", model_id)),
            },
            size_bytes,
            "llama".to_string(),
            None,
        )
        .expect("create local model")
    }

    async fn register(repo: &ConcreteRepo, model_id: &str, size_bytes: i64) {
        repo.save(&make_local_model(model_id, size_bytes))
            .await
            .expect("seed model in DB");
    }

    fn use_case(storage: Arc<MockModelStoragePort>, repo: &ConcreteRepo) -> DeleteModelUseCase {
        let repository: Arc<dyn DownloadedModelRepository> = Arc::new(repo.clone());
        DeleteModelUseCase::new(storage, repository)
    }

    fn request(model_id: &str) -> DeleteModelRequestDto {
        DeleteModelRequestDto {
            model_id: model_id.to_string(),
        }
    }

    #[tokio::test]
    async fn test_delete_model_success() {
        let repo = setup_repo().await;
        register(&repo, "phi-3-mini", 1_800_000_000).await;

        let storage = Arc::new(MockModelStoragePort::with_models());
        let use_case = use_case(storage.clone(), &repo);

        let response = use_case
            .execute(request("phi-3-mini"))
            .await
            .expect("delete succeeds");

        assert!(response.success);
        assert_eq!(response.freed_space_gb, 1.8);
        assert!(!storage.is_model_downloaded("phi-3-mini").await.unwrap());
        assert!(repo
            .find_by_model_id("phi-3-mini")
            .await
            .expect("query DB")
            .is_none());
    }

    #[tokio::test]
    async fn test_delete_model_not_found() {
        let repo = setup_repo().await;
        let storage = Arc::new(MockModelStoragePort::new());
        let use_case = use_case(storage, &repo);

        let result = use_case.execute(request("nonexistent")).await;

        match result {
            Err(AppError::NotFound(msg)) => {
                assert!(msg.contains("not registered"));
            }
            _ => panic!("Expected NotFound error"),
        }
    }

    #[tokio::test]
    async fn test_delete_model_empty_id() {
        let repo = setup_repo().await;
        let storage = Arc::new(MockModelStoragePort::new());
        let use_case = use_case(storage, &repo);

        let result = use_case.execute(request("")).await;

        match result {
            Err(AppError::InvalidInput(msg)) => {
                assert!(msg.contains("cannot be empty"));
            }
            _ => panic!("Expected InvalidInput error"),
        }
    }

    #[tokio::test]
    async fn test_delete_model_calculates_freed_space() {
        let repo = setup_repo().await;
        register(&repo, "test-model", 4_100_000_000).await;

        let storage = Arc::new(MockModelStoragePort::new());
        storage.add_model(StoredModel {
            model_id: "test-model".to_string(),
            path: PathBuf::from("/models/test"),
            size_bytes: 4_100_000_000,
            downloaded_at: Utc::now(),
        });

        let use_case = use_case(storage, &repo);

        let response = use_case
            .execute(request("test-model"))
            .await
            .expect("delete succeeds");

        assert!(response.success);
        assert_eq!(response.freed_space_gb, 4.1);
    }

    #[tokio::test]
    async fn test_delete_model_removes_from_storage() {
        let repo = setup_repo().await;
        register(&repo, "mistral-7b", 4_100_000_000).await;

        let storage = Arc::new(MockModelStoragePort::with_models());
        let use_case = use_case(storage.clone(), &repo);
        assert_eq!(storage.model_count(), 2);

        use_case
            .execute(request("mistral-7b"))
            .await
            .expect("delete succeeds");

        assert_eq!(storage.model_count(), 1);
        assert!(!storage.is_model_downloaded("mistral-7b").await.unwrap());
    }

    #[tokio::test]
    async fn test_delete_model_large_model() {
        let repo = setup_repo().await;
        register(&repo, "large-model", 26_000_000_000).await;

        let storage = Arc::new(MockModelStoragePort::new());
        let use_case = use_case(storage, &repo);

        let response = use_case
            .execute(request("large-model"))
            .await
            .expect("delete succeeds");

        assert!(response.success);
        assert_eq!(response.freed_space_gb, 26.0);
    }

    #[tokio::test]
    async fn test_delete_model_small_model() {
        let repo = setup_repo().await;
        register(&repo, "tiny-model", 1_100_000_000).await;

        let storage = Arc::new(MockModelStoragePort::new());
        let use_case = use_case(storage, &repo);

        let response = use_case
            .execute(request("tiny-model"))
            .await
            .expect("delete succeeds");

        assert!(response.success);
        assert_eq!(response.freed_space_gb, 1.1);
    }

    #[tokio::test]
    async fn test_delete_model_multiple_deletions() {
        let repo = setup_repo().await;
        register(&repo, "phi-3-mini", 1_800_000_000).await;
        register(&repo, "mistral-7b", 4_100_000_000).await;

        let storage = Arc::new(MockModelStoragePort::with_models());
        let use_case = use_case(storage.clone(), &repo);

        use_case
            .execute(request("phi-3-mini"))
            .await
            .expect("first delete succeeds");
        use_case
            .execute(request("mistral-7b"))
            .await
            .expect("second delete succeeds");

        assert_eq!(storage.model_count(), 0);
    }

    #[tokio::test]
    async fn test_delete_model_cannot_delete_twice() {
        let repo = setup_repo().await;
        register(&repo, "phi-3-mini", 1_800_000_000).await;

        let storage = Arc::new(MockModelStoragePort::with_models());
        let use_case = use_case(storage, &repo);

        use_case
            .execute(request("phi-3-mini"))
            .await
            .expect("first delete succeeds");

        match use_case.execute(request("phi-3-mini")).await {
            Err(AppError::NotFound(_)) => {}
            _ => panic!("Expected NotFound error on second deletion"),
        }
    }

    /// A model whose files were removed outside the app is still deleted from the
    /// `models` table.
    #[tokio::test]
    async fn test_delete_model_db_path_handles_missing_file_gracefully() {
        let repo = setup_repo().await;
        register(&repo, "phantom-model", 2_500_000_000).await;

        // Filesystem mock has NO file: delete_model returns NotFound.
        let storage = Arc::new(MockModelStoragePort::new());
        let use_case = use_case(storage, &repo);

        let response = use_case
            .execute(request("phantom-model"))
            .await
            .expect("DB-SSOT delete should succeed despite missing file");

        assert!(response.success);
        assert_eq!(response.freed_space_gb, 2.5);
        assert!(
            repo.find_by_model_id("phantom-model")
                .await
                .expect("query DB after delete")
                .is_none(),
            "DB row must be removed (authoritative delete)"
        );
    }
}
