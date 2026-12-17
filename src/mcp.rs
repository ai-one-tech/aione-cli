use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::action::{ActionRunRequest, ActionRunStatus};
use crate::api::{self, ActionDefinitionRequest, AppState};
use crate::config;
use crate::db::ProbeEventFilter;
use crate::pm2::{Pm2ProcessAction, Pm2StartRequest};
use crate::probe;
use crate::term_grid::{CellInput, CellPatch};

const PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, Deserialize)]
pub struct JsonRpcRequest {
    #[serde(default = "default_jsonrpc")]
    #[allow(dead_code)]
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

fn default_jsonrpc() -> String {
    "2.0".to_string()
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

pub async fn dispatch(state: &AppState, req: JsonRpcRequest) -> JsonRpcResponse {
    let id = req.id.clone();
    match req.method.as_str() {
        "initialize" => success(id, handle_initialize()),
        "ping" => success(id, json!({})),
        "tools/list" => success(id, json!({ "tools": list_tools() })),
        "tools/call" => match handle_tools_call(state, req.params).await {
            Ok(value) => success(id, value),
            Err(err) => error_response(id, -32602, err.to_string()),
        },
        other => error_response(id, -32601, format!("Method not found: {other}")),
    }
}

fn success(id: Option<Value>, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".to_string(),
        id,
        result: Some(result),
        error: None,
    }
}

fn error_response(id: Option<Value>, code: i64, message: String) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".to_string(),
        id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message,
            data: None,
        }),
    }
}

fn handle_initialize() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": "aione-cli",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

async fn handle_tools_call(state: &AppState, params: Option<Value>) -> anyhow::Result<Value> {
    let params = params.ok_or_else(|| anyhow!("missing tools/call params"))?;
    let params: ToolCallParams =
        serde_json::from_value(params).context("invalid tools/call params")?;
    let result = call_tool(state, &params.name, params.arguments).await;
    Ok(tool_result_to_json(result))
}

fn tool_result_to_json(result: anyhow::Result<Value>) -> Value {
    match result {
        Ok(value) => json!({
            "content": [{ "type": "text", "text": value.to_string() }],
            "isError": false,
        }),
        Err(err) => json!({
            "content": [{ "type": "text", "text": err.to_string() }],
            "isError": true,
        }),
    }
}

async fn call_tool(state: &AppState, name: &str, args: Value) -> anyhow::Result<Value> {
    match name {
        "action_list" => tool_action_list(state, args).await,
        "action_create" => tool_action_create(state, args).await,
        "action_run" => tool_action_run(state, args).await,
        "action_run_list" => tool_action_run_list(state, args).await,
        "action_run_stop" => tool_action_run_stop(state, args).await,
        "action_run_restart" => tool_action_run_restart(state, args).await,
        "pm2_list" => tool_pm2_list(state, args).await,
        "pm2_create" => tool_pm2_create(state, args).await,
        "pm2_start" => tool_pm2_start(state, args).await,
        "pm2_stop" => tool_pm2_stop(state, args).await,
        "pm2_restart" => tool_pm2_restart(state, args).await,
        "term_grid_list_links" => tool_term_grid_list_links(state, args).await,
        "term_grid_list_grids" => tool_term_grid_list_grids(state, args).await,
        "term_grid_run_grid" => tool_term_grid_run_grid(state, args).await,
        "term_grid_get_run" => tool_term_grid_get_run(state, args).await,
        "term_grid_stop" => tool_term_grid_stop(state, args).await,
        "term_grid_group_list" => tool_term_grid_group_list(state, args).await,
        "term_grid_group_create" => tool_term_grid_group_create(state, args).await,
        "term_grid_group_rename" => tool_term_grid_group_rename(state, args).await,
        "term_grid_group_delete" => tool_term_grid_group_delete(state, args).await,
        "term_grid_cell_add" => tool_term_grid_cell_add(state, args).await,
        "term_grid_cell_update" => tool_term_grid_cell_update(state, args).await,
        "term_grid_cell_clear" => tool_term_grid_cell_clear(state, args).await,
        "probe_event_query" => tool_probe_event_query(state, args).await,
        "probe_app_list" => tool_probe_app_list(state, args).await,
        "probe_session_list" => tool_probe_session_list(state, args).await,
        other => Err(anyhow!("unknown tool `{other}`")),
    }
}

