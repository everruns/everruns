// NATS-backed task notification broadcaster
//
// Decision: When NATS_URL is set, task notifications flow through NATS pub/sub
// instead of PostgreSQL NOTIFY/LISTEN. Workers are transparent to this — they
// still receive notifications via gRPC streaming. Only the server-side broadcaster
// implementation changes.
//
// NATS subjects: task.available.{activity_type}
// Each task enqueue publishes a notification to the activity type's subject.
// The broadcaster subscribes to task.available.> and forwards matching
// notifications to the broadcast channel (same as PG NOTIFY path).

use anyhow::{Context, Result};
use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{RwLock, broadcast, mpsc};
use tracing::{debug, info, warn};

use crate::live_updates::task_notifications::{TaskNotificationPayload, WorkerSubscription};

/// NATS subject prefix for task availability notifications
const NATS_TASK_SUBJECT_PREFIX: &str = "task.available";

/// The wake-up a message carries: its body (an activity type, optionally
/// naming one worker), or the subject's activity type for an empty body.
fn payload_from_message(subject: &str, payload: &[u8], prefix: &str) -> TaskNotificationPayload {
    match std::str::from_utf8(payload)
        .ok()
        .filter(|raw| !raw.is_empty())
    {
        Some(raw) => TaskNotificationPayload::parse(raw),
        None => TaskNotificationPayload::parse(subject.strip_prefix(prefix).unwrap_or(subject)),
    }
}

/// NATS-backed task notification broadcaster.
/// Same public API as `TaskNotificationBroadcaster` — drop-in replacement.
pub struct NatsTaskNotificationBroadcaster {
    sender: broadcast::Sender<TaskNotificationPayload>,
    subscribers: Arc<RwLock<HashMap<String, Vec<String>>>>,
    shutdown_tx: mpsc::Sender<()>,
    /// NATS client for publishing task notifications (used by enqueue path)
    nats_client: async_nats::Client,
}

impl NatsTaskNotificationBroadcaster {
    /// Connect to NATS and start listening for task notifications.
    /// Verifies the initial subscription succeeds before returning.
    pub async fn new(nats_url: &str) -> Result<Self> {
        let client = crate::live_updates::nats::connect(nats_url)
            .await
            .context("Failed to connect to NATS for task notifications")?;

        // Verify we can subscribe before returning Ok (fail fast on permissions/config errors)
        let subject = format!("{NATS_TASK_SUBJECT_PREFIX}.>");
        let test_sub = client
            .subscribe(subject)
            .await
            .context("Failed initial NATS subscription for task notifications")?;
        drop(test_sub);

        let (sender, _) = broadcast::channel(1024);
        let subscribers = Arc::new(RwLock::new(HashMap::new()));
        let (shutdown_tx, shutdown_rx) = mpsc::channel(1);

        // Start NATS subscription loop (with reconnection)
        let sender_clone = sender.clone();
        let client_clone = client.clone();
        tokio::spawn(async move {
            Self::listen_loop(client_clone, sender_clone, shutdown_rx).await;
        });

        info!("NATS task notification broadcaster ready");

        Ok(Self {
            sender,
            subscribers,
            shutdown_tx,
            nats_client: client,
        })
    }

    /// Subscribe a worker to task notifications (same API as PG broadcaster)
    pub async fn subscribe(
        &self,
        worker_id: String,
        activity_types: Vec<String>,
    ) -> WorkerSubscription {
        {
            let mut subs = self.subscribers.write().await;
            subs.insert(worker_id.clone(), activity_types.clone());
        }

        debug!(
            worker_id = %worker_id,
            activity_types = ?activity_types,
            "Worker subscribed to NATS task notifications"
        );

        WorkerSubscription {
            worker_id,
            activity_types,
            receiver: self.sender.subscribe(),
        }
    }

    /// Unsubscribe a worker
    pub async fn unsubscribe(&self, worker_id: &str) {
        let mut subs = self.subscribers.write().await;
        subs.remove(worker_id);
        debug!(worker_id = %worker_id, "Worker unsubscribed from NATS task notifications");
    }

    /// Get subscriber count
    pub async fn subscriber_count(&self) -> usize {
        self.subscribers.read().await.len()
    }

