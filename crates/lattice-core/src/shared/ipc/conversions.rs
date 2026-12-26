//! Mapping application, domain, I/O, database and serialization errors onto `ApiError`.
use super::*;

/// The code of a domain error.
impl From<&DomainError> for ErrorCode {
    fn from(err: &DomainError) -> Self {
        match err {
            DomainError::EntityNotFound { .. } => ErrorCode::NotFound,
            DomainError::InvalidState { .. } => ErrorCode::InvalidState,
            DomainError::ValidationFailed { .. } => ErrorCode::ValidationError,
            DomainError::UnsupportedFileType { .. } => ErrorCode::UnsupportedFileType,
            DomainError::FileTooLarge { .. } => ErrorCode::FileTooLarge,
            DomainError::ConcurrentModification { .. } => ErrorCode::ConcurrentModification,
            DomainError::ConstraintViolation { .. } => ErrorCode::ConstraintViolation,
        }
    }
}

/// The code of an application error.
impl From<&ApplicationError> for ErrorCode {
    fn from(err: &ApplicationError) -> Self {
        match err {
            ApplicationError::Domain(domain_err) => ErrorCode::from(domain_err),
            ApplicationError::InvalidConfig { .. } => ErrorCode::InvalidConfig,
            ApplicationError::ServiceNotAvailable { .. } => ErrorCode::ServiceNotAvailable,
            ApplicationError::SerializationFailed { .. } => ErrorCode::SerializationError,
            ApplicationError::DeserializationFailed { .. } => ErrorCode::DeserializationError,
            ApplicationError::JsonError { .. } | ApplicationError::ParsingError { .. } => {
                ErrorCode::ParsingError
            }
            ApplicationError::UseCaseFailed { .. } | ApplicationError::MappingError { .. } => {
                ErrorCode::ProcessingError
            }
        }
    }
}

/// The one code of an error, for the frontend, the logs and the audit records.
impl From<&AppError> for ErrorCode {
    fn from(err: &AppError) -> Self {
        match err {
            AppError::Context { source, .. } => ErrorCode::from(source.as_ref()),
            AppError::Domain(domain_err) => ErrorCode::from(&**domain_err),
            AppError::Application(app_err) => ErrorCode::from(&**app_err),
            AppError::InvalidConfig(_) => ErrorCode::InvalidConfig,
            AppError::WindowTooSmall(_) => ErrorCode::WindowTooSmall,
            AppError::LearningModelNotSet(_) => ErrorCode::LearningModelNotSet,
            AppError::ModelServerCannotStart(_) => ErrorCode::ModelLoadError,
            AppError::NotFound(_) => ErrorCode::NotFound,
            AppError::PermissionDenied(_) => ErrorCode::PermissionDenied,
            AppError::InvalidInput(_) | AppError::InvalidUrl(_) | AppError::InvalidData(_) => {
                ErrorCode::InvalidInput
            }
            AppError::PromptExceedsWindow { .. } => ErrorCode::PromptExceedsWindow,
            AppError::ValidationFailed(_) => ErrorCode::ValidationError,
            AppError::Conflict(_) => ErrorCode::Conflict,
            AppError::InvalidState(_) => ErrorCode::InvalidState,
            AppError::Cancelled(_) => ErrorCode::Cancelled,
            AppError::FileNotFound { .. } => ErrorCode::FileNotFound,
            AppError::FileTooLarge { .. } => ErrorCode::FileTooLarge,
            AppError::UnsupportedFileType { .. } => ErrorCode::UnsupportedFileType,
            AppError::FileRead { .. } => ErrorCode::FileReadError,
            AppError::FileStorage(_) | AppError::FileSystem(_) | AppError::Io { .. } => {
                ErrorCode::FileSystemError
            }
            AppError::DatabaseBusy(_) => ErrorCode::DatabaseBusy,
            AppError::Database(_) => ErrorCode::DatabaseError,
            AppError::Migration(_) => ErrorCode::MigrationError,
            AppError::Network(_) => ErrorCode::NetworkError,
            AppError::HttpStatus { .. } => ErrorCode::HttpStatus,
            AppError::RateLimitExceeded(_) => ErrorCode::RateLimitExceeded,
            AppError::ServiceNotAvailable(_) | AppError::InsufficientMemory(_) => {
                ErrorCode::ServiceNotAvailable
            }
            AppError::ModelRejected(_) => ErrorCode::ModelRejected,
            AppError::ModelAnswerUnusable(_) | AppError::AnswerOverBudget(_) => {
                ErrorCode::ModelAnswerUnusable
            }
            AppError::AnswerCutOff(_) => ErrorCode::AnswerCutOff,
            AppError::AiModelsNotInstalled(_) => ErrorCode::ModelNotLoaded,
            AppError::ModelLoadFailed(_) => ErrorCode::ModelLoadError,
            AppError::EmbeddingFailed { .. } => ErrorCode::EmbeddingError,
            AppError::ContentExtraction { .. } => ErrorCode::ExtractionError,
            AppError::TokenizationError { .. } => ErrorCode::TokenizationError,
            AppError::Serialization(_) => ErrorCode::SerializationError,
            AppError::Deserialization(_) | AppError::Parsing(_) => ErrorCode::DeserializationError,
            AppError::ConcurrentModification { .. } => ErrorCode::ConcurrentModification,
            AppError::BackupCreationFailed(_) => ErrorCode::BackupCreationFailed,
            AppError::BackupRestoreFailed(_) => ErrorCode::BackupRestoreFailed,
            AppError::BackupCorrupted(_) => ErrorCode::BackupCorrupted,
            AppError::Json { .. } => ErrorCode::ParsingError,
            AppError::Security(_) | AppError::KeyringError(_) => ErrorCode::SecurityViolation,
            AppError::Storage(_) | AppError::InternalError(_) | AppError::Other(_) => {
                ErrorCode::InternalError
            }
            AppError::LessonHeld(_) => ErrorCode::LessonHeld,
        }
    }
}

