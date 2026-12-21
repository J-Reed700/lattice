//! Bearer token resolution and zeroized storage.
//!
//! Resolution order:
//! 1. `LATTICE_HUB_TOKEN` environment variable
//! 2. `--token-file` / `LATTICE_HUB_TOKEN_FILE` (Unix mode must have no group/other bits)
//! 3. OS keychain (service `tech.lattice.hub`, configured account)

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use thiserror::Error;
use zeroize::Zeroizing;

pub const KEYCHAIN_SERVICE: &str = "tech.lattice.hub";

/// Maximum accepted token file size (16 KiB).
///
/// Security/memory bound: a 256-bit bearer token plus surrounding whitespace is
/// well under 1 KiB; this prevents accidentally reading a large file into memory.
pub const MAX_TOKEN_FILE_BYTES: u64 = 16 * 1024;

/// A bearer token kept in zeroizing memory whose `Debug` impl never reveals the secret.
#[derive(Clone, PartialEq, Eq)]
pub struct BearerToken(Zeroizing<String>);

impl BearerToken {
    pub fn new(raw: String) -> Result<Self, TokenError> {
        let mut raw = Zeroizing::new(raw);
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(TokenError::Empty);
        }
        if trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(TokenError::InvalidCharacters);
        }
        let value = Zeroizing::new(trimmed.to_owned());
        raw.clear();
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for BearerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BearerToken([REDACTED])")
    }
}

#[derive(Debug, Error)]
pub enum TokenError {
    #[error("bearer token is empty")]
    Empty,
    #[error("bearer token contains whitespace or control characters")]
    InvalidCharacters,
    #[error("token file `{path}` is not a regular file")]
    NotRegularFile { path: PathBuf },
    #[cfg(unix)]
    #[error(
        "token file `{path}` has insecure permissions {mode:04o}; restrict it to owner-only (e.g. chmod 0600)"
    )]
    InsecureFilePermissions { path: PathBuf, mode: u32 },
    #[error("token file `{path}` exceeds maximum size of {MAX_TOKEN_FILE_BYTES} bytes")]
    FileTooLarge { path: PathBuf },
    #[error("failed to read token file `{path}`: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "no bearer token configured: set LATTICE_HUB_TOKEN, pass --token-file (mode 0600), or store a token in the OS keychain under service `{KEYCHAIN_SERVICE}` account `{account}` ({reason})"
    )]
    KeychainUnavailable { account: String, reason: String },
}

/// Resolves the bearer token using the process environment, optional token file, and OS keychain.
pub fn resolve_token(token_file: Option<&Path>, account: &str) -> Result<BearerToken, TokenError> {
    let env_token = std::env::var(crate::cli::ENV_HUB_TOKEN).ok();
    resolve_token_with(env_token, token_file, || read_keychain_token(account))
}

/// Pure, testable token resolver separating env/file/keychain lookup order from global state.
pub fn resolve_token_with<K>(
    env_token: Option<String>,
    token_file: Option<&Path>,
    keychain_lookup: K,
) -> Result<BearerToken, TokenError>
where
    K: FnOnce() -> Result<String, TokenError>,
{
    if let Some(raw) = env_token {
        return BearerToken::new(raw);
    }

    if let Some(path) = token_file {
        return read_token_file(path);
    }

    let raw = keychain_lookup()?;
    BearerToken::new(raw)
}

