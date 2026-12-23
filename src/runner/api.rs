//! `/api/runner/*`：Runner 管理页面的 HTTP 接口。
//!
//! 状态与控制命令经 sqlite 与 master 进程里的 Runner 客户端桥接，见
//! [`super::control`]。`runner_secret` 永远不会通过接口返回明文。

use std::sync::atomic::{AtomicBool, Ordering};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post, put},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use super::control::{
    RunnerSnapshot, CMD_PAUSE, CMD_RESTART, CMD_RESUME, SNAPSHOT_STALE_SECS, STATE_PAUSED,
};
use super::{sysinfo_collector, HEARTBEAT_INTERVAL};
use crate::api::AppState;
use crate::config;

type ApiResult = Result<Json<Value>, (StatusCode, Json<Value>)>;

fn err(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message.into() })))
}

fn internal(error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    err(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/runner", get(get_runner))
        .route("/api/runner/config", put(update_config))
        .route("/api/runner/start", post(start))
        .route("/api/runner/restart", post(restart))
        .route("/api/runner/pause", post(pause))
        .route("/api/runner/resume", post(resume))
        .route("/api/runner/events", get(list_events))
        .route("/api/runner/tasks", get(list_tasks))
        .route("/api/runner/tasks/:id", get(get_task))
}

/// `runner_secret` 只展示末 4 位。
fn mask_secret(secret: &str) -> String {
    let tail: String = secret
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("****{tail}")
}

async fn get_runner(State(state): State<AppState>) -> ApiResult {
    let config_path = state.inner.paths.config.clone();
    let db = state.inner.db.clone();

    let (identity, snapshot, updated_at) = tokio::task::spawn_blocking(move || {
        let identity = config::load_config(Some(config_path)).map(|(_, c)| c.runner);
        let snapshot: Option<(String, String)> = db.conn().ok().and_then(|conn| {
            conn.query_row(
                "select data, updated_at from runner_state where id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()
        });
        let parsed = snapshot
            .as_ref()
            .and_then(|(data, _)| serde_json::from_str::<RunnerSnapshot>(data).ok());
        (identity, parsed, snapshot.map(|(_, t)| t))
    })
    .await
    .map_err(internal)?;
    let identity = identity.map_err(internal)?;

    let alive = updated_at
        .as_deref()
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| (Utc::now() - t.with_timezone(&Utc)).num_seconds() <= SNAPSHOT_STALE_SECS)
        .unwrap_or(false);

    let system = tokio::task::spawn_blocking(sysinfo_collector::collect_local_system_info)
        .await
        .map_err(internal)?;

    let identity_json = identity.as_ref().map(|runner| {
        json!({
            "machine_id": runner.machine_id,
            "worker_id": runner.runner_id,
            "workspace_id": runner.workspace_id,
            "server_url": runner.server_url,
            "token_set": runner.runner_secret.as_deref().is_some_and(|s| !s.is_empty()),
            "token_masked": runner.runner_secret.as_deref().filter(|s| !s.is_empty()).map(mask_secret),
        })
    });

    // 进程不存活时（Runner 未启动 / 进程已退出），快照只作为"最后一次状态"参考。
    let paused = snapshot.as_ref().is_some_and(|s| s.state == STATE_PAUSED);
    Ok(Json(json!({
        "configured": identity.is_some(),
        "alive": alive,
        "paused": paused,
        "identity": identity_json,
        "status": snapshot,
        "heartbeat_interval_secs": HEARTBEAT_INTERVAL.as_secs(),
        "runner_version": env!("CARGO_PKG_VERSION"),
        "report": {
            "computer_name": system.computer_name,
            "os_name": system.os_name,
            "os_version": system.os_version,
            "mac_addresses": system.mac_addresses,
            "internal_ips": system.internal_ips,
            "cpu": system.cpu,
            "memory": system.memory,
        },
    })))
}

#[derive(Debug, Deserialize)]
struct UpdateConfigRequest {
    /// 服务端分配的 worker_id（即 runner_id）。
    worker_id: Option<String>,
    /// 签名用的 runner_secret（token）。留空表示不修改。
    token: Option<String>,
    server_url: Option<String>,
}

async fn update_config(
    State(state): State<AppState>,
    Json(req): Json<UpdateConfigRequest>,
) -> ApiResult {
    let paths = state.inner.paths.clone();
    let db = state.inner.db.clone();

    tokio::task::spawn_blocking(move || -> Result<(), (StatusCode, Json<Value>)> {
        let (_, mut cfg) = config::load_config(Some(paths.config.clone())).map_err(internal)?;
        let runner = cfg.runner.as_mut().ok_or_else(|| {
            err(
                StatusCode::CONFLICT,
                "本机尚未启用 Runner（需要先使用 --runner-* 参数启动一次以生成身份）",
            )
        })?;

        if let Some(worker_id) = req.worker_id.as_deref().map(str::trim) {
            if worker_id.is_empty() {
                return Err(err(StatusCode::BAD_REQUEST, "worker_id 不能为空"));
            }
            runner.runner_id = Some(worker_id.to_string());
        }
        if let Some(token) = req
            .token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            runner.runner_secret = Some(token.to_string());
        }
        if let Some(server_url) = req.server_url.as_deref().map(str::trim) {
            if !(server_url.starts_with("http://") || server_url.starts_with("https://")) {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "服务器地址必须以 http:// 或 https:// 开头",
                ));
            }
            runner.server_url = server_url.trim_end_matches('/').to_string();
        }

        config::save_config(&paths.config, &cfg).map_err(internal)?;
        config::secure_config_file_permissions(&paths.config).map_err(internal)?;
        enqueue(&db, CMD_RESTART).map_err(internal)?;
        Ok(())
    })
    .await
    .map_err(internal)??;

    Ok(Json(json!({ "ok": true })))
}

