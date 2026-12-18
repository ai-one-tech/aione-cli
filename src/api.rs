use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub mod diagnostics;
mod fs_browse;
mod git;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, COOKIE, SET_COOKIE,
};
use axum::http::{HeaderMap, HeaderValue, Request};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::RwLock;
use tower_http::cors::{AllowOrigin, CorsLayer};
use uuid::Uuid;

use crate::action::{ActionRunManager, ActionRunRequest};
use crate::command::{run_defined_command, RunRequest};
use crate::config::{
    self, ActionType, AppConfig, AppSettings, CommandDefinition, ParserDefinition, Paths,
};
use crate::db::{Database, ProbeEvent, ProbeEventFilter};
use crate::pm2::{Pm2ProcessAction, Pm2StartRequest};
use crate::probe::{IngestProbeEventRequest, ProbeEventManager};
use crate::session::{CreateSessionRequest, SendCommandRequest, SessionManager, SetEnvRequest};
use crate::term_grid::{CellInput, CellPatch, GroupView, TermGridLinkSummary, TgError};
use anyhow::Context;

include!(concat!(env!("OUT_DIR"), "/embedded_web.rs"));

const AUTH_COOKIE: &str = "aione_auth";

#[derive(Clone)]
pub struct AppState {
    pub(crate) inner: Arc<AppStateInner>,
}

pub struct AppStateInner {
    pub paths: Paths,
    pub config: Arc<RwLock<AppConfig>>,
    pub db: Database,
    /// 本地 CLI 直连测试/执行共享调用器；与 runner 后台使用同一套
    /// 超时、并发与历史落库逻辑。
    pub cli_invoker: crate::runner::cli_invoker::CliInvoker,
    pub sessions: SessionManager,
    pub action_runs: ActionRunManager,
    pub probe: ProbeEventManager,
    pub pm2: crate::pm2::Pm2Manager,
    pub term_grid: crate::term_grid::TermGridManager,
    /// TermGrid 的 Git 仓库池（按 repo root 去重）。见 [`crate::git`]。
    pub git: crate::git::GitRepoRegistry,
    pub runs: crate::runs_event::RunsManager,
    /// 端口探测 + localtunnel 动态域名管理。周期扫描运行中目标监听的端口，
    /// 命中 `port_tunnels` 配置的自动拉起 `lt`。见 [`crate::tunnel::PortManager`]。
    pub ports: crate::tunnel::PortManager,
    /// 「内网穿透」工具的手动隧道管理（`source = 'manual'`）；action/pm2 来源
    /// 仍由 `ports` 持有，这里只是统一面板的历史/生命周期入口。见
    /// [`crate::tools::intranet_tunnel::IntranetTunnelManager`]。
    pub intranet_tunnels: crate::tools::intranet_tunnel::IntranetTunnelManager,
    pub auth: AuthSettings,
    /// Centralized per-task heartbeat registry used by
    /// `GET /api/diagnostics/background`. See `diagnostics::Heartbeats`.
    pub heartbeats: Arc<diagnostics::Heartbeats>,
    /// 共享的 reqwest::Client：所有远端拉取（agent_provider 的 npm / GitHub
    /// latest_version、refresh_agents endpoint）都走这一个连接池。单次
    /// 8s 默认 timeout 与 [`crate::agent_provider::scheduler::PER_REQUEST_TIMEOUT`]
    /// 一致；调用方仍可在单请求上覆盖。
    pub http_client: reqwest::Client,
    /// Bounded ring buffer of recent diagnostic samples fed by the
    /// background sampler. Read by `GET /api/diagnostics/history`.
    pub sampler: Arc<std::sync::RwLock<crate::runtime::sampler::RingBuffer>>,
    /// In-memory view of the credentials file. Loaded once at startup so
    /// handlers can list / mutate entries without re-reading from disk on
    /// every request. `None` when the file is absent (POSIX) or on
    /// Windows. Always `Some` when the file existed at startup.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub credentials: Arc<tokio::sync::RwLock<Option<crate::credentials::CredentialsFile>>>,
    /// Path to the credentials file. Kept alongside the in-memory copy so
    /// handlers can persist updates without re-deriving it.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub credentials_path: std::path::PathBuf,
}

#[derive(Debug, Clone)]
pub struct AuthSettings {
    enabled: bool,
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    token: String,
}

#[derive(Debug, Serialize)]
pub struct AuthStatusResponse {
    enabled: bool,
    authenticated: bool,
    version: &'static str,
}

#[derive(Debug, Serialize)]
pub struct McpInfoResponse {
    path: &'static str,
    enabled: bool,
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct IndexQuery {
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListCommandsQuery {
    /// Repeatable `?group=a&group=b`. When empty / missing, every command
    /// is returned. Used by the frontend when a subset of groups is
    /// currently selected, so we don't have to ship every action when
    /// only a handful of groups are visible.
    #[serde(default)]
    group: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Default)]
pub struct ListTermGridActionsQuery {
    /// When supplied, only return actions for the term-grid link with this
    /// id. Used by the frontend when a single `.tg` is active so we don't
    /// have to parse every linked project on each panel switch.
    link_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListRunsQuery {
    command_id: Option<String>,
    #[serde(default = "default_limit")]
    limit: i64,
    log_lines: Option<usize>,
}

fn default_limit() -> i64 {
    50
}

pub fn effective_log_lines(configured: usize, requested: Option<usize>) -> usize {
    requested
        .unwrap_or(configured)
        .max(1)
        .min(configured.max(1))
}

#[derive(Debug, Default, Deserialize)]
pub struct ListProbeEventsQuery {
    app_id: Option<String>,
    session_id: Option<String>,
    #[serde(rename = "type")]
    event_type: Option<String>,
    level: Option<String>,
    since: Option<String>,
    until: Option<String>,
    q: Option<String>,
    #[serde(default = "default_probe_limit")]
    limit: i64,
    #[serde(default)]
    offset: i64,
}

fn default_probe_limit() -> i64 {
    100
}

impl ListProbeEventsQuery {
    fn into_filter(self) -> Result<(ProbeEventFilter, i64, i64), ApiError> {
        let since = self
            .since
            .as_deref()
            .map(crate::probe::parse_rfc3339)
            .transpose()
            .map_err(|err| ApiError::bad_request(&err.to_string()))?;
        let until = self
            .until
            .as_deref()
            .map(crate::probe::parse_rfc3339)
            .transpose()
            .map_err(|err| ApiError::bad_request(&err.to_string()))?;
        let filter = ProbeEventFilter {
            app_id: self.app_id,
            session_id: self.session_id,
            event_type: self.event_type,
            level: self.level,
            since,
            until,
            q: self.q,
        };
        // Clamp the page size to keep payloads bounded and reject negative
        // offsets so the SQL layer can blindly append them to `OFFSET ?`.
        let limit = self.limit.clamp(1, 1000);
        let offset = self.offset.max(0);
        Ok((filter, limit, offset))
    }
}

#[derive(Debug, Deserialize)]
pub struct ListProbeSessionsQuery {
    app_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GroupsResponse {
    groups: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct ActionDefinitionRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub env_file: Option<PathBuf>,
    #[serde(
        default = "default_action_type",
        rename = "type",
        alias = "action_type"
    )]
    pub action_type: ActionType,
    pub command: String,
}

#[derive(Debug, Deserialize)]
pub struct LinkTermGridRequest {
    pub path: PathBuf,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSettingsRequest {
    pub terminal_log_lines: usize,
    #[serde(default = "config::default_probe_retention_days")]
    pub probe_retention_days: u32,
    #[serde(default = "config::default_runs_retention_days")]
    pub runs_retention_days: u32,
    #[serde(default = "config::default_terminal_log_bytes_per_line")]
    pub terminal_log_bytes_per_line: usize,
    #[serde(default = "config::default_terminal_log_bytes_per_run")]
    pub terminal_log_bytes_per_run: usize,
    #[serde(default = "config::default_terminal_log_list_lines")]
    pub terminal_log_list_lines: usize,
    /// localtunnel `--host` 服务器地址；留空 = lt 默认服务器。
    #[serde(default)]
    pub lt_host: String,
    /// lt 域名后缀，仅供前台预览自定义子域名（`<label>.<suffix>`）。
    #[serde(default)]
    pub lt_domain_suffix: String,
    /// 端口探测循环间隔（秒）。改动在下次重启后生效（探测循环已在启动时按旧值起）。
    #[serde(default = "config::default_port_probe_interval_secs")]
    pub port_probe_interval_secs: u64,
}

fn default_action_type() -> ActionType {
    ActionType::Shell
}

impl AppState {
    pub async fn new(
        config_path: Option<PathBuf>,
        database_path: Option<PathBuf>,
        auth_token: Option<String>,
    ) -> anyhow::Result<Self> {
        let (mut paths, config) = config::load_config(config_path)?;
        if let Some(database) = database_path {
            paths.database = database;
        }
        if config.settings.terminal_log_lines == 0 {
            anyhow::bail!("settings.terminal_log_lines must be greater than 0");
        }
        let auth = AuthSettings::from_config(&config, auth_token)?;
        let db = Database::open(&paths.database)?;
        let cli_invoker = crate::runner::cli_invoker::CliInvoker::new(db.clone());
        cli_invoker.cleanup_old_history();
        let heartbeats = diagnostics::Heartbeats::new();
        // 共享 reqwest::Client，连接池复用；8s 单次超时由 PER_REQUEST_TIMEOUT 覆盖。
        // `Client::builder().build()` 在网络栈初始化失败时返回 Err —— 我们 bail!
        // 整个 AppState::new，避免带病启动（refresh / 定时扫描都会失败）。
        let http_client = reqwest::Client::builder()
            .timeout(crate::agent_provider::scheduler::PER_REQUEST_TIMEOUT)
            .build()
            .context("build reqwest::Client for app state")?;
        let sessions = SessionManager::new(db.clone());
        let probe = ProbeEventManager::new(db.clone());
        let pm2_interval = config.settings.pm2_poll_interval_secs.max(1);
        let term_grid_interval = config.settings.term_grid_poll_interval_secs.max(1);
        // Probe cleanup runs on its own 30s loop (was previously inside
        // the hourly `cleanup` loop in main::serve). Hardcoded for now;
        // configurable later via AppSettings if needed.
        let probe_interval: u64 = 30;
        let probe_retention = config.settings.probe_retention_days;
        let pm2 = crate::pm2::Pm2Manager::with_poll_interval(pm2_interval, Arc::clone(&heartbeats));
        let runs = crate::runs_event::RunsManager::new();
        let action_runs = ActionRunManager::with_runs_sender(
            db.clone(),
            crate::action::LogRetention::with_chunk_defaults(
                config.settings.terminal_log_lines,
                config.settings.terminal_log_bytes_per_line,
                config.settings.terminal_log_bytes_per_run,
                config.settings.terminal_log_list_lines,
            ),
            runs.sender_clone(),
        );
        // 跨重启存活：把 home 目录下的 `runs/` 子目录作为 detached 子进程的
        // 日志输出目录。`runs_detached = false` 时仍按内存 pipe 模式运行
        // （行为兼容旧版本），开关用于回滚。
        let action_runs = action_runs.with_log_dir(paths.home.join("runs"));
        // Share a single credentials handle between the action runtime
        // and the API layer. The handle is populated by
        // `main::load_credentials_into_state` at startup.
        let credentials = Arc::new(tokio::sync::RwLock::new(None));
        let action_runs = action_runs.with_credentials(Arc::clone(&credentials));
        // Capture the sampler knobs BEFORE `config` is moved into
        // `config_lock`. They are u64 / usize and cheap to copy.
        let history_capacity = config.settings.history_capacity;
        let sample_interval_secs = config.settings.sample_interval_secs;
        let config_lock = Arc::new(RwLock::new(config));
        let term_grid = crate::term_grid::TermGridManager::with_poll_interval(
            Arc::clone(&config_lock),
            term_grid_interval,
            Arc::clone(&heartbeats),
        );
        // Probe events cleanup is now its own 30s loop (previously it lived
        // inside the hourly `cleanup` loop in main::serve).
        // 30s tick; probe.spawn_periodic_cleanup takes an interval_secs
        // argument so it stays overridable later via config.
        probe.spawn_periodic_cleanup(probe_interval, probe_retention, Arc::clone(&heartbeats));
        // Sampler for /api/diagnostics/history. Spawned once at AppState
        // construction; the returned Arc is what the handler reads from.
        let sampler = crate::runtime::sampler::spawn_raw(
            history_capacity,
            sample_interval_secs,
            Arc::clone(&heartbeats),
        );
        // Credentials are loaded outside of `AppState::new` so that the
        // root-check in `main::serve` can decide whether to panic first.
        // Here we just install an empty in-memory slot. The `credentials`
        // variable is already constructed above and shared with the
        // `ActionRunManager` so a single file load reaches both readers.
        let credentials_path = paths.credentials.clone();
        // 端口探测 / 动态域名。间隔取 settings.port_probe_interval_secs。
        // 构造后立即拉起探测循环——它就是"卡片启动后挂的钩子"：探测到端口后
        // 查 port_tunnels，命中 enabled 的自动起 lt；未关联则仅上报端口供展示。
        let port_probe_interval = {
            let cfg = config_lock.read().await;
            cfg.settings.port_probe_interval_secs.max(1)
        };
        let ports = crate::tunnel::PortManager::new(
            Arc::clone(&config_lock),
            db.clone(),
            action_runs.clone(),
            pm2.clone(),
        );
        ports.spawn_probe_loop(port_probe_interval);
        let git = crate::git::GitRepoRegistry::new(action_runs.clone());
        let intranet_tunnels = crate::tools::intranet_tunnel::IntranetTunnelManager::new(
            Arc::clone(&config_lock),
            db.clone(),
        );
        Ok(Self {
            inner: Arc::new(AppStateInner {
                paths,
                config: config_lock,
                db,
                cli_invoker,
                sessions,
                action_runs,
                probe,
                pm2,
                term_grid,
                git,
                runs,
                ports,
                intranet_tunnels,
                auth,
                heartbeats,
                http_client,
                sampler,
                credentials,
                credentials_path,
            }),
        })
    }

