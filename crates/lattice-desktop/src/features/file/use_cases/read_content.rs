//! Read File Content Use Case
//!
//! Reads the content of a text file with memory-based admission.

use crate::features::file::dto::{FileContentDto, ReadFileContentRequestDto};
use crate::infrastructure::security::{FileAccessConfig, ValidatedFile};
use crate::infrastructure::services::memory_admission::{
    check_read_content_admission, MemoryOperation, MemoryProbe, SysinfoMemoryProbe,
};
use lattice_core::application::ports::{ContentExtractionPort, FileStoragePort};
use lattice_core::shared::error::{AppError, Result};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;

/// Removes the temporary preview copy on drop so task cancellation during
/// structured extraction never leaks a plaintext copy of a user file in temp.
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::debug!(
                    path = %self.0.display(),
                    error = %error,
                    "Failed to remove secure preview copy"
                );
            }
        }
    }
}

enum PreparedPreview {
    Text {
        validated_path: PathBuf,
        size_bytes: u64,
        content: String,
    },
    NeedsExtraction {
        validated_path: PathBuf,
        size_bytes: u64,
        read_error: String,
        validated_file: ValidatedFile,
    },
}

/// Use case for reading file content as text.
///
/// This use case:
/// 1. Validates the file path (security: CWE-22)
/// 2. Checks file existence
/// 3. Validates available system memory headroom (security: prevents DoS)
/// 4. Reads file content as UTF-8 text
/// 5. Returns content with metadata
///
/// # Security
///
/// - Path validation prevents directory traversal (CWE-22)
/// - Memory-based admission prevents resource exhaustion (CWE-770, CWE-400)
/// - UTF-8 validation ensures safe text processing
pub struct ReadFileContentUseCase {
    file_access_config: Arc<FileAccessConfig>,
    /// Reads text out of a document that is not plain UTF-8 (a PDF, an office
    /// file), gated by available-memory admission and sharing the app's parser
    /// workers with indexing.
    preview_extractor: Arc<dyn ContentExtractionPort>,
    memory_probe: Arc<dyn MemoryProbe>,
}

impl ReadFileContentUseCase {
    /// Create a new use case instance.
    pub fn new(
        _file_storage: Arc<dyn FileStoragePort>,
        file_access_config: Arc<FileAccessConfig>,
        preview_extractor: Arc<dyn ContentExtractionPort>,
    ) -> Self {
        Self {
            file_access_config,
            preview_extractor,
            memory_probe: Arc::new(SysinfoMemoryProbe),
        }
    }

    /// Override the memory probe (primarily for deterministic testing).
    #[must_use]
    pub fn with_memory_probe(mut self, memory_probe: Arc<dyn MemoryProbe>) -> Self {
        self.memory_probe = memory_probe;
        self
    }

