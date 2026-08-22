use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub mod diagnostics;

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
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::RwLock;
use tower_http::cors::{AllowOrigin, CorsLayer};
use uuid::Uuid;

use crate::action::{ActionRunManager, ActionRunRequest};
use crate::command::{run_defined_command, RunRequest};
use crate::config::{self, ActionType, AppConfig, AppSettings, CommandDefinition, ParserDefinition, Paths};
use crate::db::{Database, ProbeEvent, ProbeEventFilter};
use crate::pm2::{Pm2ProcessAction, Pm2StartRequest};
use crate::probe::{IngestProbeEventRequest, ProbeEventManager};
use crate::session::{CreateSessionRequest, SendCommandRequest, SessionManager, SetEnvRequest};
use crate::term_grid::TermGridLinkSummary;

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
    pub sessions: SessionManager,
    pub action_runs: ActionRunManager,
    pub probe: ProbeEventManager,
    pub pm2: crate::pm2::Pm2Manager,
    pub term_grid: crate::term_grid::TermGridManager,
    pub runs: crate::runs_event::RunsManager,
    pub auth: AuthSettings,
    /// Centralized per-task heartbeat registry used by
    /// `GET /api/diagnostics/background`. See `diagnostics::Heartbeats`.
    pub heartbeats: Arc<diagnostics::Heartbeats>,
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
    group: Option<String>,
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

fn effective_log_lines(configured: usize, requested: Option<usize>) -> usize {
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

#[derive(Debug, Deserialize)]
pub struct ProbeEventsStreamQuery {
    app_id: Option<String>,
    session_id: Option<String>,
    #[serde(rename = "type")]
    event_type: Option<String>,
    level: Option<String>,
}

impl ProbeEventsStreamQuery {
    fn matches(&self, event: &ProbeEvent) -> bool {
        self.app_id.as_deref().is_none_or(|v| v == event.app_id)
            && self
                .session_id
                .as_deref()
                .is_none_or(|v| v == event.session_id)
            && self
                .event_type
                .as_deref()
                .is_none_or(|v| v == event.event_type)
            && self.level.as_deref().is_none_or(|v| Some(v) == event.level.as_deref())
    }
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
        let heartbeats = diagnostics::Heartbeats::new();
        let sessions = SessionManager::new(db.clone());
        let probe = ProbeEventManager::new(db.clone());
        let pm2_interval = config.settings.pm2_poll_interval_secs.max(1);
        let term_grid_interval = config.settings.term_grid_poll_interval_secs.max(1);
        // Probe cleanup runs on its own 30s loop (was previously inside
        // the hourly `cleanup` loop in main::serve). Hardcoded for now;
        // configurable later via AppSettings if needed.
        let probe_interval: u64 = 30;
        let probe_retention = config.settings.probe_retention_days;
        let pm2 = crate::pm2::Pm2Manager::with_poll_interval(
            pm2_interval,
            Arc::clone(&heartbeats),
        );
        let runs = crate::runs_event::RunsManager::new();
        let action_runs = ActionRunManager::with_runs_sender(
            db.clone(),
            crate::action::LogRetention {
                lines: config.settings.terminal_log_lines,
                bytes_per_line: config.settings.terminal_log_bytes_per_line,
                bytes_per_run: config.settings.terminal_log_bytes_per_run,
                list_lines: config.settings.terminal_log_list_lines,
            },
            runs.sender_clone(),
        );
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
        Ok(Self {
            inner: Arc::new(AppStateInner {
                paths,
                config: config_lock,
                db,
                sessions,
                action_runs,
                probe,
                pm2,
                term_grid,
                runs,
                auth,
                heartbeats,
                sampler,
                credentials,
                credentials_path,
            }),
        })
    }

    pub async fn shutdown(&self) {
        self.inner.action_runs.stop_all().await;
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
        .route("/api/term-grid/actions", get(list_term_grid_actions))
        .route("/api/term-grid/actions/stream", get(term_grid_actions_stream))
        .route("/api/term-grid/actions/:id/run", post(run_term_grid_action))
        .route("/api/auto-start", get(list_auto_start))
        .route(
            "/api/auto-start/:target_kind/:target_id",
            axum::routing::put(set_auto_start),
        )
        .route("/api/action-runs", get(list_action_runs))
        .route("/api/action-runs/:id", get(get_action_run))
        .route("/api/action-runs/:id/stop", post(stop_action_run))
        .route("/api/action-runs/:id/restart", post(restart_action_run))
        .route(
            "/api/action-runs/:id/clear-logs",
            post(clear_action_run_logs),
        )
        .route("/api/action-runs/:id/events", get(action_run_events))
        .route("/api/action-runs/stream", get(action_runs_stream))
        .route(
            "/api/pm2/processes",
            get(list_pm2_processes).post(create_pm2_process),
        )
        .route("/api/pm2/processes/stream", get(pm2_processes_stream))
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
        .route("/api/runs/stream", get(runs_stream))
        .route("/api/sessions", get(list_sessions).post(create_session))
        .route("/api/sessions/:id/send", post(send_session_command))
        .route("/api/sessions/:id/env", post(set_session_env))
        .route("/api/sessions/:id/events", get(session_events))
        .route("/api/sessions/:id", delete(delete_session))
        .route("/api/probe/events", get(list_probe_events))
        .route("/api/probe/events/stream", get(probe_events_stream))
        .route("/api/probe/events/:id", get(get_probe_event))
        .route("/api/probe/apps", get(list_probe_apps))
        .route("/api/probe/sessions", get(list_probe_sessions))
        .route("/api/settings/users", get(get_users).put(put_users))
        .route("/api/settings/users/verify", post(verify_user))
        .route("/api/settings/users/:id", delete(delete_user))
        .route("/api/settings/platform", get(get_platform))
        .layer(middleware::from_fn_with_state(state.clone(), require_auth));

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::mirror_request())
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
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
        .route(
            "/api/diagnostics",
            get(diagnostics::snapshot_handler),
        )
        .route(
            "/api/diagnostics/history",
            get(diagnostics::history_handler),
        )
        .route(
            "/api/diagnostics/background",
            get(diagnostics::background_handler),
        )
        .layer(cors)
        .with_state(state.clone())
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
        [(CONTENT_TYPE, HeaderValue::from_static("text/markdown; charset=utf-8"))],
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
        config::save_config(&state.inner.paths.config, &config)?;
        config.settings.clone()
    };
    state
        .inner
        .action_runs
        .update_log_settings(crate::action::LogRetention {
            lines: settings.terminal_log_lines,
            bytes_per_line: settings.terminal_log_bytes_per_line,
            bytes_per_run: settings.terminal_log_bytes_per_run,
            list_lines: settings.terminal_log_list_lines,
        })
        .await;
    Ok(Json(settings))
}