    pub async fn shutdown(&self) {
        // 注意：这里不再调用 `action_runs.stop_all()`。aione-cli 服务关闭时
        // 不应该去杀掉用户已经启动的其他服务（action 子进程 / pm2 进程等），
        // 它们由调用方通过 /api/action-runs/:id/stop 或 pm2 自己的 stop 流程
        // 单独控制。服务自身的生命周期与其他服务的生命周期解耦。
        //
        // 保留 `shutdown` 入口是为了让 `main::shutdown_signal` 的 future
        // 仍然是一个可 await 的位置，便于将来挂接真正必要的清理工作
        // （例如持久化最终心跳、刷新 sampler ring buffer 等）。
        //
        // 例外：localtunnel（`lt`）子进程是 aione 自己派生的辅助进程（不是用户
        // 的服务），必须随 aione 一起关掉，否则会遗留孤儿进程占用子域名、
        // 重启后重复分配。Linux 下已额外挂了 PR_SET_PDEATHSIG 兜底硬崩溃。
        self.inner.ports.shutdown().await;
        self.inner.intranet_tunnels.shutdown().await;
    }
}

impl AuthSettings {
    fn from_config(config: &AppConfig, auth_token: Option<String>) -> anyhow::Result<Self> {
        let token = auth_token.or_else(|| config.auth.token.clone());
        let enabled = config.auth.enabled || token.is_some();
        if enabled
            && token
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .is_empty()
        {
            anyhow::bail!("auth is enabled but no auth token is configured");
        }
        Ok(Self { enabled, token })
    }

    fn token_matches(&self, candidate: &str) -> bool {
        self.token
            .as_deref()
            .map(|token| token == candidate)
            .unwrap_or(false)
    }
}

pub fn router(state: AppState) -> Router {
    let protected = Router::new()
        .route("/api/health", get(health))
        .route("/api/settings", get(get_settings).put(update_settings))
        .route("/api/commands", get(list_commands))
        .route("/api/commands/groups", get(command_groups))
        .route("/api/commands/:id", get(get_command))
        .route("/api/commands/:id/run", post(run_command))
        .route("/api/actions", get(list_actions).post(create_action))
        .route("/api/actions/groups", get(action_groups))
        .route(
            "/api/actions/:id",
            get(get_action).put(update_action).delete(delete_action),
        )
        .route("/api/actions/:id/run", post(run_action))
        .route(
            "/api/term-grid/links",
            get(list_term_grid_links).post(link_term_grid_project),
        )
        .route("/api/term-grid/links/:id", delete(delete_term_grid_link))
        .route(
            "/api/term-grid/links/:id/groups",
            get(list_term_grid_groups).post(create_term_grid_group),
        )
        .route(
            "/api/term-grid/links/:id/groups/:file",
            patch(rename_term_grid_group).delete(delete_term_grid_group),
        )
        .route(
            "/api/term-grid/links/:id/groups/:file/cells",
            post(add_term_grid_cell),
        )
        .route(
            "/api/term-grid/links/:id/groups/:file/cells/:cell",
            patch(update_term_grid_cell).delete(clear_term_grid_cell),
        )
        .route("/api/fs/dirs", get(fs_browse::list_dirs))
        .route("/api/term-grid/actions", get(list_term_grid_actions))
        .route("/api/term-grid/actions/:id/run", post(run_term_grid_action))
        .route("/api/git/repos", get(git::list_repos))
        .route("/api/git/repos/refresh", post(git::refresh_repos))
        .route("/api/git/repos/:id/refresh", post(git::refresh_repo))
        .route("/api/git/repos/:id/detail", get(git::repo_detail))
        .route("/api/git/repos/:id/running-cells", get(git::running_cells))
        .route("/api/git/repos/:id/ops/:op", post(git::write_op))
        .route("/api/auto-start", get(list_auto_start))
        .route(
            "/api/auto-start/:target_kind/:target_id",
            axum::routing::put(set_auto_start),
        )
        .route("/api/port-tunnels", get(list_port_tunnels))
        .route(
            "/api/port-tunnels/:target_kind/:target_id/:port",
            axum::routing::put(set_port_tunnel).delete(delete_port_tunnel),
        )
        .route("/api/action-runs", get(list_action_runs))
        .route("/api/action-runs/:id", get(get_action_run))
        .route("/api/action-runs/:id/stop", post(stop_action_run))
        .route("/api/action-runs/:id/restart", post(restart_action_run))
        .route(
            "/api/action-runs/:id/clear-logs",
            post(clear_action_run_logs),
        )
        .route("/api/action-runs/:id/logs", get(action_run_logs))
        .route(
            "/api/pm2/processes",
            get(list_pm2_processes).post(create_pm2_process),
        )
        .route("/api/pm2/processes/:id/start", post(start_pm2_process))
        .route("/api/pm2/processes/:id/stop", post(stop_pm2_process))
        .route("/api/pm2/processes/:id/restart", post(restart_pm2_process))
        .route("/api/pm2/processes/:id/reload", post(reload_pm2_process))
        .route("/api/pm2/processes/:id/logs/events", get(pm2_log_events))
        .route(
            "/api/pm2/processes/:id/logs/flush",
            post(flush_pm2_process_logs),
        )
        .route("/api/pm2/processes/:id", delete(delete_pm2_process))
        .route("/api/pm2/logs/flush", post(flush_pm2_logs))
        .route("/api/pm2/save", post(save_pm2))
        .route("/api/runs", get(list_runs))
        .route("/api/sessions", get(list_sessions).post(create_session))
        .route("/api/sessions/:id/send", post(send_session_command))
        .route("/api/sessions/:id/env", post(set_session_env))
        .route("/api/sessions/:id", delete(delete_session))
        .route("/api/probe/events", get(list_probe_events))
        .route("/api/probe/events/:id", get(get_probe_event))
        .route("/api/probe/apps", get(list_probe_apps))
        .route("/api/probe/sessions", get(list_probe_sessions))
        .route("/api/settings/users", get(get_users).put(put_users))
        .route("/api/settings/users/verify", post(verify_user))
        .route("/api/settings/users/:id", delete(delete_user))
        .route("/api/settings/platform", get(get_platform))
        .route("/api/tools", get(list_tools))
        .route(
            "/api/tools/local-processes",
            get(list_local_processes_handler),
        )
        .route(
            "/api/tools/local-processes/processes/:pid/stop",
            post(stop_local_process_handler),
        )
        .route("/api/tools/sql-query", post(run_sql_query_handler))
        .route(
            "/api/tools/intranet-tunnel/tunnels",
            get(list_intranet_tunnels).post(create_intranet_tunnel),
        )
        .route(
            "/api/tools/intranet-tunnel/tunnels/:id/start",
            post(start_intranet_tunnel),
        )
        .route(
            "/api/tools/intranet-tunnel/tunnels/:id/stop",
            post(stop_intranet_tunnel),
        )
        .route(
            "/api/tools/intranet-tunnel/tunnels/:id",
            put(update_intranet_tunnel).delete(delete_intranet_tunnel),
        )
        .merge(crate::agent_provider::api::router())
        .merge(crate::runner::api::router())
        .layer(middleware::from_fn_with_state(state.clone(), require_auth));

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::mirror_request())
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([AUTHORIZATION, CONTENT_TYPE, COOKIE])
        .allow_credentials(true)
        .allow_private_network(true);