    /// Execute the use case.
    ///
    /// # Errors
    ///
    /// - `AppError::NotFound` if file does not exist
    /// - `AppError::InvalidInput` if path is invalid or is a directory
    /// - `AppError::InsufficientMemory` if file exceeds available-memory headroom
    /// - `AppError::Io` if file cannot be read or is not valid UTF-8
    pub async fn execute(&self, request: ReadFileContentRequestDto) -> Result<FileContentDto> {
        let file_access_config = Arc::clone(&self.file_access_config);
        let memory_probe = Arc::clone(&self.memory_probe);
        let req_path = request.path;

        let prepared = tokio::task::spawn_blocking(move || -> Result<PreparedPreview> {
            // Validation and open happen as one operation. All metadata and bytes
            // below come from this same handle, so a path cannot be swapped to an
            // out-of-scope symlink between validation and reading.
            let mut validated_file = match file_access_config.open_file(&req_path) {
                Ok(file) => file,
                // Windows cannot open a directory as a file at all: `CreateFile`
                // without FILE_FLAG_BACKUP_SEMANTICS fails with "Access is
                // denied", so the `is_dir()` rejection below is unreachable there
                // and callers would get an opaque `FileRead` instead of the
                // "that's a folder" message Unix produces. Re-classify only the
                // post-scope-check IO failure, so an out-of-scope path still
                // reports `Security` and reveals nothing about what it points at.
                Err(AppError::FileRead { path, reason }) => {
                    // repository-barrier-allow: classifying an error about this very
                    // file resource, after the scope check already granted access.
                    return Err(if std::path::Path::new(&req_path).is_dir() {
                        AppError::InvalidInput(format!("Cannot read directory as file: {}", path))
                    } else {
                        AppError::FileRead { path, reason }
                    });
                }
                Err(other) => return Err(other),
            };
            let validated_path = validated_file.path().to_path_buf();
            // repository-barrier-allow: metadata comes from the already-open user file resource.
            let is_directory = validated_file.metadata().is_dir();
            let size_bytes = validated_file.metadata().len();

            if is_directory {
                return Err(AppError::InvalidInput(format!(
                    "Cannot read directory as file: {}",
                    validated_path.display()
                )));
            }

            // Check memory admission against measured available OS memory (security: prevent DoS)
            check_read_content_admission(size_bytes, memory_probe.available_memory_bytes())
                .into_result(MemoryOperation::Preview, &validated_path, size_bytes)?;

            match validated_file.read_to_string() {
                Ok(content) => Ok(PreparedPreview::Text {
                    validated_path,
                    size_bytes,
                    content,
                }),
                Err(read_error) => Ok(PreparedPreview::NeedsExtraction {
                    validated_path,
                    size_bytes,
                    read_error: read_error.to_string(),
                    validated_file,
                }),
            }
        })
        .await
        .map_err(|error| AppError::InternalError(format!("File preview task failed: {error}")))??;

        let (validated_path, size_bytes, content) = match prepared {
            PreparedPreview::Text {
                validated_path,
                size_bytes,
                content,
            } => (validated_path, size_bytes, content),
            PreparedPreview::NeedsExtraction {
                validated_path,
                size_bytes,
                read_error,
                validated_file,
            } => {
                // Fall back to structured extraction using a private copy made from
                // the already-open handle. The extractor never re-opens the original
                // user-controlled path.
                if let Some(extracted) = self.try_extract_preview_content(validated_file).await {
                    (validated_path, size_bytes, extracted)
                } else {
                    return Err(AppError::FileRead {
                        path: validated_path.display().to_string(),
                        reason: read_error,
                    });
                }
            }
        };

        Ok(FileContentDto {
            path: validated_path.to_string_lossy().to_string(),
            content,
            size_bytes: size_bytes as i64,
            encoding: "UTF-8".to_string(),
        })
    }

    async fn try_extract_preview_content(&self, mut file: ValidatedFile) -> Option<String> {
        let path = file.path().to_path_buf();
        let extractor = &self.preview_extractor;

        if !extractor.is_supported(&path) {
            return None;
        }

        let temp_guard = tokio::task::spawn_blocking(move || -> Option<TempFileGuard> {
            if file.handle_mut().seek(SeekFrom::Start(0)).is_err() {
                return None;
            }
            let mut bytes = Vec::with_capacity(file.metadata().len() as usize);
            if file.handle_mut().read_to_end(&mut bytes).is_err() {
                return None;
            }

            let extension = file
                .path()
                .extension()
                .and_then(|value| value.to_str())
                .filter(|value| value.chars().all(|ch| ch.is_ascii_alphanumeric()))
                .map(|value| format!(".{value}"))
                .unwrap_or_default();
            let temp_path = std::env::temp_dir().join(format!(
                "lattice-secure-preview-{}{}",
                uuid::Uuid::new_v4(),
                extension
            ));
            let write_result = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)
                .and_then(|mut temp_file| {
                    temp_file.write_all(&bytes)?;
                    temp_file.sync_all()
                });
            if let Err(error) = write_result {
                let _ = std::fs::remove_file(&temp_path);
                tracing::debug!(error = %error, "Failed to create secure preview copy");
                return None;
            }
            Some(TempFileGuard(temp_path))
        })
        .await
        .ok()??;

        let result = extractor.extract_content(&temp_guard.0).await;
        drop(temp_guard);

