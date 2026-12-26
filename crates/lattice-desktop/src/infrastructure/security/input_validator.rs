use super::json_validator::json_depth;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::path_safety::{reject_parent_components, single_file_name, PathUnsafe};
use serde_json::Value;

pub use lattice_core::shared::constants::MAX_CHAT_MESSAGE_CHARS;

/// Physical single-string IPC payload allocation guard (16 MiB).
///
/// Prevents unbounded single-string heap allocation from malformed IPC payloads
/// while allowing arbitrarily long pasted passages and natural-language queries
/// without artificial character cutoffs.
pub const MAX_IPC_STRING_BYTES: usize = 16 * 1024 * 1024;

/// Sanity guard for conversation titles (10 KB). Titles appear in sidebar rows,
/// window headings, and every `list_conversations` IPC payload.
pub const MAX_CONVERSATION_TITLE_BYTES: usize = 10_000;

/// External LLM tool-calling protocol limit for function/tool identifiers
/// (OpenAI/Anthropic/llama.cpp enforce short identifier names; 256 bytes gives
/// headroom for namespaced MCP tool identifiers while rejecting malformed blobs).
pub const MAX_FUNCTION_NAME_BYTES: usize = 256;

/// SECURITY FIX: Comprehensive input validation (CWE-20)
/// Validates and sanitizes all user inputs
#[derive(Debug, Clone)]
pub struct InputValidator;

impl Default for InputValidator {
    fn default() -> Self {
        Self::new()
    }
}

impl InputValidator {
    pub fn new() -> Self {
        Self
    }