    Router::new()
        .route("/", get(index))
        .route("/api/auth/status", get(auth_status))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/probe/ingest", post(ingest_probe_event))
        .route("/api/probe/ingest/batch", post(ingest_probe_events_batch))
        .route("/api/skills", get(list_skills))
        .route("/api/skills/:id/download", get(download_skill))
        .merge(protected)
        .route("/assets/*path", get(asset))
        .route("/mcp", post(mcp_handler))
        .route("/api/mcp/info", get(mcp_info))
        // Public runtime diagnostics endpoints. No auth required so
        // curl/浏览器 can hit them directly during incident response.
        .route("/api/diagnostics", get(diagnostics::snapshot_handler))
        .route(
            "/api/diagnostics/history",
            get(diagnostics::history_handler),
        )
        .route(
            "/api/diagnostics/background",
            get(diagnostics::background_handler),
        )
        // 单一 WebSocket 端点替换旧的 5 条 SSE stream（见 src/realtime.rs）。
        .route("/api/realtime", get(crate::realtime::realtime_handler))
        .layer(cors)
        .layer(middleware::from_fn(log_error_responses))
        .with_state(state.clone())
}

/// 记录所有非 2xx/3xx 响应（含 axum 提取器拒绝、路由 404/405 等不经过 `ApiError` 的错误）。
/// 响应体只在错误时缓冲（上限 8KB），成功响应（含 SSE / WebSocket）原样透传。
async fn log_error_responses(req: Request<Body>, next: Next) -> Response {
    let method = req.method().clone();
    let uri = req.uri().path().to_string();
    let response = next.run(req).await;
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 8 * 1024)
        .await
        .unwrap_or_default();
    let detail = String::from_utf8_lossy(&bytes);
    if status.is_server_error() {
        tracing::error!(%method, path = %uri, status = %status, response = %detail, "api request failed");
    } else {
        tracing::warn!(%method, path = %uri, status = %status, response = %detail, "api request rejected");
    }
    Response::from_parts(parts, Body::from(bytes))
}

async fn index(State(state): State<AppState>, Query(query): Query<IndexQuery>) -> Response {
    let html = Html(INDEX_HTML);
    if let Some(token) = query.token.as_deref() {
        if state.inner.auth.enabled && state.inner.auth.token_matches(token) {
            let cookie = format!(
                "{AUTH_COOKIE}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000",
                hex_encode(token.as_bytes())
            );
            return ([(SET_COOKIE, cookie)], html).into_response();
        }
    }
    html.into_response()
}

async fn asset(Path(path): Path<String>) -> Response {
    let Some(asset) = EMBEDDED_ASSETS.iter().find(|asset| asset.path == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let mut response = Body::from(asset.bytes).into_response();
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    response
}

async fn auth_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Json<AuthStatusResponse> {
    Json(AuthStatusResponse {
        enabled: state.inner.auth.enabled,
        authenticated: !state.inner.auth.enabled
            || request_is_authenticated(&state, &headers, None),
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn auth_login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    if !state.inner.auth.enabled {
        return Ok(Json(AuthStatusResponse {
            enabled: false,
            authenticated: true,
            version: env!("CARGO_PKG_VERSION"),
        })
        .into_response());
    }
    if !state.inner.auth.token_matches(req.token.trim()) {
        return Err(ApiError::unauthorized("invalid auth token"));
    }
    let cookie = format!(
        "{AUTH_COOKIE}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000",
        hex_encode(req.token.trim().as_bytes())
    );
    Ok((
        [(SET_COOKIE, cookie)],
        Json(AuthStatusResponse {
            enabled: true,
            authenticated: true,
            version: env!("CARGO_PKG_VERSION"),
        }),
    )
        .into_response())
}

async fn auth_logout(State(state): State<AppState>) -> Response {
    let cookie = format!("{AUTH_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    (
        [(SET_COOKIE, cookie)],
        Json(AuthStatusResponse {
            enabled: state.inner.auth.enabled,
            authenticated: false,
            version: env!("CARGO_PKG_VERSION"),
        }),
    )
        .into_response()
}

async fn require_auth(State(state): State<AppState>, req: Request<Body>, next: Next) -> Response {
    if !state.inner.auth.enabled {
        return next.run(req).await;
    }
    let headers = req.headers();
    let query = req.uri().query();
    if request_is_authenticated(&state, headers, query) {
        next.run(req).await
    } else {
        ApiError::unauthorized("authentication required").into_response()
    }
}

fn request_is_authenticated(state: &AppState, headers: &HeaderMap, query: Option<&str>) -> bool {
    if auth_header_token(headers)
        .map(|token| state.inner.auth.token_matches(token))
        .unwrap_or(false)
    {
        return true;
    }
    if api_key_header_token(headers)
        .map(|token| state.inner.auth.token_matches(token))
        .unwrap_or(false)
    {
        return true;
    }
    if cookie_token(headers)
        .as_deref()
        .map(|token| state.inner.auth.token_matches(token))
        .unwrap_or(false)
    {
        return true;
    }
    query_token(query)
        .map(|token| state.inner.auth.token_matches(token))
        .unwrap_or(false)
}

fn auth_header_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
}

fn api_key_header_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
}

fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(COOKIE)
        .and_then(|value| value.to_str().ok())
        .and_then(|cookies| {
            cookies.split(';').find_map(|cookie| {
                let cookie = cookie.trim();
                let (name, value) = cookie.split_once('=')?;
                (name == AUTH_COOKIE).then(|| hex_decode(value)).flatten()
            })
        })
}

fn query_token(query: Option<&str>) -> Option<&str> {
    query.and_then(|query| {
        query.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == "token").then_some(value)
        })
    })
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(value: &str) -> Option<String> {
    if value.len() % 2 != 0 {
        return None;
    }
    let bytes = value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let high = hex_value(pair[0])?;
            let low = hex_value(pair[1])?;
            Some((high << 4) | low)
        })
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

async fn mcp_handler(
    State(state): State<AppState>,
    Json(req): Json<crate::mcp::JsonRpcRequest>,
) -> Json<crate::mcp::JsonRpcResponse> {
    Json(crate::mcp::dispatch(&state, req).await)
}

async fn mcp_info(State(_state): State<AppState>) -> Json<McpInfoResponse> {
    // MCP 端点为公开端点，不再需要 token；`enabled` 永远为 true，`token` 永远为 None。
    Json(McpInfoResponse {
        path: "/mcp",
        enabled: true,
        token: None,
    })
}

/// List every skill embedded at build time. Returns a JSON object so the
/// response shape can grow (e.g. add `total` / pagination later) without
/// breaking existing clients.
async fn list_skills() -> Json<serde_json::Value> {
    let summaries = crate::skills::list_summaries();
    Json(json!({ "skills": summaries }))
}

/// Download the raw `SKILL.md` of a skill as a UTF-8 text attachment so the
/// browser's "Save As" dialog gets a meaningful filename.
///
/// Returns 404 if no skill with the given id is embedded.
async fn download_skill(Path(id): Path<String>) -> Response {
    let Some(skill) = crate::skills::find(&id) else {
        return (StatusCode::NOT_FOUND, "skill not found").into_response();
    };
    // Skill ids are validated as `[A-Za-z0-9_-]+` in build.rs, so the
    // filename is guaranteed ASCII and safe to embed in a header value.
    let filename = format!("{}.SKILL.md", skill.id);
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
        .expect("ASCII filename should always be a valid header value");

    let mut response = (
        StatusCode::OK,
        [(
            CONTENT_TYPE,
            HeaderValue::from_static("text/markdown; charset=utf-8"),
        )],
        skill.body.to_string(),
    )
        .into_response();
    response
        .headers_mut()
        .insert(CONTENT_DISPOSITION, disposition);
    // Skills are baked into the binary at build time, so they are immutable
    // per release; safe to cache forever.
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    response
}

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    let config = state.inner.config.read().await;
    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "config": state.inner.paths.config,
        "database": state.inner.paths.database,
        "commands": config.commands.len()
    }))
}

async fn get_settings(State(state): State<AppState>) -> Json<AppSettings> {
    Json(state.inner.config.read().await.settings.clone())
}

async fn update_settings(
    State(state): State<AppState>,
    Json(req): Json<UpdateSettingsRequest>,
) -> Result<Json<AppSettings>, ApiError> {
    if req.terminal_log_lines == 0 {
        return Err(ApiError::bad_request(
            "terminal_log_lines must be greater than 0",
        ));
    }
    if req.probe_retention_days == 0 {
        return Err(ApiError::bad_request(
            "probe_retention_days must be greater than 0",
        ));
    }
    if req.runs_retention_days == 0 {
        return Err(ApiError::bad_request(
            "runs_retention_days must be greater than 0",
        ));
    }
    let settings = {
        let mut config = state.inner.config.write().await;
        config.settings.terminal_log_lines = req.terminal_log_lines;
        config.settings.terminal_log_bytes_per_line = req.terminal_log_bytes_per_line;
        config.settings.terminal_log_bytes_per_run = req.terminal_log_bytes_per_run;
        config.settings.terminal_log_list_lines = req.terminal_log_list_lines;
        config.settings.probe_retention_days = req.probe_retention_days;
        config.settings.runs_retention_days = req.runs_retention_days;
        // localtunnel / 端口探测配置。lt_host / lt_domain_suffix 立即生效
        //（PortManager 每次起隧道都读当前 config）；port_probe_interval_secs
        // 改动只在下次重启后生效——探测循环已在 AppState::new 时按旧值起。
        config.settings.lt_host = req.lt_host.trim().to_string();
        config.settings.lt_domain_suffix = req.lt_domain_suffix.trim().to_string();
        config.settings.port_probe_interval_secs = req.port_probe_interval_secs.max(1);
        config::save_config(&state.inner.paths.config, &config)?;
        config.settings.clone()
    };
    state
        .inner
        .action_runs
        .update_log_settings(crate::action::LogRetention::with_chunk_defaults(
            settings.terminal_log_lines,
            settings.terminal_log_bytes_per_line,
            settings.terminal_log_bytes_per_run,
            settings.terminal_log_list_lines,
        ))
        .await;
    Ok(Json(settings))
}