/// Convert ApplicationError (application layer) to ApiError
impl From<ApplicationError> for ApiError {
    fn from(err: ApplicationError) -> Self {
        let code = ErrorCode::from(&err);
        match err {
            // Domain errors
            ApplicationError::Domain(domain_err) => domain_err.into(),

            // Configuration errors
            ApplicationError::InvalidConfig { ref details } => ApiError {
                code,
                message: "Invalid configuration".to_string(),
                details: Some(details.clone()),
            },

            // Service errors
            ApplicationError::ServiceNotAvailable {
                ref service,
                ref reason,
            } => ApiError {
                code,
                message: format!("Service '{}' not available", service),
                details: Some(reason.clone()),
            },

            // Serialization errors
            ApplicationError::SerializationFailed {
                ref context,
                ref reason,
            } => ApiError {
                code,
                message: format!("Serialization failed for {}", context),
                details: Some(reason.clone()),
            },

            // Deserialization errors
            ApplicationError::DeserializationFailed {
                ref context,
                ref reason,
            } => ApiError {
                code,
                message: format!("Deserialization failed for {}", context),
                details: Some(reason.clone()),
            },

            // JSON errors
            ApplicationError::JsonError {
                ref message,
                line,
                column,
            } => ApiError {
                code,
                message: "JSON parsing error".to_string(),
                details: Some(format!("{}:{}: {}", line, column, message)),
            },

            // Parsing errors
            ApplicationError::ParsingError {
                ref context,
                ref reason,
            } => ApiError {
                code,
                message: format!("Parsing error in {}", context),
                details: Some(reason.clone()),
            },

            ApplicationError::UseCaseFailed {
                ref use_case,
                ref reason,
            } => ApiError {
                code,
                message: format!("Use case '{}' failed", use_case),
                details: Some(reason.clone()),
            },

            // Mapping errors
            ApplicationError::MappingError {
                ref context,
                ref reason,
            } => ApiError {
                code,
                message: format!("Mapping error in {}", context),
                details: Some(reason.clone()),
            },
        }
    }
}