fn parse_args_default<T>(value: Value) -> anyhow::Result<T>
where
    T: serde::de::DeserializeOwned + Default,
{
    if value.is_null() {
        Ok(T::default())
    } else {
        serde_json::from_value(value).context("invalid tool arguments")
    }
}

#[derive(Debug, Deserialize, Default)]
struct ActionListArgs {
    #[serde(default)]
    group: Option<String>,
}

async fn tool_action_list(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: ActionListArgs = parse_args_default(args)?;
    let config = state.inner.config.read().await;
    let actions: Vec<_> = config
        .commands
        .iter()
        .filter(|cmd| {
            args.group
                .as_ref()
                .map_or(true, |group| &cmd.group == group)
        })
        .cloned()
        .collect();
    Ok(serde_json::to_value(actions)?)
}

async fn tool_action_create(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let req: ActionDefinitionRequest =
        serde_json::from_value(args).context("invalid action_create arguments")?;
    let mut config = state.inner.config.write().await;
    let action = api::action_from_request(req, &config, None)
        .map_err(|err| anyhow!(err.message().to_string()))?;
    config.commands.push(action.clone());
    config::save_config(&state.inner.paths.config, &config)?;
    Ok(serde_json::to_value(action)?)
}

#[derive(Debug, Deserialize)]
struct ActionRunArgs {
    id: String,
    #[serde(default)]
    params: BTreeMap<String, String>,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

async fn tool_action_run(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: ActionRunArgs =
        serde_json::from_value(args).context("invalid action_run arguments")?;
    let action = {
        let config = state.inner.config.read().await;
        config
            .commands
            .iter()
            .find(|cmd| cmd.id == args.id)
            .cloned()
            .ok_or_else(|| anyhow!("action `{}` not found", args.id))?
    };
    let request = ActionRunRequest {
        params: args.params,
        cwd: args.cwd,
        env: args.env,
    };
    let snapshot = state.inner.action_runs.run(action, request).await?;
    Ok(serde_json::to_value(snapshot)?)
}

#[derive(Debug, Deserialize, Default)]
struct ActionRunListArgs {
    #[serde(default)]
    action_id: Option<String>,
}

async fn tool_action_run_list(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: ActionRunListArgs = parse_args_default(args)?;
    let list_lines = state
        .inner
        .config
        .read()
        .await
        .settings
        .terminal_log_list_lines
        .max(1);
    let runs = state
        .inner
        .action_runs
        .list(crate::action::LogInclusion::Tail(list_lines), None)
        .await;
    let filtered: Vec<_> = runs
        .into_iter()
        .filter(|run| {
            args.action_id
                .as_ref()
                .map_or(true, |id| &run.meta.action_id == id)
        })
        .collect();
    Ok(serde_json::to_value(filtered)?)
}

#[derive(Debug, Deserialize)]
struct RunIdArgs {
    run_id: String,
}

async fn tool_action_run_stop(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: RunIdArgs =
        serde_json::from_value(args).context("invalid action_run_stop arguments")?;
    let snapshot = state.inner.action_runs.stop(&args.run_id).await?;
    Ok(serde_json::to_value(snapshot)?)
}

async fn tool_action_run_restart(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: RunIdArgs =
        serde_json::from_value(args).context("invalid action_run_restart arguments")?;
    let run_id = args.run_id;
    let old = state
        .inner
        .action_runs
        .get(&run_id, crate::action::LogInclusion::Full)
        .await?;
    let action_id = old.meta.action_id.clone();
    // 运行中的 run：先 stop 再启动（保持旧行为）。
    // 已停止/已失败的 run：直接基于同名 action 启动新 run，避免对不在内存的
    // run 调用 `stop` 报 `unknown action run`。前者负责"重启"，后者负责"再跑一次"。
    if old.meta.status == ActionRunStatus::Running {
        let _ = state.inner.action_runs.stop(&run_id).await?;
        for _ in 0..20 {
            let current = state
                .inner
                .action_runs
                .get(&run_id, crate::action::LogInclusion::Full)
                .await?;
            if current.meta.status != ActionRunStatus::Running {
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
                .ok_or_else(|| anyhow!("action not found"))?
        }
    };
    let snapshot = state
        .inner
        .action_runs
        .run(action, ActionRunRequest::default())
        .await?;
    Ok(serde_json::to_value(snapshot)?)
}

async fn tool_pm2_list(state: &AppState, _args: Value) -> anyhow::Result<Value> {
    let processes = state.inner.pm2.list_processes().await?;
    Ok(serde_json::to_value(processes)?)
}

async fn tool_pm2_create(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let req: Pm2StartRequest =
        serde_json::from_value(args).context("invalid pm2_create arguments")?;
    let response = state.inner.pm2.start_process(req).await?;
    Ok(serde_json::to_value(response)?)
}

#[derive(Debug, Deserialize)]
struct Pm2IdArgs {
    id: i64,
}

async fn tool_pm2_start(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: Pm2IdArgs = serde_json::from_value(args).context("invalid pm2_start arguments")?;
    let response = state
        .inner
        .pm2
        .process_action(args.id, Pm2ProcessAction::Start)
        .await?;
    Ok(serde_json::to_value(response)?)
}

async fn tool_pm2_stop(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: Pm2IdArgs = serde_json::from_value(args).context("invalid pm2_stop arguments")?;
    let response = state
        .inner
        .pm2
        .process_action(args.id, Pm2ProcessAction::Stop)
        .await?;
    Ok(serde_json::to_value(response)?)
}

async fn tool_pm2_restart(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: Pm2IdArgs = serde_json::from_value(args).context("invalid pm2_restart arguments")?;
    let response = state
        .inner
        .pm2
        .process_action(args.id, Pm2ProcessAction::Restart)
        .await?;
    Ok(serde_json::to_value(response)?)
}

async fn tool_term_grid_list_links(state: &AppState, _args: Value) -> anyhow::Result<Value> {
    let config = state.inner.config.read().await;
    let links: Vec<_> = config
        .term_grid_links
        .iter()
        .map(|link| state.inner.term_grid.summarize_link(link))
        .collect();
    Ok(serde_json::to_value(links)?)
}

#[derive(Debug, Deserialize, Default)]
struct TermGridListGridsArgs {
    #[serde(default)]
    link_id: Option<String>,
}

async fn tool_term_grid_list_grids(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridListGridsArgs = parse_args_default(args)?;
    let config = state.inner.config.read().await;
    let grids = match args.link_id {
        Some(link_id) => {
            let link = config
                .term_grid_links
                .iter()
                .find(|link| link.id == link_id)
                .ok_or_else(|| anyhow!("term-grid link `{link_id}` not found"))?;
            state.inner.term_grid.actions_for_link(link)?
        }
        None => state
            .inner
            .term_grid
            .actions_for_links(&config.term_grid_links),
    };
    Ok(serde_json::to_value(grids)?)
}

#[derive(Debug, Deserialize)]
struct TermGridRunArgs {
    id: String,
    #[serde(default)]
    params: BTreeMap<String, String>,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct TermGridGetRunArgs {
    id: String,
    #[serde(default)]
    log_lines: Option<usize>,
    #[serde(default)]
    include_logs: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TermGridStopArgs {
    id: String,
}

async fn tool_term_grid_run_grid(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridRunArgs =
        serde_json::from_value(args).context("invalid term_grid_run_grid arguments")?;
    let action = {
        let config = state.inner.config.read().await;
        state
            .inner
            .term_grid
            .find_action(&config.term_grid_links, &args.id)?
            .ok_or_else(|| anyhow!("term-grid grid `{}` not found", args.id))?
    };
    let action_id = action.id.clone();

    // 幂等语义：若 cell 已在跑，直接返回当前 snapshot，不 stop、不 spawn。
    // 与 `tool_action_run` 的行为一致——同 action 同一时刻只允许一个 run。
    // 主动重启请走前端 UI 的"重启"按钮或 HTTP DELETE/POST 显式重启路径，
    // 避免被自动化脚本误触发"kill + 再起"。
    if let Some(active_run_id) = state.inner.action_runs.active_run_id(&action_id).await {
        if state.inner.action_runs.is_action_running(&action_id).await {
            let snapshot = state
                .inner
                .action_runs
                .get(&active_run_id, crate::action::LogInclusion::None)
                .await?;
            return Ok(serde_json::to_value(snapshot)?);
        }
    }

    let request = ActionRunRequest {
        params: args.params,
        cwd: args.cwd,
        env: args.env,
    };
    let snapshot = state.inner.action_runs.run(action, request).await?;
    Ok(serde_json::to_value(snapshot)?)
}

async fn tool_term_grid_get_run(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridGetRunArgs =
        serde_json::from_value(args).context("invalid term_grid_get_run arguments")?;
    let action_id = {
        let config = state.inner.config.read().await;
        state
            .inner
            .term_grid
            .find_action(&config.term_grid_links, &args.id)?
            .ok_or_else(|| anyhow!("term-grid grid `{}` not found", args.id))?
            .id
    };

    let default_list_lines = state
        .inner
        .config
        .read()
        .await
        .settings
        .terminal_log_list_lines
        .max(1);
    let resolved_lines = args.log_lines.unwrap_or(default_list_lines).max(1);
    let raw_inclusion = args.include_logs.as_deref();
    let inclusion = if args.log_lines.is_some() && raw_inclusion.is_none() {
        crate::action::LogInclusion::Tail(resolved_lines)
    } else {
        crate::action::LogInclusion::from_query(raw_inclusion, resolved_lines)
    };

    let Some(run_id) = state.inner.action_runs.active_run_id(&action_id).await else {
        return Ok(serde_json::json!({
            "action_id": action_id,
            "status": "stopped",
        }));
    };
    let snapshot = state.inner.action_runs.get(&run_id, inclusion).await?;
    Ok(serde_json::to_value(snapshot)?)
}

async fn tool_term_grid_stop(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridStopArgs =
        serde_json::from_value(args).context("invalid term_grid_stop arguments")?;
    let action_id = {
        let config = state.inner.config.read().await;
        state
            .inner
            .term_grid
            .find_action(&config.term_grid_links, &args.id)?
            .ok_or_else(|| anyhow!("term-grid grid `{}` not found", args.id))?
            .id
    };

    let Some(run_id) = state.inner.action_runs.active_run_id(&action_id).await else {
        return Ok(serde_json::json!({
            "action_id": action_id,
            "status": "stopped",
        }));
    };
    let snapshot = state.inner.action_runs.stop(&run_id).await?;
    Ok(serde_json::to_value(snapshot)?)
}

async fn term_grid_link(
    state: &AppState,
    link_id: &str,
) -> anyhow::Result<crate::config::TermGridLink> {
    state
        .inner
        .config
        .read()
        .await
        .term_grid_links
        .iter()
        .find(|link| link.id == link_id)
        .cloned()
        .ok_or_else(|| anyhow!("term-grid link `{link_id}` not found"))
}

#[derive(Debug, Deserialize)]
struct TermGridGroupListArgs {
    link_id: String,
}

async fn tool_term_grid_group_list(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridGroupListArgs =
        serde_json::from_value(args).context("invalid term_grid_group_list arguments")?;
    let link = term_grid_link(state, &args.link_id).await?;
    Ok(serde_json::to_value(
        state.inner.term_grid.list_groups(&link)?,
    )?)
}

#[derive(Debug, Deserialize)]
struct TermGridGroupCreateArgs {
    link_id: String,
    file: String,
    #[serde(default)]
    name: Option<String>,
}

async fn tool_term_grid_group_create(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridGroupCreateArgs =
        serde_json::from_value(args).context("invalid term_grid_group_create arguments")?;
    let link = term_grid_link(state, &args.link_id).await?;
    let group = state
        .inner
        .term_grid
        .create_group(&link, &args.file, args.name.as_deref())
        .await?;
    Ok(serde_json::to_value(group)?)
}

#[derive(Debug, Deserialize)]
struct TermGridGroupRenameArgs {
    link_id: String,
    file: String,
    name: String,
}

async fn tool_term_grid_group_rename(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridGroupRenameArgs =
        serde_json::from_value(args).context("invalid term_grid_group_rename arguments")?;
    let link = term_grid_link(state, &args.link_id).await?;
    let group = state
        .inner
        .term_grid
        .rename_group(&link, &args.file, &args.name)
        .await?;
    Ok(serde_json::to_value(group)?)
}

#[derive(Debug, Deserialize)]
struct TermGridGroupDeleteArgs {
    link_id: String,
    file: String,
}

async fn tool_term_grid_group_delete(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridGroupDeleteArgs =
        serde_json::from_value(args).context("invalid term_grid_group_delete arguments")?;
    let link = term_grid_link(state, &args.link_id).await?;
    api::delete_term_grid_group_and_runs(state, &link, &args.file)
        .await
        .map_err(|err| anyhow!(err.message().to_string()))?;
    Ok(json!({ "ok": true }))
}

/// 取出并移除 `key` 对应的字符串参数，剩余字段原样交给 `CellInput` / `CellPatch`
/// 解析（二者都 `deny_unknown_fields`，不能与定位参数 flatten 在一起）。
fn take_string_arg(args: &mut serde_json::Map<String, Value>, key: &str) -> anyhow::Result<String> {
    match args.remove(key) {
        Some(Value::String(value)) => Ok(value),
        _ => Err(anyhow!("`{key}` is required and must be a string")),
    }
}

fn into_object(args: Value, tool: &str) -> anyhow::Result<serde_json::Map<String, Value>> {
    match args {
        Value::Object(map) => Ok(map),
        _ => Err(anyhow!("invalid {tool} arguments: expected an object")),
    }
}

async fn tool_term_grid_cell_add(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let mut args = into_object(args, "term_grid_cell_add")?;
    let link_id = take_string_arg(&mut args, "link_id")?;
    let file = take_string_arg(&mut args, "file")?;
    let input: CellInput = serde_json::from_value(Value::Object(args))
        .context("invalid term_grid_cell_add arguments")?;
    let link = term_grid_link(state, &link_id).await?;
    let group = state.inner.term_grid.add_cell(&link, &file, input).await?;
    Ok(serde_json::to_value(group)?)
}

async fn tool_term_grid_cell_update(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let mut args = into_object(args, "term_grid_cell_update")?;
    let link_id = take_string_arg(&mut args, "link_id")?;
    let file = take_string_arg(&mut args, "file")?;
    let cell_id = take_string_arg(&mut args, "cell_id")?;
    let patch: CellPatch = serde_json::from_value(Value::Object(args))
        .context("invalid term_grid_cell_update arguments")?;
    let link = term_grid_link(state, &link_id).await?;
    let group = state
        .inner
        .term_grid
        .update_cell(&link, &file, &cell_id, patch)
        .await?;
    Ok(serde_json::to_value(group)?)
}

#[derive(Debug, Deserialize)]
struct TermGridCellClearArgs {
    link_id: String,
    file: String,
    cell_id: String,
}

async fn tool_term_grid_cell_clear(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: TermGridCellClearArgs =
        serde_json::from_value(args).context("invalid term_grid_cell_clear arguments")?;
    let link = term_grid_link(state, &args.link_id).await?;
    let group = state
        .inner
        .term_grid
        .clear_cell(&link, &args.file, &args.cell_id)
        .await?;
    Ok(serde_json::to_value(group)?)
}

#[derive(Debug, Deserialize, Default)]
struct ProbeEventQueryArgs {
    #[serde(default)]
    app_id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default, rename = "type")]
    event_type: Option<String>,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    since: Option<String>,
    #[serde(default)]
    until: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default = "default_probe_query_limit")]
    limit: i64,
}

