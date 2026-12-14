//! # Generate Batch Embeddings Use Case
//!
//! Generates vector embeddings for multiple text inputs efficiently.
//!
//! This use case orchestrates:
//! 1. Batch validation (non-empty)
//! 2. Individual text validation (non-empty)
//! 3. Chunked batch embedding generation (internal sub-batches of 64)
//! 4. Order preservation (output matches input order)

use std::sync::Arc;

use crate::features::embedding::dto::{
    GenerateBatchEmbeddingsRequestDto, GenerateBatchEmbeddingsResponseDto,
};
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::shared::error::{AppError, Result};

/// Minimum batch size (1 item)
const MIN_BATCH_SIZE: usize = 1;

/// Internal sub-batch size sent to `EmbeddingPort::embed_batch` per call so
/// arbitrarily large batches scale cleanly without overwhelming a single
/// inference request.
const EMBEDDING_CHUNK_SIZE: usize = 64;

/// Generate batch embeddings use case.
///
/// Generates embeddings for multiple texts in bounded internal sub-batches:
/// - More efficient than repeated single calls
/// - Optimized for GPU/remote API batching
/// - Preserves input order across arbitrary batch sizes
///
/// ## Dependencies
///
/// - `EmbeddingPort`: Handles batch embedding generation
pub struct GenerateBatchEmbeddingsUseCase {
    embedding_service: Arc<dyn EmbeddingPort>,
}

impl GenerateBatchEmbeddingsUseCase {
    /// Create a new generate batch embeddings use case.
    pub fn new(embedding_service: Arc<dyn EmbeddingPort>) -> Self {
        Self { embedding_service }
    }

    /// Execute batch embedding generation.
    ///
    /// # Errors
    ///
    /// Returns error if:
    /// - Batch is empty
    /// - Any text is empty
    /// - Embedding generation fails
    pub async fn execute(
        &self,
        request: GenerateBatchEmbeddingsRequestDto,
    ) -> Result<GenerateBatchEmbeddingsResponseDto> {
        // 1. Validate batch is non-empty
        let batch_size = request.texts.len();

        if batch_size < MIN_BATCH_SIZE {
            return Err(AppError::InvalidInput("Batch cannot be empty".to_string()));
        }

        // 2. Validate each text
        for (i, text) in request.texts.iter().enumerate() {
            if text.trim().is_empty() {
                return Err(AppError::InvalidInput(format!(
                    "Text at index {} is empty",
                    i
                )));
            }
        }

        // 3. Normalize texts (trim whitespace)
        let normalized_texts: Vec<String> =
            request.texts.iter().map(|t| t.trim().to_string()).collect();

        // 4. Generate embeddings via port in internal chunks of 64, preserving order
        let mut embeddings = Vec::with_capacity(batch_size);
        for chunk in normalized_texts.chunks(EMBEDDING_CHUNK_SIZE) {
            let chunk_embeddings = self.embedding_service.embed_batch(chunk).await?;
            if chunk_embeddings.len() != chunk.len() {
                return Err(AppError::EmbeddingFailed {
                    reason: format!(
                        "Batch embedding response size mismatch: expected {}, got {}",
                        chunk.len(),
                        chunk_embeddings.len()
                    ),
                });
            }
            embeddings.extend(chunk_embeddings);
        }

        // 5. Return response
        Ok(GenerateBatchEmbeddingsResponseDto { embeddings })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;

    /// Mock embedding service for testing
    struct MockEmbeddingService {
        dimension: usize,
        should_fail: bool,
        chunk_sizes: parking_lot::Mutex<Vec<usize>>,
    }

    impl MockEmbeddingService {
        fn new(dimension: usize) -> Self {
            Self {
                dimension,
                should_fail: false,
                chunk_sizes: parking_lot::Mutex::new(Vec::new()),
            }
        }

        fn with_failure() -> Self {
            Self {
                dimension: 384,
                should_fail: true,
                chunk_sizes: parking_lot::Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl EmbeddingPort for MockEmbeddingService {
        async fn embed_single(&self, _text: &str) -> Result<Vec<f32>> {
            unimplemented!("Not used in batch tests")
        }

        async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            self.chunk_sizes.lock().push(texts.len());
            if self.should_fail {
                return Err(AppError::EmbeddingFailed {
                    reason: "Batch model error".to_string(),
                });
            }

            let embeddings = texts
                .iter()
                .map(|text| {
                    let value = (text.len() as f32) / 100.0;
                    vec![value; self.dimension]
                })
                .collect();

            Ok(embeddings)
        }

        fn dimension(&self) -> usize {
            self.dimension
        }

        async fn is_ready(&self) -> Result<bool> {
            Ok(!self.should_fail)
        }
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_small_batch() {
        let mock_service = Arc::new(MockEmbeddingService::new(384));
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service);

        let texts = vec![
            "First document".to_string(),
            "Second document".to_string(),
            "Third document".to_string(),
        ];

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto { texts })
            .await;

        assert!(result.is_ok());
        let response = result.unwrap();
        assert_eq!(response.embeddings.len(), 3);
        assert_eq!(response.embeddings[0].len(), 384);
        assert_eq!(response.embeddings[1].len(), 384);
        assert_eq!(response.embeddings[2].len(), 384);
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_large_batch() {
        let mock_service = Arc::new(MockEmbeddingService::new(384));
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service.clone());

        let texts: Vec<String> = (0..100).map(|i| format!("Document number {}", i)).collect();

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto { texts })
            .await;

        assert!(result.is_ok());
        let response = result.unwrap();
        assert_eq!(response.embeddings.len(), 100);
        assert_eq!(*mock_service.chunk_sizes.lock(), vec![64, 36]);
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_too_large() {
        let mock_service = Arc::new(MockEmbeddingService::new(384));
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service.clone());

        // Batches exceeding the legacy 100-item ceiling succeed via internal 64-item chunking
        let texts: Vec<String> = (0..150)
            .map(|i| format!("Document {}", "x".repeat(i + 1)))
            .collect();

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto {
                texts: texts.clone(),
            })
            .await;

        assert!(result.is_ok());
        let response = result.unwrap();
        assert_eq!(response.embeddings.len(), 150);
        assert_eq!(*mock_service.chunk_sizes.lock(), vec![64, 64, 22]);
        assert!(response.embeddings[0][0] < response.embeddings[75][0]);
        assert!(response.embeddings[75][0] < response.embeddings[149][0]);
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_empty_batch() {
        let mock_service = Arc::new(MockEmbeddingService::new(384));
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service);

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto { texts: vec![] })
            .await;