/// Convert AppError (shared layer) to ApiError
impl From<AppError> for ApiError {
    fn from(err: AppError) -> Self {
        let code = ErrorCode::from(&err);
        match err {
            AppError::Context { context, source } => {
                let inner = ApiError::from(*source);
                ApiError {
                    code: inner.code,
                    message: format!("{}: {}", context, inner.message),
                    details: inner.details,
                }
            }

            // Domain errors
            AppError::Domain(domain_err) => (*domain_err).into(),

            // Application layer errors
            AppError::Application(app_err) => (*app_err).into(),

            // Configuration errors
            AppError::InvalidConfig(ref details) => ApiError {
                code,
                message: "Invalid configuration".to_string(),
                details: Some(details.clone()),
            },
            AppError::WindowTooSmall(ref details) => ApiError {
                code,
                message: "Invalid configuration".to_string(),
                details: Some(details.clone()),
            },

            AppError::LearningModelNotSet(ref details) => ApiError {
                code,
                message: "No Learning model is set".to_string(),
                details: Some(details.clone()),
            },
            AppError::ModelServerCannotStart(ref details) => ApiError {
                code,
                message: "The model server could not start".to_string(),
                details: Some(details.clone()),
            },

            // Resource errors
            AppError::NotFound(ref msg) => ApiError {
                code,
                message: format!("Not found: {}", msg),
                details: None,
            },

            // Permission errors
            AppError::PermissionDenied(ref msg) => ApiError {
                code,
                message: format!("Permission denied: {}", msg),
                details: None,
            },

            AppError::InvalidInput(ref msg) => ApiError {
                code,
                message: msg.clone(),
                details: None,
            },
            AppError::PromptExceedsWindow { ref message, .. } => ApiError {
                code,
                message: message.clone(),
                details: None,
            },
            AppError::ValidationFailed(ref msg) => ApiError {
                code,
                message: format!("Validation failed: {}", msg),
                details: None,
            },
            AppError::Conflict(ref msg) => ApiError {
                code,
                message: msg.clone(),
                details: None,
            },
            AppError::InvalidState(ref msg) | AppError::Cancelled(ref msg) => ApiError {
                code,
                message: msg.clone(),
                details: None,
            },

            // File errors
            AppError::FileNotFound { ref path } => ApiError {
                code,
                message: format!("File not found: {}", path),
                details: None,
            },
            AppError::FileTooLarge {
                ref path,
                size_bytes,
                max_size_bytes,
            } => ApiError {
                code,
                message: format!("File too large: {}", path),
                details: Some(format!(
                    "Size: {} bytes, Max: {} bytes",
                    size_bytes, max_size_bytes
                )),
            },
            AppError::UnsupportedFileType {
                ref path,
                ref detected_type,
            } => ApiError {
                code,
                message: format!("Unsupported file type: {}", path),
                details: Some(format!("Detected type: {}", detected_type)),
            },
            AppError::FileRead {
                ref path,
                ref reason,
            } => ApiError {
                code,
                message: format!("Failed to read file: {}", path),
                details: Some(reason.clone()),
            },
            AppError::FileStorage(ref msg) | AppError::FileSystem(ref msg) => ApiError {
                code,
                message: "File system error".to_string(),
                details: Some(msg.clone()),
            },

            // Database errors
            AppError::DatabaseBusy(ref msg) => ApiError {
                code,
                message: "Database busy".to_string(),
                details: Some(sanitize_database_error(msg)),
            },
            AppError::Database(ref msg) => ApiError {
                code,
                message: "Database error".to_string(),
                details: Some(sanitize_database_error(msg)),
            },
            AppError::Migration(ref msg) => ApiError {
                code,
                message: "Database migration failed".to_string(),
                details: Some(msg.clone()),
            },

            // Network errors
            AppError::Network(ref msg) => ApiError {
                code,
                message: "Network error".to_string(),
                details: Some(msg.clone()),
            },
            AppError::HttpStatus { ref message, .. } => ApiError {
                code,
                message: message.clone(),
                details: None,
            },
            AppError::InvalidUrl(ref msg) => ApiError {
                code,
                message: "Invalid URL".to_string(),
                details: Some(msg.clone()),
            },
            AppError::RateLimitExceeded(ref msg) => ApiError {
                code,
                message: "Rate limit exceeded".to_string(),
                details: Some(msg.clone()),
            },

            // Service errors
            AppError::ServiceNotAvailable(ref msg) => ApiError {
                code,
                message: "Service not available".to_string(),
                details: Some(msg.clone()),
            },
            AppError::InsufficientMemory(ref msg) => ApiError {
                code,
                message: "Insufficient memory".to_string(),
                details: Some(msg.clone()),
            },
            AppError::ModelRejected(ref msg) => ApiError {
                code,
                message: "The model rejected the request".to_string(),
                details: Some(msg.clone()),
            },
            AppError::ModelAnswerUnusable(ref msg)
            | AppError::AnswerCutOff(ref msg)
            | AppError::AnswerOverBudget(ref msg) => ApiError {
                code,
                message: "The model's answer could not be used".to_string(),
                details: Some(msg.clone()),
            },
            AppError::AiModelsNotInstalled(ref msg) => ApiError {
                code,
                message: if msg.trim().is_empty() {
                    "AI model not available".to_string()
                } else {
                    msg.clone()
                },
                details: Some(msg.clone()),
            },
            AppError::ModelLoadFailed(ref msg) => ApiError {
                code,
                message: if msg.trim().is_empty() {
                    "Failed to load AI model".to_string()
                } else {
                    msg.clone()
                },
                details: Some(msg.clone()),
            },

            // Processing errors
            AppError::EmbeddingFailed { ref reason } => ApiError {
                code,
                message: "Embedding generation failed".to_string(),
                details: Some(reason.clone()),
            },
            AppError::ContentExtraction {
                ref path,
                ref reason,
            } => ApiError {
                code,
                message: format!("Content extraction failed: {} ({})", path, reason),
                details: Some(reason.clone()),
            },
            AppError::TokenizationError { ref reason } => ApiError {
                code,
                message: "Tokenization error".to_string(),
                details: Some(reason.clone()),
            },
            AppError::Serialization(ref msg) => ApiError {
                code,
                message: "Serialization failed".to_string(),
                details: Some(msg.clone()),
            },
            AppError::Deserialization(ref msg) | AppError::Parsing(ref msg) => ApiError {
                code,
                message: "Deserialization failed".to_string(),
                details: Some(msg.clone()),
            },

            // Concurrency errors
            AppError::ConcurrentModification {
                ref resource,
                ref details,
            } => ApiError {
                code,
                message: format!("Concurrent modification: {}", resource),
                details: Some(details.clone()),
            },

            // Backup errors
            AppError::BackupCreationFailed(ref msg) => ApiError {
                code,
                message: "Backup creation failed".to_string(),
                details: Some(msg.clone()),
            },
            AppError::BackupRestoreFailed(ref msg) => ApiError {
                code,
                message: "Backup restore failed".to_string(),
                details: Some(msg.clone()),
            },
            AppError::BackupCorrupted(ref msg) => ApiError {
                code,
                message: "Backup file is corrupted".to_string(),
                details: Some(msg.clone()),
            },

            // I/O errors
            AppError::Io { ref message, .. } => ApiError {
                code,
                message: "I/O error".to_string(),
                details: Some(message.clone()),
            },

            // JSON errors
            AppError::Json {
                ref message,
                line,
                column,
            } => ApiError {
                code,
                message: "JSON parsing error".to_string(),
                details: Some(format!("{}:{}: {}", line, column, message)),
            },

            // Security errors
            AppError::Security(ref msg) | AppError::KeyringError(ref msg) => ApiError {
                code,
                message: "Security error".to_string(),
                details: Some(msg.clone()),
            },

            // Generic errors
            AppError::InvalidData(ref msg) => ApiError {
                code,
                message: "Invalid data".to_string(),
                details: Some(msg.clone()),
            },
            AppError::Storage(ref msg) => ApiError {
                code,
                message: "Storage error".to_string(),
                details: Some(msg.clone()),
            },
            AppError::LessonHeld(ref msg) => ApiError {
                code,
                message: if msg.trim().is_empty() {
                    "Lesson held back for review".to_string()
                } else {
                    msg.clone()
                },
                details: None,
            },
            AppError::InternalError(ref msg) | AppError::Other(ref msg) => ApiError {
                code,
                message: "Internal error".to_string(),
                details: Some(msg.clone()),
            },
        }
    }
}