fn enqueue(db: &crate::db::Database, command: &str) -> anyhow::Result<()> {
    let conn = db.conn()?;
    conn.execute(
        "insert into runner_commands (command, created_at) values (?1, ?2)",
        rusqlite::params![command, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

async fn send_command(state: AppState, command: &'static str) -> ApiResult {
    let db = state.inner.db.clone();
    tokio::task::spawn_blocking(move || enqueue(&db, command))
        .await
        .map_err(internal)?
        .map_err(internal)?;
    Ok(Json(json!({ "ok": true })))
}

/// 本进程内是否已经拉起过 Runner 客户端任务（防止重复点击重复启动）。
static RUNNER_SPAWNED: AtomicBool = AtomicBool::new(false);

/// 启动 Runner：仅单 worker 模式支持（此时 HTTP 服务与 master 同进程）。
/// 复用 `config.yaml` 中已保存的身份，不需要再传安装令牌。
async fn start(State(state): State<AppState>) -> ApiResult {
    if std::env::var_os("AIONE_WORKER_CHILD").is_some() {
        return Err(err(
            StatusCode::CONFLICT,
            "多 worker 模式下不支持在页面启动 Runner，请使用 --workers 1 或带 --runner-* 参数重启服务",
        ));
    }

    let paths = state.inner.paths.clone();
    let db = state.inner.db.clone();
    let (identity, alive) = tokio::task::spawn_blocking(move || {
        let identity = config::load_config(Some(paths.config.clone())).map(|(_, c)| c.runner);
        let alive = db
            .conn()
            .ok()
            .and_then(|conn| {
                conn.query_row(
                    "select updated_at from runner_state where id = 1",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .ok()
            })
            .and_then(|t| DateTime::parse_from_rfc3339(&t).ok())
            .is_some_and(|t| {
                (Utc::now() - t.with_timezone(&Utc)).num_seconds() <= SNAPSHOT_STALE_SECS
            });
        (identity, alive)
    })
    .await
    .map_err(internal)?;
    let identity = identity.map_err(internal)?.ok_or_else(|| {
        err(
            StatusCode::CONFLICT,
            "本机尚未生成 Runner 身份，需要先使用 --runner-* 参数启动一次",
        )
    })?;

    if alive {
        return Err(err(StatusCode::CONFLICT, "Runner 已在运行"));
    }
    if RUNNER_SPAWNED.swap(true, Ordering::SeqCst) {
        return Err(err(StatusCode::CONFLICT, "Runner 正在启动中"));
    }

    let paths = state.inner.paths.clone();
    tokio::spawn(async move {
        if let Err(error) = super::client::run(
            paths,
            identity.workspace_id,
            identity.server_url,
            None,
            false,
        )
        .await
        {
            tracing::error!(error = %error, "runner client exited with error");
        }
        RUNNER_SPAWNED.store(false, Ordering::SeqCst);
    });
    Ok(Json(json!({ "ok": true })))
}

async fn restart(State(state): State<AppState>) -> ApiResult {
    send_command(state, CMD_RESTART).await
}

async fn pause(State(state): State<AppState>) -> ApiResult {
    send_command(state, CMD_PAUSE).await
}

async fn resume(State(state): State<AppState>) -> ApiResult {
    send_command(state, CMD_RESUME).await
}

#[derive(Debug, Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

async fn list_events(State(state): State<AppState>, Query(q): Query<LimitQuery>) -> ApiResult {
    let limit = q.limit.unwrap_or(200).clamp(1, 500);
    let db = state.inner.db.clone();
    let items = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Value>> {
        let conn = db.conn()?;
        let mut stmt = conn.prepare(
            "select id, ts, level, message from runner_events order by id desc limit ?1",
        )?;
        let rows = stmt.query_map([limit], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "ts": row.get::<_, String>(1)?,
                "level": row.get::<_, String>(2)?,
                "message": row.get::<_, String>(3)?,
            }))
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    Ok(Json(json!(items)))
}

async fn list_tasks(State(state): State<AppState>, Query(q): Query<LimitQuery>) -> ApiResult {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let db = state.inner.db.clone();
    let items = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Value>> {
        let conn = db.conn()?;
        let mut stmt = conn.prepare(
            "select id, correlation_id, purpose, provider, model_id, status, exit_code,
                    duration_ms, started_at, finished_at, error_message,
                    report_status, reported_at, report_error
             from cli_invocations order by created_at desc limit ?1",
        )?;
        let rows = stmt.query_map([limit], |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "correlation_id": row.get::<_, String>(1)?,
                "purpose": row.get::<_, String>(2)?,
                "provider": row.get::<_, String>(3)?,
                "model_id": row.get::<_, Option<String>>(4)?,
                "status": row.get::<_, String>(5)?,
                "exit_code": row.get::<_, Option<i64>>(6)?,
                "duration_ms": row.get::<_, i64>(7)?,
                "started_at": row.get::<_, String>(8)?,
                "finished_at": row.get::<_, String>(9)?,
                "error_message": row.get::<_, Option<String>>(10)?,
                "report_status": row.get::<_, Option<String>>(11)?,
                "reported_at": row.get::<_, Option<String>>(12)?,
                "report_error": row.get::<_, Option<String>>(13)?,
            }))
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    Ok(Json(json!(items)))
}

async fn get_task(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let db = state.inner.db.clone();
    let item = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<Value>> {
        let conn = db.conn()?;
        let row = conn.query_row(
            "select id, correlation_id, purpose, provider, binary, args, model_id, status,
                    exit_code, duration_ms, stdout_tail, stderr_tail, error_message,
                    started_at, finished_at, report_status, reported_at, report_error
             from cli_invocations where id = ?1",
            [&id],
            |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "correlation_id": row.get::<_, String>(1)?,
                    "purpose": row.get::<_, String>(2)?,
                    "provider": row.get::<_, String>(3)?,
                    "binary": row.get::<_, String>(4)?,
                    "args": row.get::<_, String>(5)?,
                    "model_id": row.get::<_, Option<String>>(6)?,
                    "status": row.get::<_, String>(7)?,
                    "exit_code": row.get::<_, Option<i64>>(8)?,
                    "duration_ms": row.get::<_, i64>(9)?,
                    "stdout_tail": row.get::<_, String>(10)?,
                    "stderr_tail": row.get::<_, String>(11)?,
                    "error_message": row.get::<_, Option<String>>(12)?,
                    "started_at": row.get::<_, String>(13)?,
                    "finished_at": row.get::<_, String>(14)?,
                    "report_status": row.get::<_, Option<String>>(15)?,
                    "reported_at": row.get::<_, Option<String>>(16)?,
                    "report_error": row.get::<_, Option<String>>(17)?,
                }))
            },
        );
        match row {
            Ok(value) => Ok(Some(value)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(error) => Err(error.into()),
        }
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    item.map(Json)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "任务记录不存在"))
}
