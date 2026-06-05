use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower_http::cors::CorsLayer;

use crate::command::{run_defined_command, RunRequest};
use crate::config::{self, AppConfig, CommandDefinition, Paths};
use crate::db::Database;
use crate::session::{CreateSessionRequest, SendCommandRequest, SessionManager, SetEnvRequest};

#[derive(Clone)]
pub struct AppState {
    inner: Arc<AppStateInner>,
}

pub struct AppStateInner {
    pub paths: Paths,
    pub config: AppConfig,
    pub db: Database,
    pub sessions: SessionManager,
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
}

fn default_limit() -> i64 {
    50
}

#[derive(Debug, Serialize)]
pub struct GroupsResponse {
    groups: Vec<String>,
}

impl AppState {
    pub async fn new(
        config_path: Option<PathBuf>,
        database_path: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let (mut paths, config) = config::load_config(config_path)?;
        if let Some(database) = database_path {
            paths.database = database;
        }
        let db = Database::open(&paths.database)?;
        let sessions = SessionManager::new(db.clone());
        Ok(Self {
            inner: Arc::new(AppStateInner {
                paths,
                config,
                db,
                sessions,
            }),
        })
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/health", get(health))
        .route("/api/commands", get(list_commands))
        .route("/api/commands/groups", get(command_groups))
        .route("/api/commands/:id", get(get_command))
        .route("/api/commands/:id/run", post(run_command))
        .route("/api/runs", get(list_runs))
        .route("/api/sessions", get(list_sessions).post(create_session))
        .route("/api/sessions/:id/send", post(send_session_command))
        .route("/api/sessions/:id/env", post(set_session_env))
        .route("/api/sessions/:id/events", get(session_events))
        .route("/api/sessions/:id", delete(delete_session))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../web/dist/index.html"))
}

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({
        "ok": true,
        "config": state.inner.paths.config,
        "database": state.inner.paths.database,
        "commands": state.inner.config.commands.len()
    }))
}

async fn list_commands(
    State(state): State<AppState>,
    Query(query): Query<ListCommandsQuery>,
) -> Json<Vec<CommandDefinition>> {
    let commands = state
        .inner
        .config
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
    let mut groups = state
        .inner
        .config
        .commands
        .iter()
        .map(|cmd| cmd.group.clone())
        .collect::<Vec<_>>();
    groups.sort();
    groups.dedup();
    Json(GroupsResponse { groups })
}

async fn get_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<CommandDefinition>, ApiError> {
    state
        .inner
        .config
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
    let run = run_defined_command(&state.inner.config, &id, req).await?;
    state.inner.db.insert_run(&run)?;
    Ok(Json(run))
}

async fn list_runs(
    State(state): State<AppState>,
    Query(query): Query<ListRunsQuery>,
) -> Result<Json<Vec<crate::db::RunRecord>>, ApiError> {
    let limit = query.limit.clamp(1, 500);
    Ok(Json(
        state
            .inner
            .db
            .list_runs(query.command_id.as_deref(), limit)?,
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
}

impl From<anyhow::Error> for ApiError {
    fn from(value: anyhow::Error) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: value.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}