/// Convert DomainError to ApiError
impl From<DomainError> for ApiError {
    fn from(err: DomainError) -> Self {
        let code = ErrorCode::from(&err);
        match err {
            DomainError::EntityNotFound {
                ref entity_type,
                ref identifier,
            } => ApiError {
                code,
                message: format!("{} not found", entity_type),
                details: Some(format!("Identifier: {}", identifier)),
            },
            DomainError::InvalidState { ref details } => ApiError {
                code,
                message: "Invalid state".to_string(),
                details: Some(details.clone()),
            },
            DomainError::ValidationFailed {
                ref field,
                ref reason,
            } => ApiError {
                code,
                message: format!("Validation failed for field '{}'", field),
                details: Some(reason.clone()),
            },
            DomainError::UnsupportedFileType {
                ref path,
                ref detected_type,
            } => ApiError {
                code,
                message: format!("Unsupported file type: {}", path.display()),
                details: detected_type.clone(),
            },
            DomainError::FileTooLarge {
                ref path,
                size_bytes,
                max_size_bytes,
            } => ApiError {
                code,
                message: format!("File too large: {}", path.display()),
                details: Some(format!(
                    "Size: {} bytes, Max: {} bytes",
                    size_bytes, max_size_bytes
                )),
            },
            DomainError::ConcurrentModification {
                ref resource,
                ref details,
            } => ApiError {
                code,
                message: format!("Concurrent modification: {}", resource),
                details: Some(details.clone()),
            },
            DomainError::ConstraintViolation { ref constraint } => ApiError {
                code,
                message: "Constraint violation".to_string(),
                details: Some(constraint.clone()),
            },
        }
    }
}