/// Reads a bearer token from disk, enforcing owner-only permissions on Unix via `fstat`.
///
/// Note: stays `std`-only (no `libc` `O_NOFOLLOW` / `O_NONBLOCK`), so `File::open`
/// follows symlinks and assumes a regular token file rather than a FIFO.
pub fn read_token_file(path: &Path) -> Result<BearerToken, TokenError> {
    let file = File::open(path).map_err(|source| TokenError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;

    // Check metadata on the open file descriptor rather than the path to avoid TOCTOU races.
    let meta = file.metadata().map_err(|source| TokenError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;

    if !meta.file_type().is_file() {
        return Err(TokenError::NotRegularFile {
            path: path.to_path_buf(),
        });
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(TokenError::InsecureFilePermissions {
                path: path.to_path_buf(),
                mode,
            });
        }
    }

    let mut buffer = Zeroizing::new(String::new());
    let mut bounded = file.take(MAX_TOKEN_FILE_BYTES + 1);
    bounded
        .read_to_string(&mut buffer)
        .map_err(|source| TokenError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;

    if buffer.len() as u64 > MAX_TOKEN_FILE_BYTES {
        return Err(TokenError::FileTooLarge {
            path: path.to_path_buf(),
        });
    }

    BearerToken::new(std::mem::take(&mut *buffer))
}

fn read_keychain_token(account: &str) -> Result<String, TokenError> {
    let entry = keyring::Entry::new(KEYCHAIN_SERVICE, account).map_err(|err| {
        TokenError::KeychainUnavailable {
            account: account.to_owned(),
            reason: err.to_string(),
        }
    })?;
    entry
        .get_password()
        .map_err(|err| TokenError::KeychainUnavailable {
            account: account.to_owned(),
            reason: err.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_impl_redacts_secret() {
        let token = BearerToken::new("super-secret-value".to_owned()).ok();
        let formatted = format!("{token:?}");
        assert!(!formatted.contains("super-secret-value"));
        assert!(formatted.contains("REDACTED"));
    }

    #[test]
    fn rejects_empty_and_control_character_tokens() {
        assert!(matches!(
            BearerToken::new("   \n\t ".to_owned()),
            Err(TokenError::Empty)
        ));
        assert!(matches!(
            BearerToken::new("abc\r\nX-Injected: 1".to_owned()),
            Err(TokenError::InvalidCharacters)
        ));
        assert!(matches!(
            BearerToken::new("two words".to_owned()),
            Err(TokenError::InvalidCharacters)
        ));
    }

    #[test]
    fn env_token_takes_precedence_over_file_and_keychain() {
        let mut called = false;
        let resolved = resolve_token_with(
            Some("  env-token-123 \n".to_owned()),
            Some(Path::new("/nonexistent/token")),
            || {
                called = true;
                Ok("keychain-token".to_owned())
            },
        );
        assert!(!called);
        assert_eq!(
            resolved.ok().map(|t| t.as_str().to_owned()),
            Some("env-token-123".to_owned())
        );
    }

    #[cfg(unix)]
    #[test]
    fn token_file_accepts_0600_and_rejects_0644() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir();
        assert!(dir.is_ok());
        let Ok(dir) = dir else { return };

        let good_path = dir.path().join("good-token");
        let good_file = File::create(&good_path);
        assert!(good_file.is_ok());
        let Ok(mut good_file) = good_file else { return };
        assert!(writeln!(good_file, "valid-hex-token-0123").is_ok());
        drop(good_file);
        assert!(
            std::fs::set_permissions(&good_path, std::fs::Permissions::from_mode(0o600)).is_ok()
        );

        let token = read_token_file(&good_path);
        assert_eq!(
            token.ok().map(|t| t.as_str().to_owned()),
            Some("valid-hex-token-0123".to_owned())
        );

        let bad_path = dir.path().join("bad-token");
        let bad_file = File::create(&bad_path);
        assert!(bad_file.is_ok());
        let Ok(mut bad_file) = bad_file else { return };
        assert!(writeln!(bad_file, "valid-hex-token-0123").is_ok());
        drop(bad_file);
        assert!(
            std::fs::set_permissions(&bad_path, std::fs::Permissions::from_mode(0o644)).is_ok()
        );

        assert!(matches!(
            read_token_file(&bad_path),
            Err(TokenError::InsecureFilePermissions { mode: 0o644, .. })
        ));

        let group_path = dir.path().join("group-token");
        let group_file = File::create(&group_path);
        assert!(group_file.is_ok());
        let Ok(mut group_file) = group_file else {
            return;
        };
        assert!(writeln!(group_file, "valid-hex-token-0123").is_ok());
        drop(group_file);
        assert!(
            std::fs::set_permissions(&group_path, std::fs::Permissions::from_mode(0o640)).is_ok()
        );

        assert!(matches!(
            read_token_file(&group_path),
            Err(TokenError::InsecureFilePermissions { mode: 0o640, .. })
        ));
    }

    #[test]
    fn token_file_precedes_keychain_fallback() {
        let mut called = false;
        let resolved = resolve_token_with(None, None, || {
            called = true;
            Ok("from-keychain".to_owned())
        });
        assert!(called);
        assert_eq!(
            resolved.ok().map(|t| t.as_str().to_owned()),
            Some("from-keychain".to_owned())
        );
    }
}
