//! What can go wrong between this device and the Hub, and which of it to wait out.

use lattice_core::shared::error::AppError;
use lattice_hub::domain::ErrorCode;
use thiserror::Error;

/// Errors returned by [`SpokeHttpClient`](super::SpokeHttpClient).
#[derive(Debug, Error)]
pub enum SpokeError {
    #[error("invalid hub URL: {0}")]
    InvalidUrl(String),
    #[error("invalid bearer token header")]
    InvalidToken,
    #[error("local file error: {0}")]
    Io(String),
    #[error("HTTP transport error: {0}")]
    Transport(String),
    /// The Hub answered, and then sending the file to it broke off.
    #[error("the upload was interrupted: {0}")]
    UploadInterrupted(String),
    #[error("hub rejected authentication (HTTP 401)")]
    Unauthorized,
    #[error("hub denied permission (HTTP 403): {0}")]
    Forbidden(String),
    #[error("hub resource not found (HTTP 404): {0}")]
    NotFound(String),
    #[error("hub rejected upload (HTTP {status}): {body}")]
    HttpStatus { status: u16, body: String },
    #[error("hub {tool} tool returned error ({code}): {message}")]
    Tool {
        tool: String,
        code: String,
        message: String,
    },
    #[error("unexpected hub response: {0}")]
    Protocol(String),
}

impl SpokeError {
    /// Returns `true` when retrying later may succeed (network outage, 5xx, 429, or
    /// a tool that ran out of time or broke down inside the Hub, which the Hub
    /// answers with HTTP 200).
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Transport(_) | Self::UploadInterrupted(_) => true,
            Self::HttpStatus { status, .. } => *status == 429 || *status >= 500,
            Self::Tool { code, .. } => {
                *code == ErrorCode::TimedOut.as_str() || *code == ErrorCode::InternalError.as_str()
            }
            _ => false,
        }
    }
}

/// What a failed call means to the job that made it. A Hub that gave no answer
/// is an outage, and the job waits for it however long that takes. A Hub that
/// keeps answering with the same error ends the job.
impl From<SpokeError> for AppError {
    fn from(err: SpokeError) -> Self {
        let message = err.to_string();
        match err {
            // 502 to 504 come from a proxy whose Hub is not there.
            SpokeError::Transport(_)
            | SpokeError::HttpStatus {
                status: 502..=504, ..
            } => Self::Network(message),
            SpokeError::HttpStatus { status: 429, .. } => Self::RateLimitExceeded(message),
            err if err.is_transient() => Self::ServiceNotAvailable(message),
            // The Hub read the request and will refuse the same one every time.
            SpokeError::Tool { ref code, .. } if *code == ErrorCode::InvalidQuery.as_str() => {
                Self::InvalidInput(message)
            }
            _ => Self::Other(message),
        }
    }
}