    /// Publish a task notification to NATS (called when a task is enqueued)
    pub async fn notify_task_available(&self, activity_type: &str) {
        self.notify_task_available_to(activity_type, None).await;
    }

    /// Publish a wake-up for `activity_type`, for one worker's subscriptions
    /// only when `target_worker` names one. The subject stays the activity
    /// type's; the body carries the target.
    pub async fn notify_task_available_to(&self, activity_type: &str, target_worker: Option<&str>) {
        // Sanitize activity_type: NATS subjects cannot contain spaces, *, >, or .
        let sanitized: String = activity_type
            .chars()
            .map(|c| {
                if matches!(c, ' ' | '*' | '>' | '.') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let subject = format!("{NATS_TASK_SUBJECT_PREFIX}.{sanitized}");
        if let Err(e) = self
            .nats_client
            .publish(
                subject,
                TaskNotificationPayload::encode(activity_type, target_worker)
                    .into_bytes()
                    .into(),
            )
            .await
        {
            warn!(
                error = %e.with_causes(),
                activity_type,
                "Failed to publish task notification to NATS"
            );
        }
    }

    /// Signal shutdown
    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(()).await;
        let _ = self.nats_client.drain().await;
    }

    /// Background loop: subscribe to task.available.> and broadcast to workers
    /// Background loop with reconnection (mirrors PG NOTIFY listen_loop pattern).
    async fn listen_loop(
        client: async_nats::Client,
        sender: broadcast::Sender<TaskNotificationPayload>,
        mut shutdown_rx: mpsc::Receiver<()>,
    ) {
        use futures::StreamExt;

        info!("Starting NATS subscription for task notifications");

        let subject = format!("{NATS_TASK_SUBJECT_PREFIX}.>");
        let prefix = format!("{NATS_TASK_SUBJECT_PREFIX}.");

        // Outer retry loop — re-subscribe on connection loss (same pattern as PG NOTIFY)
        loop {
            let mut subscription = match client.subscribe(subject.clone()).await {
                Ok(sub) => sub,
                Err(e) => {
                    warn!(error = %e.with_causes(), "Failed to subscribe to NATS task notifications, retrying in 5s");
                    tokio::select! {
                        _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => continue,
                        _ = shutdown_rx.recv() => {
                            info!("NATS task notification listener shutting down");
                            return;
                        }
                    }
                }
            };

            info!(subject = %subject, "Listening for NATS task notifications");

            // Inner message loop
            loop {
                tokio::select! {
                    msg = subscription.next() => {
                        match msg {
                            Some(msg) => {
                                let payload =
                                    payload_from_message(&msg.subject, &msg.payload, &prefix);

                                debug!(
                                    activity_type = %payload.activity_type,
                                    target_worker = ?payload.target_worker,
                                    "NATS task notification received"
                                );
                                let _ = sender.send(payload);
                            }
                            None => {
                                warn!("NATS task subscription closed, re-subscribing in 1s...");
                                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                                break; // Break inner loop → outer loop re-subscribes
                            }
                        }
                    }
                    _ = shutdown_rx.recv() => {
                        info!("NATS task notification listener shutting down");
                        return;
                    }
                }
            }
        }
    }
}

impl Drop for NatsTaskNotificationBroadcaster {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.try_send(());
    }
}

#[cfg(test)]
mod tests {
    use super::payload_from_message;

    #[test]
    fn uses_payload_activity_type_when_available() {
        let payload = payload_from_message(
            "task.available.email_send_batch",
            b"email.send batch",
            "task.available.",
        );

        assert_eq!(payload.activity_type, "email.send batch");
        assert_eq!(payload.target_worker, None);
    }

    #[test]
    fn falls_back_to_subject_suffix_when_payload_invalid() {
        let payload = payload_from_message("task.available.foo", &[0xFF], "task.available.");

        assert_eq!(payload.activity_type, "foo");
    }

    #[test]
    fn a_body_naming_a_worker_targets_it() {
        let payload = payload_from_message(
            "task.available.session_actor",
            b"session_actor@worker-1",
            "task.available.",
        );

        assert_eq!(payload.activity_type, "session_actor");
        assert_eq!(payload.target_worker.as_deref(), Some("worker-1"));
    }
}
