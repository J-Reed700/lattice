use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use sourcework_sync::config::AppConfig;
use sourcework_sync::http::router;
use sourcework_sync::http::state::AppState;
use sourcework_sync::persistence::db::Database;
use sourcework_sync::persistence::listener::spawn_pg_notify_bridge;
use sourcework_sync::persistence::sync_repository::PgSyncRepository;
use sourcework_sync::sync::events::SyncEventHub;
use sourcework_sync::sync::service::SyncServiceImpl;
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

    let event_hub = Arc::new(SyncEventHub::new());
    let mut sync_repo = PgSyncRepository::new(database.clone());
    sync_repo = sync_repo.with_instance_id(event_hub.instance_id());
    let sync_repo = Arc::new(sync_repo);
    let hub_for_service = Arc::clone(&event_hub);
    let sync_service = Arc::new(SyncServiceImpl::with_event_hub(sync_repo, hub_for_service));
    let notify_bridge = if config.enable_pg_notify_bridge {
        let hub_for_bridge = Arc::clone(&event_hub);
        Some(spawn_pg_notify_bridge(database.clone(), hub_for_bridge))
    } else {
        None
    };

    let state = AppState::new(
        database,
        sync_service,
        config.auth.clone(),
        config.cors_allowed_origins.clone(),
    )
    .with_loopback_host_check(sourcework_sync::http::is_loopback_bind(&config.host));
    let app = router(state);

    let socket: SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .context("failed to parse server bind address")?;
    let listener = tokio::net::TcpListener::bind(socket)
        .await
        .context("failed to bind server socket")?;

    info!("sourcework-sync service listening on {}", socket);

    let serve_result = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(event_hub))
        .await
        .context("server terminated with error");

    if let Some(handle) = notify_bridge {
        handle.abort();
    }

    serve_result
}

fn init_tracing() {
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "sourcework_sync=info,tower_http=info".into());

    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(true)
        .compact()
        .init();
}

async fn shutdown_signal(event_hub: Arc<SyncEventHub>) {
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
    event_hub.shutdown();
}
