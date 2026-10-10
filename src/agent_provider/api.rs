//! `/api/agent-provider/*` 路由集合。
//!
//! 所有路由挂到现有 protected 子路由组（带 auth middleware）。
//! 端点命名稳定，便于未来 remote 服务端远程调用同一组 API。

use crate::action::ActionRunStatus;
use crate::agent_provider;
use crate::api::AppState;
use axum::{
    extract::{Path, State},
    response::sse::{Event, KeepAlive, Sse},
    routing::{get, post, put},
    Json, Router,
};
use futures_util::Stream;
use serde::Serialize;
use serde_json::json;
use std::time::Duration;
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        // agents
        .route("/api/agent-provider/agents", get(list_agents))
        .route("/api/agent-provider/agents/refresh", post(refresh_agents))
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
            "/api/agent-provider/agents/:id/refresh-baseline",
            post(refresh_baseline),
        )
        .route(
            "/api/agent-provider/agents/:id/installations",
            get(list_installations),
        )
        .route(
            "/api/agent-provider/installations/:installation_id/logs/events",
            get(stream_installation_logs),
        )
        .route(
            "/api/agent-provider/agents/:id/upgrade",
            post(upgrade_agent),
        )
        .route("/api/agent-provider/agents/:id/test", post(test_agent))
        .route(
            "/api/agent-provider/agents/:id/binding",
            get(get_binding).put(set_binding),
        )
        .route(
            "/api/agent-provider/agents/:id/binding/preview",
            post(preview_binding),
        )
        .route(
            "/api/agent-provider/agents/:id/binding/apply-multi",
            post(apply_multi_binding),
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
            get(list_provider_models).post(add_provider_model),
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
        .route(
            "/api/agent-provider/backups",
            get(list_backups).post(create_manual_backup),
        )
        .route(
            "/api/agent-provider/backup-operations",
            get(list_backup_operations),
        )
        .route(
            "/api/agent-provider/backup-operations/:id/backups",
            get(list_operation_backups),
        )
        .route(
            "/api/agent-provider/backup-users",
            get(list_backup_target_users),
        )
        .route(
            "/api/agent-provider/backups/:id/restore",
            post(restore_backup),
        )
}

// ---------------- agents ----------------

async fn list_agents(State(s): State<AppState>) -> Json<serde_json::Value> {
    let agents = agent_provider::agents::list_agents(&s.inner.db).unwrap_or_default();
    Json(json!(agents))
}

/// refresh 接口的整体响应 deadline。`scan_and_persist_agent_versions` 内部
/// 已经用 ~6s 兜底（并发 4 agent × 单条 5s + 1s 缓冲），这里给整个 handler
/// 再加 8s 兜底（含 seed_* 同步 + scan + list_agents 读库），任一阶段意外
/// 阻塞（如 DB 写锁）时 curl 端不会无限等待 —— 到点直接 200 返回当前 DB
/// 快照，前端 spinner 也能在合理时间内复位。
const REFRESH_HANDLER_DEADLINE: Duration = Duration::from_secs(8);

async fn refresh_agents(State(s): State<AppState>) -> Json<serde_json::Value> {
    let db = &s.inner.db;
    let do_refresh = async {
        agent_provider::agents::sync_registry_to_db(db).ok();
        // Seed builtin agent 的官方默认配置到 ap_agent_configs。
        // 只 seed 不存在行（用户的修改是 source of truth）；失败用 warn 兜底，
        // 不阻塞 refresh 响应。spec: agents-refresh-seed-configs/builtin-config-seed
        let _ = agent_provider::agents::seed_builtin_configs(db).map_err(|e| {
            tracing::warn!(error = %e, "seed_builtin_configs failed; refresh returning partial state");
        });
        // 同步 4 条官方 provider 到 ap_providers（幂等 upsert，保留用户编辑）；
        // 启动期 Database::migrate 已跑一次，这里再跑一次兜底 + 与
        // sync_registry_to_db / seed_builtin_configs 对称。
        let _ = agent_provider::providers::seed_official_providers(db).map_err(|e| {
            tracing::warn!(error = %e, "seed_official_providers failed; refresh returning partial state");
        });
        // 立即扫一遍 4 个 builtin agent 的本地 + 远端版本写回 DB —— 与
        // scheduler 每小时一次的工作相同，但这里是手动触发。失败仅 warn
        // （内部对单 agent 失败有兜底），不影响响应。
        let registry_url = s
            .inner
            .config
            .read()
            .await
            .settings
            .npm_registry_url
            .clone();
        let github_token = s.inner.config.read().await.settings.github_token.clone();
        let _ = agent_provider::agents::scan_and_persist_agent_versions(
            db,
            &s.inner.http_client,
            &registry_url,
            github_token.as_deref(),
            agent_provider::scheduler::PER_REQUEST_TIMEOUT,
        )
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "refresh_agents: scan_and_persist failed; returning current DB state");
        });
        agent_provider::agents::list_agents(db).unwrap_or_default()
    };

    let agents = match tokio::time::timeout(REFRESH_HANDLER_DEADLINE, do_refresh).await {
        Ok(list) => list,
        Err(_) => {
            tracing::warn!(
                timeout_ms = REFRESH_HANDLER_DEADLINE.as_millis() as u64,
                "refresh_agents: handler deadline elapsed; returning current DB snapshot"
            );
            agent_provider::agents::list_agents(db).unwrap_or_default()
        }
    };
    Json(json!(agents))
}

