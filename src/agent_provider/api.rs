//! `/api/agent-provider/*` 路由集合。
//!
//! 所有路由挂到现有 protected 子路由组（带 auth middleware）。
//! 端点命名稳定，便于未来 remote 服务端远程调用同一组 API。

use crate::agent_provider;
use crate::api::AppState;
// Bring the `Transport` trait into scope so `transport.get_json(...)` and
// `transport.post_json(...)` resolve on `HttpTransport`.
use crate::agent_provider::test_runner::Transport;
use axum::{
    extract::{Path, State},
    routing::{delete, get, post, put},
    Json, Router,
};
use serde_json::json;

pub fn router() -> Router<AppState> {
    Router::new()
        // agents
        .route(
            "/api/agent-provider/agents",
            get(list_agents).post(create_custom_agent),
        )
        .route(
            "/api/agent-provider/agents/:id",
            delete(delete_custom_agent),
        )
        .route(
            "/api/agent-provider/agents/:id/refresh",
            post(refresh_agents),
        )
        .route(
            "/api/agent-provider/agents/:id/configs",
            get(list_agent_configs),
        )
        .route(
            "/api/agent-provider/agents/:id/configs/:role",
            put(update_agent_config),
        )
        .route(
            "/api/agent-provider/agents/:id/install",
            post(install_agent),
        )
        .route(
            "/api/agent-provider/agents/:id/installations",
            get(list_installations),
        )
        .route(
            "/api/agent-provider/agents/:id/upgrade",
            post(upgrade_agent),
        )
        .route(
            "/api/agent-provider/agents/:id/binding",
            get(get_binding).put(set_binding),
        )
        .route(
            "/api/agent-provider/agents/:id/mappings",
            get(list_mappings).put(replace_mappings),
        )
        // providers
        .route(
            "/api/agent-provider/providers",
            get(list_providers).post(create_provider),
        )
        .route(
            "/api/agent-provider/providers/:id",
            get(get_provider)
                .put(update_provider)
                .delete(delete_provider),
        )
        .route(
            "/api/agent-provider/providers/:id/fetch-models",
            post(fetch_provider_models),
        )
        .route(
            "/api/agent-provider/providers/:id/models",
            get(list_provider_models),
        )
        .route(
            "/api/agent-provider/providers/:id/models/:model_id",
            put(set_provider_model_enabled),
        )
        .route(
            "/api/agent-provider/providers/:id/test",
            post(test_provider),
        )
        // backups
        .route("/api/agent-provider/backups", get(list_backups))
        .route(
            "/api/agent-provider/backups/:id/restore",
            post(restore_backup),
        )
}

// ---------------- agents ----------------

async fn list_agents(State(s): State<AppState>) -> Json<serde_json::Value> {
    let mut agents = agent_provider::agents::list_agents(&s.inner.db).unwrap_or_default();
    for a in &mut agents {
        a.installed_version = agent_provider::agents::probe_version(&a.binary_name, &a.version_arg);
    }
    Json(json!(agents))
}

