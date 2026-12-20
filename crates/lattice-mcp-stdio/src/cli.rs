//! Minimal CLI flag and environment parsing for `lattice-mcp-stdio`.

use std::path::PathBuf;

use thiserror::Error;
use url::Url;

pub const DEFAULT_HUB_URL: &str = "http://127.0.0.1:7420/mcp";
pub const DEFAULT_KEYCHAIN_ACCOUNT: &str = "default";

pub const ENV_HUB_URL: &str = "LATTICE_HUB_URL";
pub const ENV_HUB_TOKEN: &str = "LATTICE_HUB_TOKEN";
pub const ENV_HUB_TOKEN_FILE: &str = "LATTICE_HUB_TOKEN_FILE";
pub const ENV_HUB_ACCOUNT: &str = "LATTICE_HUB_ACCOUNT";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub hub_url: Url,
    pub token_file: Option<PathBuf>,
    pub account: String,
    pub show_help: bool,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CliError {
    #[error("missing value for flag `{0}`")]
    MissingValue(&'static str),
    #[error("unknown argument `{0}` (run with --help for usage)")]
    UnknownArg(String),
    #[error("invalid hub URL `{url}`: {reason}")]
    InvalidUrl { url: String, reason: String },
    #[error("account name must not be empty")]
    EmptyAccount,
}

pub fn usage() -> &'static str {
    "\
Usage: lattice-mcp-stdio [OPTIONS]

Bridges newline-delimited JSON-RPC over stdio to a Lattice memory hub
stateless Streamable HTTP endpoint.

Options:
  --hub <url>           Hub URL or /mcp endpoint (env: LATTICE_HUB_URL)
                        [default: http://127.0.0.1:7420/mcp]
  --token-file <path>   File containing bearer token; on Unix must be mode 0600
                        (env: LATTICE_HUB_TOKEN_FILE)
  --account <name>      OS keychain account under service tech.lattice.hub
                        (env: LATTICE_HUB_ACCOUNT) [default: default]
  -h, --help            Print this help text and exit

Token resolution order (never accepted on argv to avoid leaking via ps):
  1. LATTICE_HUB_TOKEN environment variable
  2. --token-file / LATTICE_HUB_TOKEN_FILE
  3. OS keychain (service: tech.lattice.hub)
"
}

pub fn parse_from_env() -> Result<Config, CliError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env_url = std::env::var(ENV_HUB_URL).ok();
    let env_token_file = std::env::var(ENV_HUB_TOKEN_FILE).ok().map(PathBuf::from);
    let env_account = std::env::var(ENV_HUB_ACCOUNT).ok();
    parse_args(
        &args,
        env_url.as_deref(),
        env_token_file,
        env_account.as_deref(),
    )
}

pub fn parse_args(
    args: &[String],
    env_hub_url: Option<&str>,
    env_token_file: Option<PathBuf>,
    env_account: Option<&str>,
) -> Result<Config, CliError> {
    let mut raw_hub_url = env_hub_url
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_HUB_URL)
        .to_owned();
    let mut token_file = env_token_file.filter(|p| !p.as_os_str().is_empty());
    let mut account = env_account
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_KEYCHAIN_ACCOUNT)
        .to_owned();
    let mut show_help = false;

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                show_help = true;
            }
            "--hub" => {
                let value = iter.next().ok_or(CliError::MissingValue("--hub"))?;
                raw_hub_url = value.clone();
            }
            "--token-file" => {
                let value = iter.next().ok_or(CliError::MissingValue("--token-file"))?;
                token_file = Some(PathBuf::from(value));
            }
            "--account" => {
                let value = iter.next().ok_or(CliError::MissingValue("--account"))?;
                account = value.clone();
            }
            other => {
                if let Some(value) = other.strip_prefix("--hub=") {
                    raw_hub_url = value.to_owned();
                } else if let Some(value) = other.strip_prefix("--token-file=") {
                    token_file = Some(PathBuf::from(value));
                } else if let Some(value) = other.strip_prefix("--account=") {
                    account = value.to_owned();
                } else {
                    return Err(CliError::UnknownArg(other.to_owned()));
                }
            }
        }
    }

    if account.trim().is_empty() {
        return Err(CliError::EmptyAccount);
    }

    let hub_url = normalize_hub_url(&raw_hub_url)?;
    Ok(Config {
        hub_url,
        token_file,
        account,
        show_help,
    })
}