        match result {
            Ok(extracted) => Some(extracted.text),
            Err(err) => {
                tracing::debug!(
                    path = %path.display(),
                    error = %err,
                    "Structured extraction fallback failed for preview content"
                );
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::path::Path;

    fn preview_extractor() -> Arc<dyn ContentExtractionPort> {
        Arc::new(
            crate::features::indexing::content_extraction_adapter::ContentExtractionAdapter::new(),
        )
    }

    struct MockFileStorage {
        files: Vec<(String, String, u64)>, // (path, content, size)
        force_read_error: bool,
    }

    impl MockFileStorage {
        fn new() -> Self {
            Self {
                files: Vec::new(),
                force_read_error: false,
            }
        }

        fn with_file(mut self, path: &str, content: &str) -> Self {
            let size = content.len() as u64;
            self.files
                .push((path.to_string(), content.to_string(), size));
            self
        }

        fn with_directory(mut self, path: &str) -> Self {
            let dir_path = if path.ends_with('/') {
                path.to_string()
            } else {
                format!("{}/", path)
            };
            self.files.push((dir_path, String::new(), 0));
            self
        }

        fn with_read_error(mut self) -> Self {
            self.force_read_error = true;
            self
        }
    }

    #[async_trait]
    impl FileStoragePort for MockFileStorage {
        async fn read_file(&self, path: &Path) -> Result<String> {
            if self.force_read_error {
                return Err(AppError::FileRead {
                    path: path.to_string_lossy().to_string(),
                    reason: "forced read failure".to_string(),
                });
            }

            let path_str = path.to_string_lossy().to_string();
            self.files
                .iter()
                .find(|(p, _, _)| p == &path_str || p == &path.display().to_string())
                .map(|(_, content, _)| content.clone())
                .ok_or_else(|| AppError::NotFound(format!("File not found: {}", path.display())))
        }

        async fn read_file_bytes(&self, _path: &Path) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }

        async fn write_file(&self, _path: &Path, _content: &str) -> Result<()> {
            Ok(())
        }

        async fn write_file_bytes(&self, _path: &Path, _content: &[u8]) -> Result<()> {
            Ok(())
        }

        async fn delete_file(&self, _path: &Path) -> Result<()> {
            Ok(())
        }

        async fn compute_hash(&self, _path: &Path) -> Result<String> {
            Ok("mock_hash".to_string())
        }

        async fn exists(&self, path: &Path) -> bool {
            let path_str = path.to_string_lossy().to_string();
            let path_with_slash = format!("{}/", path_str);
            self.files.iter().any(|(p, _, _)| {
                p == &path_str || p == &path.display().to_string() || p == &path_with_slash
            })
        }

        async fn metadata(
            &self,
            path: &Path,
        ) -> Result<lattice_core::application::ports::FileMetadata> {
            let path_str = path.to_string_lossy().to_string();
            let path_with_slash = format!("{}/", path_str);
            self.files
                .iter()
                .find(|(p, _, _)| {
                    p == &path_str || p == &path.display().to_string() || p == &path_with_slash
                })
                .map(|(p, _, size)| {
                    let is_directory = p.ends_with('/');

                    lattice_core::application::ports::FileMetadata {
                        size: *size,
                        modified_at: 0,
                        is_file: !is_directory,
                        is_directory,
                    }
                })
                .ok_or_else(|| AppError::NotFound(format!("File not found: {}", path.display())))
        }
    }

    #[tokio::test]
    async fn test_read_file_content_success() {
        use crate::infrastructure::security::FileAccessConfig;
        use std::env;

        let temp_dir = env::temp_dir();
        let test_file = temp_dir.join("test_read_content.txt");
        std::fs::write(&test_file, "Hello, World!").ok();

        let canonical_path = test_file.canonicalize().unwrap_or(test_file.clone());
        let file_access_config = Arc::new(FileAccessConfig::new(vec![temp_dir.clone()]));
        let file_storage = Arc::new(
            MockFileStorage::new().with_file(&canonical_path.to_string_lossy(), "Hello, World!"),
        );
        let use_case =
            ReadFileContentUseCase::new(file_storage, file_access_config, preview_extractor());

        let request = ReadFileContentRequestDto {
            path: test_file.to_string_lossy().to_string(),
        };

        let result = use_case.execute(request).await;

        std::fs::remove_file(&test_file).ok();

        assert!(result.is_ok());
        let content_dto = result.unwrap();
        assert_eq!(content_dto.content, "Hello, World!");
        assert_eq!(content_dto.size_bytes, 13);
        assert_eq!(content_dto.encoding, "UTF-8");
    }

    #[tokio::test]
    async fn test_read_file_content_file_not_found() {
        use crate::infrastructure::security::FileAccessConfig;
        use std::env;

        let temp_dir = env::temp_dir();
        let file_access_config = Arc::new(FileAccessConfig::new(vec![temp_dir.clone()]));
        let file_storage = Arc::new(MockFileStorage::new()); // No files
        let use_case =
            ReadFileContentUseCase::new(file_storage, file_access_config, preview_extractor());

        let nonexistent = temp_dir.join("nonexistent_read_test.txt");
        let request = ReadFileContentRequestDto {
            path: nonexistent.to_string_lossy().to_string(),
        };

        let result = use_case.execute(request).await;

        assert!(result.is_err());
        assert!(matches!(result, Err(AppError::NotFound(_))));
    }

    #[tokio::test]
    async fn test_read_file_content_file_too_large() {
        use crate::infrastructure::security::FileAccessConfig;
        use crate::infrastructure::services::memory_admission::FixedMemoryProbe;
        use std::env;

        const MIB: u64 = 1024 * 1024;
        let temp_dir = env::temp_dir();
        let test_file = temp_dir.join("large_test.txt");
        std::fs::write(&test_file, "").ok();

        let _canonical_path = test_file.canonicalize().unwrap_or(test_file.clone());
        let file_access_config = Arc::new(FileAccessConfig::new(vec![temp_dir.clone()]));
        // 6 MiB available -> 3 MiB headroom -> 1 MiB text preview limit.
        let max_input = MIB;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&test_file)
            .and_then(|file| file.set_len(max_input + 1))
            .expect("create sparse oversized test file");
        let file_storage = Arc::new(MockFileStorage::new());
        let use_case =
            ReadFileContentUseCase::new(file_storage, file_access_config, preview_extractor())
                .with_memory_probe(Arc::new(FixedMemoryProbe(Some(6 * MIB))));

        let request = ReadFileContentRequestDto {
            path: test_file.to_string_lossy().to_string(),
        };

        let result = use_case.execute(request).await;

        std::fs::remove_file(&test_file).ok();

        assert!(matches!(
            result,
            Err(AppError::InsufficientMemory(msg)) if msg.contains("Insufficient available memory")
        ));
    }

