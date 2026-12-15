//! Credentials Adapter Implementation
//!
//! Implements CredentialsPort over the OS keyring (`SecureStorage`).
//!
//! # Security
//! - API keys stored in OS-level keyring (Windows Credential Manager, macOS Keychain, Linux Secret Service)
//! - Custom endpoints stored in config file (not sensitive)
//! - Never stores credentials in plaintext

use crate::infrastructure::security::keyring_storage::SecureStorage;
use async_trait::async_trait;
use lattice_core::application::ports::credentials_port::CredentialsPort;
use lattice_core::application::services::credentials::CredentialKey;
use lattice_core::shared::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::info;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EndpointConfig {
    custom_endpoint: Option<String>,
}

/// Credentials adapter using OS keyring
pub struct CredentialsAdapter {
    storage: Arc<SecureStorage>,
    config_path: PathBuf,
}

impl CredentialsAdapter {
    pub fn new(config_path: PathBuf) -> Self {
        Self {
            storage: Arc::new(SecureStorage::new()),
            config_path,
        }
    }

    /// Explicit OS-keyring constructor for manual `#[ignore]` live evals.
    pub fn os_keyring(config_path: PathBuf) -> Self {
        Self {
            storage: Arc::new(SecureStorage::os_keyring()),
            config_path,
        }
    }

    pub fn with_service(service: String, config_path: PathBuf) -> Self {
        Self {
            storage: Arc::new(SecureStorage::with_service(service)),
            config_path,
        }
    }

    fn load_endpoint_config(config_path: &Path) -> Result<EndpointConfig> {
        if !config_path.exists() {
            return Ok(EndpointConfig {
                custom_endpoint: None,
            });
        }

        let content = fs::read_to_string(config_path)
            .map_err(|e| AppError::FileSystem(format!("Failed to read config: {}", e)))?;

        serde_json::from_str(&content)
            .map_err(|e| AppError::Serialization(format!("Failed to parse config: {}", e)))
    }

    fn save_endpoint_config(config_path: &Path, config: &EndpointConfig) -> Result<()> {
        if let Some(parent) = config_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| AppError::FileSystem(format!("Failed to create config dir: {}", e)))?;
        }

        let content = serde_json::to_string_pretty(config)
            .map_err(|e| AppError::Serialization(format!("Failed to serialize config: {}", e)))?;

        fs::write(config_path, content)
            .map_err(|e| AppError::FileSystem(format!("Failed to write config: {}", e)))
    }
}