/// Convert anyhow::Error to ApiError
impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        ApiError {
            code: ErrorCode::InternalError,
            message: "Internal error".to_string(),
            details: Some(format!("{:#}", err)),
        }
    }
}

/// Convert std::io::Error to ApiError
impl From<std::io::Error> for ApiError {
    fn from(err: std::io::Error) -> Self {
        use std::io::ErrorKind;

        let code = match err.kind() {
            ErrorKind::NotFound => ErrorCode::FileNotFound,
            ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
            ErrorKind::TimedOut => ErrorCode::Timeout,
            ErrorKind::InvalidInput | ErrorKind::InvalidData => ErrorCode::InvalidInput,
            _ => ErrorCode::FileSystemError,
        };

        ApiError {
            code,
            message: "I/O error".to_string(),
            details: Some(err.to_string()),
        }
    }
}

/// Convert serde_json::Error to ApiError
impl From<serde_json::Error> for ApiError {
    fn from(err: serde_json::Error) -> Self {
        ApiError {
            code: ErrorCode::SerializationError,
            message: "JSON serialization error".to_string(),
            details: Some(err.to_string()),
        }
    }
}

/// Convert a database failure to ApiError by what kind of failure it was.
impl From<crate::shared::persistence::PersistenceError> for ApiError {
    fn from(err: crate::shared::persistence::PersistenceError) -> Self {
        use crate::shared::persistence::PersistenceErrorKind as Kind;

        let (code, message) = match err.kind() {
            Kind::NotFound => (ErrorCode::NotFound, "Record not found"),
            Kind::Busy => (ErrorCode::DatabaseBusy, "Database busy"),
            Kind::Closed => (
                ErrorCode::DatabaseConnectionError,
                "Database connection error",
            ),
            Kind::Misconfigured => (ErrorCode::InvalidConfig, "Database configuration error"),
            Kind::Other => (ErrorCode::DatabaseError, "Database error"),
        };

        ApiError {
            code,
            message: message.to_string(),
            details: Some(sanitize_database_error(&err.to_string())),
        }
    }
}