async fn list_commands(
    State(state): State<AppState>,
    Query(query): Query<ListCommandsQuery>,
) -> Json<Vec<CommandDefinition>> {
    let config = state.inner.config.read().await;
    let group_filter: Option<std::collections::HashSet<String>> = query
        .group
        .as_ref()
        .map(|groups| groups.iter().filter(|g| !g.is_empty()).cloned().collect())
        .filter(|set: &std::collections::HashSet<String>| !set.is_empty());
    let commands = config
        .commands
        .iter()
        .filter(|cmd| match &group_filter {
            Some(allowed) => allowed.contains(&cmd.group),
            None => true,
        })
        .cloned()
        .collect();
    Json(commands)
}

async fn command_groups(State(state): State<AppState>) -> Json<GroupsResponse> {
    let config = state.inner.config.read().await;
    let mut groups = config
        .commands
        .iter()
        .map(action_group_name)
        .collect::<Vec<_>>();
    groups.sort();
    groups.dedup();
    Json(GroupsResponse { groups })
}

async fn get_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<CommandDefinition>, ApiError> {
    let config = state.inner.config.read().await;
    config
        .commands
        .iter()
        .find(|cmd| cmd.id == id)
        .cloned()
        .map(Json)
        .ok_or_else(|| ApiError::not_found("command not found"))
}

async fn run_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<RunRequest>,
) -> Result<Json<crate::command::RunResponse>, ApiError> {
    let config = state.inner.config.read().await.clone();
    let run = run_defined_command(&config, &id, req).await?;
    // `Database::insert_run` does a synchronous `INSERT INTO runs`,
    // which under load can hold the connection while SQLite flushes
    // the WAL. Push it to the blocking pool so the handler worker
    // stays responsive to other `/api/*` calls. We move `run` into
    // the closure and capture the response body fields by clone
    // *before* the move — cloning here only adds an Arc-free clone
    // of `run.id` / `command_id` / status (the heavy stdout/stderr
    // blobs are not returned to the caller; they live in `runs`
    // and are fetched lazily via `/api/runs/:id`).
    let response = crate::command::RunResponse {
        id: run.id.clone(),
        command_id: run.command_id.clone(),
        rendered_command: run.rendered_command.clone(),
        cwd: run.cwd.clone(),
        stdout: String::new(),
        stderr: String::new(),
        status: run.status,
    };
    let db = state.inner.db.clone();
    tokio::task::spawn_blocking(move || db.insert_run(&run)).await??;
    Ok(Json(response))
}

async fn list_actions(
    State(state): State<AppState>,
    Query(query): Query<ListCommandsQuery>,
) -> Json<Vec<CommandDefinition>> {
    list_commands(State(state), Query(query)).await
}

async fn action_groups(State(state): State<AppState>) -> Json<GroupsResponse> {
    command_groups(State(state)).await
}

