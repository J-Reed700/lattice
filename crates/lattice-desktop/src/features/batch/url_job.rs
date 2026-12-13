//! A URL import's items: each page is fetched and ingested as one document.
use super::dto::BatchImportOptionsDto;
use super::file_job::EmbeddingLoader;
use super::items::BatchItem;
use super::worker::{ItemImporter, ItemResult};
use crate::features::web::dto::IngestWebUrlRequestDto;
use crate::features::web::use_cases::IngestWebUrlUseCase;
use async_trait::async_trait;
use lattice_core::shared::{
    error::{AppError, Result},
    runtime::jobs::JobContext,
};
use std::sync::Arc;

pub(crate) struct UrlImporter {
    pub ingest: Arc<IngestWebUrlUseCase>,
    pub load_embedding: EmbeddingLoader,
}

fn validate_url_import_options(requested: &serde_json::Value) -> Result<bool> {
    let options: Option<BatchImportOptionsDto> =
        serde_json::from_value(requested.clone()).map_err(|error| {
            AppError::InvalidInput(format!("Invalid batch URL import options: {error}"))
        })?;
    let extract_article = options
        .and_then(|opts| opts.extract_article)
        .unwrap_or(true);
    if !extract_article {
        return Err(AppError::InvalidInput(
            "Batch URL import requires article extraction; raw HTML import (extractArticle=false) is not supported"
                .into(),
        ));
    }
    Ok(extract_article)
}

#[async_trait]
impl ItemImporter for UrlImporter {
    async fn prepare(&self, context: &JobContext) -> Result<()> {
        validate_url_import_options(&context.job().requested)?;
        lattice_core::application::ports::require_loaded_ready((self.load_embedding)().await).await
    }

    async fn import(&self, context: &JobContext, item: &BatchItem) -> Result<ItemResult> {
        validate_url_import_options(&context.job().requested)?;
        // A page fetch may take long; cancelling drops it at once.
        let ingested = context
            .until_cancelled(self.ingest.execute(IngestWebUrlRequestDto {
                url: item.target.clone(),
            }))
            .await;
        Ok(match ingested {
            None => ItemResult::Stopped,
            Some(Ok(response)) => ItemResult::Imported {
                document_id: response.document_id,
            },
            Some(Err(error)) => ItemResult::Failed {
                error: error.to_string(),
                document_id: None,
            },
        })
    }

    fn noun(&self) -> &'static str {
        "URL"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_import_options_accept_default_and_true_and_reject_false() {
        assert!(validate_url_import_options(&serde_json::Value::Null).unwrap());
        assert!(
            validate_url_import_options(&serde_json::json!({ "extractArticle": true })).unwrap()
        );
        assert!(matches!(
            validate_url_import_options(&serde_json::json!({ "extractArticle": false })),
            Err(AppError::InvalidInput(_))
        ));
    }
}