    /// Validate and sanitize a search query
    ///
    /// This validator focuses on basic input quality (non-empty, reasonable length).
    /// It does NOT filter SQL injection patterns because SQLx uses parameterized queries
    /// which provide real protection. Character filtering would break legitimate searches
    /// like "O'Brien", "don't", and quoted phrases.
    ///
    /// # Security Note
    ///
    /// SQL injection protection is provided by SQLx's parameterized queries (.bind()),
    /// not by character filtering. All database queries in this application use
    /// parameterized queries, which prevent SQL injection by design.
    pub fn validate_search_query(&self, query: &str) -> Result<String> {
        if query.contains('\0') {
            return Err(AppError::InvalidInput(
                "Search query cannot contain null bytes".to_string(),
            ));
        }

        if query.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Search query cannot be empty".to_string(),
            ));
        }

        if query.len() > MAX_IPC_STRING_BYTES {
            return Err(AppError::InvalidInput(format!(
                "Search query exceeds physical IPC payload limit ({MAX_IPC_STRING_BYTES} bytes)"
            )));
        }

        Ok(query.trim().to_string())
    }

    /// Validate a conversation title (non-empty, no null bytes, bounded to
    /// [`MAX_CONVERSATION_TITLE_BYTES`] so sidebar lists and `list_conversations`
    /// IPC payloads remain compact).
    pub fn validate_conversation_title(&self, title: &str) -> Result<String> {
        if title.contains('\0') {
            return Err(AppError::InvalidInput(
                "Title cannot contain null bytes".to_string(),
            ));
        }

        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput("Title cannot be empty".to_string()));
        }

        if trimmed.len() > MAX_CONVERSATION_TITLE_BYTES {
            return Err(AppError::InvalidInput(format!(
                "Title too long (max {MAX_CONVERSATION_TITLE_BYTES} bytes)"
            )));
        }

        Ok(trimmed.to_string())
    }

    /// Validate an LLM tool/function name (non-empty, no null bytes, bounded to
    /// [`MAX_FUNCTION_NAME_BYTES`] per external tool-calling protocol limits).
    pub fn validate_function_name(&self, name: &str) -> Result<String> {
        if name.contains('\0') {
            return Err(AppError::InvalidInput(
                "Function name cannot contain null bytes".to_string(),
            ));
        }

        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "Function name cannot be empty".to_string(),
            ));
        }

        if trimmed.len() > MAX_FUNCTION_NAME_BYTES {
            return Err(AppError::InvalidInput(format!(
                "Function name too long (max {MAX_FUNCTION_NAME_BYTES} bytes)"
            )));
        }

        Ok(trimmed.to_string())
    }

    /// Validate a chat message. Chat turns routinely carry pasted documents or
    /// codebases; the bound is `MAX_CHAT_MESSAGE_CHARS` (a physical IPC payload
    /// allocation guard counted in Unicode scalar values so non-Latin text gets
    /// the same allowance).
    pub fn validate_chat_message(&self, message: &str) -> Result<String> {
        if message.contains('\0') {
            return Err(AppError::InvalidInput(
                "Message cannot contain null bytes".to_string(),
            ));
        }

        let trimmed = message.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "Message cannot be empty".to_string(),
            ));
        }

        if trimmed.len() > MAX_CHAT_MESSAGE_CHARS
            && trimmed.chars().count() > MAX_CHAT_MESSAGE_CHARS
        {
            return Err(AppError::InvalidInput(format!(
                "Message too long (max {MAX_CHAT_MESSAGE_CHARS} characters)"
            )));
        }

        Ok(trimmed.to_string())
    }

    /// Validate JSON input for deserialization
    pub fn validate_json(json_str: &str, max_depth: usize) -> Result<Value> {
        if json_str.len() > 10 * 1024 * 1024 {
            return Err(AppError::InvalidInput(
                "JSON input too large (max 10MB)".to_string(),
            ));
        }

        let value: Value = serde_json::from_str(json_str)?;

        // Check depth to prevent stack overflow
        if json_depth(&value) > max_depth {
            return Err(AppError::InvalidInput(format!(
                "JSON nesting too deep (max depth: {})",
                max_depth
            )));
        }

        Ok(value)
    }

    /// Validate file upload
    pub fn validate_file_upload(
        filename: &str,
        content: &[u8],
        allowed_extensions: &[&str],
        max_size: usize,
    ) -> Result<()> {
        if filename.is_empty() {
            return Err(AppError::InvalidInput(
                "Filename cannot be empty".to_string(),
            ));
        }

        if content.len() > max_size {
            return Err(AppError::InvalidInput(format!(
                "File too large: {} bytes (max: {} bytes)",
                content.len(),
                max_size
            )));
        }

        let extension = filename
            .rsplit('.')
            .next()
            .ok_or_else(|| AppError::InvalidInput("File has no extension".to_string()))?
            .to_lowercase();

        if !allowed_extensions.contains(&extension.as_str()) {
            return Err(AppError::InvalidInput(format!(
                "File type '{}' not allowed. Allowed types: {:?}",
                extension, allowed_extensions
            )));
        }

        if !Self::verify_file_signature(content, &extension) {
            return Err(AppError::InvalidInput(
                "File content does not match extension".to_string(),
            ));
        }

        Ok(())
    }

    /// Verify file signature matches extension
    fn verify_file_signature(content: &[u8], extension: &str) -> bool {
        if content.is_empty() {
            return false;
        }

        match extension {
            "pdf" => content.starts_with(b"%PDF"),
            "png" => content.starts_with(&[0x89, 0x50, 0x4E, 0x47]),
            "jpg" | "jpeg" => content.starts_with(&[0xFF, 0xD8, 0xFF]),
            "gif" => content.starts_with(b"GIF87a") || content.starts_with(b"GIF89a"),
            "zip" => content.starts_with(&[0x50, 0x4B, 0x03, 0x04]),
            "txt" | "md" | "json" | "xml" | "html" | "css" | "js" => true, // Text files
            _ => true, // Allow other extensions but log warning
        }
    }

    /// Validate and sanitize HTML content
    pub fn sanitize_html(html: &str) -> String {
        let mut sanitized = html.to_string();
        sanitized = sanitized.replace("<script", "&lt;script");
        sanitized = sanitized.replace("</script>", "&lt;/script&gt;");

        let event_handlers = [
            "onload",
            "onerror",
            "onclick",
            "onmouseover",
            "onmouseout",
            "onkeydown",
            "onkeyup",
            "onfocus",
            "onblur",
            "onchange",
        ];

        for handler in &event_handlers {
            sanitized = sanitized.replace(handler, "data-disabled");
        }

        sanitized = sanitized.replace("javascript:", "");
        sanitized = sanitized.replace("data:", "");
        sanitized = sanitized.replace("vbscript:", "");

        sanitized
    }

    /// Validate email address
    pub fn validate_email(email: &str) -> Result<String> {
        if email.is_empty() {
            return Err(AppError::InvalidInput("Email cannot be empty".to_string()));
        }

        if email.len() > 254 {
            return Err(AppError::InvalidInput("Email too long".to_string()));
        }

        // Basic email validation
        if !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
            return Err(AppError::InvalidInput("Invalid email format".to_string()));
        }

        let parts: Vec<&str> = email.split('@').collect();
        let (local, domain) = match parts.as_slice() {
            [local, domain] => (*local, *domain),
            _ => return Err(AppError::InvalidInput("Invalid email format".to_string())),
        };

        if local.is_empty() || domain.is_empty() {
            return Err(AppError::InvalidInput("Invalid email format".to_string()));
        }

        if !domain.contains('.') {
            return Err(AppError::InvalidInput("Invalid email domain".to_string()));
        }

        Ok(email.to_lowercase())
    }

    /// Validate and sanitize URL
    pub fn validate_url(url: &str) -> Result<String> {
        if url.is_empty() {
            return Err(AppError::InvalidInput("URL cannot be empty".to_string()));
        }

        if url.len() > 2048 {
            return Err(AppError::InvalidInput("URL too long".to_string()));
        }

        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(AppError::InvalidInput(
                "Only HTTP/HTTPS URLs are allowed".to_string(),
            ));
        }

        let sanitized = url
            .replace("<", "%3C")
            .replace(">", "%3E")
            .replace("\"", "%22")
            .replace("'", "%27");

        Ok(sanitized)
    }

    /// Validate model name/ID for model management operations
    ///
    /// Prevents path traversal and ensures basic format compliance.
    ///
    /// # Security
    ///
    /// - Rejects empty strings
    /// - Rejects strings longer than 255 characters
    /// - Rejects path traversal attempts (..)
    /// - Rejects path separators (/, \)
    /// - Rejects null bytes
    pub fn validate_model_name(&self, name: &str) -> Result<String> {
        if name.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Model name cannot be empty".to_string(),
            ));
        }

        if name.len() > 255 {
            return Err(AppError::InvalidInput(
                "Model name must be 1-255 characters".to_string(),
            ));
        }

        single_file_name(name.trim()).map_err(|reason| match reason {
            PathUnsafe::ParentDir => {
                AppError::InvalidInput("Model name cannot be '..' (path traversal)".to_string())
            }
            PathUnsafe::NulByte => {
                AppError::InvalidInput("Model name contains null bytes".to_string())
            }
            PathUnsafe::NotSingleName | PathUnsafe::NotRepoId => {
                AppError::InvalidInput("Model name cannot contain path separators".to_string())
            }
        })?;

        Ok(name.trim().to_string())
    }

    /// SECURITY FIX (CWE-22): Validate directory path for watch folder operations
    ///
    /// Validates that a path is safe for use as a watch folder. This prevents:
    /// - Path traversal attacks (../)
    /// - Null byte injection
    /// - Non-absolute paths
    /// - Non-existent directories
    ///
    /// # Security Checks
    ///
    /// 1. Path must not be empty
    /// 2. Must not contain null bytes (CWE-158)
    /// 3. Must not contain .. (path traversal CWE-22)
    /// 4. Must be an absolute path
    /// 5. If require_exists is true, must exist and be a directory
    pub fn validate_directory_path(&self, path: &str, require_exists: bool) -> Result<String> {
        self.validate_directory_path_with_app_data(path, require_exists, None)
    }

    /// Like [`Self::validate_directory_path`], also rejecting Lattice's own
    /// `app_data_dir` (and any parent directory containing it) so settings or
    /// vault roots can never target internal database/key storage.
    pub fn validate_directory_path_with_app_data(
        &self,
        path: &str,
        require_exists: bool,
        app_data_dir: Option<&std::path::Path>,
    ) -> Result<String> {
        // Check 1: Path must not be empty
        if path.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Directory path cannot be empty".to_string(),
            ));
        }

        // Checks 2 and 3: no null bytes (CWE-158) and no parent component (CWE-22)
        reject_parent_components(std::path::Path::new(path)).map_err(|reason| match reason {
            PathUnsafe::NulByte => {
                AppError::Security("Path contains null bytes (CWE-158)".to_string())
            }
            _ => AppError::Security(format!(
                "Path traversal detected (CWE-22): path contains '..' - {}",
                path
            )),
        })?;

        // Check 4: Must be an absolute path and not a sensitive system/credential/app-data root
        let path_obj = std::path::Path::new(path);
        if !path_obj.is_absolute() {
            return Err(AppError::InvalidInput(
                "Directory path must be absolute".to_string(),
            ));
        }
        lattice_core::shared::fs::confinement::reject_sensitive_root(path_obj, app_data_dir)?;

        if require_exists {
            if !path_obj.exists() {
                return Err(AppError::FileNotFound {
                    path: path.to_string(),
                });
            }

            let metadata = std::fs::metadata(path_obj).map_err(|e| {
                AppError::FileSystem(format!("Failed to read directory metadata: {}", e))
            })?;

            if !metadata.is_dir() {
                return Err(AppError::InvalidInput(format!(
                    "Path is not a directory: {}",
                    path
                )));
            }
        }

        Ok(path.trim().to_string())
    }

    /// SECURITY FIX (CWE-22): Validate model file path
    ///
    /// Comprehensive path validation to prevent:
    /// - Path traversal attacks (a `..` component)
    /// - Null byte injection
    /// - Invalid file extensions
    /// - Non-existent files
    /// - Symlink attacks
    ///
    /// # Security Checks
    ///
    /// 1. Must be valid UTF-8, hold no null byte and no `..` component (`..`
    ///    inside a name such as `v1..v2` is allowed)
    /// 2. Must exist and not be a symlink
    /// 3. Must be a `.gguf` or `.safetensors` file, or a directory holding
    ///    `config.json`
    /// 4. The canonical path is returned
    pub fn validate_model_artifact(&self, path: &std::path::Path) -> Result<std::path::PathBuf> {
        // Checks 1 and 2: valid UTF-8, no null bytes (CWE-158), no parent component (CWE-22)
        if path.to_str().is_none() {
            return Err(AppError::Security(
                "Path contains invalid UTF-8".to_string(),
            ));
        }

        reject_parent_components(path).map_err(|reason| match reason {
            PathUnsafe::NulByte => {
                AppError::Security("Path contains null bytes (CWE-158)".to_string())
            }
            _ => AppError::Security(format!(
                "Path traversal detected (CWE-22): path contains '..' - {}",
                path.display()
            )),
        })?;

        // Check 3: File must exist
        if !path.exists() {
            return Err(AppError::FileNotFound {
                path: path.display().to_string(),
            });
        }

        let metadata = std::fs::symlink_metadata(path)
            .map_err(|e| AppError::FileSystem(format!("Failed to read file metadata: {}", e)))?;

        if metadata.file_type().is_symlink() {
            return Err(AppError::Security(format!(
                "Path is a symlink (CWE-59): {}",
                path.display()
            )));
        }

        if metadata.is_dir() {
            let config_marker = path.join("config.json");
            if !config_marker.is_file() {
                return Err(AppError::InvalidInput(format!(
                    "Model directory missing config.json marker — expected a safetensors layout: {}",
                    path.display()
                )));
            }
        } else if metadata.is_file() {
            // Single-file format: must have a known extension.
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .ok_or_else(|| {
                    AppError::InvalidInput(format!("File has no extension: {}", path.display()))
                })?;

            if extension != "gguf" && extension != "safetensors" {
                return Err(AppError::InvalidInput(format!(
                    "Invalid model file extension '{}' (expected '.gguf' or '.safetensors'; or a directory containing config.json): {}",
                    extension,
                    path.display()
                )));
            }
        } else {
            return Err(AppError::Security(format!(
                "Path is neither a regular file nor a directory: {}",
                path.display()
            )));
        }

        let canonical_path = path.canonicalize().map_err(|e| {
            AppError::Security(format!(
                "Failed to canonicalize path (possible symlink attack): {}",
                e
            ))
        })?;

        // ALL CHECKS PASSED: Path is safe
        Ok(canonical_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::shared::testing::paths as test_paths;

    #[test]
    fn test_search_query_validation() {
        let validator = InputValidator::new();

        // Valid queries
        assert!(validator.validate_search_query("normal query").is_ok());
        assert!(validator.validate_search_query("O'Brien").is_ok());
        assert!(validator.validate_search_query("don't").is_ok());
        assert!(validator
            .validate_search_query("SELECT * FROM table;")
            .is_ok());

        // Invalid queries
        assert!(validator.validate_search_query("").is_err());
        assert!(validator.validate_search_query("   ").is_err());
        assert!(validator.validate_search_query("bad\0query").is_err());

        // Long pasted search queries (>10k bytes) succeed without arbitrary truncation/rejection
        let long_query = "quantum entanglement ".repeat(1_000);
        assert!(long_query.len() > 10_000);
        assert!(validator.validate_search_query(&long_query).is_ok());

        let result = validator
            .validate_search_query("O'Brien's \"research\" on SQL;")
            .unwrap();
        assert_eq!(result, "O'Brien's \"research\" on SQL;");
    }

    #[test]
    fn chat_message_allows_large_pasted_prompts_and_counts_characters() {
        let validator = InputValidator::new();

        // Prompts exceeding the legacy 200k-char cap succeed cleanly.
        let large_prompt = "a".repeat(250_000);
        assert_eq!(
            validator
                .validate_chat_message(&format!("  {large_prompt}  "))
                .unwrap()
                .len(),
            250_000
        );

        // Multi-byte text is measured in characters, not UTF-8 byte length.
        let at_cap = format!("{}é", "a".repeat(MAX_CHAT_MESSAGE_CHARS - 1));
        assert_eq!(at_cap.len(), MAX_CHAT_MESSAGE_CHARS + 1);
        assert!(validator.validate_chat_message(&at_cap).is_ok());
        assert!(validator
            .validate_chat_message(&format!("{at_cap}a"))
            .is_err());

        assert!(validator.validate_chat_message("   ").is_err());
        assert!(validator.validate_chat_message("hello\0world").is_err());
    }

    #[test]
    fn test_json_validation() {
        let valid_json = r#"{"key": "value"}"#;
        assert!(InputValidator::validate_json(valid_json, 10).is_ok());

        let deep_json = r#"{"a":{"b":{"c":{"d":{"e":"f"}}}}}"#;
        assert!(InputValidator::validate_json(deep_json, 3).is_err());
        assert!(InputValidator::validate_json(deep_json, 10).is_ok());
    }

    #[test]
    fn test_email_validation() {
        assert!(InputValidator::validate_email("test@example.com").is_ok());
        assert!(InputValidator::validate_email("invalid").is_err());
        assert!(InputValidator::validate_email("@example.com").is_err());
        assert!(InputValidator::validate_email("test@").is_err());
    }

    #[test]
    fn test_model_name_validation() {
        let validator = InputValidator::new();

        // Valid model names
        assert!(validator
            .validate_model_name("llama-3.2-1b-instruct")
            .is_ok());
        assert!(validator.validate_model_name("model-name-v1").is_ok());
        assert!(validator.validate_model_name("simple_model").is_ok());

        // Invalid: empty
        assert!(validator.validate_model_name("").is_err());
        assert!(validator.validate_model_name("   ").is_err());

        // Invalid: path traversal
        assert!(validator
            .validate_model_name("../../../etc/passwd")
            .is_err());
        assert!(validator.validate_model_name("..").is_err());

        // Invalid: path separators
        assert!(validator.validate_model_name("path/to/model").is_err());
        assert!(validator.validate_model_name("path\\to\\model").is_err());

        // Invalid: null bytes
        assert!(validator.validate_model_name("model\0name").is_err());

        // Invalid: too long
        let long_name = "a".repeat(256);
        assert!(validator.validate_model_name(&long_name).is_err());
    }

    #[test]
    fn a_model_name_with_two_dots_inside_it_is_accepted() {
        let validator = InputValidator::new();

        assert!(validator.validate_model_name("model..Q4_K_M.gguf").is_ok());
        assert!(validator.validate_model_name("v1..v2").is_ok());
        assert!(validator.validate_model_name(" ..").is_err());
    }

    #[test]
    fn a_directory_path_with_two_dots_inside_a_name_is_accepted() {
        let validator = InputValidator::new();

        assert!(validator
            .validate_directory_path(&test_paths::abs_str("home/v1..v2/notes..md"), false)
            .is_ok());
    }

    #[test]
    fn a_model_path_with_two_dots_inside_a_name_is_accepted() {
        let validator = InputValidator::new();
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("v1..v2");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("model..Q4_K_M.gguf");
        std::fs::write(&file, b"gguf").unwrap();

        assert!(validator.validate_model_artifact(&file).is_ok());
    }

    #[test]
    fn a_model_path_with_a_parent_component_is_still_rejected() {
        let validator = InputValidator::new();
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("model.gguf");
        std::fs::write(&file, b"gguf").unwrap();
        let sneaky = temp.path().join("sub").join("..").join("model.gguf");

        assert!(validator.validate_model_artifact(&sneaky).is_err());
    }

    #[test]
    fn test_directory_path_validation() {
        let validator = InputValidator::new();

        // Valid absolute paths (existence not required). Spelled through the
        // host's own convention: a POSIX root is not absolute on Windows, so
        // hard-coding `/Users/...` here asserted nothing but "Unix".
        assert!(validator
            .validate_directory_path(&test_paths::abs_str("Users/example/Documents"), false)
            .is_ok());
        assert!(validator
            .validate_directory_path(&test_paths::abs_str("home/user/folder"), false)
            .is_ok());

        // Windows path only valid on Windows
        #[cfg(target_os = "windows")]
        assert!(validator
            .validate_directory_path("C:\\Users\\example\\Documents", false)
            .is_ok());

        // Invalid: empty path
        assert!(validator.validate_directory_path("", false).is_err());
        assert!(validator.validate_directory_path("   ", false).is_err());

        // Invalid: path traversal (CWE-22). These are absolute on the host, so
        // the rejection has to come from the `..` check rather than from the
        // path incidentally failing the absoluteness check.
        assert!(validator
            .validate_directory_path(&test_paths::abs_str("Users/example/../../../etc"), false)
            .is_err());
        assert!(validator
            .validate_directory_path(&test_paths::abs_str("home/../root"), false)
            .is_err());
        assert!(validator
            .validate_directory_path("/var/log/..\\..\\etc", false)
            .is_err());

        // Invalid: relative paths
        assert!(validator
            .validate_directory_path("Documents/folder", false)
            .is_err());
        assert!(validator
            .validate_directory_path("./folder", false)
            .is_err());
        assert!(validator.validate_directory_path("folder", false).is_err());

        // Invalid: null bytes (CWE-158)
        assert!(validator
            .validate_directory_path("/Users/example\0/evil", false)
            .is_err());

        let temp = tempfile::tempdir().unwrap();
        let temp_path = temp.path().to_str().unwrap();

        // Valid: exists and is a directory
        assert!(validator.validate_directory_path(temp_path, true).is_ok());

        // Invalid: path doesn't exist. Absolute on the host, so the failure is
        // the existence check and not the absoluteness check.
        assert!(validator
            .validate_directory_path(&test_paths::abs_str("nonexistent/path/xyz123"), true)
            .is_err());
    }
}