    #[tokio::test]
    async fn test_read_directory_fails() {
        use crate::infrastructure::security::FileAccessConfig;
        use std::env;

        let temp_dir = env::temp_dir();
        let test_dir = temp_dir.join("test_read_dir");
        std::fs::create_dir_all(&test_dir).ok();

        let canonical_path = test_dir.canonicalize().unwrap_or(test_dir.clone());
        let file_access_config = Arc::new(FileAccessConfig::new(vec![temp_dir.clone()]));
        let file_storage =
            Arc::new(MockFileStorage::new().with_directory(&canonical_path.to_string_lossy()));
        let use_case =
            ReadFileContentUseCase::new(file_storage, file_access_config, preview_extractor());

        let request = ReadFileContentRequestDto {
            path: test_dir.to_string_lossy().to_string(),
        };

        let result = use_case.execute(request).await;

        std::fs::remove_dir(&test_dir).ok();

        assert!(result.is_err());
        assert!(matches!(result, Err(AppError::InvalidInput(_))));
    }

    #[tokio::test]
    async fn test_read_file_content_falls_back_to_structured_extraction() {
        use crate::infrastructure::security::FileAccessConfig;
        use std::env;

        let temp_dir = env::temp_dir();
        let test_file = temp_dir.join("test_read_content_fallback.md");
        std::fs::write(&test_file, "# Header\n\nFallback extraction works.").ok();

        let canonical_path = test_file.canonicalize().unwrap_or(test_file.clone());
        let file_access_config = Arc::new(FileAccessConfig::new(vec![temp_dir.clone()]));
        let file_storage = Arc::new(
            MockFileStorage::new()
                .with_file(
                    &canonical_path.to_string_lossy(),
                    "# Header\n\nFallback extraction works.",
                )
                .with_read_error(),
        );
        let use_case =
            ReadFileContentUseCase::new(file_storage, file_access_config, preview_extractor());

        let request = ReadFileContentRequestDto {
            path: test_file.to_string_lossy().to_string(),
        };

        let result = use_case.execute(request).await;

        std::fs::remove_file(&test_file).ok();

        assert!(result.is_ok());
        let content_dto = result.unwrap();
        assert!(content_dto.content.contains("Fallback extraction works."));
    }
}