async fn get_action(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<CommandDefinition>, ApiError> {
    get_command(State(state), Path(id)).await
}

async fn create_action(
    State(state): State<AppState>,
    Json(req): Json<ActionDefinitionRequest>,
) -> Result<Json<CommandDefinition>, ApiError> {
    let mut config = state.inner.config.write().await;
    let action = action_from_request(req, &config, None)?;
    config.commands.push(action.clone());
    config::save_config(&state.inner.paths.config, &config)?;
    Ok(Json(action))
}

async fn update_action(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ActionDefinitionRequest>,
) -> Result<Json<CommandDefinition>, ApiError> {
    let mut config = state.inner.config.write().await;
    let index = config
        .commands
        .iter()
        .position(|cmd| cmd.id == id)
        .ok_or_else(|| ApiError::not_found("action not found"))?;
    let existing = config
        .commands
        .get(index)
        .cloned()
        .ok_or_else(|| ApiError::not_found("action not found"))?;
    let action = action_from_request(req, &config, Some(&existing))?;
    config.commands[index] = action.clone();
    config::save_config(&state.inner.paths.config, &config)?;
    Ok(Json(action))
}

async fn delete_action(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.inner.action_runs.stop_action(&id).await?;
    let mut config = state.inner.config.write().await;
    let len_before = config.commands.len();
    config.commands.retain(|cmd| cmd.id != id);
    if config.commands.len() == len_before {
        return Err(ApiError::not_found("action not found"));
    }
    config::save_config(&state.inner.paths.config, &config)?;
    drop(config);
    let _ = state.inner.db.delete_auto_start_entries_for_target(&id)?;
    Ok(Json(json!({ "ok": true })))
}

async fn run_action(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ActionRunRequest>,
) -> Result<Json<crate::action::ActionRunSnapshot>, ApiError> {
    let action = {
        let config = state.inner.config.read().await;
        config
            .commands
            .iter()
            .find(|cmd| cmd.id == id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("action not found"))?
    };
    Ok(Json(state.inner.action_runs.run(action, req).await?))
}

async fn list_term_grid_links(State(state): State<AppState>) -> Json<Vec<TermGridLinkSummary>> {
    let config = state.inner.config.read().await;
    Json(
        config
            .term_grid_links
            .iter()
            .map(|link| state.inner.term_grid.summarize_link(link))
            .collect(),
    )
}

async fn link_term_grid_project(
    State(state): State<AppState>,
    Json(req): Json<LinkTermGridRequest>,
) -> Result<Json<TermGridLinkSummary>, ApiError> {
    let mut config = state.inner.config.write().await;
    let link = state.inner.term_grid.new_link(req.path)?;
    if config
        .term_grid_links
        .iter()
        .any(|existing| existing.path == link.path)
    {
        return Err(ApiError::bad_request("term-grid project is already linked"));
    }
    let summary = state.inner.term_grid.summarize_link(&link);
    config.term_grid_links.push(link.clone());
    config::save_config(&state.inner.paths.config, &config)?;
    state.inner.term_grid.notify_link_added(link);
    Ok(Json(summary))
}

async fn delete_term_grid_link(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let actions = {
        let config = state.inner.config.read().await;
        let link = config
            .term_grid_links
            .iter()
            .find(|link| link.id == id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("term-grid link not found"))?;
        state.inner.term_grid.actions_for_link(&link)?
    };
    let action_ids = actions
        .into_iter()
        .map(|action| action.id)
        .collect::<Vec<_>>();
    state
        .inner
        .action_runs
        .stop_actions_and_wait(&action_ids)
        .await?;

    let mut config = state.inner.config.write().await;
    let len_before = config.term_grid_links.len();
    config.term_grid_links.retain(|link| link.id != id);
    if config.term_grid_links.len() == len_before {
        return Err(ApiError::not_found("term-grid link not found"));
    }
    config::save_config(&state.inner.paths.config, &config)?;
    drop(config);
    for action_id in &action_ids {
        let _ = state
            .inner
            .db
            .delete_auto_start_entries_for_target(action_id)?;
    }
    state.inner.term_grid.notify_link_removed(&id);
    Ok(Json(json!({ "ok": true })))
}

async fn find_term_grid_link(
    state: &AppState,
    id: &str,
) -> Result<crate::config::TermGridLink, ApiError> {
    state
        .inner
        .config
        .read()
        .await
        .term_grid_links
        .iter()
        .find(|link| link.id == id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("term-grid link not found"))
}

/// 写接口统一先收 `Value` 再手动反序列化，让字段校验失败返回 400 而不是 axum 默认的 422。
fn parse_body<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, ApiError> {
    serde_json::from_value(value).map_err(|err| ApiError::bad_request(&err.to_string()))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateTermGridGroupRequest {
    file: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameTermGridGroupRequest {
    name: String,
}

async fn list_term_grid_groups(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<GroupView>>, ApiError> {
    let link = find_term_grid_link(&state, &id).await?;
    Ok(Json(state.inner.term_grid.list_groups(&link)?))
}

async fn create_term_grid_group(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<GroupView>, ApiError> {
    let req: CreateTermGridGroupRequest = parse_body(body)?;
    let link = find_term_grid_link(&state, &id).await?;
    let group = state
        .inner
        .term_grid
        .create_group(&link, req.file.trim(), req.name.as_deref())
        .await?;
    Ok(Json(group))
}

async fn rename_term_grid_group(
    State(state): State<AppState>,
    Path((id, file)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<GroupView>, ApiError> {
    let req: RenameTermGridGroupRequest = parse_body(body)?;
    let link = find_term_grid_link(&state, &id).await?;
    Ok(Json(
        state
            .inner
            .term_grid
            .rename_group(&link, &file, &req.name)
            .await?,
    ))
}

/// 与解除关联同一套收尾：先停掉该分组下运行中的 cell 并清理自启动记录，再删文件。
async fn delete_term_grid_group(
    State(state): State<AppState>,
    Path((id, file)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let link = find_term_grid_link(&state, &id).await?;
    delete_term_grid_group_and_runs(&state, &link, &file).await?;
    Ok(Json(json!({ "ok": true })))
}

/// 删除分组：先停掉该文件下运行中的 cell，再删文件并清理自启动记录。api 与 mcp 共用。
pub(crate) async fn delete_term_grid_group_and_runs(
    state: &AppState,
    link: &crate::config::TermGridLink,
    file: &str,
) -> Result<(), ApiError> {
    let action_ids = state.inner.term_grid.action_ids_for_group(link, file)?;
    state
        .inner
        .action_runs
        .stop_actions_and_wait(&action_ids)
        .await?;
    state.inner.term_grid.delete_group(link, file).await?;
    for action_id in &action_ids {
        let _ = state
            .inner
            .db
            .delete_auto_start_entries_for_target(action_id)?;
    }
    Ok(())
}

async fn add_term_grid_cell(
    State(state): State<AppState>,
    Path((id, file)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<GroupView>, ApiError> {
    let input: CellInput = parse_body(body)?;
    let link = find_term_grid_link(&state, &id).await?;
    Ok(Json(
        state.inner.term_grid.add_cell(&link, &file, input).await?,
    ))
}

async fn update_term_grid_cell(
    State(state): State<AppState>,
    Path((id, file, cell)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<GroupView>, ApiError> {
    let patch: CellPatch = parse_body(body)?;
    let link = find_term_grid_link(&state, &id).await?;
    Ok(Json(
        state
            .inner
            .term_grid
            .update_cell(&link, &file, &cell, patch)
            .await?,
    ))
}

async fn clear_term_grid_cell(
    State(state): State<AppState>,
    Path((id, file, cell)): Path<(String, String, String)>,
) -> Result<Json<GroupView>, ApiError> {
    let link = find_term_grid_link(&state, &id).await?;
    Ok(Json(
        state
            .inner
            .term_grid
            .clear_cell(&link, &file, &cell)
            .await?,
    ))
}

async fn list_term_grid_actions(
    State(state): State<AppState>,
    Query(query): Query<ListTermGridActionsQuery>,
) -> Json<Vec<CommandDefinition>> {
    let config = state.inner.config.read().await;
    if let Some(link_id) = query.link_id.as_deref().filter(|s| !s.is_empty()) {
        if let Some(link) = config.term_grid_links.iter().find(|l| l.id == link_id) {
            Json(
                state
                    .inner
                    .term_grid
                    .actions_for_link(link)
                    .unwrap_or_default(),
            )
        } else {
            Json(Vec::new())
        }
    } else {
        Json(
            state
                .inner
                .term_grid
                .actions_for_links(&config.term_grid_links),
        )
    }
}

async fn list_auto_start(
    State(state): State<AppState>,
) -> Result<Json<Vec<crate::db::AutoStartEntry>>, ApiError> {
    let entries = state.inner.db.list_auto_start_entries()?;
    Ok(Json(entries))
}

#[derive(Debug, Deserialize)]
struct AutoStartToggleRequest {
    pub enabled: bool,
}

async fn set_auto_start(
    State(state): State<AppState>,
    Path((target_kind, target_id)): Path<(String, String)>,
    Json(req): Json<AutoStartToggleRequest>,
) -> Result<Json<crate::db::AutoStartEntry>, ApiError> {
    if target_kind != "action" && target_kind != "term_grid" {
        return Err(ApiError::bad_request(
            "target_kind must be 'action' or 'term_grid'",
        ));
    }
    state
        .inner
        .db
        .upsert_auto_start_entry(&target_kind, &target_id, req.enabled)?;
    let entries = state.inner.db.list_auto_start_entries()?;
    let updated = entries
        .into_iter()
        .find(|entry| entry.target_kind == target_kind && entry.target_id == target_id)
        .ok_or_else(|| ApiError::not_found("auto-start entry missing"))?;
    Ok(Json(updated))
}

async fn list_port_tunnels(
    State(state): State<AppState>,
) -> Result<Json<Vec<crate::db::PortTunnel>>, ApiError> {
    let db = state.inner.db.clone();
    let entries = tokio::task::spawn_blocking(move || db.list_all_port_tunnels()).await??;
    Ok(Json(entries))
}

#[derive(Debug, Deserialize, Default)]
struct SetPortTunnelRequest {
    /// 子域名标签；留空 / 省略 = 由 lt 服务器随机分配。
    #[serde(default)]
    subdomain: Option<String>,
    /// 是否随目标（action run / pm2 进程）重新出现而自动拉起隧道；省略 = 关闭。
    #[serde(default)]
    auto_start: bool,
}

/// 校验 target_kind：仅 "action"（含 term-grid）/ "pm2" 两类。
fn validate_target_kind(kind: &str) -> Result<(), ApiError> {
    if kind == crate::tunnel::TARGET_KIND_ACTION || kind == crate::tunnel::TARGET_KIND_PM2 {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "target_kind must be 'action' or 'pm2'",
        ))
    }
}

async fn set_port_tunnel(
    State(state): State<AppState>,
    Path((target_kind, target_id, port)): Path<(String, String, u16)>,
    Json(req): Json<SetPortTunnelRequest>,
) -> Result<Json<crate::tunnel::TunnelInfo>, ApiError> {
    validate_target_kind(&target_kind)?;
    // 同步等待 lt 分配好公网域名再返回，前端拿到 url 立即展示。
    let info = state
        .inner
        .ports
        .set_tunnel_wait(
            &target_kind,
            &target_id,
            port,
            req.subdomain,
            req.auto_start,
        )
        .await?;
    // lt 未安装 / spawn 失败 / 超时：回 4xx 让前端 toast 出明确原因（含安装指引）。
    if info.status == crate::tunnel::TunnelStatus::Error {
        return Err(ApiError::bad_request(
            info.error.as_deref().unwrap_or("分配动态域名失败"),
        ));
    }
    Ok(Json(info))
}

async fn delete_port_tunnel(
    State(state): State<AppState>,
    Path((target_kind, target_id, port)): Path<(String, String, u16)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    validate_target_kind(&target_kind)?;
    state
        .inner
        .ports
        .remove_tunnel(&target_kind, &target_id, port)
        .await?;
    // 返回 JSON 而非 204：前端共享的 `api()` helper 总是对响应体做 json()
    // 解析，空 body 会抛错。
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn run_term_grid_action(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ActionRunRequest>,
) -> Result<Json<crate::action::ActionRunSnapshot>, ApiError> {
    let action = {
        let config = state.inner.config.read().await;
        state
            .inner
            .term_grid
            .find_action(&config.term_grid_links, &id)?
            .ok_or_else(|| ApiError::not_found("term-grid action not found"))?
    };
    Ok(Json(state.inner.action_runs.run(action, req).await?))
}

#[derive(Debug, Deserialize, Default)]
struct ActionRunLogsQuery {
    /// 严格小于此 rfc3339 时间戳的行才返回. None = 从头读 (返回最早历史).
    /// 前端用 liveLogs 里的最小 created_at 当初值, 严格小于比较保证"已通过
    /// WS 实时推送看到的行" 不会在历史分页里被重复返回. WS 帧 created_at
    /// 与 SQLite 落库 created_at 共用同一份字面量 (见 spawn_reader), 即便
    /// 落库发生在 WS 推送前几微秒, 也不会因时钟误差出现漏掉或重复.
    #[serde(default)]
    before_created_at: Option<String>,
    /// 取 M 行. 默认 200, 上限 5000 防止单次响应过大.
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, Default)]
struct ListActionRunsQuery {
    /// Controls how many log events are embedded in each snapshot.
    /// `"none"` (list default) omits `logs` entirely; `"summary"` returns at
    /// most the trailing `log_lines` events; `"full"` returns every retained
    /// event. List default changed from `summary` → `none` so a bare
    /// `/api/action-runs` request stays bounded; detail callers should hit
    /// `/api/action-runs/:id` for full logs.
    #[serde(default)]
    include_logs: Option<String>,
    /// Override the trailing-line count used by the `"summary"` mode.
    /// Falls back to `settings.terminal_log_list_lines` when absent.
    #[serde(default)]
    log_lines: Option<usize>,
    /// Pagination cursor for in-memory runs: only return events whose
    /// `created_at` is strictly older than this RFC3339 timestamp.
    /// Combined with `log_lines`, returns the trailing `log_lines` events
    /// whose timestamps fall in `[newer, before_created_at)`. Ignored when
    /// `include_logs=full`/`none` overrides it.
    #[serde(default)]
    before_created_at: Option<String>,
    /// Pagination cursor for on-disk runs: skip this many total stdout+stderr
    /// lines from the end before slicing the trailing `log_lines` events.
    /// Used by the frontend to load progressively older history in chunks.
    #[serde(default)]
    before_lines: Option<usize>,
    /// Optional list of `command_id`s to scope the response to (repeatable
    /// `?command_id=a&command_id=b`). When supplied (non-empty), the
    /// underlying SQL `WHERE command_id IN (...)` filter keeps the response
    /// bounded to the actions the caller currently cares about — used by
    /// the frontend when only a subset of groups / a single term-grid link
    /// is active.
    #[serde(default)]
    command_ids: Option<Vec<String>>,
}

/// Parse an RFC3339 `before_created_at` cursor into a `DateTime<Utc>`.
/// Invalid values fall back to `None` so a bad cursor simply returns the
/// trailing slice instead of an error.
fn parse_before_created_at(
    raw: Option<&str>,
) -> anyhow::Result<Option<chrono::DateTime<chrono::Utc>>> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = chrono::DateTime::parse_from_rfc3339(trimmed)
        .map_err(|err| anyhow::anyhow!("parsing before_created_at `{trimmed}`: {err}"))?
        .with_timezone(&chrono::Utc);
    Ok(Some(parsed))
}

async fn list_action_runs(
    State(state): State<AppState>,
    Query(query): Query<ListActionRunsQuery>,
) -> Json<Vec<crate::action::ActionRunSnapshot>> {
    let default_list_lines = state
        .inner
        .config
        .read()
        .await
        .settings
        .terminal_log_list_lines
        .max(1);
    let resolved_lines = query.log_lines.unwrap_or(default_list_lines).max(1);
    let raw_inclusion = query.include_logs.as_deref();
    // 列表接口默认不带 logs：长日志 run 累积下，单次响应几百 MB，客户端要
    // 走 GET /api/action-runs/:id?include_logs=full 单独拉详情。
    // ?include_logs=summary / =full / =none 走显式分支。
    let inclusion = match raw_inclusion {
        Some(value) => crate::action::LogInclusion::from_query(Some(value), resolved_lines),
        None => {
            if let Some(lines) = query.log_lines {
                crate::action::LogInclusion::Tail(lines.max(1))
            } else {
                crate::action::LogInclusion::None
            }
        }
    };
    let command_ids = query
        .command_ids
        .as_ref()
        .map(|ids| {
            ids.iter()
                .filter(|id| !id.is_empty())
                .cloned()
                .collect::<Vec<_>>()
        })
        .filter(|ids| !ids.is_empty());
    Json(
        state
            .inner
            .action_runs
            .list(inclusion, command_ids.as_deref())
            .await,
    )
}

async fn get_action_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<ListActionRunsQuery>,
) -> Result<Json<crate::action::ActionRunSnapshot>, ApiError> {
    let default_list_lines = state
        .inner
        .config
        .read()
        .await
        .settings
        .terminal_log_list_lines
        .max(1);
    let resolved_lines = query.log_lines.unwrap_or(default_list_lines).max(1);
    let raw_inclusion = query.include_logs.as_deref();
    let inclusion = if query.log_lines.is_some() && raw_inclusion.is_none() {
        crate::action::LogInclusion::Tail(resolved_lines)
    } else {
        crate::action::LogInclusion::from_query(raw_inclusion, resolved_lines)
    };
    let before_created_at =
        parse_before_created_at(query.before_created_at.as_deref()).map_err(ApiError::from)?;
    let before_lines = query.before_lines.unwrap_or(0);
    let snapshot = state
        .inner
        .action_runs
        .get_with_cursor(&id, inclusion, before_created_at, before_lines)
        .await?;
    Ok(Json(snapshot))
}

async fn stop_action_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<crate::action::ActionRunSnapshot>, ApiError> {
    Ok(Json(state.inner.action_runs.stop(&id).await?))
}

async fn clear_action_run_logs(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<crate::action::ActionRunSnapshot>, ApiError> {
    Ok(Json(state.inner.action_runs.clear_logs(&id).await?))
}

/// 方案 B (PR 3): 分页接口. `GET /api/action-runs/:id/logs?offset=N&limit=M`.
/// 直接走 `Database::load_run_logs` (OFFSET/LIMIT), 不经过 ActionRunManager,
/// 因为日志分页是"读 DB"语义, 不需要走运行中的内存逻辑. 既支持已结束
/// run, 也支持运行中 run (运行中 run 的 chunks 在 spawn_reader 阶段已
/// 增量落库, 这里读到的是当前已持久化的快照).
///
/// 方案 B (PR 5): 分页接口.
/// `GET /api/action-runs/:id/logs?before_created_at=X&limit=M`.
/// 直接走 `Database::load_run_logs` (按 created_at 全局时序切片),
/// 不经过 ActionRunManager, 因为日志分页是"读 DB"语义, 不需要走
/// 运行中的内存逻辑. 既支持已结束 run, 也支持运行中 run (运行中
/// run 的 chunks 在 spawn_reader 阶段已增量落库, 这里读到的是
/// 当前已持久化的快照).
/// `` `
/// `before_created_at` 是上界游标 —— 严格小于比较保证前端用
/// liveLogs.created_at 推进时不会重复拉已收到 WS 帧的行.
/// None = 从头读 (返回该 run 的最早历史).
///
/// 返回结构与前端 `useLogPagination` 协议对齐:
///   - `total_lines`: 该 run 总行数 (来自 runs_log_meta)
///   - `has_more`: 是否还有更早历史
///   - `stdout_lines` / `stderr_lines`: 每项是 RunLogLine (含 seq, created_at, data)
async fn action_run_logs(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<ActionRunLogsQuery>,
) -> Result<Json<crate::db::RunLogSlice>, ApiError> {
    let limit = query.limit.unwrap_or(200).clamp(1, 5000);
    let slice = state
        .inner
        .db
        .load_run_logs(&id, query.before_created_at.as_deref(), limit)
        .map_err(ApiError::from)?;
    Ok(Json(slice))
}

async fn restart_action_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<crate::action::ActionRunSnapshot>, ApiError> {
    let old = state
        .inner
        .action_runs
        .get(&id, crate::action::LogInclusion::Full)
        .await?;
    let action_id = old.meta.action_id.clone();
    // 运行中的 run：先 stop 再启动（保持旧行为）。
    // 已停止/已失败的 run：直接基于同名 action 启动新 run，避免对不在内存的
    // run 调用 `stop` 报 `unknown action run`。前者负责"重启"，后者负责"再跑一次"。
    if old.meta.status == crate::action::ActionRunStatus::Running {
        let _ = state.inner.action_runs.stop(&id).await?;
        for _ in 0..20 {
            let current = state
                .inner
                .action_runs
                .get(&id, crate::action::LogInclusion::Full)
                .await?;
            if current.meta.status != crate::action::ActionRunStatus::Running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let action = {
        let config = state.inner.config.read().await;
        if let Some(action) = config
            .commands
            .iter()
            .find(|cmd| cmd.id == action_id)
            .cloned()
        {
            action
        } else {
            state
                .inner
                .term_grid
                .find_action(&config.term_grid_links, &action_id)?
                .ok_or_else(|| ApiError::not_found("action not found"))?
        }
    };
    Ok(Json(
        state
            .inner
            .action_runs
            .run(action, ActionRunRequest::default())
            .await?,
    ))
}

async fn list_pm2_processes(
    State(state): State<AppState>,
) -> Result<Json<Vec<crate::pm2::Pm2Process>>, ApiError> {
    Ok(Json(state.inner.pm2.list_processes().await?))
}

async fn create_pm2_process(
    State(state): State<AppState>,
    Json(req): Json<Pm2StartRequest>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(state.inner.pm2.start_process(req).await?))
}

async fn start_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state
            .inner
            .pm2
            .process_action(id, Pm2ProcessAction::Start)
            .await?,
    ))
}

async fn stop_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state
            .inner
            .pm2
            .process_action(id, Pm2ProcessAction::Stop)
            .await?,
    ))
}

async fn restart_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state
            .inner
            .pm2
            .process_action(id, Pm2ProcessAction::Restart)
            .await?,
    ))
}

async fn reload_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state
            .inner
            .pm2
            .process_action(id, Pm2ProcessAction::Reload)
            .await?,
    ))
}

