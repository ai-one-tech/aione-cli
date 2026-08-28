use anyhow::anyhow;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::db::{Database, ProbeEvent, ProbeEventFilter, ProbeSessionSummary};

fn default_event_type() -> String {
    "log".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct IngestProbeEventRequest {
    pub app_id: String,
    pub session_id: String,
    #[serde(default = "default_event_type", rename = "type")]
    pub event_type: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Clone)]
pub struct ProbeEventManager {
    db: Database,
    sender: broadcast::Sender<ProbeEvent>,
}

impl ProbeEventManager {
    pub fn new(db: Database) -> Self {
        let (sender, _) = broadcast::channel(1024);
        Self { db, sender }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ProbeEvent> {
        self.sender.subscribe()
    }

    pub async fn ingest(&self, req: IngestProbeEventRequest) -> anyhow::Result<ProbeEvent> {
        if req.app_id.trim().is_empty() {
            return Err(anyhow!("app_id is required"));
        }
        if req.session_id.trim().is_empty() {
            return Err(anyhow!("session_id is required"));
        }
        if req.event_type.trim().is_empty() {
            return Err(anyhow!("type must not be empty"));
        }
        if req.event_type == "log" && req.message.as_deref().unwrap_or("").trim().is_empty() {
            return Err(anyhow!("message is required for type `log`"));
        }

        let event = ProbeEvent {
            id: Uuid::new_v4().to_string(),
            app_id: req.app_id,
            session_id: req.session_id,
            event_type: req.event_type,
            source: req.source,
            level: req.level,
            message: req.message,
            location: req.location,
            payload: req.payload,
            created_at: Utc::now(),
        };

        self.db.insert_probe_event(&event)?;
        let _ = self.sender.send(event.clone());
        Ok(event)
    }

    pub async fn ingest_batch(
        &self,
        reqs: Vec<IngestProbeEventRequest>,
    ) -> anyhow::Result<Vec<ProbeEvent>> {
        let mut events = Vec::with_capacity(reqs.len());
        for req in reqs {
            events.push(self.ingest(req).await?);
        }
        Ok(events)
    }

    pub fn query(
        &self,
        filter: &ProbeEventFilter,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<Vec<ProbeEvent>> {
        self.db.list_probe_events(filter, limit, offset)
    }

    pub fn get(&self, id: &str) -> anyhow::Result<Option<ProbeEvent>> {
        self.db.get_probe_event(id)
    }

    pub fn list_apps(&self) -> anyhow::Result<Vec<String>> {
        self.db.list_probe_apps()
    }

    pub fn list_sessions(&self, app_id: Option<&str>) -> anyhow::Result<Vec<ProbeSessionSummary>> {
        self.db.list_probe_sessions(app_id)
    }

    #[allow(dead_code)]
    pub async fn cleanup_once(&self, retention_days: u32) -> anyhow::Result<usize> {
        self.db.delete_probe_events_older_than(retention_days)
    }

    /// Spawn a tokio task that periodically runs `cleanup_once` so probe
    /// events older than `retention_days` are pruned without relying on
    /// the hourly `cleanup` loop in `main::serve`. Each tick records into
    /// `heartbeats` so `/api/diagnostics/background` sees the real cost.
    pub fn spawn_periodic_cleanup(
        &self,
        interval_secs: u64,
        retention_days: u32,
        heartbeats: Arc<crate::api::diagnostics::Heartbeats>,
    ) {
        let db = self.db.clone();
        tokio::spawn(async move {
            let mut ticker =
                tokio::time::interval(std::time::Duration::from_secs(interval_secs.max(1)));
            ticker.tick().await; // skip immediate fire
            loop {
                ticker.tick().await;
                let started = std::time::Instant::now();
                match db.delete_probe_events_older_than(retention_days) {
                    Ok(n) => {
                        if n > 0 {
                            tracing::debug!(deleted = n, "probe events cleanup");
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "probe events cleanup failed");
                        heartbeats.record_error("probe", err.to_string());
                    }
                }
                heartbeats.record_tick("probe", started);
            }
        });
    }
}

pub fn parse_rfc3339(value: &str) -> anyhow::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|err| anyhow!("invalid timestamp `{value}`: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn test_manager() -> (tempfile::TempDir, ProbeEventManager) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        (dir, ProbeEventManager::new(db))
    }

    fn base_request() -> IngestProbeEventRequest {
        IngestProbeEventRequest {
            app_id: "demo".to_string(),
            session_id: "s1".to_string(),
            event_type: default_event_type(),
            source: Some("manual".to_string()),
            level: Some("info".to_string()),
            message: Some("hello".to_string()),
            location: None,
            payload: Value::Null,
        }
    }

    #[tokio::test]
    async fn ingest_persists_and_broadcasts() {
        let (_dir, manager) = test_manager();
        let mut rx = manager.subscribe();
        let event = manager.ingest(base_request()).await.unwrap();
        assert_eq!(event.app_id, "demo");
        assert_eq!(event.event_type, "log");

        let broadcasted = rx.recv().await.unwrap();
        assert_eq!(broadcasted.id, event.id);

        let stored = manager.get(&event.id).unwrap().unwrap();
        assert_eq!(stored.message.as_deref(), Some("hello"));
    }

    #[tokio::test]
    async fn ingest_rejects_missing_app_id() {
        let (_dir, manager) = test_manager();
        let mut req = base_request();
        req.app_id = "".to_string();
        assert!(manager.ingest(req).await.is_err());
    }

    #[tokio::test]
    async fn ingest_rejects_empty_log_message() {
        let (_dir, manager) = test_manager();
        let mut req = base_request();
        req.message = None;
        assert!(manager.ingest(req).await.is_err());
    }

    #[tokio::test]
    async fn ingest_batch_inserts_all() {
        let (_dir, manager) = test_manager();
        let events = manager
            .ingest_batch(vec![base_request(), base_request()])
            .await
            .unwrap();
        assert_eq!(events.len(), 2);
    }
}
