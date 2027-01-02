//! In-process real-time event hub and PostgreSQL `LISTEN`/`NOTIFY` wire
//! envelope for sub-100ms SSE wakeups, instant device revocation disconnects,
//! RAII channel cleanup, and clean graceful shutdown.

use std::collections::HashMap;
use std::sync::{Arc, RwLock, Weak};

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

/// PostgreSQL `LISTEN`/`NOTIFY` channel name used to bridge sync events
/// across horizontally scaled `sourcework-sync` instances.
pub const PG_NOTIFY_CHANNEL: &str = "sourcework_sync_events";

/// Per-user broadcast ring-buffer capacity for in-process SSE subscribers.
///
/// Memory & backpressure guard: bounds queued unread notifications per active
/// user inside the server process. Subscribers that lag past this ring buffer
/// receive an explicit SSE `resync` event instructing them to call `/v1/sync/pull`
/// from their last acknowledged sequence, so no delta is ever lost.
const USER_CHANNEL_CAPACITY: usize = 1024;

/// Compact zero-knowledge delta wakeup emitted when a push or conflict
/// resolution commits new applied operations in `document_ops`.
///
/// Deliberately carries ONLY opaque routing metadata (never plaintext content
/// or titles) so both PostgreSQL `NOTIFY` (8 KiB payload limit) and SSE
/// wakeups preserve zero-knowledge E2EE guarantees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncDeltaEvent {
    pub user_id: i64,
    pub device_id: Uuid,
    pub high_watermark_seq: i64,
    pub op_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_id: Option<i64>,
}

/// Real-time hub event routed per tenant user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncHubEvent {
    Delta(SyncDeltaEvent),
    DeviceRevoked { user_id: i64, device_id: Uuid },
}

impl SyncHubEvent {
    pub fn user_id(&self) -> i64 {
        match self {
            Self::Delta(delta) => delta.user_id,
            Self::DeviceRevoked { user_id, .. } => *user_id,
        }
    }
}

/// Wire payload emitted over PostgreSQL `pg_notify('sourcework_sync_events', ...)`.
///
/// Carries `origin_instance_id` so the originating server process skips echo
/// notifications that it has already fanned out in-process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgNotifyEnvelope {
    pub origin_instance_id: Uuid,
    pub event: SyncHubEvent,
}

/// Outcome of awaiting the next event on a [`SyncSubscription`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecvOutcome {
    Event(SyncHubEvent),
    Lagged(u64),
    Closed,
}

#[derive(Debug)]
struct HubInner {
    channels: RwLock<HashMap<i64, broadcast::Sender<SyncHubEvent>>>,
    shutdown_tx: watch::Sender<bool>,
}

/// RAII subscription to a single user's event stream.
///
/// Automatically prunes the user's broadcast channel entry from the hub on drop
/// once the last active subscriber disconnects, preventing memory leaks from
/// read-only or idle clients.
#[derive(Debug)]
pub struct SyncSubscription {
    user_id: i64,
    rx: Option<broadcast::Receiver<SyncHubEvent>>,
    shutdown_rx: watch::Receiver<bool>,
    hub: Weak<HubInner>,
}

impl SyncSubscription {
    /// Awaits the next hub event, returning [`RecvOutcome::Closed`] immediately
    /// when the hub's graceful shutdown signal fires or the channel closes.
    pub async fn recv(&mut self) -> RecvOutcome {
        if *self.shutdown_rx.borrow() {
            return RecvOutcome::Closed;
        }
        let Some(rx) = self.rx.as_mut() else {
            return RecvOutcome::Closed;
        };
        tokio::select! {
            biased;
            _ = self.shutdown_rx.changed() => RecvOutcome::Closed,
            msg = rx.recv() => match msg {
                Ok(event) => RecvOutcome::Event(event),
                Err(broadcast::error::RecvError::Lagged(skipped)) => RecvOutcome::Lagged(skipped),
                Err(broadcast::error::RecvError::Closed) => RecvOutcome::Closed,
            },
        }
    }

    /// Non-blocking receive for synchronous tests.
    pub fn try_recv(&mut self) -> Result<SyncHubEvent, broadcast::error::TryRecvError> {
        match self.rx.as_mut() {
            Some(rx) => rx.try_recv(),
            None => Err(broadcast::error::TryRecvError::Closed),
        }
    }
}

impl Drop for SyncSubscription {
    fn drop(&mut self) {
        // Drop the receiver before taking the hub write lock so
        // `receiver_count()` reflects only other live subscribers.
        drop(self.rx.take());
        if let Some(hub) = self.hub.upgrade() {
            let mut guard = hub
                .channels
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard
                .get(&self.user_id)
                .is_some_and(|sender| sender.receiver_count() == 0)
            {
                guard.remove(&self.user_id);
            }
        }
    }
}

/// Per-user in-process broadcast hub backing `GET /v1/sync/stream`.
#[derive(Debug)]
pub struct SyncEventHub {
    instance_id: Uuid,
    inner: Arc<HubInner>,
}

impl Default for SyncEventHub {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncEventHub {
    pub fn new() -> Self {
        let (shutdown_tx, _shutdown_rx) = watch::channel(false);
        Self {
            instance_id: Uuid::now_v7(),
            inner: Arc::new(HubInner {
                channels: RwLock::new(HashMap::new()),
                shutdown_tx,
            }),
        }
    }

    /// Unique UUIDv7 identifying this server process for `LISTEN/NOTIFY`
    /// echo suppression.
    pub fn instance_id(&self) -> Uuid {
        self.instance_id
    }