async fn delete_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state
            .inner
            .pm2
            .process_action(id, Pm2ProcessAction::Delete)
            .await?,
    ))
}

async fn flush_pm2_logs(
    State(state): State<AppState>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(state.inner.pm2.flush_logs().await?))
}

async fn flush_pm2_process_logs(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(state.inner.pm2.flush_process_logs(id).await?))
}

async fn save_pm2(
    State(state): State<AppState>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(state.inner.pm2.save().await?))
}

async fn pm2_log_events(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Sse<impl Stream<Item = Result<Event, axum::Error>>>, ApiError> {
    let terminal_log_lines = state.inner.config.read().await.settings.terminal_log_lines;
    Ok(
        Sse::new(crate::pm2::log_stream(id, terminal_log_lines).await?).keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        ),
    )
}

async fn list_runs(
    State(state): State<AppState>,
    Query(query): Query<ListRunsQuery>,
) -> Result<Json<Vec<crate::db::RunRecord>>, ApiError> {
    let limit = query.limit.clamp(1, 500);
    let configured_log_lines = state.inner.config.read().await.settings.terminal_log_lines;
    let log_lines = effective_log_lines(configured_log_lines, query.log_lines);
    let db = state.inner.db.clone();
    let command_id = query.command_id.clone();
    let records =
        tokio::task::spawn_blocking(move || db.list_runs(command_id.as_deref(), limit, log_lines))
            .await??;
    Ok(Json(records))
}

async fn ingest_probe_event(
    State(state): State<AppState>,
    Json(req): Json<IngestProbeEventRequest>,
) -> Result<Json<ProbeEvent>, ApiError> {
    Ok(Json(state.inner.probe.ingest(req).await?))
}

async fn ingest_probe_events_batch(
    State(state): State<AppState>,
    Json(reqs): Json<Vec<IngestProbeEventRequest>>,
) -> Result<Json<Vec<ProbeEvent>>, ApiError> {
    Ok(Json(state.inner.probe.ingest_batch(reqs).await?))
}

async fn list_probe_events(
    State(state): State<AppState>,
    Query(query): Query<ListProbeEventsQuery>,
) -> Result<Json<Vec<ProbeEvent>>, ApiError> {
    let (filter, limit, offset) = query.into_filter()?;
    Ok(Json(state.inner.probe.query(&filter, limit, offset)?))
}

async fn get_probe_event(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ProbeEvent>, ApiError> {
    state
        .inner
        .probe
        .get(&id)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("probe event not found"))
}

async fn list_probe_apps(State(state): State<AppState>) -> Result<Json<Vec<String>>, ApiError> {
    Ok(Json(state.inner.probe.list_apps()?))
}

async fn list_probe_sessions(
    State(state): State<AppState>,
    Query(query): Query<ListProbeSessionsQuery>,
) -> Result<Json<Vec<crate::db::ProbeSessionSummary>>, ApiError> {
    Ok(Json(
        state.inner.probe.list_sessions(query.app_id.as_deref())?,
    ))
}

async fn create_session(
    State(state): State<AppState>,
    Json(req): Json<CreateSessionRequest>,
) -> Result<Json<crate::session::SessionMeta>, ApiError> {
    Ok(Json(state.inner.sessions.create(req).await?))
}

async fn list_sessions(State(state): State<AppState>) -> Json<Vec<crate::session::SessionMeta>> {
    Json(state.inner.sessions.list().await)
}

async fn send_session_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SendCommandRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.inner.sessions.send(&id, &req.command).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn set_session_env(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SetEnvRequest>,
) -> Result<Json<crate::session::SessionMeta>, ApiError> {
    Ok(Json(
        state
            .inner
            .sessions
            .set_env(&id, req.key, req.value)
            .await?,
    ))
}

async fn delete_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.inner.sessions.destroy(&id).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn not_found(message: &str) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.to_string(),
        }
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }
}

pub(crate) fn action_from_request(
    req: ActionDefinitionRequest,
    config: &AppConfig,
    existing: Option<&CommandDefinition>,
) -> Result<CommandDefinition, ApiError> {
    if req.name.trim().is_empty() {
        return Err(ApiError::bad_request("action name is required"));
    }
    if req.command.trim().is_empty() {
        return Err(ApiError::bad_request("shell command is required"));
    }
    let id = existing
        .map(|action| action.id.clone())
        .or(req.id)
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| generated_action_id(&req.name));
    if existing.is_none() && config.commands.iter().any(|cmd| cmd.id == id) {
        return Err(ApiError::bad_request("action id already exists"));
    }
    if let Some(existing) = existing {
        if config
            .commands
            .iter()
            .any(|cmd| cmd.id == id && cmd.id != existing.id)
        {
            return Err(ApiError::bad_request("action id already exists"));
        }
    }
    let existing = existing.cloned();
    let existing_user_credential_id = existing
        .as_ref()
        .and_then(|action| action.user_credential_id.clone());
    Ok(CommandDefinition {
        id,
        name: req.name.trim().to_string(),
        group: action_group_value(&req.group),
        action_type: req.action_type,
        description: existing
            .as_ref()
            .map(|action| action.description.clone())
            .unwrap_or_default(),
        cwd: req.cwd,
        env: req.env,
        env_file: req.env_file,
        env_files: Vec::new(),
        command: req.command,
        params: existing
            .as_ref()
            .map(|action| action.params.clone())
            .unwrap_or_default(),
        parser: existing
            .map(|action| action.parser)
            .unwrap_or(ParserDefinition::Raw),
        user_credential_id: existing_user_credential_id.clone(),
    })
}

fn generated_action_id(name: &str) -> String {
    let mut slug = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() { "action" } else { slug };
    format!(
        "{base}-{}",
        Uuid::new_v4().simple().to_string()[..8].to_string()
    )
}

fn action_group_value(group: &str) -> String {
    let group = group.trim();
    if group.is_empty() {
        "default".to_string()
    } else {
        group.to_string()
    }
}

fn action_group_name(command: &CommandDefinition) -> String {
    action_group_value(&command.group)
}

impl ApiError {
    fn bad_request(message: &str) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.to_string(),
        }
    }

    fn unauthorized(message: &str) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: message.to_string(),
        }
    }

    fn forbidden(message: &str) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: message.to_string(),
        }
    }
}

