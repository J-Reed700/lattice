use super::*;
use crate::shared::ipc::ErrorCode;

#[test]
fn test_builder_methods() {
    let not_found = AppError::not_found("Document", "doc-123");
    assert!(not_found.to_string().contains("Document"));
    assert!(not_found.to_string().contains("doc-123"));
    assert_eq!(ErrorCode::from(&not_found), ErrorCode::NotFound);

    let validation = AppError::validation_failed("email", "Invalid format");
    assert!(validation.to_string().contains("email"));
    assert!(validation.to_string().contains("Invalid format"));
    assert_eq!(ErrorCode::from(&validation), ErrorCode::ValidationError);

    let rate_limit = AppError::rate_limited(Some(60));
    assert!(rate_limit.to_string().contains("60 seconds"));
    assert_eq!(ErrorCode::from(&rate_limit), ErrorCode::RateLimitExceeded);
}

#[test]
fn a_network_error_and_an_invalid_input_say_what_happened_and_nothing_else() {
    assert_eq!(
        AppError::Network("x".to_string()).to_string(),
        "Network error: x"
    );
    assert_eq!(
        AppError::InvalidInput("x".to_string()).to_string(),
        "Invalid input: x"
    );
}

#[test]
fn a_web_status_displays_its_message_alone() {
    let error = AppError::HttpStatus {
        status: 403,
        message: "HTTP 403 Forbidden: Site blocked automated access.".to_string(),
    };
    assert_eq!(
        error.to_string(),
        "HTTP 403 Forbidden: Site blocked automated access."
    );
    assert_eq!(ErrorCode::from(&error), ErrorCode::HttpStatus);
}

#[test]
fn test_error_codes() {
    assert_eq!(
        ErrorCode::from(&AppError::Database("test".to_string())),
        ErrorCode::DatabaseError
    );
    assert_eq!(
        ErrorCode::from(&AppError::Network("test".to_string())),
        ErrorCode::NetworkError
    );
}

#[test]
fn test_context_methods() {
    let error = AppError::not_found("User", "123").with_context("While processing user request");
    assert!(error.to_string().contains("While processing"));

    let error = AppError::validation_failed("email", "Invalid format")
        .with_suggestion("Please use a valid email format like user@example.com");
    assert!(error.to_string().contains("Suggestion"));
}

#[test]
fn test_domain_error_integration() {
    let domain_err = DomainError::EntityNotFound {
        entity_type: "Document".to_string(),
        identifier: "doc-123".to_string(),
    };

    let app_err: AppError = domain_err.into();
    assert_eq!(ErrorCode::from(&app_err), ErrorCode::NotFound);
}

#[test]
fn the_error_kinds_the_classes_name_say_what_the_learner_already_read() {
    let window = AppError::WindowTooSmall("window".to_string());
    assert_eq!(
        window.to_string(),
        AppError::InvalidConfig("window".to_string()).to_string()
    );
    assert_eq!(
        AppError::Cancelled("Stopped.".to_string()).to_string(),
        "Stopped."
    );
    assert_eq!(
        AppError::LessonHeld("Held.".to_string()).to_string(),
        "Held."
    );
    assert_eq!(
        AppError::DatabaseBusy("locked".to_string()).to_string(),
        "Database busy: locked"
    );
}

#[test]
fn test_is_fatal() {
    assert!(AppError::Database("error".to_string()).is_fatal());
    assert!(AppError::Migration("error".to_string()).is_fatal());
    assert!(AppError::BackupCorrupted("error".to_string()).is_fatal());
    assert!(!AppError::Network("error".to_string()).is_fatal());
}

#[test]
fn context_preserves_variant_classification_code_fatality_and_source_chain() {
    use crate::shared::error::{ErrorClass, ResultExt};
    use std::error::Error;

    let wrapped = AppError::DatabaseBusy("locked".into()).with_context("saving note");
    assert_eq!(wrapped.to_string(), "saving note: Database busy: locked");
    assert_eq!(ErrorClass::of(&wrapped), ErrorClass::Outage);
    assert_eq!(ErrorCode::from(&wrapped), ErrorCode::DatabaseBusy);
    assert!(!wrapped.is_fatal());
    assert!(wrapped.source().is_some());

    let fatal = AppError::Database("corrupt".into()).with_context("loading workspace");
    assert!(fatal.is_fatal());
    assert_eq!(ErrorCode::from(&fatal), ErrorCode::DatabaseError);
    assert!(fatal.source().is_some());

    let via_ext: Result<()> = Err(AppError::DatabaseBusy("locked".into()));
    let ext_result = via_ext.context("saving note");
    assert!(ext_result.is_err());
    if let Err(ext_wrapped) = ext_result {
        assert_eq!(ErrorClass::of(&ext_wrapped), ErrorClass::Outage);
        assert_eq!(ErrorCode::from(&ext_wrapped), ErrorCode::DatabaseBusy);
        assert!(ext_wrapped.source().is_some());
    }
}

#[test]
fn file_too_large_formats_sub_mb_and_mb_sizes_without_zero_mb_truncation() {
    let sub_mb = AppError::FileTooLarge {
        path: "small.txt".into(),
        size_bytes: 512 * 1024,
        max_size_bytes: 256 * 1024,
    };
    let rendered = sub_mb.to_string();
    assert!(rendered.contains("512 KB"), "{rendered}");
    assert!(rendered.contains("256 KB"), "{rendered}");
    assert!(!rendered.contains("0 MB"), "{rendered}");

    let exact_mb = AppError::FileTooLarge {
        path: "big.pdf".into(),
        size_bytes: 12 * 1024 * 1024,
        max_size_bytes: 10 * 1024 * 1024,
    };
    let rendered = exact_mb.to_string();
    assert!(rendered.contains("12 MB"), "{rendered}");
    assert!(rendered.contains("10 MB"), "{rendered}");
}