async fn create_custom_agent(
    State(s): State<AppState>,
    Json(req): Json<agent_provider::agents::NewCustomAgent>,
) -> Result<Json<agent_provider::agents::Agent>, axum::http::StatusCode> {
    agent_provider::agents::create_custom_agent(&s.inner.db, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn delete_custom_agent(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    agent_provider::agents::delete_custom_agent(&s.inner.db, &id)
        .map(|_| Json(json!({"ok": true})))
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)
}

async fn refresh_agents(State(s): State<AppState>) -> Json<serde_json::Value> {
    agent_provider::agents::sync_registry_to_db(&s.inner.db).ok();
    let agents = agent_provider::agents::scan_agents(&s.inner.db).unwrap_or_default();
    Json(json!(agents))
}

async fn list_agent_configs(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    let cfgs = agent_provider::configs::list_configs(&s.inner.db, &id).unwrap_or_default();
    Json(json!(cfgs))
}

async fn update_agent_config(
    State(s): State<AppState>,
    Path((id, role)): Path<(String, String)>,
    Json(req): Json<agent_provider::configs::UpsertConfig>,
) -> Result<Json<agent_provider::configs::AgentConfig>, axum::http::StatusCode> {
    if req.role != role {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    agent_provider::configs::upsert_config(&s.inner.db, &id, req)
        .map(Json)
        // version conflict (expected_version mismatch) → 409; other errors → 500.
        .map_err(|e| {
            if e.to_string().contains("version conflict") {
                axum::http::StatusCode::CONFLICT
            } else {
                axum::http::StatusCode::INTERNAL_SERVER_ERROR
            }
        })
}

async fn install_agent(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<agent_provider::installations::Installation>, axum::http::StatusCode> {
    agent_provider::installations::trigger_install(
        &s.inner.db,
        &s.inner.action_runs,
        &id,
        agent_provider::installations::InstallRequest {
            kind: agent_provider::installations::InstallKind::Install,
        },
    )
    .await
    .map(Json)
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn list_installations(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<agent_provider::installations::Installation>>, axum::http::StatusCode> {
    agent_provider::installations::list_installations(&s.inner.db, &id)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn upgrade_agent(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<agent_provider::installations::Installation>, axum::http::StatusCode> {
    agent_provider::installations::trigger_install(
        &s.inner.db,
        &s.inner.action_runs,
        &id,
        agent_provider::installations::InstallRequest {
            kind: agent_provider::installations::InstallKind::Upgrade,
        },
    )
    .await
    .map(Json)
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn get_binding(State(s): State<AppState>, Path(id): Path<String>) -> Json<serde_json::Value> {
    let b = agent_provider::bindings::get_binding(&s.inner.db, &id).unwrap_or(None);
    Json(json!(b))
}

async fn set_binding(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<agent_provider::bindings::ApplyBindingRequest>,
) -> Result<Json<agent_provider::bindings::ApplyBindingResult>, axum::http::StatusCode> {
    agent_provider::bindings::apply_binding(&s.inner.db, &id, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn list_mappings(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    let m = agent_provider::mappings::list_mappings(&s.inner.db, &id).unwrap_or_default();
    Json(json!(m))
}

async fn replace_mappings(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<Vec<agent_provider::mappings::NewMapping>>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    agent_provider::mappings::replace_mappings(&s.inner.db, &id, req)
        .map(|list| Json(json!(list)))
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

// ---------------- providers ----------------

async fn list_providers(State(s): State<AppState>) -> Json<serde_json::Value> {
    let p = agent_provider::providers::list_providers(&s.inner.db).unwrap_or_default();
    Json(json!(p))
}

async fn create_provider(
    State(s): State<AppState>,
    Json(req): Json<agent_provider::providers::NewProvider>,
) -> Result<Json<agent_provider::providers::Provider>, axum::http::StatusCode> {
    agent_provider::providers::create_provider(&s.inner.db, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn get_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<agent_provider::providers::Provider>, axum::http::StatusCode> {
    agent_provider::providers::get_provider(&s.inner.db, &id)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)
}

async fn update_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<agent_provider::providers::UpdateProvider>,
) -> Result<Json<agent_provider::providers::Provider>, axum::http::StatusCode> {
    agent_provider::providers::update_provider(&s.inner.db, &id, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn delete_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    agent_provider::providers::delete_provider(&s.inner.db, &id)
        .map(|_| Json(json!({"ok": true})))
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)
}

async fn fetch_provider_models(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    let provider = agent_provider::providers::get_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    let url = agent_provider::test_runner::list_models_url(&provider.base_url, &provider.protocol);
    let transport = agent_provider::test_runner::HttpTransport::default();
    // `Transport::get_json` takes `Vec<(&str, &str)>`; keep the auth header
    // string alive in this function scope so `headers` can borrow it for the
    // duration of the request (no leaking).
    let bearer = if provider.api_key.is_empty() {
        None
    } else {
        Some(format!("Bearer {}", provider.api_key))
    };
    let headers: Vec<(&str, &str)> = bearer
        .as_deref()
        .map(|s| vec![("Authorization", s)])
        .unwrap_or_default();
    let payload = transport.get_json(&url, headers).await.map_err(|e| {
        tracing::warn!(error = %e, "fetch models failed");
        axum::http::StatusCode::BAD_GATEWAY
    })?;
    let ids = agent_provider::test_runner::extract_model_ids(&payload);
    let n = agent_provider::provider_models::upsert_models_from_list(&s.inner.db, &id, ids)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"upserted": n})))
}

async fn list_provider_models(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    let m = agent_provider::provider_models::list_models_for_provider(&s.inner.db, &id)
        .unwrap_or_default();
    Json(json!(m))
}

async fn set_provider_model_enabled(
    State(s): State<AppState>,
    Path((id, model_id)): Path<(String, String)>,
    Json(req): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    let enabled = req
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let models = agent_provider::provider_models::list_models_for_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    let row = models
        .iter()
        .find(|m| m.model_id == model_id)
        .ok_or(axum::http::StatusCode::NOT_FOUND)?;
    agent_provider::provider_models::set_enabled(&s.inner.db, &row.id, enabled)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"ok": true})))
}

async fn test_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<serde_json::Value>,
) -> Result<Json<agent_provider::test_runner::TestReport>, axum::http::StatusCode> {
    let provider = agent_provider::providers::get_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    let model_id = req
        .get("model_id")
        .and_then(|v| v.as_str())
        .ok_or(axum::http::StatusCode::BAD_REQUEST)?;
    // 前置：模型必须已拉取且 enabled
    let models = agent_provider::provider_models::list_models_for_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    let m = models
        .iter()
        .find(|m| m.model_id == model_id && m.enabled)
        .ok_or(axum::http::StatusCode::PRECONDITION_FAILED)?;
    let transport = agent_provider::test_runner::HttpTransport::default();
    let report = agent_provider::test_runner::run_test(
        &transport,
        &provider.base_url,
        &provider.api_key,
        &provider.protocol,
        &m.model_id,
    )
    .await;
    Ok(Json(report))
}

// ---------------- backups ----------------

async fn list_backups(
    State(s): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let agent_id = q.get("agent_id").cloned().unwrap_or_default();
    let role = q.get("role").cloned();
    let list = agent_provider::backups::list_backups(&s.inner.db, &agent_id, role.as_deref())
        .unwrap_or_default();
    Json(json!(list))
}

async fn restore_backup(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    let b = agent_provider::backups::get_backup(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    let cfg = agent_provider::configs::upsert_config(
        &s.inner.db,
        &b.agent_id,
        agent_provider::configs::UpsertConfig {
            role: b.role.clone(),
            format: b.format.clone(),
            content: b.content.clone(),
            expected_version: None,
        },
    )
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    // 落盘到 builtin target path（如果有）
    if let Some(path) = agent_provider::bindings::builtin_target_paths(&b.agent_id, &b.role) {
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&path, &b.content)
            .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    Ok(Json(json!({"ok": true, "config": cfg})))
}
