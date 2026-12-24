//! Runtime-neutral contract for reading script-rendered web pages in a hidden
//! browser engine. The desktop shell implements [`BrowserPageReader`] using a
//! locked-down Tauri webview window; headless callers and tests may omit it.

use std::time::Duration;

use async_trait::async_trait;
use lattice_core::shared::error::{AppError, Result};

/// How long one read may take, challenge included. A Cloudflare check clears
/// in a few seconds when it clears at all.
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(25);

/// A page as the browser rendered it.
#[derive(Debug, Clone)]
pub struct BrowserPage {
    /// Where the browser ended up, after redirects and the challenge.
    pub final_url: String,
    pub title: Option<String>,
    /// Paragraph and heading text, chosen as the HTTP extractor chooses it.
    pub text: String,
}

/// A rendered DOM page with its complete HTML document.
#[derive(Debug, Clone)]
pub struct BrowserDomPage {
    pub final_url: String,
    pub title: Option<String>,
    pub html: String,
}

/// Why a read fails when the web service has no browser reader attached.
pub fn unavailable() -> AppError {
    AppError::ServiceNotAvailable("no browser is available to read pages".to_string())
}

/// Reads pages in a hidden browser window for sites that refuse plain HTTP
/// clients or require client-side JavaScript rendering.
#[async_trait]
pub trait BrowserPageReader: Send + Sync {
    async fn read(&self, url: &str, timeout: Duration) -> Result<BrowserPage>;
    async fn read_dom(&self, url: &str, timeout: Duration) -> Result<BrowserDomPage>;
    async fn read_document(&self, url: &str, timeout: Duration) -> Result<BrowserDomPage>;
}