fn default_probe_query_limit() -> i64 {
    100
}

async fn tool_probe_event_query(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: ProbeEventQueryArgs = parse_args_default(args)?;
    let since = args
        .since
        .as_deref()
        .map(probe::parse_rfc3339)
        .transpose()?;
    let until = args
        .until
        .as_deref()
        .map(probe::parse_rfc3339)
        .transpose()?;
    let filter = ProbeEventFilter {
        app_id: args.app_id,
        session_id: args.session_id,
        event_type: args.event_type,
        level: args.level,
        since,
        until,
        q: args.q,
    };
    let limit = args.limit.clamp(1, 1000);
    // MCP tool only exposes `limit`; default offset to 0. Pagination through
    // MCP can be added later if needed.
    let events = state.inner.probe.query(&filter, limit, 0)?;
    Ok(serde_json::to_value(events)?)
}

async fn tool_probe_app_list(state: &AppState, _args: Value) -> anyhow::Result<Value> {
    let apps = state.inner.probe.list_apps()?;
    Ok(serde_json::to_value(apps)?)
}

#[derive(Debug, Deserialize, Default)]
struct ProbeSessionListArgs {
    #[serde(default)]
    app_id: Option<String>,
}

async fn tool_probe_session_list(state: &AppState, args: Value) -> anyhow::Result<Value> {
    let args: ProbeSessionListArgs = parse_args_default(args)?;
    let sessions = state.inner.probe.list_sessions(args.app_id.as_deref())?;
    Ok(serde_json::to_value(sessions)?)
}