async fn list_commands(
    State(state): State<AppState>,
    Query(query): Query<ListCommandsQuery>,
) -> Json<Vec<CommandDefinition>> {
    let config = state.inner.config.read().await;
    let commands = config
        .commands
        .iter()
        .filter(|cmd| {
            query
                .group
                .as_ref()
                .map_or(true, |group| &cmd.group == group)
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
        parsed: run.parsed.clone(),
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
        let _ = state.inner.db.delete_auto_start_entries_for_target(action_id)?;
    }
    state.inner.term_grid.notify_link_removed(&id);
    Ok(Json(json!({ "ok": true })))
}

async fn list_term_grid_actions(State(state): State<AppState>) -> Json<Vec<CommandDefinition>> {
    let config = state.inner.config.read().await;
    Json(state.inner.term_grid.actions_for_links(&config.term_grid_links))
}

async fn term_grid_actions_stream(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    // Same subscribe-then-snapshot ordering as action_runs_stream / pm2_stream.
    let mut rx = state.inner.term_grid.subscribe();
    let snapshot = state.inner.term_grid.snapshot_actions().await;
    let stream = async_stream::stream! {
        match serde_json::to_string(&snapshot) {
            Ok(payload) => {
                let evt = Event::default().event("snapshot").data(payload);
                yield Ok::<_, axum::Error>(evt);
            }
            Err(err) => {
                tracing::warn!(error = %err, "term-grid actions stream snapshot serialize failed");
            }
        }
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let sse_event = Event::default()
                        .event("delta")
                        .json_data(event)
                        .unwrap_or_else(|_| Event::default().event("delta").data("{}"));
                    yield Ok::<_, axum::Error>(sse_event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "term-grid actions stream broadcast lagged");
                    continue;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    )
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
}

/// Parse an RFC3339 `before_created_at` cursor into a `DateTime<Utc>`.
/// Invalid values fall back to `None` so a bad cursor simply returns the
/// trailing slice instead of an error.
fn parse_before_created_at(raw: Option<&str>) -> anyhow::Result<Option<chrono::DateTime<chrono::Utc>>> {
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
    Json(state.inner.action_runs.list(inclusion).await)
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
    let before_created_at = parse_before_created_at(query.before_created_at.as_deref())
        .map_err(ApiError::from)?;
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

async fn action_run_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<Event, axum::Error>>>, ApiError> {
    let mut rx = state.inner.action_runs.subscribe(&id).await?;
    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let terminal = event
                        .status
                        .as_ref()
                        .is_some_and(crate::action::ActionRunStatus::is_terminal);
                    let sse_event = Event::default()
                        .json_data(event)
                        .unwrap_or_else(|_| Event::default().data("{}"));
                    yield Ok::<_, axum::Error>(sse_event);
                    if terminal {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}

async fn action_runs_stream(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    // Per spec-delta (Requirement: 服务端 push snapshot — Scenario: subscribe 与 snapshot 的顺序):
    // we MUST grab the receiver first, *then* emit the snapshot. The reverse order
    // would let an event fire between snapshot emission and subscribe, and that
    // event would be lost because no one was listening yet.
    let mut rx = state.inner.action_runs.subscribe_all();
    // Snapshot payload 用 Tail(terminal_log_list_lines) 截断，避免长日志
    // run 在 stream 首帧就向客户端推送几百 MB；前端 cache 里只看到每个
    // run 的尾部 tail，需要更多日志时再走 GET /api/action-runs/:id。
    let snapshot_inclusion = {
        let list_lines = state
            .inner
            .config
            .read()
            .await
            .settings
            .terminal_log_list_lines
            .max(1);
        crate::action::LogInclusion::Tail(list_lines)
    };
    let snapshot = state.inner.action_runs.list(snapshot_inclusion).await;
    // 周期性 heartbeat 间隔。1 足够分钟级 UI 刷新且开销低；上限定为 30s 以
    // 保证秒级进度（如 `已运行 1 分` -> `已运行 2 分`）不会超过 30s 才更新。
    let heartbeat_interval = Duration::from_secs(5);
    let stream = async_stream::stream! {
        // Snapshot frame first — mirrors GET /api/action-runs with
        // Tail(terminal_log_list_lines) so the frontend can call
        // setQueryData unchanged but the payload stays bounded.
        match serde_json::to_string(&snapshot) {
            Ok(payload) => {
                let evt = Event::default()
                    .event("snapshot")
                    .data(payload);
                yield Ok::<_, axum::Error>(evt);
            }
            Err(err) => {
                tracing::warn!(error = %err, "action-runs stream snapshot serialize failed");
            }
        }

        // 优先从广播通道接收 delta 事件；每隔 `heartbeat_interval` 拉一次运行
        // 中 run 的最新 uptime，让前端 "已运行 X" 标签可以实时刷新而不依赖
        // 本地 setInterval。`tokio::select!` 同时监听两个分支，第一个完成
        // 即 yield，保持 SSE 顺序。
        let mut ticker = tokio::time::interval(heartbeat_interval);
        // `interval` 默认立即触发一次；这里我们不需要这次触发，交给后续
        // delta 分支收尾。
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;

        loop {
            tokio::select! {
                biased;
                recv = rx.recv() => {
                    match recv {
                        Ok(event) => {
                            let sse_event = Event::default()
                                .event("delta")
                                .json_data(event)
                                .unwrap_or_else(|_| Event::default().event("delta").data("{}"));
                            yield Ok::<_, axum::Error>(sse_event);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            // Three-defence layer 1: lagged send — main business is not
                            // affected, the next snapshot via reconnect will reconcile.
                            tracing::warn!(skipped, "action-runs stream broadcast lagged");
                            continue;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = ticker.tick() => {
                    // 拉取所有 running run 的最新 uptime 并 push 为 delta 帧
                    // `{ kind: 'running_tick', ... }`。前端通过 kind 判别，
                    // 直接 merge 到现有 cache（保留 logs 不变）。
                    let heartbeats = state.inner.action_runs.running_heartbeat().await;
                    if heartbeats.is_empty() {
                        continue;
                    }
                    for heartbeat in heartbeats {
                        let payload = serde_json::json!({
                            "kind": "running_tick",
                            "run_id": heartbeat.run_id,
                            "action_id": heartbeat.action_id,
                            "status": heartbeat.status,
                            "started_at": heartbeat.started_at,
                            "finished_at": heartbeat.finished_at,
                            "uptime_secs": heartbeat.uptime_secs,
                        });
                        match serde_json::to_string(&payload) {
                            Ok(text) => {
                                let evt = Event::default().event("delta").data(text);
                                yield Ok::<_, axum::Error>(evt);
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "action-runs heartbeat serialize failed");
                            }
                        }
                    }
                }
            }
        }
    };
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    )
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
        state.inner.pm2.process_action(id, Pm2ProcessAction::Start).await?,
    ))
}

async fn stop_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state.inner.pm2.process_action(id, Pm2ProcessAction::Stop).await?,
    ))
}