impl From<TgError> for ApiError {
    fn from(value: TgError) -> Self {
        let status = match &value {
            TgError::NotFound(_) => StatusCode::NOT_FOUND,
            TgError::Conflict(_) => StatusCode::CONFLICT,
            TgError::BadRequest(_) => StatusCode::BAD_REQUEST,
            // 读写 .tg、YAML 序列化等服务端故障：不是调用方的错，按 500 返回并落日志。
            TgError::Other(err) => {
                tracing::error!(error = %format!("{err:#}"), "term-grid operation failed");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        Self {
            status,
            message: value.to_string(),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(value: anyhow::Error) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: value.to_string(),
        }
    }
}

impl From<tokio::task::JoinError> for ApiError {
    fn from(value: tokio::task::JoinError) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: format!("background task failed: {value}"),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

// =============================================================================
// User credential management endpoints (POSIX only).
//
// These are intentionally platform-gated: on Windows the handlers below
// are compiled as 404 stubs so the router stays symmetric and the frontend
// can use the platform field to decide whether to render the UI at all.
// =============================================================================

#[derive(Debug, Serialize)]
struct CredentialView {
    id: String,
    username: String,
    display_name: Option<String>,
    last_verified_at: Option<u64>,
    /// True iff the underlying credential has a non-empty `password`.
    /// Always surfaced so the UI can render the eye toggle correctly.
    password_set: bool,
}

impl CredentialView {
    #[cfg(unix)]
    fn from_credential(c: &crate::credentials::Credential) -> Self {
        Self {
            id: c.id.clone(),
            username: c.username.clone(),
            display_name: c.display_name.clone(),
            last_verified_at: c.last_verified_at,
            password_set: !c.password.is_empty(),
        }
    }
}

#[derive(Debug, Serialize)]
struct UsersListResponse {
    credentials: Vec<CredentialView>,
}

#[cfg(unix)]
#[derive(Debug, Deserialize)]
struct CredentialInput {
    id: String,
    username: String,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
}

#[cfg(unix)]
impl CredentialInput {
    fn into_credential(self, existing_password: Option<String>) -> crate::credentials::Credential {
        let password = self
            .password
            .unwrap_or_else(|| existing_password.unwrap_or_default());
        crate::credentials::Credential {
            id: self.id,
            username: self.username,
            password,
            display_name: self.display_name,
            last_verified_at: None,
        }
    }
}

#[cfg(unix)]
#[derive(Debug, Deserialize)]
struct UsersPutRequest {
    credentials: Vec<CredentialInput>,
}

#[cfg(unix)]
#[derive(Debug, Deserialize)]
struct UserVerifyRequest {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    username: Option<String>,
    password: String,
}

#[derive(Debug, Serialize)]
struct PlatformInfo {
    platform: &'static str,
    runtime_uid: u32,
}

#[cfg(unix)]
async fn get_users(State(state): State<AppState>) -> Result<Json<UsersListResponse>, ApiError> {
    let guard = state.inner.credentials.read().await;
    let file = guard.as_ref();
    let credentials = match file {
        Some(f) => f
            .credentials
            .iter()
            .map(CredentialView::from_credential)
            .collect(),
        None => Vec::new(),
    };
    Ok(Json(UsersListResponse { credentials }))
}

#[cfg(not(unix))]
async fn get_users() -> Result<Json<UsersListResponse>, ApiError> {
    Err(ApiError::not_found(
        "credentials are not supported on this platform",
    ))
}

#[cfg(unix)]
async fn put_users(
    State(state): State<AppState>,
    Json(req): Json<UsersPutRequest>,
) -> Result<Json<UsersListResponse>, ApiError> {
    if !req.credentials.is_empty() && unsafe { libc::geteuid() } != 0 {
        return Err(ApiError::forbidden(
            "aione must run as root to configure user credentials",
        ));
    }

    // Snapshot the on-file credentials once so the validator can tell
    // "edit existing entry, keep its password" from "brand new entry,
    // must supply a password".
    let (existing_ids, existing_pw) = {
        let guard = state.inner.credentials.read().await;
        let mut ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut pws: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        if let Some(file) = guard.as_ref() {
            for c in &file.credentials {
                ids.insert(c.id.clone());
                pws.insert(c.id.clone(), c.password.clone());
            }
        }
        (ids, pws)
    };

    crate::credentials::validate_credentials(
        &req.credentials
            .iter()
            .map(|c| crate::credentials::Credential {
                id: c.id.clone(),
                username: c.username.clone(),
                password: c.password.clone().unwrap_or_default(),
                display_name: c.display_name.clone(),
                last_verified_at: None,
            })
            .collect::<Vec<_>>(),
        &existing_ids,
    )
    .map_err(|err| ApiError::bad_request(&err.to_string()))?;

    // `existing_pw` carries the previously stored passwords for any ids
    // that omitted one in this PUT body — see `CredentialInput::into_credential`.

    let mut new_file = crate::credentials::CredentialsFile {
        version: crate::credentials::CREDENTIALS_FILE_VERSION,
        credentials: req
            .credentials
            .into_iter()
            .map(|c| {
                let existing = existing_pw.get(&c.id).cloned();
                c.into_credential(existing)
            })
            .collect(),
    };
    new_file.sanitise_for_update();
    new_file
        .save(&state.inner.credentials_path)
        .map_err(|err| {
            tracing::warn!(error = %err, "failed to persist credentials file");
            ApiError::bad_request(&err.to_string())
        })?;

    let view: Vec<CredentialView> = new_file
        .credentials
        .iter()
        .map(CredentialView::from_credential)
        .collect();
    let mut guard = state.inner.credentials.write().await;
    *guard = Some(new_file);
    Ok(Json(UsersListResponse { credentials: view }))
}

#[cfg(not(unix))]
async fn put_users() -> Result<Json<UsersListResponse>, ApiError> {
    Err(ApiError::not_found(
        "credentials are not supported on this platform",
    ))
}

#[cfg(unix)]
async fn delete_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut guard = state.inner.credentials.write().await;
    let file = guard
        .as_mut()
        .ok_or_else(|| ApiError::not_found("credentials file not loaded"))?;
    if !file.remove(&id) {
        return Err(ApiError::not_found("credential not found"));
    }
    file.save(&state.inner.credentials_path).map_err(|err| {
        tracing::warn!(error = %err, "failed to persist credentials file");
        ApiError::bad_request(&err.to_string())
    })?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

#[cfg(not(unix))]
async fn delete_user(
    _state: State<AppState>,
    _id: Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    Err(ApiError::not_found(
        "credentials are not supported on this platform",
    ))
}

#[cfg(unix)]
async fn verify_user(
    State(state): State<AppState>,
    Json(req): Json<UserVerifyRequest>,
) -> Result<Json<crate::credentials::VerifyResult>, ApiError> {
    let (id_for_mark, username) = match (req.id.as_deref(), req.username.as_deref()) {
        (Some(id), _) => {
            // Resolve id -> username from the in-memory copy. If the id is
            // unknown (e.g. the caller is verifying a draft that has not
            // been saved yet) fall back to the explicit `username` field
            // rather than rejecting outright — that lets the UI surface a
            // concrete reason (`su: authentication failure`) instead of a
            // generic "credential not found".
            let guard = state.inner.credentials.read().await;
            let resolved = guard
                .as_ref()
                .and_then(|file| file.find(id).map(|c| c.username.clone()));
            match resolved {
                Some(uname) => (Some(id.to_string()), uname),
                None => match req.username.as_deref() {
                    Some(user) => (None, user.to_string()),
                    None => return Err(ApiError::not_found("credential not found")),
                },
            }
        }
        (None, Some(user)) => (None, user.to_string()),
        (None, None) => {
            return Err(ApiError::bad_request(
                "verify request requires either `id` or `username`",
            ))
        }
    };

    let result = crate::credentials::verify_credential(&username, &req.password).await;

    if result.ok {
        if let Some(id) = id_for_mark.as_deref() {
            let mut guard = state.inner.credentials.write().await;
            if let Some(file) = guard.as_mut() {
                file.mark_verified(
                    id,
                    result
                        .verified_at
                        .unwrap_or_else(crate::credentials::unix_now_secs),
                );
                let _ = file.save(&state.inner.credentials_path);
            }
        }
    }
    Ok(Json(result))
}

#[cfg(not(unix))]
async fn verify_user(
    _state: State<AppState>,
) -> Result<Json<crate::credentials::VerifyResult>, ApiError> {
    Err(ApiError::not_found(
        "credentials are not supported on this platform",
    ))
}

async fn get_platform(State(state): State<AppState>) -> Json<PlatformInfo> {
    let (platform, uid) = platform_info(&state);
    Json(PlatformInfo {
        platform,
        runtime_uid: uid,
    })
}

#[cfg(unix)]
fn platform_info(_state: &AppState) -> (&'static str, u32) {
    let platform = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unix"
    };
    let uid = unsafe { libc::geteuid() } as u32;
    (platform, uid)
}

#[cfg(not(unix))]
fn platform_info(_state: &AppState) -> (&'static str, u32) {
    ("windows", 0)
}

// ---------------- Coding Tools: 本地工具 ----------------

async fn list_tools(State(_state): State<AppState>) -> Json<Vec<crate::tools::ToolDescriptor>> {
    Json(crate::tools::list_tools())
}

async fn list_local_processes_handler(
    State(_state): State<AppState>,
) -> Result<Json<Vec<crate::tools::LocalProcess>>, ApiError> {
    match crate::tools::list_local_processes().await {
        Ok(entries) => Ok(Json(entries)),
        Err(err) => {
            tracing::warn!(error = %err, "failed to list local processes");
            Err(err.into())
        }
    }
}

async fn stop_local_process_handler(
    State(_state): State<AppState>,
    Path(pid): Path<u32>,
    Json(req): Json<crate::tools::StopProcessRequest>,
) -> Result<Json<crate::tools::StopProcessResult>, ApiError> {
    match crate::tools::stop_process(pid, req).await {
        Ok(result) => Ok(Json(result)),
        Err(err) => {
            tracing::warn!(pid, error = %err, "failed to stop process");
            Err(err.into())
        }
    }
}

async fn run_sql_query_handler(
    State(state): State<AppState>,
    Json(req): Json<crate::tools::SqlQueryRequest>,
) -> Result<Json<crate::db::SqlQueryResult>, ApiError> {
    match crate::tools::run_sql_query(state.inner.db.clone(), req).await {
        Ok(result) => Ok(Json(result)),
        Err(err) => Err(err.into()),
    }
}

/// 「内网穿透」创建请求。`provider` 目前只接受 `localtunnel`（白名单校验见
/// `validate_intranet_tunnel_provider`），预留字段是为了未来 ngrok/frp 等
/// 扩展时前端只需多传一个值，不需要改请求结构。
#[derive(Debug, Deserialize)]
struct CreateIntranetTunnelRequest {
    name: String,
    #[serde(default = "default_intranet_tunnel_provider")]
    provider: String,
    forward_host: String,
    port: u16,
    #[serde(default)]
    subdomain: Option<String>,
    #[serde(default)]
    auto_start: bool,
}

fn default_intranet_tunnel_provider() -> String {
    "localtunnel".to_string()
}

/// 当前支持的内网穿透实现方式白名单。新增方式时只改这一处 + `IntranetTunnelManager`
/// 里的 match 分支，不需要动表结构（`provider` 是自由文本列）。
const INTRANET_TUNNEL_PROVIDERS: &[&str] = &["localtunnel"];

fn validate_intranet_tunnel_provider(provider: &str) -> Result<(), ApiError> {
    if INTRANET_TUNNEL_PROVIDERS.contains(&provider) {
        Ok(())
    } else {
        Err(ApiError::bad_request(&format!(
            "不支持的内网穿透方式：{provider}，目前仅支持：{}",
            INTRANET_TUNNEL_PROVIDERS.join(", ")
        )))
    }
}

async fn list_intranet_tunnels(
    State(state): State<AppState>,
) -> Result<Json<Vec<crate::db::IntranetTunnelRecord>>, ApiError> {
    let db = state.inner.db.clone();
    let entries = tokio::task::spawn_blocking(move || db.list_intranet_tunnels()).await??;
    Ok(Json(entries))
}

async fn create_intranet_tunnel(
    State(state): State<AppState>,
    Json(req): Json<CreateIntranetTunnelRequest>,
) -> Result<Json<crate::db::IntranetTunnelRecord>, ApiError> {
    validate_intranet_tunnel_provider(&req.provider)?;
    if req.name.trim().is_empty() {
        return Err(ApiError::bad_request("名称不能为空"));
    }
    if req.forward_host.trim().is_empty() {
        return Err(ApiError::bad_request("转发 IP 不能为空"));
    }
    // 手动隧道首次创建：binding_key 由后端生成，"启动"续绑定时复用同一个 key。
    let binding_key = Uuid::new_v4().to_string();
    let record = state
        .inner
        .intranet_tunnels
        .start_manual(
            &binding_key,
            &req.provider,
            req.name.trim(),
            req.forward_host.trim(),
            req.port,
            req.subdomain.as_deref(),
            req.auto_start,
        )
        .await?;
    Ok(Json(record))
}

/// 「内网穿透」编辑请求。不含 `provider`——编辑不允许更换实现方式，字段和
/// 校验规则与 `CreateIntranetTunnelRequest` 保持一致。
#[derive(Debug, Deserialize)]
struct UpdateIntranetTunnelRequest {
    name: String,
    forward_host: String,
    port: u16,
    #[serde(default)]
    subdomain: Option<String>,
    #[serde(default)]
    auto_start: bool,
}

/// 只允许编辑 `source = manual` 且当前处于 `stopped`/`error`（即"可以点启动"）
/// 的记录：`forward_host`/`port`/`subdomain` 不会推送给一个正在跑的 lt 子
/// 进程，运行中/启动中允许编辑会让卡片展示的配置和进程实际转发目标不一致。
async fn update_intranet_tunnel(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateIntranetTunnelRequest>,
) -> Result<Json<crate::db::IntranetTunnelRecord>, ApiError> {
    let db = state.inner.db.clone();
    let lookup_id = id.clone();
    let row = tokio::task::spawn_blocking(move || db.get_intranet_tunnel(&lookup_id))
        .await??
        .ok_or_else(|| ApiError::not_found("intranet tunnel not found"))?;

    if row.source != "manual" {
        return Err(ApiError::bad_request("仅手动创建的记录支持编辑"));
    }
    if !matches!(
        row.status,
        crate::db::IntranetTunnelStatus::Stopped | crate::db::IntranetTunnelStatus::Error
    ) {
        return Err(ApiError::bad_request(
            "运行中/启动中时不可编辑，请先停止后再编辑",
        ));
    }
    if req.name.trim().is_empty() {
        return Err(ApiError::bad_request("名称不能为空"));
    }
    if req.forward_host.trim().is_empty() {
        return Err(ApiError::bad_request("转发 IP 不能为空"));
    }

    let db = state.inner.db.clone();
    let (name, forward_host, port, subdomain, auto_start) = (
        req.name.trim().to_string(),
        req.forward_host.trim().to_string(),
        req.port,
        req.subdomain.clone(),
        req.auto_start,
    );
    let update_id = id.clone();
    tokio::task::spawn_blocking(move || {
        db.update_intranet_tunnel_fields(
            &update_id,
            &name,
            &forward_host,
            port,
            subdomain.as_deref(),
            auto_start,
        )
    })
    .await??;

    let db = state.inner.db.clone();
    let updated = tokio::task::spawn_blocking(move || db.get_intranet_tunnel(&id))
        .await??
        .ok_or_else(|| ApiError::not_found("intranet tunnel not found"))?;
    Ok(Json(updated))
}

/// 该 binding_key 当前最新一行（`created_at` 最大者）。action/pm2 来源"启动"
/// 会新增一行历史（`open_intranet_tunnel_attempt` 的续绑定语义），原 `id`
/// 对应的行不会被更新，所以这里按 binding_key 重新定位最新状态，而不是直接
/// 用调用方传入的旧 `id` 重新查询。
async fn latest_intranet_tunnel_by_binding_key(
    state: &AppState,
    binding_key: &str,
) -> Result<crate::db::IntranetTunnelRecord, ApiError> {
    let db = state.inner.db.clone();
    let entries = tokio::task::spawn_blocking(move || db.list_intranet_tunnels()).await??;
    entries
        .into_iter()
        .filter(|r| r.binding_key == binding_key)
        .max_by(|a, b| a.created_at.cmp(&b.created_at))
        .ok_or_else(|| ApiError::not_found("intranet tunnel not found"))
}

async fn start_intranet_tunnel(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<crate::db::IntranetTunnelRecord>, ApiError> {
    let db = state.inner.db.clone();
    let lookup_id = id.clone();
    let row = tokio::task::spawn_blocking(move || db.get_intranet_tunnel(&lookup_id))
        .await??
        .ok_or_else(|| ApiError::not_found("intranet tunnel not found"))?;

    match row.source.as_str() {
        "manual" => {
            let record = state
                .inner
                .intranet_tunnels
                .start_manual(
                    &row.binding_key,
                    &row.provider,
                    &row.name,
                    &row.forward_host,
                    row.port,
                    row.subdomain.as_deref(),
                    row.auto_start,
                )
                .await?;
            Ok(Json(record))
        }
        "action" | "pm2" => {
            let target_kind = row
                .target_kind
                .clone()
                .ok_or_else(|| ApiError::bad_request("记录缺少 target_kind"))?;
            let target_id = row
                .target_id
                .clone()
                .ok_or_else(|| ApiError::bad_request("记录缺少 target_id"))?;
            // 与旧 Ports 面板 `PUT /api/port-tunnels/...` 走同一个函数，两个入口
            // 永远操作同一份 port_tunnels / active 状态，不会出现状态分裂。
            // `auto_start` 沿用历史记录里最近一次落库的值，避免"从内网穿透列表
            // 手动点启动"这个动作意外把端口设置里的自动启动开关悄悄改掉。
            let info = state
                .inner
                .ports
                .set_tunnel_wait(
                    &target_kind,
                    &target_id,
                    row.port,
                    row.subdomain.clone(),
                    row.auto_start,
                )
                .await?;
            if info.status == crate::tunnel::TunnelStatus::Error {
                return Err(ApiError::bad_request(
                    info.error.as_deref().unwrap_or("分配动态域名失败"),
                ));
            }
            let updated = latest_intranet_tunnel_by_binding_key(&state, &row.binding_key).await?;
            Ok(Json(updated))
        }
        other => Err(ApiError::bad_request(&format!("未知的来源：{other}"))),
    }
}

async fn stop_intranet_tunnel(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<crate::db::IntranetTunnelRecord>, ApiError> {
    let db = state.inner.db.clone();
    let lookup_id = id.clone();
    let row = tokio::task::spawn_blocking(move || db.get_intranet_tunnel(&lookup_id))
        .await??
        .ok_or_else(|| ApiError::not_found("intranet tunnel not found"))?;

    match row.source.as_str() {
        "manual" => {
            state
                .inner
                .intranet_tunnels
                .stop_manual(&row.binding_key)
                .await?;
        }
        "action" | "pm2" => {
            let target_kind = row
                .target_kind
                .clone()
                .ok_or_else(|| ApiError::bad_request("记录缺少 target_kind"))?;
            let target_id = row
                .target_id
                .clone()
                .ok_or_else(|| ApiError::bad_request("记录缺少 target_id"))?;
            // 项目现状没有更细粒度的 disable 路径，"停止"在语义上等于"删配置"，
            // 与旧 Ports 面板的"移除隧道"是同一个操作。
            state
                .inner
                .ports
                .remove_tunnel(&target_kind, &target_id, row.port)
                .await?;
        }
        other => return Err(ApiError::bad_request(&format!("未知的来源：{other}"))),
    }

    let db = state.inner.db.clone();
    let updated = tokio::task::spawn_blocking(move || db.get_intranet_tunnel(&id))
        .await??
        .ok_or_else(|| ApiError::not_found("intranet tunnel not found"))?;
    Ok(Json(updated))
}

async fn delete_intranet_tunnel(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let db = state.inner.db.clone();
    let lookup_id = id.clone();
    let row = tokio::task::spawn_blocking(move || db.get_intranet_tunnel(&lookup_id))
        .await??
        .ok_or_else(|| ApiError::not_found("intranet tunnel not found"))?;

    // 若这行恰好是该 binding_key 当前 starting/running 的那行，删除前先执行
    // 等价于"停止"的动作，避免出现"面板看不到了但 lt 进程还活着"的悬空态。
    if matches!(
        row.status,
        crate::db::IntranetTunnelStatus::Starting | crate::db::IntranetTunnelStatus::Running
    ) {
        match row.source.as_str() {
            "manual" => {
                state
                    .inner
                    .intranet_tunnels
                    .stop_manual(&row.binding_key)
                    .await?;
            }
            "action" | "pm2" => {
                if let (Some(target_kind), Some(target_id)) =
                    (row.target_kind.clone(), row.target_id.clone())
                {
                    state
                        .inner
                        .ports
                        .remove_tunnel(&target_kind, &target_id, row.port)
                        .await?;
                }
            }
            _ => {}
        }
    }

    let db = state.inner.db.clone();
    tokio::task::spawn_blocking(move || db.delete_intranet_tunnel(&id)).await??;
    Ok(Json(serde_json::json!({ "ok": true })))
}
