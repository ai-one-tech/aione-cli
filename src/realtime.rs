use std::time::Duration;

use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    extract::State,
    response::IntoResponse,
};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;

use crate::action::LogInclusion;
use crate::api::AppState;
use crate::db::ProbeEventFilter;

/// Topic names emitted over `/api/realtime`. Keep these in sync with
/// `web/src/lib/useRealtime.ts`.
pub mod topic {
    pub const TERM_GRID_ACTIONS: &str = "term_grid_actions";
    pub const ACTION_RUNS: &str = "action_runs";
    pub const RUNS: &str = "runs";
    /// Git 仓库池。snapshot 为 `Vec<RepoSnapshot>`，delta 为 `GitEvent`（upsert / removed）。
    pub const GIT_REPOS: &str = "git_repos";
    pub const PM2_PROCESSES: &str = "pm2_processes";
    pub const PROBE_EVENTS: &str = "probe_events";
    /// 端口 + 动态域名。snapshot 为 `Vec<PortsEvent>`（全量），delta 为单个
    /// `PortsEvent`（按 target 增量更新）。
    pub const PORTS: &str = "ports";
}

/// Heartbeat cadence — prevents idle proxies / load balancers from killing
/// the WebSocket while the UI is just sitting open.
const HEARTBEAT: Duration = Duration::from_secs(15);

/// WebSocket upgrade handler. Auth runs through the standard middleware in
/// `api::router` (the cookie / token is read by the extractor before this is
/// reached) so we don't need to re-check here.
pub async fn realtime_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| realtime_connection(socket, state))
}

/// Gather each topic's authoritative snapshot value. Used both for the
/// initial connection handshake and to resync a single topic in place when
/// its broadcast receiver falls behind (see `RecvError::Lagged` handling in
/// the delta loop below).
async fn term_grid_snapshot_value(state: &AppState) -> Value {
    json!(state.inner.term_grid.snapshot_actions().await)
}

async fn action_runs_snapshot_value(state: &AppState, inclusion: LogInclusion) -> Value {
    json!(state.inner.action_runs.list(inclusion, None).await)
}

async fn runs_snapshot_value(state: &AppState) -> Value {
    let configured = state.inner.config.read().await.settings.terminal_log_lines;
    let log_lines = crate::api::effective_log_lines(configured, None);
    let db = state.inner.db.clone();
    tokio::task::spawn_blocking(move || db.list_runs(None, 200, log_lines))
        .await
        .ok()
        .and_then(Result::ok)
        .map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
        .unwrap_or(Value::Null)
}

async fn pm2_snapshot_value(state: &AppState) -> Value {
    match state.inner.pm2.list_processes().await {
        Ok(v) => serde_json::to_value(v).unwrap_or(Value::Null),
        Err(err) => {
            tracing::warn!(error = %err, "realtime pm2 snapshot failed");
            Value::Array(Vec::new())
        }
    }
}

async fn probe_snapshot_value(state: &AppState) -> Value {
    match state
        .inner
        .probe
        .query(&ProbeEventFilter::default(), 100, 0)
    {
        Ok(v) => serde_json::to_value(v).unwrap_or(Value::Null),
        Err(err) => {
            tracing::warn!(error = %err, "realtime probe snapshot failed");
            Value::Array(Vec::new())
        }
    }
}

async fn git_snapshot_value(state: &AppState) -> Value {
    json!(state.inner.git.snapshots().await)
}

async fn ports_snapshot_value(state: &AppState) -> Value {
    json!(state.inner.ports.snapshot().await)
}

