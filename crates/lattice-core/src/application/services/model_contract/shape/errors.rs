//! Structured field-level error types shared across schema validation and shape reading.

/// Structured category of a [`FieldError`], used to deduplicate diagnostics
/// across schema validation and field reading on `(path, kind)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FieldErrorKind {
    InvalidJson,
    MissingField,
    UnexpectedField,
    TypeMismatch,
    InvalidNumber,
    InvalidEnum,
    UnknownHandle,
    DuplicateHandle,
    MissingShownHandle,
    ConflictingEntry,
    InvalidContent,
    Contradicted,
    Refused,
    ArrayLength,
    Constraint,
}

/// One structured field-level problem found while reading or validating a model answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub path: String,
    pub kind: FieldErrorKind,
    pub message: String,
}

impl FieldError {
    pub fn new(path: impl Into<String>, kind: FieldErrorKind, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            kind,
            message: message.into(),
        }
    }

    /// Formats this error with its JSON path, or its message alone at root.
    pub fn format(&self) -> String {
        if self.path.is_empty() {
            self.message.clone()
        } else {
            format!("{}: {}", self.path, self.message)
        }
    }
}

/// Joins a field segment onto a JSON path (`""` + `"cites"` -> `"cites"`,
/// `"ideas[0]"` + `"sections"` -> `"ideas[0].sections"`).
pub(super) fn child_path(parent: &str, segment: &str) -> String {
    if parent.is_empty() {
        segment.to_owned()
    } else {
        format!("{parent}.{segment}")
    }
}

pub(super) fn format_handle_sample(handles: &[String]) -> String {
    if handles.is_empty() {
        return "none shown".to_owned();
    }
    let head: Vec<&str> = handles.iter().take(6).map(String::as_str).collect();
    if handles.len() > 6 {
        format!("{} ... ({} total)", head.join(", "), handles.len())
    } else {
        head.join(", ")
    }
}