    /// Subscribes to delta and revocation events for `user_id`.
    pub fn subscribe(&self, user_id: i64) -> SyncSubscription {
        let rx = {
            let mut guard = self
                .inner
                .channels
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let sender = guard
                .entry(user_id)
                .or_insert_with(|| broadcast::channel(USER_CHANNEL_CAPACITY).0);
            sender.subscribe()
        };
        SyncSubscription {
            user_id,
            rx: Some(rx),
            shutdown_rx: self.inner.shutdown_tx.subscribe(),
            hub: Arc::downgrade(&self.inner),
        }
    }

    /// Publishes any [`SyncHubEvent`] to active subscribers for its tenant.
    pub fn publish(&self, event: SyncHubEvent) {
        let user_id = event.user_id();
        let maybe_sender = {
            let guard = self
                .inner
                .channels
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.get(&user_id).cloned()
        };

        if let Some(sender) = maybe_sender
            && sender.send(event).is_err()
        {
            let mut guard = self
                .inner
                .channels
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard
                .get(&user_id)
                .is_some_and(|existing| existing.receiver_count() == 0)
            {
                guard.remove(&user_id);
            }
        }
    }

    /// Publishes a committed delta wakeup event.
    pub fn publish_delta(&self, delta: SyncDeltaEvent) {
        self.publish(SyncHubEvent::Delta(delta));
    }

    /// Publishes an instant device revocation event so open SSE streams
    /// authenticated as `device_id` terminate immediately.
    pub fn publish_revocation(&self, user_id: i64, device_id: Uuid) {
        self.publish(SyncHubEvent::DeviceRevoked { user_id, device_id });
    }

    /// Ends every open subscription, for when events may have been missed. A
    /// client that reconnects is authenticated again and catches up from its
    /// last sequence, so neither a revocation nor a delta stays lost.
    pub fn disconnect_all(&self) {
        self.inner
            .channels
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Signals all active SSE subscriptions to close cleanly for server shutdown.
    pub fn shutdown(&self) {
        let _ = self.inner.shutdown_tx.send(true);
    }

    /// Returns `true` after [`Self::shutdown`] has been called.
    pub fn is_shutdown(&self) -> bool {
        *self.inner.shutdown_tx.borrow()
    }

    /// Returns the number of active subscribers currently attached for `user_id`.
    pub fn active_subscribers(&self, user_id: i64) -> usize {
        let guard = self
            .inner
            .channels
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(&user_id)
            .map_or(0, broadcast::Sender::receiver_count)
    }

    /// Returns the total number of allocated per-user channels in the hub.
    pub fn channel_count(&self) -> usize {
        let guard = self
            .inner
            .channels
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_scopes_events_per_tenant_and_prunes_channels_immediately_on_drop() {
        let hub = SyncEventHub::new();
        assert_eq!(hub.instance_id().get_version_num(), 7);
        assert_eq!(hub.channel_count(), 0);

        let mut rx_a = hub.subscribe(10);
        let mut rx_b = hub.subscribe(20);
        assert_eq!(hub.active_subscribers(10), 1);
        assert_eq!(hub.active_subscribers(20), 1);
        assert_eq!(hub.channel_count(), 2);

        let dev = Uuid::now_v7();
        hub.publish_delta(SyncDeltaEvent {
            user_id: 10,
            device_id: dev,
            high_watermark_seq: 42,
            op_count: 3,
            conflict_id: None,
        });

        let received = rx_a.try_recv().unwrap();
        assert_eq!(
            received,
            SyncHubEvent::Delta(SyncDeltaEvent {
                user_id: 10,
                device_id: dev,
                high_watermark_seq: 42,
                op_count: 3,
                conflict_id: None,
            })
        );
        assert!(rx_b.try_recv().is_err());

        // Dropping a read-only subscriber prunes its channel without needing publish().
        drop(rx_b);
        assert_eq!(hub.active_subscribers(20), 0);
        assert_eq!(hub.channel_count(), 1);

        drop(rx_a);
        assert_eq!(hub.active_subscribers(10), 0);
        assert_eq!(hub.channel_count(), 0);
    }

    #[tokio::test]
    async fn hub_shutdown_and_revocation_wake_subscribers_immediately() {
        let hub = SyncEventHub::new();
        let dev = Uuid::now_v7();
        let mut sub = hub.subscribe(42);

        hub.publish_revocation(42, dev);
        assert_eq!(
            sub.recv().await,
            RecvOutcome::Event(SyncHubEvent::DeviceRevoked {
                user_id: 42,
                device_id: dev,
            })
        );

        hub.shutdown();
        assert!(hub.is_shutdown());
        assert_eq!(sub.recv().await, RecvOutcome::Closed);
    }

    #[test]
    fn pg_notify_envelope_round_trips_delta_and_revocation_compactly() {
        let delta = PgNotifyEnvelope {
            origin_instance_id: Uuid::now_v7(),
            event: SyncHubEvent::Delta(SyncDeltaEvent {
                user_id: 99,
                device_id: Uuid::now_v7(),
                high_watermark_seq: 512,
                op_count: 2,
                conflict_id: Some(11),
            }),
        };
        let encoded = serde_json::to_string(&delta).unwrap();
        assert!(encoded.len() < 512);
        let decoded: PgNotifyEnvelope = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, delta);

        let revoked = PgNotifyEnvelope {
            origin_instance_id: Uuid::now_v7(),
            event: SyncHubEvent::DeviceRevoked {
                user_id: 99,
                device_id: Uuid::now_v7(),
            },
        };
        let rev_encoded = serde_json::to_string(&revoked).unwrap();
        assert!(rev_encoded.len() < 512);
        let rev_decoded: PgNotifyEnvelope = serde_json::from_str(&rev_encoded).unwrap();
        assert_eq!(rev_decoded, revoked);
    }
}
