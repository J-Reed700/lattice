//! Standalone stdio ↔ stateless Streamable HTTP bridge for the Lattice memory hub.
//!
//! All diagnostics go strictly to stderr so stdout remains clean JSON-RPC.

mod bridge;
mod cli;
mod framing;
mod token;

use std::process::ExitCode;

use tokio::io::BufReader;

use crate::bridge::{Bridge, ReqwestTransport};

#[tokio::main]
async fn main() -> ExitCode {
    let config = match cli::parse_from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("lattice-mcp-stdio: {err}");
            return ExitCode::FAILURE;
        }
    };

    if config.show_help {
        eprint!("{}", cli::usage());
        return ExitCode::SUCCESS;
    }

    let token = match token::resolve_token(config.token_file.as_deref(), &config.account) {
        Ok(token) => token,
        Err(err) => {
            eprintln!("lattice-mcp-stdio: {err}");
            return ExitCode::FAILURE;
        }
    };

    let transport = match ReqwestTransport::new() {
        Ok(transport) => transport,
        Err(err) => {
            eprintln!("lattice-mcp-stdio: failed to initialize HTTP client: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut bridge = Bridge::new(config.hub_url, token, transport);
    let mut stdin = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();

    if let Err(err) = bridge.run(&mut stdin, &mut stdout).await {
        eprintln!("lattice-mcp-stdio: fatal I/O error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