async fn restart_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state.inner.pm2.process_action(id, Pm2ProcessAction::Restart).await?,
    ))
}

async fn reload_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state.inner.pm2.process_action(id, Pm2ProcessAction::Reload).await?,
    ))
}

async fn delete_pm2_process(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::pm2::Pm2CommandResponse>, ApiError> {
    Ok(Json(
        state.inner.pm2.process_action(id, Pm2ProcessAction::Delete).await?,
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

async fn pm2_processes_stream(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    // Mirror of action_runs_stream: subscribe FIRST, then emit snapshot, per
    // spec-delta scenario 'subscribe 与 snapshot 的顺序' to avoid the lost
    // event between snapshot emit and subscribe.
    let mut rx = state.inner.pm2.subscribe();
    let snapshot = state.inner.pm2.list_processes().await.unwrap_or_default();
    let stream = async_stream::stream! {
        match serde_json::to_string(&snapshot) {
            Ok(payload) => {
                let evt = Event::default().event("snapshot").data(payload);
                yield Ok::<_, axum::Error>(evt);
            }
            Err(err) => {
                tracing::warn!(error = %err, "pm2 stream snapshot serialize failed");
            }
        }
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let sse_event = Event::default()
                        .event("delta")
                        .json_data(event)
                        .unwrap_or_else(|_| Event::default().event("delta").data("{}"));
                    yield Ok::<_, axum::Error>(sse_event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "pm2 stream broadcast lagged");
                    continue;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    )
}

async fn pm2_log_events(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Sse<impl Stream<Item = Result<Event, axum::Error>>>, ApiError> {
    let terminal_log_lines = state.inner.config.read().await.settings.terminal_log_lines;
    Ok(Sse::new(crate::pm2::log_stream(id, terminal_log_lines).await?).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}

async fn list_runs(
    State(state): State<AppState>,
    Query(query): Query<ListRunsQuery>,
) -> Result<Json<Vec<crate::db::RunRecord>>, ApiError> {
    let limit = query.limit.clamp(1, 500);
    let configured_log_lines = state.inner.config.read().await.settings.terminal_log_lines;
    let log_lines = effective_log_lines(configured_log_lines, query.log_lines);
    Ok(Json(
        state
            .inner
            .db
            .list_runs(query.command_id.as_deref(), limit, log_lines)?,
    ))
}

async fn runs_stream(
    State(state): State<AppState>,
    Query(query): Query<ListRunsQuery>,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    // Same subscribe-then-snapshot ordering as the other streams. The snapshot
    // payload mirrors GET /api/runs (limit 200) and honors the same log-line
    // cap as the regular history query.
    let mut rx = state.inner.runs.subscribe();
    let configured_log_lines = state.inner.config.read().await.settings.terminal_log_lines;
    let log_lines = effective_log_lines(configured_log_lines, query.log_lines);
    let snapshot = state
        .inner
        .db
        .list_runs(query.command_id.as_deref(), 200, log_lines)
        .unwrap_or_default();
    let stream = async_stream::stream! {
        match serde_json::to_string(&snapshot) {
            Ok(payload) => {
                let evt = Event::default().event("snapshot").data(payload);
                yield Ok::<_, axum::Error>(evt);
            }
            Err(err) => {
                tracing::warn!(error = %err, "runs stream snapshot serialize failed");
            }
        }
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let sse_event = Event::default()
                        .event("delta")
                        .json_data(event)
                        .unwrap_or_else(|_| Event::default().event("delta").data("{}"));
                    yield Ok::<_, axum::Error>(sse_event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "runs stream broadcast lagged");
                    continue;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    )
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

async fn probe_events_stream(
    State(state): State<AppState>,
    Query(query): Query<ProbeEventsStreamQuery>,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    let mut rx = state.inner.probe.subscribe();
    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if !query.matches(&event) {
                        continue;
                    }
                    let sse_event = Event::default()
                        .json_data(event)
                        .unwrap_or_else(|_| Event::default().data("{}"));
                    yield Ok::<_, axum::Error>(sse_event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    )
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

async fn session_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<Event, axum::Error>>>, ApiError> {
    let mut rx = state.inner.sessions.subscribe(&id).await?;
    let stream = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let sse_event = Event::default()
                        .json_data(event)
                        .unwrap_or_else(|_| Event::default().data("{}"));
                    yield Ok::<_, axum::Error>(sse_event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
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

#[derive(Debug, Deserialize)]
struct CredentialInput {
    id: String,
    username: String,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
}

impl CredentialInput {
    fn into_credential(self, existing_password: Option<String>) -> crate::credentials::Credential {
        let password = self.password.unwrap_or_else(|| {
            existing_password.unwrap_or_default()
        });
        crate::credentials::Credential {
            id: self.id,
            username: self.username,
            password,
            display_name: self.display_name,
            last_verified_at: None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct UsersPutRequest {
    credentials: Vec<CredentialInput>,
}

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
        Some(f) => f.credentials.iter().map(CredentialView::from_credential).collect(),
        None => Vec::new(),
    };
    Ok(Json(UsersListResponse { credentials }))
}

#[cfg(not(unix))]
async fn get_users() -> Result<Json<UsersListResponse>, ApiError> {
    Err(ApiError::not_found("credentials are not supported on this platform"))
}

#[cfg(unix)]
async fn put_users(
    State(state): State<AppState>,
    Json(req): Json<UsersPutRequest>,
) -> Result<Json<UsersListResponse>, ApiError> {
    // Snapshot the on-file credentials once so the validator can tell
    // "edit existing entry, keep its password" from "brand new entry,
    // must supply a password".
    let (existing_ids, existing_pw) = {
        let guard = state.inner.credentials.read().await;
        let mut ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut pws: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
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
    new_file.save(&state.inner.credentials_path).map_err(|err| {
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
    Err(ApiError::not_found("credentials are not supported on this platform"))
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
    Err(ApiError::not_found("credentials are not supported on this platform"))
}

#[cfg(unix)]
async fn verify_user(
    State(state): State<AppState>,
    Json(req): Json<UserVerifyRequest>,
) -> Result<Json<crate::credentials::VerifyResult>, ApiError> {
    let (id_for_mark, username) = match (req.id.as_deref(), req.username.as_deref()) {
        (Some(id), _) => {
            // Resolve id -> username from the in-memory copy so the client
            // doesn't need to send both fields.
            let guard = state.inner.credentials.read().await;
            let file = guard
                .as_ref()
                .ok_or_else(|| ApiError::not_found("credentials file not loaded"))?;
            let cred = file
                .find(id)
                .ok_or_else(|| ApiError::not_found("credential not found"))?;
            (Some(id.to_string()), cred.username.clone())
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
                file.mark_verified(id, result.verified_at.unwrap_or_else(crate::credentials::unix_now_secs));
                let _ = file.save(&state.inner.credentials_path);
            }
        }
    }
    Ok(Json(result))
}

#[cfg(not(unix))]
async fn verify_user(
    _state: State<AppState>,
    _req: Json<UserVerifyRequest>,
) -> Result<Json<crate::credentials::VerifyResult>, ApiError> {
    Err(ApiError::not_found("credentials are not supported on this platform"))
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
