//! Checks on one field of a request, refusing it as invalid input. `label` is
//! the field as the refusal names it.
use lattice_core::shared::error::{AppError, Result};

/// `value` is a UUID, as the identifiers Learning mints are.
pub(crate) fn require_uuid(value: &str, label: &str) -> Result<()> {
    uuid::Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| AppError::InvalidInput(format!("Invalid {label} ID")))
}

/// `value` is a UUID; refused with a trailing period (`"Invalid {label} ID."`),
/// matching the recall and portability repositories.
pub(crate) fn require_uuid_sentence(value: &str, label: &str) -> Result<()> {
    uuid::Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| AppError::InvalidInput(format!("Invalid {label} ID.")))
}

/// `value` holds more than whitespace; refused as "must not be empty".
pub(crate) fn require_not_empty(value: &str, label: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(AppError::InvalidInput(format!(
            "{label} must not be empty."
        )));
    }
    Ok(())
}

/// `value` holds more than whitespace; refused as "must not be blank".
pub(crate) fn require_not_blank(value: &str, label: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(AppError::InvalidInput(format!(
            "{label} must not be blank."
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(result: Result<()>) -> Option<String> {
        match result {
            Err(AppError::InvalidInput(message)) => Some(message),
            _ => None,
        }
    }

    #[test]
    fn each_check_names_the_field_it_refuses() {
        assert!(require_uuid(&uuid::Uuid::new_v4().to_string(), "program").is_ok());
        assert_eq!(
            refusal(require_uuid("p-1", "program")).as_deref(),
            Some("Invalid program ID")
        );
        assert!(require_uuid_sentence(&uuid::Uuid::new_v4().to_string(), "program").is_ok());
        assert_eq!(
            refusal(require_uuid_sentence("p-1", "program")).as_deref(),
            Some("Invalid program ID.")
        );
        assert!(require_not_empty(" a ", "Title").is_ok());
        assert_eq!(
            refusal(require_not_empty(" \n", "Title")).as_deref(),
            Some("Title must not be empty.")
        );
        assert!(require_not_blank("a", "Title").is_ok());
        assert_eq!(
            refusal(require_not_blank("\t", "Title")).as_deref(),
            Some("Title must not be blank.")
        );
    }
}
