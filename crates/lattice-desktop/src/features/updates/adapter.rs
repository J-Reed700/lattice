//! Update Checker Adapter Implementation
//!
//! Implements UpdateCheckerPort using Tauri's updater.
//!
//! # Features
//! - Check for application updates
//! - Get current version
//! - Fetch release notes
//! - Provide download URLs
//!
//! # Notes
//! - Uses Tauri's built-in updater when available
//! - Falls back to manual version checking if updater is not configured
//! - Respects update configuration in tauri.conf.json

use async_trait::async_trait;
use lattice_core::application::ports::update_checker_port::{UpdateCheckerPort, UpdateInfoData};
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::http::reqwest_client_builder;
use semver::Version;
use serde::{Deserialize, Serialize};
use tracing::{error, info};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const GITHUB_REPO: &str = "J-Reed700/lattice";
const GITHUB_API_BASE: &str = "https://api.github.com/repos";

#[derive(Debug, Serialize, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    prerelease: bool,
    draft: bool,
}

/// Update checker using GitHub releases API
pub struct UpdateCheckerAdapter {
    api_base: String,
    repo: String,
    current_version: String,
    client: std::result::Result<reqwest::Client, String>,
}

impl UpdateCheckerAdapter {
    pub fn new() -> Self {
        Self::with_repo(GITHUB_REPO.to_string())
    }

    pub fn with_repo(repo: String) -> Self {
        Self::build(GITHUB_API_BASE.to_string(), repo)
    }

    #[cfg(test)]
    fn with_api_base(api_base: String, repo: String) -> Self {
        Self::build(api_base, repo)
    }

    fn build(api_base: String, repo: String) -> Self {
        let client = reqwest_client_builder()
            .user_agent("Lattice-Desktop")
            .build()
            .map_err(|e| format!("Failed to create HTTP client: {}", WithCauses(&e)));
        Self {
            api_base,
            repo,
            current_version: APP_VERSION.to_string(),
            client,
        }
    }

    /// Fetch latest release from GitHub API
    async fn fetch_latest_release(&self) -> Result<GitHubRelease> {
        let url = format!("{}/{}/releases/latest", self.api_base, self.repo);

        let client = self
            .client
            .as_ref()
            .map_err(|e| AppError::Network(e.clone()))?;

        let response = client.get(&url).send().await.map_err(|e| {
            AppError::Network(format!("Failed to fetch release info: {}", WithCauses(&e)))
        })?;

        if !response.status().is_success() {
            return Err(AppError::Network(format!(
                "GitHub API returned status: {}",
                response.status()
            )));
        }

        let release: GitHubRelease = response.json().await.map_err(|e| {
            AppError::Serialization(format!("Failed to parse release info: {}", WithCauses(&e)))
        })?;

        Ok(release)
    }

    /// Compare version strings according to Semantic Versioning.
    fn is_newer_version(&self, current: &str, latest: &str) -> bool {
        let parse = |value: &str| Version::parse(value.trim().trim_start_matches('v'));
        match (parse(current), parse(latest)) {
            (Ok(current), Ok(latest)) => latest.cmp_precedence(&current).is_gt(),
            (current_result, latest_result) => {
                tracing::warn!(
                    current,
                    latest,
                    current_error = ?current_result.err(),
                    latest_error = ?latest_result.err(),
                    "Ignoring update comparison with an invalid semantic version"
                );
                false
            }
        }
    }
}

impl Default for UpdateCheckerAdapter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl UpdateCheckerPort for UpdateCheckerAdapter {
    async fn check_for_updates(&self) -> Result<UpdateInfoData, AppError> {
        info!(
            "Checking for updates (current version: {})",
            self.current_version
        );

        let release = match self.fetch_latest_release().await {
            Ok(release) => release,
            Err(e) => {
                error!("Failed to check for updates: {}", e);
                return Err(e);
            }
        };

        // Skip drafts and prereleases
        if release.draft || release.prerelease {
            return Ok(UpdateInfoData {
                available: false,
                current_version: self.current_version.clone(),
                latest_version: None,
                download_url: None,
                release_notes: None,
            });
        }

        let latest_version = release.tag_name.clone();
        let available = self.is_newer_version(&self.current_version, &latest_version);

        if available {
            info!(
                "Update available: {} -> {}",
                self.current_version, latest_version
            );
        } else {
            info!("Already on latest version");
        }

        let download_url = url::Url::parse(&release.html_url)
            .ok()
            .filter(|parsed| {
                parsed.scheme() == "https"
                    && matches!(parsed.host_str(), Some("github.com" | "www.github.com"))
            })
            .map(|parsed| parsed.to_string());

        Ok(UpdateInfoData {
            available,
            current_version: self.current_version.clone(),
            latest_version: Some(latest_version),
            download_url,
            release_notes: release.body,
        })
    }

    fn get_current_version(&self) -> String {
        self.current_version.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_current_version() {
        let adapter = UpdateCheckerAdapter::new();
        let version = adapter.get_current_version();
        assert!(!version.is_empty());
    }

    #[test]
    fn test_version_comparison() {
        let adapter = UpdateCheckerAdapter::new();

        // Newer versions
        assert!(adapter.is_newer_version("1.0.0", "1.0.1"));
        assert!(adapter.is_newer_version("1.0.0", "1.1.0"));
        assert!(adapter.is_newer_version("1.0.0", "2.0.0"));
        assert!(adapter.is_newer_version("v1.0.0", "v1.0.1"));

        // Same version
        assert!(!adapter.is_newer_version("1.0.0", "1.0.0"));
        assert!(!adapter.is_newer_version("v1.0.0", "v1.0.0"));
        assert!(!adapter.is_newer_version("1.0.0", "1.0.0+build.2"));

        // Older versions
        assert!(!adapter.is_newer_version("1.0.1", "1.0.0"));
        assert!(!adapter.is_newer_version("1.1.0", "1.0.9"));
        assert!(!adapter.is_newer_version("2.0.0", "1.9.9"));

        // Pre-release identifiers participate in precedence.
        assert!(adapter.is_newer_version("1.0.0-beta.1", "1.0.0"));
        assert!(!adapter.is_newer_version("1.0.0", "1.0.0-beta.1"));

        // Partial or malformed versions are not silently reinterpreted.
        assert!(!adapter.is_newer_version("1.0", "1.0.0"));
        assert!(!adapter.is_newer_version("not-a-version", "2.0.0"));
    }

    #[tokio::test]
    async fn test_check_updates_propagates_network_or_not_found_error() {
        let adapter = UpdateCheckerAdapter::with_api_base(
            "http://127.0.0.1:9".to_string(),
            "nonexistent/repo".to_string(),
        );
        let Err(err) = adapter.check_for_updates().await else {
            panic!("failed release lookup must return Err");
        };
        assert!(
            matches!(err, AppError::Network(_)),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_custom_repo() {
        let adapter = UpdateCheckerAdapter::with_repo("custom/repo".to_string());
        assert_eq!(adapter.repo, "custom/repo");
    }
}