/// 从磁盘读 agent 配置文件, 按白名单过滤后写回 DB 作为新基线。
///
/// 路径解析走 `target_path_for` → `dirs::home_dir()` (单用户流),
/// 与 apply 落盘路径、UI 编辑保存路径保持一致。
async fn refresh_baseline(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    let result = agent_provider::baseline_refresh::refresh_baseline_for_agent(&s.inner.db, &id)
        .unwrap_or_default();
    Json(json!(result))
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
    // write_to_disk=false: UI 编辑配置只更新 DB 基线, 磁盘文件 (如
    // ~/.claude/settings.json) 由 apply 路径 (apply_binding / apply_for_users)
    // 统一写。多用户流下避免 UI 保存单方基线就触发每个用户 home 的磁盘
    // 改动——磁盘只能通过用户主动点 "应用" 按钮才动。
    agent_provider::configs::upsert_config(&s.inner.db, &id, req, false)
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
    // 读之前先自愈：进程重启会让 status_watcher 连同它要收尾的 running
    // 记录一起丢失，不对账的话前端会一直停在"安装中"并无限轮询。
    if let Err(e) = agent_provider::installations::reconcile_stale_installations(
        &s.inner.db,
        &s.inner.action_runs,
        &id,
    )
    .await
    {
        tracing::warn!(error = %e, agent_id = %id, "reconcile installations failed");
    }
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

const AGENT_CLI_TEST_IDLE_TIMEOUT_SECONDS: u64 = 60;
const AGENT_CLI_TEST_OUTPUT_MAX_CHARS: usize = 2_000;

#[derive(Debug, Serialize)]
struct AgentCliTestReport {
    agent_id: String,
    status: &'static str,
    exit_code: Option<i32>,
    duration_ms: i64,
    stdout_tail: String,
    stderr_tail: String,
    error: Option<String>,
}

fn clip_cli_output(value: &str) -> String {
    let char_count = value.chars().count();
    if char_count <= AGENT_CLI_TEST_OUTPUT_MAX_CHARS {
        value.to_string()
    } else {
        value
            .chars()
            .skip(char_count - AGENT_CLI_TEST_OUTPUT_MAX_CHARS)
            .collect()
    }
}

async fn test_agent(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<AgentCliTestReport>, axum::http::StatusCode> {
    let binding = agent_provider::bindings::get_binding(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    let model = binding.as_ref().and_then(|binding| {
        let model_id = binding.default_model_id.trim();
        if model_id.is_empty() || model_id == "official-default" {
            None
        } else if binding.default_model_1m {
            Some(format!("{model_id}[1m]"))
        } else {
            Some(model_id.to_string())
        }
    });

    let outcome = s
        .inner
        .cli_invoker
        .invoke(crate::runner::cli_invoker::InvocationRequest {
            correlation_id: Uuid::new_v4().to_string(),
            purpose: crate::runner::cli_invoker::InvocationPurpose::ModelTest,
            provider: id.clone(),
            model,
            prompt: crate::runner::cli_invoker::PROBE_PROMPT.to_string(),
            idle_timeout_seconds: AGENT_CLI_TEST_IDLE_TIMEOUT_SECONDS,
            extra_env: Vec::new(),
        })
        .await;

    let success = outcome.status == crate::runner::cli_invoker::InvocationStatus::Success;
    let error = if success {
        None
    } else {
        outcome
            .error_message
            .clone()
            .or_else(|| {
                let stderr = outcome.stderr.trim();
                (!stderr.is_empty()).then(|| clip_cli_output(stderr))
            })
            .or_else(|| {
                let stdout = outcome.stdout.trim();
                (!stdout.is_empty()).then(|| clip_cli_output(stdout))
            })
    };

    Ok(Json(AgentCliTestReport {
        agent_id: id,
        status: outcome.status.as_str(),
        exit_code: outcome.exit_code,
        duration_ms: outcome.duration_ms,
        stdout_tail: clip_cli_output(&outcome.stdout),
        stderr_tail: clip_cli_output(&outcome.stderr),
        error,
    }))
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

/// Dry-run preview of what `set_binding` (apply_binding) would produce for
/// the current operator: rendered content + hash + target path per role,
/// without writing to disk or mutating the binding table. The UI uses this
/// to show a live preview as the operator picks a different provider or
/// model — see `agent_provider::preview`.
async fn preview_binding(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<agent_provider::preview::PreviewRequest>,
) -> Result<Json<Vec<agent_provider::bindings::RenderedFile>>, axum::http::StatusCode> {
    // 路径里的 agent_id 是 single source of truth; body 携带的老调用点
    // 也尊重 (req.agent_id 不为空时优先).
    let agent_id = req.agent_id.unwrap_or(id);
    agent_provider::preview::preview(
        &s.inner.db,
        &agent_provider::preview::PreviewRequest {
            agent_id: Some(agent_id),
            ..req
        },
    )
    .map(Json)
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

/// Multi-user apply: render once, write the rendered config to each
/// (username, role) target. Per-(user, role) outcomes land in
/// `MultiApplyResult.per_target` so the UI can render a result table;
///
/// `binding` is the canonical (provider, default_model) recorded in
/// `ap_agent_provider_bindings` — same for every user. Partial failures
/// (e.g. one user's home_dir resolves to None, or a write fails) do NOT
/// abort the whole apply; each entry reports its own `status` and any
/// `error` message. See `agent_provider::multi_user_apply`.
async fn apply_multi_binding(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<agent_provider::multi_user_apply::MultiApplyRequest>,
) -> Result<Json<agent_provider::multi_user_apply::MultiApplyResult>, axum::http::StatusCode> {
    agent_provider::multi_user_apply::apply_for_users(&s.inner.db, &id, req)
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

async fn list_providers(
    State(s): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let mut p = agent_provider::providers::list_providers(&s.inner.db).unwrap_or_default();
    // 可选 `?kind=custom|official` 过滤。提供商管理页默认只看自定义行,
    // 官方 seed 行不再混在列表里; agent 绑定弹窗仍拉全量(不带参数)。
    // 无法识别的 kind 值忽略, 返回全量 —— 宽松语义, 不给前端造 400.
    if let Some(kind) = q
        .get("kind")
        .and_then(|s| agent_provider::providers::ProviderKind::parse(s).ok())
    {
        p.retain(|prov| prov.kind == kind);
    }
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
    // 官方 provider 是由 `OFFICIAL_PROVIDER_REGISTRY` seed 进来的出厂行, 不允许删除.
    // 若直接 `delete_provider` 会把官方行抹掉, 下次 migrate 才会被 seed 复活,
    // 中间窗口里所有「官方」apply / fetch-models / 模型-协议校验都会找不到这条 provider.
    // 这里用 400 + 明确 error message 兜住, 让前端在「不允许删除」时给个友好提示.
    let provider = agent_provider::providers::get_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    if matches!(
        provider.kind,
        agent_provider::providers::ProviderKind::Official
    ) {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    agent_provider::providers::delete_provider(&s.inner.db, &id)
        .map(|_| Json(json!({"ok": true})))
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)
}

async fn fetch_provider_models(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, Json<serde_json::Value>)> {
    // 错误统一带 {"error": ...} body: 前端 lib/api.ts 的 api() 会解析该字段
    // 并 toast 给用户; 裸 StatusCode 在 HTTP/2 下连 statusText 都是空串,
    // UI 侧完全拿不到可展示的失败原因.
    fn err(
        code: axum::http::StatusCode,
        msg: String,
    ) -> (axum::http::StatusCode, Json<serde_json::Value>) {
        (code, Json(json!({"error": msg})))
    }
    let provider = agent_provider::providers::get_provider(&s.inner.db, &id).map_err(|_| {
        err(
            axum::http::StatusCode::NOT_FOUND,
            format!("provider {id} 不存在"),
        )
    })?;
    // 官方 provider 缺省 base_url/api_key 为空串, 没有真上游可拉 —— 直接 400.
    // 用户在 UI 编辑过 base_url/api_key 后, 应允许 fetch (用户自配的"官方预设").
    if provider.api_key.trim().is_empty() && provider.base_url.trim().is_empty() {
        return Err(err(
            axum::http::StatusCode::BAD_REQUEST,
            "请先填写 API 地址与 API Key".to_string(),
        ));
    }
    // 多协议 provider 下, fetch 一次只走一个协议. 默认取首项 (主协议);
    // 后续要 fan-out / 指定协议再加 query 参数.
    let protocol = provider
        .supported_protocols
        .first()
        .copied()
        .ok_or_else(|| {
            tracing::error!(provider_id = %id, "provider has no supported_protocols");
            err(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "provider 未配置任何协议".to_string(),
            )
        })?;
    // 鉴权头、URL 拼接、响应解析全部交给 rig：anthropic 自动用
    // `x-api-key + anthropic-version` 并补 /v1，openai 用 Bearer + /models，
    // gemini 用 `x-goog-api-key + /models`。Custom 走 OpenAI 兼容路径。
    let models = agent_provider::rig_provider::fetch_models(&provider)
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "fetch models failed");
            err(axum::http::StatusCode::BAD_GATEWAY, e.to_string())
        })?;
    // 把"拉取者协议"写入每条 ap_provider_models.protocol, 后续
    // test_provider / 路由层用模型协议决定走哪条 URL. 元组里第二项是
    // 上游返回的 owned_by (例如 "openai" / "deepmind"), 落库后供前端
    // 列表第二行展示, 上游未返回则为 None.
    let n = agent_provider::provider_models::upsert_models_from_list(
        &s.inner.db,
        &id,
        models,
        Some(&protocol),
        // fetch-models 默认不启用任何模型 —— 用户在 UI 上手动按需启用,
        // 避免「拉一次就把 provider 全部模型当成 active」造成的误连.
        // 已存在的行 update 时不动 enabled, 用户之前的 toggle 状态保留.
        false,
    )
    .map_err(|e| {
        err(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            format!("模型列表写入失败: {e}"),
        )
    })?;
    Ok(Json(json!({"upserted": n})))
}

async fn list_provider_models(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    // DB 单一来源后, 官方行在 ap_provider_models 里本就没行 —— 走
    // list_models_for_provider 自然返空, 不再为 official 单独短路.
    let m = agent_provider::provider_models::list_models_for_provider(&s.inner.db, &id)
        .unwrap_or_default();
    Json(json!(m))
}

/// POST /api/agent-provider/providers/:id/models 的请求体。
///
/// - `model_id` 必填；前端传空 / 仅空白时由 handler 拒绝（400）。
/// - `label` / `owned_by` 可选；空白字符串会被归一化为 `None` 落库。
/// - `protocol` 可选；显式优先于启发式。`openai` / `anthropic` / `gemini`
///   / `custom`，无法识别 → 400。
/// - `enabled` 可选；缺省 `false` —— 用户场景是"先添加再决定启用"，与
///   `fetch_provider_models` 默认全启用的语义区分开。
#[derive(Debug, serde::Deserialize)]
struct AddProviderModelRequest {
    model_id: String,
    label: Option<String>,
    protocol: Option<String>,
    owned_by: Option<String>,
    enabled: Option<bool>,
}

/// POST /api/agent-provider/providers/:id/models —— 用户在 ProviderFormDialog
/// 点 "+" 时手动新增单条模型。
///
/// 与 `fetch_provider_models`（批量从上游拉取）的区别：
/// - 这里不需要发 HTTP，仅落库。
/// - 不复用 `upsert_model`，因为它是 fetch 路径的"已存在静默更新"，会吞掉
///   用户之前手动 toggle 的 enabled / protocol；本 handler 命中冲突时直接 409
///   让前端提示（实现细节见 [`agent_provider::provider_models::add_model`]）。
///
/// 错误码：
/// - provider 不存在 → 404
/// - `model_id` 缺失 / 仅空白 / `protocol` 解析失败 / 解析出的协议不在
///   `provider.supported_protocols` → 400
/// - model_id 在该 provider 下已存在 → 409
/// - 其他 DB 错 → 500
async fn add_provider_model(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<AddProviderModelRequest>,
) -> Result<Json<agent_provider::provider_models::ProviderModel>, axum::http::StatusCode> {
    let provider = agent_provider::providers::get_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    // 官方 provider 缺省 base_url/api_key 为空串, 没真上游 —— 400.
    // 用户编辑过 base_url/api_key 后应允许加模型.
    if provider.api_key.trim().is_empty() && provider.base_url.trim().is_empty() {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    let model_id = req.model_id.trim();
    if model_id.is_empty() {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    // label / owned_by: trim 后空串归一为 None, 落库更干净.
    let label = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let owned_by = req
        .owned_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // 协议解析优先级: 显式 protocol > 启发式 (claude→anthropic, gemini→gemini,
    // 其他→openai). 与 set_provider_model_enabled handler 保持一致.
    let protocol = match req
        .protocol
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => agent_provider::providers::Protocol::parse(s)
            .map_err(|_| axum::http::StatusCode::BAD_REQUEST)?,
        None => agent_provider::provider_models::infer_protocol_from_model_id(model_id),
    };
    // 防呆: 解析出的协议必须在 provider.supported_protocols 内, 否则后续
    // test_provider 会 PRECONDITION_FAILED. 早一步 400, 让前端能即时反馈.
    if !provider.supported_protocols.contains(&protocol) {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    let enabled = req.enabled.unwrap_or(false);
    let new_id = agent_provider::provider_models::add_model(
        &s.inner.db,
        &id,
        model_id,
        label,
        Some(&protocol),
        owned_by,
        enabled,
    )
    .map_err(|e| {
        // 命中 UNIQUE(provider_id, model_id) 时 add_model 返回 "already exists"
        // 错误, 映射到 409 让前端在面板里提示用户, 而不是 500 雪藏.
        if e.to_string().contains("already exists") {
            axum::http::StatusCode::CONFLICT
        } else {
            tracing::error!(provider_id = %id, model_id = %model_id, error = %e, "add_model failed");
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        }
    })?;
    // 读回新行, 返回完整 ProviderModel, 前端无需再 GET.
    let row = agent_provider::provider_models::get_model(&s.inner.db, &new_id)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(row))
}

async fn set_provider_model_enabled(
    State(s): State<AppState>,
    Path((id, model_id)): Path<(String, String)>,
    Json(req): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    // DB 单一来源后, 官方行没有模型行可 toggle —— list_models_for_provider
    // 自然返空, find 不到 → 404. 不再为 official 单独短路.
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
    // enabled=true 时同步处理 protocol 列:
    //   - 显式传 `protocol` 字符串 → 用户手动覆盖, 写库
    //   - 缺省 → 后端启发式 (含 claude → anthropic, 含 gemini → gemini, 其他 → openai)
    //   - 解析失败 → 400, 让前端知道
    // enabled=false 时不动 protocol, 保留之前的归属.
    if enabled {
        let protocol_str = req.get("protocol").and_then(|v| v.as_str());
        let inferred = agent_provider::provider_models::infer_protocol_from_model_id(&row.model_id);
        let protocol = match protocol_str {
            Some(s) => agent_provider::providers::Protocol::parse(s)
                .map_err(|_| axum::http::StatusCode::BAD_REQUEST)?,
            None => inferred,
        };
        agent_provider::provider_models::set_protocol(&s.inner.db, &row.id, &protocol)
            .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    Ok(Json(json!({"ok": true})))
}

async fn test_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<serde_json::Value>,
) -> Result<Json<agent_provider::test_runner::TestReport>, axum::http::StatusCode> {
    let provider = agent_provider::providers::get_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    // 官方 provider 默认没 enabled 模型 —— find 不到 → 412 PRECONDITION_FAILED.
    // 用户编辑 base_url/api_key 并 fetch-models 之后应可正常 test.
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
    // 协议解析优先级:
    //   1. 请求体显式传 `protocol`
    //   2. 模型行上的 `protocol` (启用时已写入)
    //   3. 后端启发式 (infer_protocol_from_model_id)
    //   4. provider 的主协议 (supported_protocols.first())
    let protocol = if let Some(s) = req.get("protocol").and_then(|v| v.as_str()) {
        agent_provider::providers::Protocol::parse(s)
            .map_err(|_| axum::http::StatusCode::BAD_REQUEST)?
    } else if let Some(p) = m.protocol.clone() {
        p
    } else {
        agent_provider::provider_models::infer_protocol_from_model_id(&m.model_id)
    };
    // 防呆: 解析出的协议必须在 provider.supported_protocols 里, 否则视为用户没勾该协议
    if !provider.supported_protocols.contains(&protocol) {
        return Err(axum::http::StatusCode::PRECONDITION_FAILED);
    }
    // list + chat 双检改由 rig 处理，鉴权头 / URL 拼接 / 响应解析都由
    // rig 内部根据 protocol 分支走对应 provider 实现。
    let report = agent_provider::rig_provider::run_check(&provider, &protocol, &m.model_id).await;
    Ok(Json(report))
}

// ---------------- backups ----------------

async fn list_operation_backups(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    Json(json!(agent_provider::backups::list_operation_backups(
        &s.inner.db,
        &id
    )
    .unwrap_or_default()))
}

async fn create_manual_backup(
    State(s): State<AppState>,
) -> Result<Json<agent_provider::backups::ManualBackupResult>, axum::http::StatusCode> {
    let usernames: Vec<String> = s
        .inner
        .credentials
        .read()
        .await
        .as_ref()
        .map(|file| {
            file.credentials
                .iter()
                .map(|c| c.username.clone())
                .collect()
        })
        .unwrap_or_default();
    if usernames.is_empty() {
        return Err(axum::http::StatusCode::PRECONDITION_FAILED);
    }
    agent_provider::backups::snapshot_all_users(&s.inner.db, &usernames)
        .map(Json)
        .map_err(|error| {
            tracing::warn!(error = %error, "manual backup failed");
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        })
}

async fn list_backup_operations(
    State(s): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let limit = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(50);
    let offset = q.get("offset").and_then(|v| v.parse().ok()).unwrap_or(0);
    Json(json!(agent_provider::backups::list_operations(
        &s.inner.db,
        limit,
        offset
    )
    .unwrap_or_default()))
}

async fn list_backups(
    State(s): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    let agent_id = q.get("agent_id").cloned().unwrap_or_default();
    let role = q.get("role").cloned();
    let target_user = q.get("target_user").cloned();
    // 分页参数: 缺省走 default, 解析失败也兜底成 default —— 不希望 4xx 让
    // 前端 UI 整页空白. clamp 在 backups::list_* 里再做一层.
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(agent_provider::backups::BACKUP_PAGE_DEFAULT_LIMIT);
    let offset = q
        .get("offset")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    // agent_id 为空时走"全部 agent"分支 —— 前端 BackupsPanel 默认 / 切到
    // "全部" 时不带 agent_id, 这时列出所有 agent 的备份, 按 created_at desc。
    let page = if agent_id.is_empty() {
        agent_provider::backups::list_all_backups(
            &s.inner.db,
            role.as_deref(),
            target_user.as_deref(),
            limit,
            offset,
        )
    } else {
        agent_provider::backups::list_backups(
            &s.inner.db,
            &agent_id,
            role.as_deref(),
            target_user.as_deref(),
            limit,
            offset,
        )
    }
    // 失败兜底成空 page —— handler 返回空 JSON 不让 UI 闪烁红屏, 日志已足够排查
    .map_err(|e| {
        tracing::warn!(error = %e, "list_backups failed");
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(Json(json!(page)))
}

/// 返回指定 (可选) agent 下历史上出现过的 target_user 列表, 给前端 dropdown 用.
/// `agent_id` 缺省时返回全表 distinct target_user.
// Wired in Task 12: BackupsPanel user filter dropdown options.
async fn list_backup_target_users(
    State(s): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let agent_id = q.get("agent_id").cloned().unwrap_or_default();
    let users = if agent_id.is_empty() {
        agent_provider::backups::list_distinct_target_users(&s.inner.db, None)
    } else {
        agent_provider::backups::list_distinct_target_users(&s.inner.db, Some(&agent_id))
    }
    .unwrap_or_default();
    Json(json!(users))
}

async fn restore_backup(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    let b = agent_provider::backups::get_backup(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;

    // 新快照带有明确目标用户和路径时，直接恢复该文件状态；旧备份没有
    // target_path，继续走历史的 DB + 单用户 builtin 路径兼容逻辑。
    if let Some(path) = b.target_path.clone() {
        let p = std::path::Path::new(&path);
        if b.file_state == "absent" {
            if p.exists() {
                std::fs::remove_file(p)
                    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
            }
        } else {
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
            }
            let format = agent_provider::configs::ConfigFormat::parse(&b.format)
                .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
            let payload = agent_provider::configs::sanitize_content_for_disk(&format, &b.content);
            std::fs::write(p, payload)
                .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        // 多用户快照不应覆盖全局配置基线；单用户快照仍同步 DB，保持旧行为。
        if b.target_user.is_none() {
            let _ = agent_provider::configs::upsert_config(
                &s.inner.db,
                &b.agent_id,
                agent_provider::configs::UpsertConfig {
                    role: b.role.clone(),
                    format: b.format.clone(),
                    content: b.content.clone(),
                    expected_version: None,
                },
                false,
            )
            .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        return Ok(Json(
            json!({"ok": true, "restored_path": path, "target_user": b.target_user}),
        ));
    }

    let cfg = agent_provider::configs::upsert_config(
        &s.inner.db,
        &b.agent_id,
        agent_provider::configs::UpsertConfig {
            role: b.role.clone(),
            format: b.format.clone(),
            content: b.content.clone(),
            expected_version: None,
        },
        true,
    )
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"ok": true, "config": cfg})))
}

// ---------------- installation SSE logs ----------------

/// `GET /api/agent-provider/installations/:installation_id/logs/events`
///
/// Streams installation log lines and status changes. The first frame
/// is a `snapshot` carrying the current tail of the run log + current
/// status; subsequent frames are `log` (new tail chunks) and `status`
/// (state transitions).  We close the stream once the status goes
/// terminal and persist the final status to `ap_installations` via
/// `mark_finished` so the page can navigate away safely.
async fn stream_installation_logs(
    State(s): State<AppState>,
    Path(installation_id): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<Event, axum::Error>>>, axum::http::StatusCode> {
    let installation =
        match agent_provider::installations::get_installation(&s.inner.db, &installation_id) {
            Ok(Some(i)) => i,
            Ok(None) => return Err(axum::http::StatusCode::NOT_FOUND),
            Err(_) => return Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR),
        };
    let action_run_id = match installation.action_run_id {
        Some(id) => id,
        None => return Err(axum::http::StatusCode::NOT_FOUND),
    };

    let mut rx = s.inner.action_runs.subscribe_all();
    let db = s.inner.db.clone();
    let installation_id_for_stream = installation_id.clone();

    let stream = async_stream::stream! {
        // Initial snapshot: emit whatever tail has already been persisted
        // for the run plus the live status read from SQLite. Frontend
        // bootstraps its log buffer from this frame.
        let initial_slice = match db.load_run_logs(&action_run_id, None, 5000) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(error = %e, "SSE initial snapshot failed");
                return;
            }
        };
        let initial_status = match db.get_run(&action_run_id) {
            Ok(Some(record)) => status_to_ap_status(&status_from_state(&record.state)).to_string(),
            Ok(None) => "running".to_string(),
            Err(_) => "running".to_string(),
        };
        // 终态时做一次版本校验：install 探测 binary 是否可用，upgrade 还要判断
        // 版本有没有真的推进（避免「shell 退出 0 就报升级成功但版本没动」）。
        let (initial_status, initial_error) = agent_provider::installations::verify_terminal_status_with_reason(
            &db,
            &installation_id_for_stream,
            &initial_status,
        );
        yield Ok::<_, axum::Error>(Event::default()
            .event("snapshot")
            .data(serde_json::json!({
                "slice": initial_slice,
                "status": initial_status,
                "error": initial_error,
            }).to_string()));

        let mut last_total = initial_slice.total_lines;
        let mut current_status = initial_status;

        if is_ap_status_terminal(&current_status) {
            return;
        }

        loop {
            // Wait up to 5s for the next broadcast event. Periodic
            // timeouts let us re-read SQLite so a status change that
            // happened while the broadcast lagged still surfaces a
            // `status` frame.
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                Ok(Ok(evt)) => {
                    // Only events for our run are interesting; ignore
                    // everything else that flies through the shared bus.
                    if evt.run_id != action_run_id {
                        continue;
                    }

                    if let Ok(slice) = db.load_run_logs(&action_run_id, None, 5000) {
                        if slice.total_lines > last_total {
                            yield Ok::<_, axum::Error>(Event::default()
                                .event("log")
                                .data(serde_json::json!({"slice": slice}).to_string()));
                            last_total = slice.total_lines;
                        }
                    }

                    if let Some(new_status) = evt.status {
                        let (new_status_str, new_error) = agent_provider::installations::verify_terminal_status_with_reason(
                            &db,
                            &installation_id_for_stream,
                            status_to_ap_status(&new_status),
                        );
                        if new_status_str != current_status {
                            // 终态前把最后几行日志补抓齐再关流：日志按 ≤1s 合并
                            // 落库，终态事件常先于 npm 的最后一行（changed / 报错）
                            // flush 到 SQLite就到达，否则弹窗只剩 profile echo。
                            if is_ap_status_terminal(&new_status_str) {
                                let mut idle = 0u8;
                                for _ in 0..15 {
                                    tokio::time::sleep(Duration::from_millis(150)).await;
                                    match db.load_run_logs(&action_run_id, None, 5000) {
                                        Ok(slice) if slice.total_lines > last_total => {
                                            yield Ok::<_, axum::Error>(Event::default()
                                                .event("log")
                                                .data(serde_json::json!({"slice": slice}).to_string()));
                                            last_total = slice.total_lines;
                                            idle = 0;
                                        }
                                        _ => {
                                            idle += 1;
                                            if idle >= 3 {
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                            current_status = new_status_str.clone();
                            yield Ok::<_, axum::Error>(Event::default()
                                .event("status")
                                .data(serde_json::json!({
                                    "status": current_status,
                                    "error": new_error,
                                }).to_string()));
                            if is_ap_status_terminal(&current_status) {
                                let _ = agent_provider::installations::mark_finished(
                                    &db,
                                    &installation_id_for_stream,
                                    &current_status,
                                    &chrono::Utc::now().to_rfc3339(),
                                );
                                return;
                            }
                        }
                    }
                }
                Ok(Err(_recv_err)) => {
                    // Receiver errored (closed / lagged). Drop out so the
                    // client doesn't sit on a dead feed.
                    return;
                }
                Err(_timeout) => {
                    // Poll SQLite directly for status transitions that
                    // didn't come through as broadcast events (e.g.
                    // service restart / cleaned buses).
                    if let Ok(Some(record)) = db.get_run(&action_run_id) {
                        let (new_status, new_error) = agent_provider::installations::verify_terminal_status_with_reason(
                            &db,
                            &installation_id_for_stream,
                            status_to_ap_status(&status_from_state(&record.state)),
                        );
                        if new_status != current_status {
                            // 关流前补抓最后几行日志（同广播分支说明）。
                            if is_ap_status_terminal(&new_status) {
                                let mut idle = 0u8;
                                for _ in 0..15 {
                                    tokio::time::sleep(Duration::from_millis(150)).await;
                                    match db.load_run_logs(&action_run_id, None, 5000) {
                                        Ok(slice) if slice.total_lines > last_total => {
                                            yield Ok::<_, axum::Error>(Event::default()
                                                .event("log")
                                                .data(serde_json::json!({"slice": slice}).to_string()));
                                            last_total = slice.total_lines;
                                            idle = 0;
                                        }
                                        _ => {
                                            idle += 1;
                                            if idle >= 3 {
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                            current_status = new_status.clone();
                            yield Ok::<_, axum::Error>(Event::default()
                                .event("status")
                                .data(serde_json::json!({
                                    "status": current_status,
                                    "error": new_error,
                                }).to_string()));
                            if is_ap_status_terminal(&current_status) {
                                let _ = agent_provider::installations::mark_finished(
                                    &db,
                                    &installation_id_for_stream,
                                    &current_status,
                                    &chrono::Utc::now().to_rfc3339(),
                                );
                                return;
                            }
                        }
                    }
                }
            }
        }
    };

    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}

/// Map an `ActionRunStatus` to the public installation status string
/// the front-end consumes. Mirrors the `state` mapping written by
/// `finish_persist_run` in `action.rs`.
fn status_to_ap_status(s: &ActionRunStatus) -> &'static str {
    match s {
        ActionRunStatus::Running | ActionRunStatus::Stopping => "running",
        ActionRunStatus::Exited => "success",
        ActionRunStatus::Failed => "failed",
        ActionRunStatus::Stopped => "stopped",
        ActionRunStatus::Abandoned => "failed",
    }
}

/// Convert the `state` column written to `runs` (mirrors
/// `action::parse_status`) into an `ActionRunStatus`.
fn status_from_state(state: &str) -> ActionRunStatus {
    match state {
        "running" => ActionRunStatus::Running,
        "stopped" => ActionRunStatus::Stopped,
        "failed" => ActionRunStatus::Failed,
        "abandoned" => ActionRunStatus::Abandoned,
        _ => ActionRunStatus::Exited,
    }
}

fn is_ap_status_terminal(s: &str) -> bool {
    matches!(s, "success" | "failed" | "stopped")
}
