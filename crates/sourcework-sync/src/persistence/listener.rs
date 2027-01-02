//! PostgreSQL `LISTEN`/`NOTIFY` bridge forwarding cross-instance sync delta
//! and revocation events on channel `sourcework_sync_events` into the
//! in-process `SyncEventHub`.

use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::PgListener;
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::persistence::db::Database;
use crate::sync::events::{PG_NOTIFY_CHANNEL, PgNotifyEnvelope, SyncEventHub};

const INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(10);

/// Spawns a background PostgreSQL `LISTEN` task forwarding cross-instance
/// `sourcework_sync_events` notifications into the in-process [`SyncEventHub`].
///
/// Notifications originating from this same process (`origin_instance_id ==
/// hub.instance_id()`) are ignored because the service already publishes them
/// directly in-process on commit.
pub fn spawn_pg_notify_bridge(database: Database, hub: Arc<SyncEventHub>) -> JoinHandle<()> {
    // raw-spawn: long-lived PostgreSQL LISTEN/NOTIFY bridge owned and aborted by main.rs on shutdown
    tokio::spawn(async move {
        let mut backoff = INITIAL_BACKOFF;

        loop {
            let pool = database.sqlx_pool();
            let mut listener = match PgListener::connect_with(pool).await {
                Ok(listener) => listener,
                Err(sqlx::Error::PoolClosed) => {
                    debug!("pg notify bridge stopping because database pool closed");
                    break;
                }
                Err(error) => {
                    warn!(%error, "failed to attach PgListener; retrying");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    continue;
                }
            };

            if let Err(error) = listener.listen(PG_NOTIFY_CHANNEL).await {
                if matches!(error, sqlx::Error::PoolClosed) {
                    debug!("pg notify bridge stopping because database pool closed");
                    break;
                }
                warn!(%error, channel = PG_NOTIFY_CHANNEL, "failed to LISTEN; retrying");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }

            // PostgreSQL keeps nothing for a listener that is not connected.
            hub.disconnect_all();
            debug!(channel = PG_NOTIFY_CHANNEL, "pg notify bridge listening");

            loop {
                // `recv()` would hide a lost connection and what it missed.
                match listener.try_recv().await {
                    Ok(None) => {
                        warn!("pg notify listener reconnected; closing streams to catch up");
                        hub.disconnect_all();
                    }
                    Ok(Some(notification)) => {
                        backoff = INITIAL_BACKOFF;
                        match serde_json::from_str::<PgNotifyEnvelope>(notification.payload()) {
                            Ok(envelope) => {
                                if envelope.origin_instance_id != hub.instance_id() {
                                    hub.publish(envelope.event);
                                }
                            }
                            Err(error) => {
                                warn!(
                                    %error,
                                    channel = notification.channel(),
                                    "ignoring malformed sync notify payload"
                                );
                            }
                        }
                    }
                    Err(sqlx::Error::PoolClosed) => {
                        debug!("pg notify bridge exiting on pool close");
                        return;
                    }
                    Err(error) => {
                        warn!(
                            %error,
                            backoff_ms = backoff.as_millis(),
                            "pg notify listener recv failed; backing off before reconnect"
                        );
                        tokio::time::sleep(backoff).await;
                        backoff = (backoff * 2).min(MAX_BACKOFF);
                        break;
                    }
                }
            }
        }
    })
}