async fn realtime_connection(socket: WebSocket, state: AppState) {
    let (mut tx, mut rx) = socket.split();

    // Subscribe BEFORE sending snapshots, mirroring the contract the SSE
    // handlers followed — events firing between snapshot emit and subscribe
    // would otherwise be lost.
    let mut term_grid_rx = state.inner.term_grid.subscribe();
    let mut action_runs_rx = state.inner.action_runs.subscribe_all();
    let mut runs_rx = state.inner.runs.subscribe();
    let mut pm2_rx = state.inner.pm2.subscribe();
    let mut probe_rx = state.inner.probe.subscribe();
    let mut ports_rx = state.inner.ports.subscribe();
    let mut git_rx = state.inner.git.subscribe();

    // ---- Snapshot frames (gathered up front, in order) ----
    let configured_log_lines = state
        .inner
        .config
        .read()
        .await
        .settings
        .terminal_log_list_lines;
    let list_inclusion = LogInclusion::Tail(configured_log_lines.max(1));

    let term_grid_snapshot = term_grid_snapshot_value(&state).await;
    let action_runs_snapshot = action_runs_snapshot_value(&state, list_inclusion).await;
    let runs_snapshot = runs_snapshot_value(&state).await;
    let pm2_snapshot = pm2_snapshot_value(&state).await;
    let probe_snapshot = probe_snapshot_value(&state).await;
    let ports_snapshot = ports_snapshot_value(&state).await;
    let git_snapshot = git_snapshot_value(&state).await;

    for (topic, value) in [
        (topic::TERM_GRID_ACTIONS, term_grid_snapshot),
        (topic::ACTION_RUNS, action_runs_snapshot),
        (topic::RUNS, runs_snapshot),
        (topic::PM2_PROCESSES, pm2_snapshot),
        (topic::PROBE_EVENTS, probe_snapshot),
        (topic::PORTS, ports_snapshot),
        (topic::GIT_REPOS, git_snapshot),
    ] {
        if send_frame(&mut tx, "snapshot", topic, &value)
            .await
            .is_err()
        {
            return;
        }
    }

    // ---- Delta loop ----
    let mut ticker = tokio::time::interval(HEARTBEAT);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await; // consume the immediate tick

    loop {
        tokio::select! {
            // Inbound frames: respond to client ping probes with pong so the
            // UI can measure RTT. Other frames are reserved for future
            // client-driven subscribe/unsubscribe.
            incoming = rx.next() => {
                match incoming {
                    None | Some(Ok(Message::Close(_))) => break,
                    Some(Err(_)) => break,
                    Some(Ok(Message::Text(text))) => {
                        if let Some(seq) = parse_ping_seq(&text) {
                            let reply = json!({
                                "type": "pong",
                                "seq": seq,
                                "server_time": chrono::Utc::now().to_rfc3339(),
                            });
                            if tx.send(Message::Text(reply.to_string())).await.is_err() {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            evt = term_grid_rx.recv() => {
                match forward_delta(&mut tx, topic::TERM_GRID_ACTIONS, evt).await {
                    Ok(true) => {}
                    Ok(false) => {
                        let snap = term_grid_snapshot_value(&state).await;
                        if send_frame(&mut tx, "snapshot", topic::TERM_GRID_ACTIONS, &snap).await.is_err() { break; }
                    }
                    Err(_) => break,
                }
            }
            evt = action_runs_rx.recv() => {
                match forward_delta(&mut tx, topic::ACTION_RUNS, evt).await {
                    Ok(true) => {}
                    Ok(false) => {
                        let snap = action_runs_snapshot_value(&state, list_inclusion).await;
                        if send_frame(&mut tx, "snapshot", topic::ACTION_RUNS, &snap).await.is_err() { break; }
                    }
                    Err(_) => break,
                }
            }
            evt = runs_rx.recv() => {
                match forward_delta(&mut tx, topic::RUNS, evt).await {
                    Ok(true) => {}
                    Ok(false) => {
                        let snap = runs_snapshot_value(&state).await;
                        if send_frame(&mut tx, "snapshot", topic::RUNS, &snap).await.is_err() { break; }
                    }
                    Err(_) => break,
                }
            }
            evt = pm2_rx.recv() => {
                match forward_delta(&mut tx, topic::PM2_PROCESSES, evt).await {
                    Ok(true) => {}
                    Ok(false) => {
                        let snap = pm2_snapshot_value(&state).await;
                        if send_frame(&mut tx, "snapshot", topic::PM2_PROCESSES, &snap).await.is_err() { break; }
                    }
                    Err(_) => break,
                }
            }
            evt = probe_rx.recv() => {
                match forward_delta(&mut tx, topic::PROBE_EVENTS, evt).await {
                    Ok(true) => {}
                    Ok(false) => {
                        let snap = probe_snapshot_value(&state).await;
                        if send_frame(&mut tx, "snapshot", topic::PROBE_EVENTS, &snap).await.is_err() { break; }
                    }
                    Err(_) => break,
                }
            }
            evt = ports_rx.recv() => {
                match forward_delta(&mut tx, topic::PORTS, evt).await {
                    Ok(true) => {}
                    Ok(false) => {
                        let snap = ports_snapshot_value(&state).await;
                        if send_frame(&mut tx, "snapshot", topic::PORTS, &snap).await.is_err() { break; }
                    }
                    Err(_) => break,
                }
            }
            evt = git_rx.recv() => {
                match forward_delta(&mut tx, topic::GIT_REPOS, evt).await {
                    Ok(true) => {}
                    Ok(false) => {
                        let snap = git_snapshot_value(&state).await;
                        if send_frame(&mut tx, "snapshot", topic::GIT_REPOS, &snap).await.is_err() { break; }
                    }
                    Err(_) => break,
                }
            }
            _ = ticker.tick() => {
                if tx
                    .send(Message::Text(json!({"type":"ping"}).to_string()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }
}

async fn send_frame(
    tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    kind: &str,
    topic: &str,
    data: &Value,
) -> Result<(), axum::Error> {
    let frame = json!({ "type": kind, "topic": topic, "data": data });
    tx.send(Message::Text(frame.to_string()))
        .await
        .map_err(axum::Error::new)
}

/// Forwards one delta event. Returns `Ok(true)` when a delta frame was sent,
/// `Ok(false)` when the receiver lagged and the caller should resync the
/// topic with a fresh snapshot frame, and `Err` when the connection should
/// be torn down.
async fn forward_delta<T: Serialize>(
    tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    topic: &str,
    evt: Result<T, RecvError>,
) -> Result<bool, axum::Error> {
    match evt {
        Ok(value) => {
            let data = serde_json::to_value(value).unwrap_or(Value::Null);
            send_frame(tx, "delta", topic, &data).await?;
            Ok(true)
        }
        Err(RecvError::Lagged(skipped)) => {
            tracing::warn!(
                topic,
                skipped,
                "realtime broadcast lagged; resyncing with fresh snapshot"
            );
            Ok(false)
        }
        Err(RecvError::Closed) => Err(axum::Error::new(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "broadcast closed",
        ))),
    }
}

/// Cheap extractor for `{ "type": "ping", "seq": <number> }` payloads.
/// Returns the sequence number if the frame is a client ping probe, else `None`.
/// We don't use full serde here — the only producer is our own web client, so
/// a minimal scan avoids touching the rest of the frame shape.
fn parse_ping_seq(text: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("type")?.as_str()? != "ping" {
        return None;
    }
    v.get("seq")?.as_u64()
}