/// Validates the hub URL and normalizes its path to end with `/mcp`.
pub fn normalize_hub_url(raw: &str) -> Result<Url, CliError> {
    let trimmed = raw.trim();
    let mut url = Url::parse(trimmed).map_err(|err| CliError::InvalidUrl {
        url: trimmed.to_owned(),
        reason: err.to_string(),
    })?;

    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(CliError::InvalidUrl {
                url: trimmed.to_owned(),
                reason: format!("unsupported scheme `{other}`; expected http or https"),
            });
        }
    }

    if url.host_str().is_none() {
        return Err(CliError::InvalidUrl {
            url: trimmed.to_owned(),
            reason: "URL must include a host".to_owned(),
        });
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(CliError::InvalidUrl {
            url: "<redacted>".to_owned(),
            reason: "URL must not contain embedded credentials".to_owned(),
        });
    }

    if url.fragment().is_some() {
        return Err(CliError::InvalidUrl {
            url: trimmed.to_owned(),
            reason: "URL must not contain a fragment".to_owned(),
        });
    }

    let normalized_path = {
        let path = url.path().trim_end_matches('/');
        if path.is_empty() {
            "/mcp".to_owned()
        } else if path == "/mcp" || path.ends_with("/mcp") {
            path.to_owned()
        } else {
            format!("{path}/mcp")
        }
    };
    url.set_path(&normalized_path);
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_base_and_mcp_urls() {
        assert_eq!(
            normalize_hub_url("http://127.0.0.1:7420")
                .map(|u| u.to_string())
                .ok(),
            Some("http://127.0.0.1:7420/mcp".to_owned())
        );
        assert_eq!(
            normalize_hub_url("http://127.0.0.1:7420/")
                .map(|u| u.to_string())
                .ok(),
            Some("http://127.0.0.1:7420/mcp".to_owned())
        );
        assert_eq!(
            normalize_hub_url("http://127.0.0.1:7420/mcp")
                .map(|u| u.to_string())
                .ok(),
            Some("http://127.0.0.1:7420/mcp".to_owned())
        );
        assert_eq!(
            normalize_hub_url("http://127.0.0.1:7420/mcp/")
                .map(|u| u.to_string())
                .ok(),
            Some("http://127.0.0.1:7420/mcp".to_owned())
        );
        assert_eq!(
            normalize_hub_url("https://hub.example.com/lattice")
                .map(|u| u.to_string())
                .ok(),
            Some("https://hub.example.com/lattice/mcp".to_owned())
        );
        assert_eq!(
            normalize_hub_url("https://hub.example.com/lattice/mcp/")
                .map(|u| u.to_string())
                .ok(),
            Some("https://hub.example.com/lattice/mcp".to_owned())
        );
    }

    #[test]
    fn rejects_invalid_hub_urls() {
        assert!(matches!(
            normalize_hub_url("ftp://127.0.0.1:7420/mcp"),
            Err(CliError::InvalidUrl { .. })
        ));
        assert!(matches!(
            normalize_hub_url("file:///tmp/mcp"),
            Err(CliError::InvalidUrl { .. })
        ));
        assert!(matches!(
            normalize_hub_url("not-a-url"),
            Err(CliError::InvalidUrl { .. })
        ));
        assert!(matches!(
            normalize_hub_url("http://127.0.0.1:7420/mcp#frag"),
            Err(CliError::InvalidUrl { .. })
        ));
        assert_eq!(
            normalize_hub_url("http://user:secret@127.0.0.1:7420/mcp"),
            Err(CliError::InvalidUrl {
                url: "<redacted>".to_owned(),
                reason: "URL must not contain embedded credentials".to_owned(),
            })
        );
    }

    #[test]
    fn cli_flags_override_env_defaults() {
        let args = vec![
            "--hub".to_owned(),
            "https://hub.tailnet.ts.net".to_owned(),
            "--token-file=/etc/lattice/token".to_owned(),
            "--account".to_owned(),
            "builder".to_owned(),
        ];
        let cfg = parse_args(
            &args,
            Some("http://127.0.0.1:9999"),
            Some(PathBuf::from("/tmp/old")),
            Some("old"),
        );
        assert_eq!(
            cfg.ok()
                .map(|c| (c.hub_url.to_string(), c.token_file, c.account, c.show_help)),
            Some((
                "https://hub.tailnet.ts.net/mcp".to_owned(),
                Some(PathBuf::from("/etc/lattice/token")),
                "builder".to_owned(),
                false,
            ))
        );
    }

    #[test]
    fn rejects_unknown_flags_and_missing_values() {
        assert_eq!(
            parse_args(
                &["--token".to_owned(), "secret".to_owned()],
                None,
                None,
                None
            ),
            Err(CliError::UnknownArg("--token".to_owned()))
        );
        assert_eq!(
            parse_args(&["--hub".to_owned()], None, None, None),
            Err(CliError::MissingValue("--hub"))
        );
    }
}