#[async_trait]
impl CredentialsPort for CredentialsAdapter {
    async fn set_api_key(&self, service: &str, key: &str) -> Result<(), AppError> {
        let storage = Arc::clone(&self.storage);
        let service = service.to_owned();
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || storage.store_api_key(&service, &key))
            .await
            .map_err(|e| AppError::InternalError(format!("Keyring task failed: {e}")))?
    }

    async fn get_api_key(&self, service: &str) -> Result<Option<String>, AppError> {
        let storage = Arc::clone(&self.storage);
        let service = service.to_owned();
        tokio::task::spawn_blocking(move || storage.get_api_key(&service))
            .await
            .map_err(|e| AppError::InternalError(format!("Keyring task failed: {e}")))?
    }

    async fn delete_api_key(&self, service: &str) -> Result<(), AppError> {
        let storage = Arc::clone(&self.storage);
        let service = service.to_owned();
        tokio::task::spawn_blocking(move || storage.delete_api_key(&service))
            .await
            .map_err(|e| AppError::InternalError(format!("Keyring task failed: {e}")))?
    }

    async fn has_api_key(&self, service: &str) -> Result<bool, AppError> {
        let storage = Arc::clone(&self.storage);
        let service = service.to_owned();
        tokio::task::spawn_blocking(move || storage.has_api_key(&service))
            .await
            .map_err(|e| AppError::InternalError(format!("Keyring task failed: {e}")))?
    }

    async fn clear_all_credentials(&self) -> Result<(), AppError> {
        let storage = Arc::clone(&self.storage);
        tokio::task::spawn_blocking(move || {
            // The OS keyring API doesn't support enumeration, so the names are
            // listed: the legacy cloud names and every `CredentialKey`.
            let legacy_services = [
                "anthropic_api_key",
                "openai_api_key",
                "google_api_key",
                "anthropic",
                "openai",
                "google",
            ];

            for service in legacy_services
                .into_iter()
                .chain(CredentialKey::ALL.into_iter().map(CredentialKey::as_str))
            {
                let _ = storage.delete_api_key(service);
            }
        })
        .await
        .map_err(|e| AppError::InternalError(format!("Keyring clear task failed: {e}")))?;

        info!("All credentials cleared");
        Ok(())
    }

    async fn set_custom_endpoint(&self, endpoint: &str) -> Result<(), AppError> {
        let config_path = self.config_path.clone();
        let config = EndpointConfig {
            custom_endpoint: Some(endpoint.to_string()),
        };
        tokio::task::spawn_blocking(move || Self::save_endpoint_config(&config_path, &config))
            .await
            .map_err(|e| AppError::InternalError(format!("Config save task failed: {e}")))?
    }

    async fn get_custom_endpoint(&self) -> Result<Option<String>, AppError> {
        let config_path = self.config_path.clone();
        let config = tokio::task::spawn_blocking(move || Self::load_endpoint_config(&config_path))
            .await
            .map_err(|e| AppError::InternalError(format!("Config load task failed: {e}")))??;
        Ok(config.custom_endpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    #[ignore = "Requires OS keyring access - may not be available in CI"]
    async fn test_store_and_retrieve_api_key() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let adapter = CredentialsAdapter::with_service("com.lattice.test".to_string(), config_path);

        adapter
            .set_api_key("test_service", "test_key_12345")
            .await
            .unwrap();

        let retrieved = adapter.get_api_key("test_service").await.unwrap();
        assert_eq!(retrieved, Some("test_key_12345".to_string()));

        adapter.delete_api_key("test_service").await.unwrap();

        let after_delete = adapter.get_api_key("test_service").await.unwrap();
        assert_eq!(after_delete, None);
    }

    #[tokio::test]
    #[ignore = "Requires OS keyring access - may not be available in CI"]
    async fn test_has_api_key() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let adapter =
            CredentialsAdapter::with_service("com.lattice.test2".to_string(), config_path);

        assert!(!adapter.has_api_key("test_key").await.unwrap());

        adapter.set_api_key("test_key", "value").await.unwrap();
        assert!(adapter.has_api_key("test_key").await.unwrap());

        adapter.delete_api_key("test_key").await.unwrap();
    }

    #[tokio::test]
    async fn test_empty_key_rejected() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let adapter = CredentialsAdapter::new(config_path);

        let result = adapter.set_api_key("test", "").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_custom_endpoint() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let adapter = CredentialsAdapter::new(config_path);

        let endpoint = adapter.get_custom_endpoint().await.unwrap();
        assert_eq!(endpoint, None);

        adapter
            .set_custom_endpoint("http://localhost:8080")
            .await
            .unwrap();

        let endpoint = adapter.get_custom_endpoint().await.unwrap();
        assert_eq!(endpoint, Some("http://localhost:8080".to_string()));
    }

    #[tokio::test]
    #[ignore = "Requires OS keyring access - may not be available in CI"]
    async fn test_clear_all_credentials() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let adapter =
            CredentialsAdapter::with_service("com.lattice.test3".to_string(), config_path);

        adapter
            .set_api_key("anthropic_api_key", "key1")
            .await
            .unwrap();
        adapter.set_api_key("openai_api_key", "key2").await.unwrap();

        adapter.clear_all_credentials().await.unwrap();

        assert!(!adapter.has_api_key("anthropic_api_key").await.unwrap());
        assert!(!adapter.has_api_key("openai_api_key").await.unwrap());
    }
}
