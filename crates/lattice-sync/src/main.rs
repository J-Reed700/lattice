use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use lattice_sync::config::AppConfig;
use lattice_sync::http::router;
use lattice_sync::http::state::AppState;
use lattice_sync::persistence::db::Database;
use lattice_sync::persistence::sync_repository::PgSyncRepository;
use lattice_sync::sync::service::SyncServiceImpl;
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    init_tracing();

    let config = AppConfig::from_env()?;
    let database = Database::connect(&config.database_url, config.max_db_connections)
        .await
        .context("failed to initialize postgres pool")?;

    if config.run_migrations {
        database
            .migrate()
            .await
            .context("failed to run database migrations")?;
    }

    let sync_repo = Arc::new(PgSyncRepository::new(database.clone()));
    let sync_service = Arc::new(SyncServiceImpl::new(sync_repo));
    let state = AppState::new(
        database,
        sync_service,
        config.auth.clone(),
        config.cors_allowed_origins.clone(),
    )
    .with_loopback_host_check(lattice_sync::http::is_loopback_bind(&config.host));
    let app = router(state);

    let socket: SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .context("failed to parse server bind address")?;
    let listener = tokio::net::TcpListener::bind(socket)
        .await
        .context("failed to bind server socket")?;

    info!("lattice-sync service listening on {}", socket);

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("server terminated with error")?;

    Ok(())
}

fn init_tracing() {
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "lattice_sync=info,tower_http=info".into());

    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(true)
        .compact()
        .init();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "failed to install ctrl+c handler");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "failed to install SIGTERM handler");
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