        assert!(result.is_err());
        match result.unwrap_err() {
            AppError::InvalidInput(msg) => assert!(msg.contains("empty")),
            _ => panic!("Expected InvalidInput error"),
        }
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_contains_empty_text() {
        let mock_service = Arc::new(MockEmbeddingService::new(384));
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service);

        let texts = vec![
            "Valid text".to_string(),
            "".to_string(), // Empty!
            "Another valid text".to_string(),
        ];

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto { texts })
            .await;

        assert!(result.is_err());
        match result.unwrap_err() {
            AppError::InvalidInput(msg) => {
                assert!(msg.contains("index 1"));
                assert!(msg.contains("empty"));
            }
            _ => panic!("Expected InvalidInput error"),
        }
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_long_text_is_not_refused_for_its_length() {
        let mock_service = Arc::new(MockEmbeddingService::new(384));
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service);

        let texts = vec![
            "Valid text".to_string(),
            "a".repeat(50_000),
            "Another valid text".to_string(),
        ];

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto { texts })
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_model_error() {
        let mock_service = Arc::new(MockEmbeddingService::with_failure());
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service);

        let texts = vec!["Text 1".to_string(), "Text 2".to_string()];

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto { texts })
            .await;

        assert!(result.is_err());
        match result.unwrap_err() {
            AppError::EmbeddingFailed { reason } => assert_eq!(reason, "Batch model error"),
            _ => panic!("Expected EmbeddingFailed error"),
        }
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_order_preserved() {
        let mock_service = Arc::new(MockEmbeddingService::new(384));
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service);

        let texts = vec![
            "Short".to_string(),
            "Medium length text".to_string(),
            "Very long text with many words".to_string(),
        ];

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto {
                texts: texts.clone(),
            })
            .await;

        assert!(result.is_ok());
        let response = result.unwrap();

        // Embeddings should correspond to text lengths (in our mock)
        // Short text → small value, long text → larger value
        assert!(response.embeddings[0][0] < response.embeddings[1][0]);
        assert!(response.embeddings[1][0] < response.embeddings[2][0]);
    }

    #[tokio::test]
    async fn test_generate_batch_embeddings_single_item() {
        let mock_service = Arc::new(MockEmbeddingService::new(384));
        let use_case = GenerateBatchEmbeddingsUseCase::new(mock_service);

        let texts = vec!["Single document".to_string()];

        let result = use_case
            .execute(GenerateBatchEmbeddingsRequestDto { texts })
            .await;

        assert!(result.is_ok()); // Batch of 1 is valid
        let response = result.unwrap();
        assert_eq!(response.embeddings.len(), 1);
    }
}
