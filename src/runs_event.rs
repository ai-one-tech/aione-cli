use serde::Serialize;
use tokio::sync::broadcast;

use crate::db::RunRecord;

/// Snapshot/delta events emitted on the runs-history broadcast bus. Phase 4
/// only emits `Added` today — `Snapshot` / `Removed` are reserved for future
/// phases (e.g. when bulk delete is added to the history dialog).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunsEvent {
    Added(RunRecord),
}

/// Holds the runs-history broadcast bus. Wraps the bare `broadcast::Sender`
/// so we can hand out subscribers without exposing internals.
#[derive(Clone)]
pub struct RunsManager {
    sender: broadcast::Sender<RunsEvent>,
}

impl RunsManager {
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(1024);
        Self { sender }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RunsEvent> {
        self.sender.subscribe()
    }

    /// Hand the underlying `Sender` to other components (e.g. `ActionRunManager`)
    /// so they can publish events without holding a back-reference to the
    /// `RunsManager`. Cheap clone — `broadcast::Sender` is internally `Arc`-backed.
    pub fn sender_clone(&self) -> broadcast::Sender<RunsEvent> {
        self.sender.clone()
    }

    /// Emit a `RunsEvent` without blocking on Lagged / NoReceivers — per the
    /// three-defence principle in the realtime-push spec, send failures must
    /// not bubble up as mutate errors.
    #[allow(dead_code)] // Wired into the SSE handler if it ever needs to push
                        // a `RunsEvent::Snapshot` itself; today the SSE handler
                        // emits the snapshot as a raw JSON payload.
    pub fn broadcast(&self, event: RunsEvent) {
        let _ = self.sender.send(event);
    }
}

impl Default for RunsManager {
    fn default() -> Self {
        Self::new()
    }
}