fn tool(name: &str, description: &str, input_schema: Value) -> McpTool {
    McpTool {
        name: name.to_string(),
        description: description.to_string(),
        input_schema,
    }
}

fn list_tools() -> Vec<McpTool> {
    vec![
        tool(
            "action_list",
            "列出已配置的 action，可按 group 过滤",
            json!({
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "可选，按分组名过滤" }
                }
            }),
        ),
        tool(
            "action_create",
            "创建一个新的 action",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "可选，自定义 action id" },
                    "name": { "type": "string", "description": "action 名称" },
                    "group": { "type": "string", "description": "可选，分组名" },
                    "cwd": { "type": "string", "description": "可选，工作目录" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "可选，环境变量" },
                    "env_file": { "type": "string", "description": "可选，env 文件路径" },
                    "command": { "type": "string", "description": "要执行的 shell 命令" }
                },
                "required": ["name", "command"]
            }),
        ),
        tool(
            "action_run",
            "启动一次 action run",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "action id" },
                    "params": { "type": "object", "additionalProperties": { "type": "string" }, "description": "可选，命令模板参数" },
                    "cwd": { "type": "string", "description": "可选，覆盖工作目录" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "可选，覆盖/追加环境变量" }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "action_run_list",
            "列出全部 action run，可按 action_id 过滤",
            json!({
                "type": "object",
                "properties": {
                    "action_id": { "type": "string", "description": "可选，按 action id 过滤" }
                }
            }),
        ),
        tool(
            "action_run_stop",
            "停止一个正在运行的 action run",
            json!({
                "type": "object",
                "properties": {
                    "run_id": { "type": "string", "description": "要停止的 run id" }
                },
                "required": ["run_id"]
            }),
        ),
        tool(
            "action_run_restart",
            "重启一个 action run（对普通 action 与 term-grid grid 均适用）。停止旧 run，重新解析对应的 action 定义，并启动一次新 run。",
            json!({
                "type": "object",
                "properties": {
                    "run_id": { "type": "string", "description": "要重启的 run id" }
                },
                "required": ["run_id"]
            }),
        ),
        tool(
            "pm2_list",
            "列出全部 pm2 管理的进程",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "pm2_create",
            "创建并启动一个新的 pm2 进程",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "pm2 进程名称" },
                    "namespace": { "type": "string", "description": "可选，pm2 namespace" },
                    "cwd": { "type": "string", "description": "可选，工作目录" },
                    "command": { "type": "string", "description": "要执行的 shell 命令" }
                },
                "required": ["name", "command"]
            }),
        ),
        tool(
            "pm2_start",
            "启动一个已存在的 pm2 进程",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "pm2 进程 id" }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "pm2_stop",
            "停止一个 pm2 进程",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "pm2 进程 id" }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "pm2_restart",
            "重启一个 pm2 进程",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "pm2 进程 id" }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "term_grid_list_links",
            "列出已关联的 term-grid 项目",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "term_grid_list_grids",
            "列出某个（或全部）已关联 term-grid 项目下的全部 grid（cell）",
            json!({
                "type": "object",
                "properties": {
                    "link_id": { "type": "string", "description": "可选，term-grid link id，省略则返回全部已关联项目的 grid" }
                }
            }),
        ),
        tool(
            "term_grid_run_grid",
            "启动指定的 term-grid grid（cell）。如果该 grid 已有 run 在跑（status==Running），本工具会先 stop 旧 run、再 spawn 新 run（restart-first 语义）；如果未在跑则直接启动。grid id 格式为 term-grid:{link}:{file}:{cell}，可通过 term_grid_list_grids 获取。该工具是 term-grid 独立运行入口，不需要再借助 action_run_restart。要仅查看当前 run 的状态与日志而不重启，使用 term_grid_get_run；要仅停止旧 run（不重启），使用 term_grid_stop。",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "grid id，格式 term-grid:{link}:{file}:{cell}" },
                    "params": { "type": "object", "additionalProperties": { "type": "string" }, "description": "可选，命令模板参数" },
                    "cwd": { "type": "string", "description": "可选，覆盖工作目录" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "可选，覆盖/追加环境变量" }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "term_grid_get_run",
            "获取 term-grid grid 的当前运行状态和日志。grid id 格式为 term-grid:{link}:{file}:{cell}，可通过 term_grid_list_grids 获取。若该 grid 当前无 active run，返回 \"action_id\":\"...\",\"status\":\"stopped\"；若在跑，则返回 ActionRunSnapshot（meta + logs）。可选 log_lines（拉取尾部 N 条日志，默认从 config.terminal_log_list_lines 取）与 include_logs（none/tail/full）。",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "grid id，格式 term-grid:{link}:{file}:{cell}" },
                    "log_lines": { "type": "integer", "description": "可选，拉取尾部 N 条日志，不指定 include_logs 时默认 tail 模式" },
                    "include_logs": { "type": "string", "description": "可选，none/tail/full；默认 tail(log_lines)" }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "term_grid_stop",
            "停止 term-grid grid 的当前运行（不重启）。grid id 格式为 term-grid:{link}:{file}:{cell}，可通过 term_grid_list_grids 获取。若该 grid 当前无 active run，返回 \"action_id\":\"...\",\"status\":\"stopped\"；若在跑，则 stop 当前 run 并返回 ActionRunSnapshot（status 为 stopped 或失败/killed）。",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "grid id，格式 term-grid:{link}:{file}:{cell}" }
                },
                "required": ["id"]
            }),
        ),
        tool(
            "term_grid_group_list",
            "列出某个 term-grid 项目下的全部分组（每个 .tg 文件一个分组），包含只有空槽位的分组与每个 cell 的完整可编辑字段（含空槽位）。解析失败的文件会带 error 字段。",
            json!({
                "type": "object",
                "properties": {
                    "link_id": { "type": "string", "description": "term-grid link id，可通过 term_grid_list_links 获取" }
                },
                "required": ["link_id"]
            }),
        ),
        tool(
            "term_grid_group_create",
            "新建分组：在项目的 .term-grid/ 目录下创建一个独立的 .tg 文件（默认 2x2 空槽位）。目录不存在时会自动创建。",
            json!({
                "type": "object",
                "properties": {
                    "link_id": { "type": "string" },
                    "file": { "type": "string", "description": "文件名（不含 .tg），仅限小写字母/数字/-/_，且以字母或数字开头；决定 grid id，创建后不可改" },
                    "name": { "type": "string", "description": "可选，显示名，可为中文；缺省同 file" }
                },
                "required": ["link_id", "file"]
            }),
        ),
        tool(
            "term_grid_group_rename",
            "重命名分组：只修改显示名 name，文件名不变（grid id 依赖文件名）。",
            json!({
                "type": "object",
                "properties": {
                    "link_id": { "type": "string" },
                    "file": { "type": "string", "description": "分组文件名（不含 .tg）" },
                    "name": { "type": "string" }
                },
                "required": ["link_id", "file", "name"]
            }),
        ),
        tool(
            "term_grid_group_delete",
            "删除分组（.tg 文件）。会先停止该分组下运行中的 grid，并清理它们的自启动记录，再删除文件。不可恢复。",
            json!({
                "type": "object",
                "properties": {
                    "link_id": { "type": "string" },
                    "file": { "type": "string", "description": "分组文件名（不含 .tg）" }
                },
                "required": ["link_id", "file"]
            }),
        ),
        tool(
            "term_grid_cell_add",
            "在分组中新增 cell：优先填入第一个空槽位；没有空槽位时自动增加一行（最多 10 行）。其他 cell 的位置与合并单元格不变。",
            json!({
                "type": "object",
                "properties": {
                    "link_id": { "type": "string" },
                    "file": { "type": "string", "description": "分组文件名（不含 .tg）" },
                    "title": { "type": "string", "description": "1-50 字符" },
                    "command": { "type": "object", "description": "平台命令。default 必填；可选 win32 / darwin / linux 覆盖对应平台", "properties": { "default": { "type": "string" }, "win32": { "type": "string" }, "darwin": { "type": "string" }, "linux": { "type": "string" } }, "required": ["default"] },
                    "cwd": { "type": "string", "description": "可选，相对项目根或绝对路径，默认 ." },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "env_files": { "type": "array", "items": { "type": "string" } },
                    "border_color": { "type": "string", "description": "可选，#rrggbb" },
                    "delay": { "type": "integer", "description": "可选，启动延迟毫秒，0-60000" },
                    "order": { "type": "integer", "description": "可选，启动/显示顺序 1-9999，小的在前，相同则并行启动" }
                },
                "required": ["link_id", "file", "title", "command"]
            }),
        ),
        tool(
            "term_grid_cell_update",
            "更新 cell：只修改传入的字段；command 与 border_color 传 null 表示清除。id/colSpan/rowSpan 不可修改。已在运行的实例不会自动重启，修改在下次启动生效。",
            json!({
                "type": "object",
                "properties": {
                    "link_id": { "type": "string" },
                    "file": { "type": "string", "description": "分组文件名（不含 .tg）" },
                    "cell_id": { "type": "string", "description": "cell id，可通过 term_grid_group_list 获取" },
                    "title": { "type": "string" },
                    "command": { "type": "object", "description": "平台命令。default 必填；可选 win32 / darwin / linux 覆盖对应平台", "properties": { "default": { "type": "string" }, "win32": { "type": "string" }, "darwin": { "type": "string" }, "linux": { "type": "string" } }, "required": ["default"] },
                    "cwd": { "type": "string" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "env_files": { "type": "array", "items": { "type": "string" } },
                    "border_color": { "type": ["string", "null"] },
                    "delay": { "type": "integer" },
                    "order": { "type": "integer", "description": "启动/显示顺序 1-9999" }
                },
                "required": ["link_id", "file", "cell_id"]
            }),
        ),
        tool(
            "term_grid_cell_clear",
            "清空 cell：该位置变回空槽位（去掉命令/环境变量/边框色），id、位置与其他 cell 不变。运行中的实例不会被自动停止。",
            json!({
                "type": "object",
                "properties": {
                    "link_id": { "type": "string" },
                    "file": { "type": "string", "description": "分组文件名（不含 .tg）" },
                    "cell_id": { "type": "string" }
                },
                "required": ["link_id", "file", "cell_id"]
            }),
        ),
        tool(
            "probe_event_query",
            "查询 Coding Tools 上报的事件（如 AI/后端通过 HTTP 上报的调试日志），支持按 app_id/session_id/type/level/时间范围/关键词过滤，按时间倒序返回",
            json!({
                "type": "object",
                "properties": {
                    "app_id": { "type": "string", "description": "可选，按应用标识过滤" },
                    "session_id": { "type": "string", "description": "可选，按调试会话 id 过滤" },
                    "type": { "type": "string", "description": "可选，按事件类型过滤，当前只有 `log`" },
                    "level": { "type": "string", "description": "可选，按日志级别过滤，如 info/warn/error/debug" },
                    "since": { "type": "string", "description": "可选，RFC3339 时间，只返回该时间之后的事件" },
                    "until": { "type": "string", "description": "可选，RFC3339 时间，只返回该时间之前的事件" },
                    "q": { "type": "string", "description": "可选，对 message 字段做模糊关键词匹配" },
                    "limit": { "type": "integer", "description": "可选，返回条数上限，默认 100，最大 1000" }
                }
            }),
        ),
        tool(
            "probe_app_list",
            "列出所有出现过的 Coding Tools 应用标识（app_id）",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "probe_session_list",
            "列出 Coding Tools 调试会话（session_id），含每个会话的事件数、首次/最近上报时间，可按 app_id 过滤",
            json!({
                "type": "object",
                "properties": {
                    "app_id": { "type": "string", "description": "可选，按应用标识过滤" }
                }
            }),
        ),
    ]
}
