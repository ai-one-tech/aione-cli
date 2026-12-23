//! Codex 适配器：`codex exec --json`（JSONL 事件）。

use std::path::PathBuf;

use serde_json::Value;

use super::{
    probe_binary_version, probe_via_stdio, scan_skills_dir, tool_call_content, truncate_chars,
    AgentAdapter, AgentEvent, CodecStep, Detect, ExecContext, IntegrationMode, ModelInfo,
    SessionCodec, SessionLaunch, TurnEnd,
};
use crate::runner::protocol::{SkillInfo, SkillScope};

pub struct CodexAdapter;

const OUTPUT_MAX_CHARS: usize = 2000;

const MODEL_LIST_REQUEST_ID: i64 = 2;

fn probe_models_via_app_server(binary: &str) -> Result<Vec<ModelInfo>, String> {
    let requests = [
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "clientInfo": { "name": "aione-cli", "version": env!("CARGO_PKG_VERSION") } }
        }),
        serde_json::json!({ "jsonrpc": "2.0", "method": "initialized" }),
        serde_json::json!({
            "jsonrpc": "2.0", "id": MODEL_LIST_REQUEST_ID, "method": "model/list", "params": {}
        }),
    ];
    probe_via_stdio(binary, &["app-server"], &requests, |value| {
        if value.get("id").and_then(Value::as_i64) != Some(MODEL_LIST_REQUEST_ID) {
            return None;
        }
        // 命中 id 但带 error 时返回空列表，由调用方回退。
        Some(parse_codex_models(value.get("result")?))
    })
}

/// 解析 `model/list` 的 `result.data`：跳过 `hidden` 项，按 `model`（缺省 `id`）去重。
fn parse_codex_models(result: &Value) -> Vec<ModelInfo> {
    let mut seen = std::collections::HashSet::new();
    result
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| m.get("hidden").and_then(Value::as_bool) != Some(true))
        .filter_map(|m| {
            m.get("model")
                .or_else(|| m.get("id"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .filter(|id| seen.insert(id.to_string()))
        .map(|id| ModelInfo { id: id.to_string() })
        .collect()
}

/// 回退：只读 `~/.codex/config.toml` 顶层的默认模型。
fn configured_model() -> Vec<ModelInfo> {
    let path = dirs::home_dir()
        .unwrap_or_default()
        .join(".codex/config.toml");
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    content
        .parse::<toml_edit::DocumentMut>()
        .ok()
        .and_then(|doc| {
            doc.get("model")
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .filter(|m| !m.trim().is_empty())
        .map(|id| vec![ModelInfo { id }])
        .unwrap_or_default()
}

/// 任务工具 MCP 的 `-c` 覆盖项（令牌走环境变量，不进命令行）。
fn mcp_overrides(ctx: &ExecContext) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(grant) = &ctx.task_tools {
        let name = super::TASK_TOOLS_SERVER_NAME;
        args.push("-c".to_string());
        args.push(format!("mcp_servers.{name}.url=\"{}\"", grant.mcp_url));
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{name}.bearer_token_env_var=\"{}\"",
            super::TASK_TOOLS_TOKEN_ENV
        ));
    }
    args
}

const REQ_INITIALIZE: i64 = 1;
const REQ_THREAD: i64 = 2;
/// 之后的请求 id（turn/start、turn/steer、turn/interrupt）自增。
const REQ_DYNAMIC_BASE: i64 = 100;

/// codex app-server（JSON-RPC）会话 codec。
///
/// 握手：`initialize` → `initialized` → `thread/start`（或 `thread/resume`）；
/// 之后 `turn/start` 开新一轮、`turn/steer` 在进行中追加、`turn/interrupt` 中断。
pub struct CodexCodec {
    model: Option<String>,
    cwd: Option<String>,
    resume: Option<String>,
    thread_id: Option<String>,
    turn_id: Option<String>,
    /// turn/start 已发出、尚未拿到 turn id 之前为 true。
    turn_active: bool,
    /// 线程就绪前收到的输入。
    pending_inputs: Vec<String>,
    /// 轮已开始但 turn id 未知时收到的追加。
    pending_steers: Vec<String>,
    interrupt_requested: bool,
    next_id: i64,
    /// 本轮最后一条智能体消息，用作最终答复。
    last_agent_text: Option<String>,
}

impl CodexCodec {
    pub fn new(model: Option<String>, cwd: Option<String>, resume: Option<String>) -> Self {
        Self {
            model,
            cwd,
            resume,
            thread_id: None,
            turn_id: None,
            turn_active: false,
            pending_inputs: Vec::new(),
            pending_steers: Vec::new(),
            interrupt_requested: false,
            next_id: REQ_DYNAMIC_BASE,
            last_agent_text: None,
        }
    }

    fn id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }

    fn text_input(text: &str) -> Value {
        serde_json::json!([{ "type": "text", "text": text }])
    }

    fn start_turn(&mut self, text: &str) -> String {
        self.turn_active = true;
        self.turn_id = None;
        self.interrupt_requested = false;
        self.last_agent_text = None;
        let id = self.id();
        serde_json::json!({
            "jsonrpc": "2.0", "id": id, "method": "turn/start",
            "params": { "threadId": self.thread_id, "input": Self::text_input(text) }
        })
        .to_string()
    }

    fn steer(&mut self, text: &str) -> Option<String> {
        let turn = self.turn_id.clone()?;
        let id = self.id();
        Some(
            serde_json::json!({
                "jsonrpc": "2.0", "id": id, "method": "turn/steer",
                "params": {
                    "threadId": self.thread_id,
                    "expectedTurnId": turn,
                    "input": Self::text_input(text)
                }
            })
            .to_string(),
        )
    }

    /// turn id 拿到后补发积压的追加。
    fn flush_steers(&mut self) -> Vec<String> {
        let steers = std::mem::take(&mut self.pending_steers);
        steers.iter().filter_map(|t| self.steer(t)).collect()
    }

    fn handle_response(&mut self, value: &Value, step: &mut CodecStep) {
        let id = value.get("id").and_then(Value::as_i64).unwrap_or(-1);
        if let Some(error) = value.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("请求失败");
            step.events.push(AgentEvent::Error(format!(
                "codex app-server 请求出错：{message}"
            )));
            // 握手阶段失败：整轮无法进行；轮进行中收到的请求失败则不终止本轮。
            if id == REQ_INITIALIZE || id == REQ_THREAD {
                step.turn_end = Some(TurnEnd::Failed(message.to_string()));
            }
            return;
        }
        let result = value.get("result");
        match id {
            REQ_INITIALIZE => {
                step.writes.push(
                    serde_json::json!({ "jsonrpc": "2.0", "method": "initialized" }).to_string(),
                );
                let mut params = serde_json::Map::new();
                params.insert("approvalPolicy".into(), "never".into());
                if let Some(model) = &self.model {
                    params.insert("model".into(), model.clone().into());
                }
                if let Some(cwd) = &self.cwd {
                    params.insert("cwd".into(), cwd.clone().into());
                }
                let method = if let Some(thread) = &self.resume {
                    params.insert("threadId".into(), thread.clone().into());
                    "thread/resume"
                } else {
                    "thread/start"
                };
                step.writes.push(
                    serde_json::json!({
                        "jsonrpc": "2.0", "id": REQ_THREAD, "method": method, "params": params
                    })
                    .to_string(),
                );
            }
            REQ_THREAD => {
                let thread = result
                    .and_then(|r| r.pointer("/thread/id"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if let Some(thread) = thread {
                    step.session_id = Some(thread.clone());
                    self.thread_id = Some(thread);
                    let inputs = std::mem::take(&mut self.pending_inputs);
                    // 线程就绪前只可能积压「开启本轮」的第一条，其余按追加处理。
                    let mut iter = inputs.into_iter();
                    if let Some(first) = iter.next() {
                        let line = self.start_turn(&first);
                        step.writes.push(line);
                        self.pending_steers.extend(iter);
                    }
                } else {
                    step.events.push(AgentEvent::Error(
                        "codex app-server 未返回线程 id".to_string(),
                    ));
                    step.turn_end = Some(TurnEnd::Failed("未返回线程 id".to_string()));
                }
            }
            _ => {
                // turn/start 的应答带 turn id；steer / interrupt 的应答不需要处理。
                if let Some(turn) = result
                    .and_then(|r| r.pointer("/turn/id"))
                    .and_then(Value::as_str)
                {
                    if self.turn_id.is_none() {
                        self.turn_id = Some(turn.to_string());
                        step.writes.extend(self.flush_steers());
                    }
                }
            }
        }
    }

    fn handle_notification(&mut self, method: &str, params: &Value, step: &mut CodecStep) {
        match method {
            "turn/started" => {
                if let Some(turn) = params.pointer("/turn/id").and_then(Value::as_str) {
                    if self.turn_id.is_none() {
                        self.turn_id = Some(turn.to_string());
                        step.writes.extend(self.flush_steers());
                    }
                }
            }
            "item/started" => {
                if let Some(item) = params.get("item") {
                    step.events.extend(app_server_item(item, true));
                }
            }
            "item/completed" => {
                if let Some(item) = params.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("agentMessage") {
                        if let Some(text) = item.get("text").and_then(Value::as_str) {
                            self.last_agent_text = Some(text.to_string());
                        }
                    }
                    step.events.extend(app_server_item(item, false));
                }
            }
            "turn/completed" => {
                let status = params
                    .pointer("/turn/status")
                    .and_then(Value::as_str)
                    .unwrap_or("completed");
                self.turn_active = false;
                self.turn_id = None;
                match status {
                    "interrupted" => {
                        step.events.push(AgentEvent::Done(None));
                        step.turn_end = Some(TurnEnd::Interrupted);
                    }
                    "failed" => {
                        let message = params
                            .pointer("/turn/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("执行失败")
                            .to_string();
                        step.events.push(AgentEvent::Error(message.clone()));
                        step.events.push(AgentEvent::Done(None));
                        step.turn_end = Some(TurnEnd::Failed(message));
                    }
                    _ => {
                        step.events
                            .push(AgentEvent::Done(self.last_agent_text.take()));
                        step.turn_end = Some(TurnEnd::Completed);
                    }
                }
                self.interrupt_requested = false;
            }
            "error" => {
                // 可重试的错误由 codex 自行处理，只有终态错误才会伴随 turn/completed(failed)。
                let will_retry = params
                    .get("willRetry")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !will_retry {
                    let message = params
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("出错");
                    step.events.push(AgentEvent::Error(message.to_string()));
                }
            }
            // thread/*、hook/*、mcpServer/*、account/*、item/*/delta 等通知对用户无意义。
            _ => {}
        }
    }
}

impl SessionCodec for CodexCodec {
    fn open(&mut self) -> Vec<String> {
        vec![serde_json::json!({
            "jsonrpc": "2.0", "id": REQ_INITIALIZE, "method": "initialize",
            "params": { "clientInfo": { "name": "aione-cli", "version": env!("CARGO_PKG_VERSION") } }
        })
        .to_string()]
    }

    fn send_input(&mut self, text: &str) -> Vec<String> {
        if self.thread_id.is_none() {
            self.pending_inputs.push(text.to_string());
            return Vec::new();
        }
        if !self.turn_active {
            return vec![self.start_turn(text)];
        }
        match self.steer(text) {
            Some(line) => vec![line],
            None => {
                self.pending_steers.push(text.to_string());
                Vec::new()
            }
        }
    }

    fn interrupt(&mut self) -> Vec<String> {
        self.interrupt_requested = true;
        match (self.thread_id.clone(), self.turn_id.clone()) {
            (Some(thread), Some(turn)) => {
                let id = self.id();
                vec![serde_json::json!({
                    "jsonrpc": "2.0", "id": id, "method": "turn/interrupt",
                    "params": { "threadId": thread, "turnId": turn }
                })
                .to_string()]
            }
            _ => Vec::new(),
        }
    }

    fn on_line(&mut self, line: &str) -> CodecStep {
        let mut step = CodecStep::default();
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            step.events.push(AgentEvent::Raw(line.to_string()));
            return step;
        };
        let method = value.get("method").and_then(Value::as_str);
        let has_id = value.get("id").is_some();
        match (method, has_id) {
            // 服务端请求（审批、征询等）：已用 approvalPolicy=never，其余一律拒绝，避免挂死。
            (Some(method), true) => {
                step.writes.push(
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": value.get("id").cloned().unwrap_or(Value::Null),
                        "error": { "code": -32601, "message": format!("aione-cli 不支持服务端请求 {method}") }
                    })
                    .to_string(),
                );
                step.events.push(AgentEvent::Raw(format!(
                    "已拒绝 codex 服务端请求：{method}"
                )));
            }
            (Some(method), false) => {
                let params = value.get("params").cloned().unwrap_or(Value::Null);
                self.handle_notification(method, &params, &mut step);
            }
            (None, true) => self.handle_response(&value, &mut step),
            _ => step.events.push(AgentEvent::Raw(line.to_string())),
        }
        step
    }
}

/// app-server 的 ThreadItem → 统一事件（与 `codex exec --json` 的映射保持一致）。
fn app_server_item(item: &Value, started: bool) -> Vec<AgentEvent> {
    let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
    let text = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or("");
    match (item_type, started) {
        ("agentMessage", false) => {
            let t = text("text");
            if t.is_empty() {
                Vec::new()
            } else {
                vec![AgentEvent::Text(t.to_string())]
            }
        }
        ("commandExecution", true) => vec![AgentEvent::ToolCall(tool_call_content(
            "shell",
            &serde_json::json!({ "command": text("command") }),
        ))],
        ("commandExecution", false) => {
            let exit = item
                .get("exitCode")
                .and_then(Value::as_i64)
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".to_string());
            vec![AgentEvent::Raw(format!(
                "exit_code={exit}: {}",
                truncate_chars(text("aggregatedOutput"), OUTPUT_MAX_CHARS)
            ))]
        }
        ("mcpToolCall", true) => {
            let name = format!("{}.{}", text("server"), text("tool"));
            let args = item.get("arguments").cloned().unwrap_or(Value::Null);
            vec![AgentEvent::ToolCall(tool_call_content(&name, &args))]
        }
        ("fileChange", false) => {
            let changes = item.get("changes").cloned().unwrap_or(Value::Null);
            vec![AgentEvent::ToolCall(tool_call_content(
                "file_change",
                &changes,
            ))]
        }
        ("webSearch", true) => vec![AgentEvent::ToolCall(tool_call_content(
            "web_search",
            &serde_json::json!({ "query": text("query") }),
        ))],
        // 用户消息（本端已记录）、思考过程、各类配对的另一半：不上报。
        _ => Vec::new(),
    }
}

impl AgentAdapter for CodexAdapter {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn binary(&self) -> &'static str {
        "codex"
    }

    fn detect(&self) -> Detect {
        probe_binary_version(self.binary())
    }

    fn list_models(&self) -> Vec<ModelInfo> {
        // `codex app-server` 的 JSON-RPC `model/list` 返回 codex 自己（含自定义
        // provider、鉴权）解析出的可用模型。失败时回退为只上报 config.toml 里的默认模型。
        match probe_models_via_app_server(self.binary()) {
            Ok(models) if !models.is_empty() => models,
            Ok(_) => configured_model(),
            Err(err) => {
                eprintln!("[agent_scan] codex 模型探测失败，回退读取 config.toml：{err}");
                configured_model()
            }
        }
    }

    fn list_skills(&self) -> Vec<SkillInfo> {
        // 与 claude 相同的 `<name>/SKILL.md` 结构，位于 `~/.codex/skills`，只上报不启用。
        match self.skills_dir() {
            Some(dir) => scan_skills_dir(&dir, SkillScope::Global),
            None => Vec::new(),
        }
    }

    fn skills_dir(&self) -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join(".codex").join("skills"))
    }

    fn skill_invocation(&self, _names: &[String]) -> Result<String, String> {
        // 尚未找到 codex 按名称调用技能的官方依据，核实前明确不支持，避免静默少执行。
        Err("codex 暂不支持按所选技能启用，请改用 claude-code 或不选择技能".to_string())
    }

    fn build_command(&self, ctx: &ExecContext) -> Vec<String> {
        let mut args = vec![
            "exec".to_string(),
            "--json".to_string(),
            "--skip-git-repo-check".to_string(),
        ];
        if let Some(model) = ctx.model.as_deref().filter(|m| !m.trim().is_empty()) {
            args.push("--model".to_string());
            args.push(model.to_string());
        }
        if let Some(dir) = &ctx.work_dir {
            args.push("-C".to_string());
            args.push(dir.display().to_string());
        }
        for dir in &ctx.extra_dirs {
            args.push("--add-dir".to_string());
            args.push(dir.display().to_string());
        }
        args.extend(mcp_overrides(ctx));
        args
    }

    fn integration(&self) -> IntegrationMode {
        IntegrationMode::Stream
    }

    fn session(&self, ctx: &ExecContext, resume: Option<&str>) -> Option<SessionLaunch> {
        let mut args = vec!["app-server".to_string()];
        args.extend(mcp_overrides(ctx));
        // app-server 没有 `--add-dir`：额外目录通过沙箱可写根配置授予（启动时生效）
        if !ctx.extra_dirs.is_empty() {
            let roots: Vec<String> = ctx
                .extra_dirs
                .iter()
                .map(|d| d.display().to_string())
                .collect();
            args.push("-c".to_string());
            args.push(format!(
                "sandbox_workspace_write.writable_roots={}",
                serde_json::to_string(&roots).unwrap_or_else(|_| "[]".to_string())
            ));
        }
        let resume = resume.map(str::trim).filter(|v| !v.is_empty());
        Some(SessionLaunch {
            args,
            codec: Box::new(CodexCodec::new(
                ctx.model.clone().filter(|m| !m.trim().is_empty()),
                ctx.work_dir.as_ref().map(|d| d.display().to_string()),
                resume.map(str::to_string),
            )),
        })
    }

    fn parse_output(&self, line: &str) -> Vec<AgentEvent> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return vec![AgentEvent::Raw(line.to_string())];
        };
        match value.get("type").and_then(Value::as_str) {
            Some("thread.started") | Some("turn.started") => Vec::new(),
            Some("turn.completed") => vec![AgentEvent::Done(None)],
            Some("turn.failed") => {
                let message = value
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("执行失败");
                vec![AgentEvent::Error(message.to_string())]
            }
            Some("error") => {
                let message = value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("出错");
                vec![AgentEvent::Error(message.to_string())]
            }
            Some("item.started") => parse_item(&value, true, line),
            Some("item.completed") => parse_item(&value, false, line),
            _ => vec![AgentEvent::Raw(line.to_string())],
        }
    }
}

fn parse_item(value: &Value, started: bool, line: &str) -> Vec<AgentEvent> {
    let Some(item) = value.get("item") else {
        return vec![AgentEvent::Raw(line.to_string())];
    };
    let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
    let text = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or("");
    match (item_type, started) {
        ("agent_message", false) => {
            let t = text("text");
            if t.is_empty() {
                Vec::new()
            } else {
                vec![AgentEvent::Text(t.to_string())]
            }
        }
        ("reasoning", _) => Vec::new(),
        // codex 的 item.error 多为配置告警等非致命信息，按原始输出保留。
        ("error", false) => vec![AgentEvent::Raw(format!("warning: {}", text("message")))],
        ("command_execution", true) => vec![AgentEvent::ToolCall(tool_call_content(
            "shell",
            &serde_json::json!({ "command": text("command") }),
        ))],
        ("command_execution", false) => {
            let exit = item
                .get("exit_code")
                .and_then(Value::as_i64)
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".to_string());
            vec![AgentEvent::Raw(format!(
                "exit_code={exit}: {}",
                truncate_chars(text("aggregated_output"), OUTPUT_MAX_CHARS)
            ))]
        }
        ("mcp_tool_call", true) => {
            let name = format!("{}.{}", text("server"), text("tool"));
            let args = item.get("arguments").cloned().unwrap_or(Value::Null);
            vec![AgentEvent::ToolCall(tool_call_content(&name, &args))]
        }
        ("file_change", false) => {
            let changes = item.get("changes").cloned().unwrap_or(Value::Null);
            vec![AgentEvent::ToolCall(tool_call_content(
                "file_change",
                &changes,
            ))]
        }
        ("web_search", true) => vec![AgentEvent::ToolCall(tool_call_content(
            "web_search",
            &serde_json::json!({ "query": text("query") }),
        ))],
        // 其余 started / completed 配对中的另一半不重复上报。
        ("mcp_tool_call", false) | ("web_search", false) | ("file_change", true) => Vec::new(),
        _ => vec![AgentEvent::Raw(line.to_string())],
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_codex_models_skips_hidden_and_dedups() {
        let result = serde_json::json!({"data": [
            {"id": "a", "model": "gpt-a", "hidden": false},
            {"id": "b", "model": "gpt-b", "hidden": true},
            {"id": "c"},
            {"id": "x", "model": "gpt-a"}
        ]});
        let ids: Vec<String> = parse_codex_models(&result)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, ["gpt-a", "c"]);
    }

    use super::*;

    // 样例取自本机 codex-cli 0.172.0 的真实 `exec --json` 输出（精简）。
    #[test]
    fn parses_recorded_jsonl_and_keeps_unknown_as_raw() {
        let adapter = CodexAdapter;
        assert!(adapter
            .parse_output(r#"{"type":"thread.started","thread_id":"t"}"#)
            .is_empty());
        assert_eq!(
            adapter.parse_output(
                r#"{"type":"item.completed","item":{"id":"i","type":"agent_message","text":"ok"}}"#
            ),
            vec![AgentEvent::Text("ok".into())]
        );
        assert_eq!(
            adapter.parse_output(r#"{"type":"turn.completed","usage":{}}"#),
            vec![AgentEvent::Done(None)]
        );
        let started = adapter.parse_output(
            r#"{"type":"item.started","item":{"type":"command_execution","command":"ls"}}"#,
        );
        assert!(matches!(&started[0], AgentEvent::ToolCall(c) if c.contains("shell")));
        assert!(matches!(
            adapter.parse_output("plain text line").as_slice(),
            [AgentEvent::Raw(_)]
        ));
        assert!(matches!(
            adapter
                .parse_output(r#"{"type":"item.completed","item":{"type":"future_item"}}"#)
                .as_slice(),
            [AgentEvent::Raw(_)]
        ));
    }

    #[test]
    fn builds_command_with_model_and_work_dir() {
        let adapter = CodexAdapter;
        let args = adapter.build_command(&ExecContext {
            model: Some("gpt-x".into()),
            work_dir: Some("/tmp/w".into()),
            ..Default::default()
        });
        assert_eq!(
            args,
            [
                "exec",
                "--json",
                "--skip-git-repo-check",
                "--model",
                "gpt-x",
                "-C",
                "/tmp/w"
            ]
        );
    }

    #[test]
    fn adds_mcp_overrides_only_when_task_tools_present() {
        let adapter = CodexAdapter;
        let args = adapter.build_command(&ExecContext {
            task_tools: Some(crate::runner::protocol::TaskToolsGrant {
                mcp_url: "http://h/mcp-node".into(),
                token: "mhnt_secret".into(),
            }),
            ..Default::default()
        });
        assert!(
            args.windows(2)
                .any(|w| w[0] == "-c"
                    && w[1] == "mcp_servers.monihub_tasks.url=\"http://h/mcp-node\"")
        );
        assert!(args.windows(2).any(|w| w[0] == "-c"
            && w[1] == "mcp_servers.monihub_tasks.bearer_token_env_var=\"MONIHUB_NODE_TOKEN\""));
        assert!(
            !args.join(" ").contains("mhnt_secret"),
            "令牌不得出现在命令行"
        );
        assert_eq!(
            adapter.build_command(&ExecContext::default()),
            ["exec", "--json", "--skip-git-repo-check"]
        );
    }

    // ---- 会话（app-server）codec ----

    fn parse(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    fn handshake(codec: &mut CodexCodec) -> Vec<String> {
        let open = codec.open();
        assert_eq!(parse(&open[0])["method"], "initialize");
        let step = codec.on_line(r#"{"id":1,"result":{}}"#);
        assert_eq!(parse(&step.writes[0])["method"], "initialized");
        let start = parse(&step.writes[1]);
        assert_eq!(start["method"], "thread/start");
        assert_eq!(start["params"]["approvalPolicy"], "never");
        step.writes
    }

    #[test]
    fn codex_session_command_is_app_server_with_mcp_overrides() {
        let adapter = CodexAdapter;
        assert_eq!(adapter.integration(), IntegrationMode::Stream);
        let launch = adapter.session(&ExecContext::default(), None).unwrap();
        assert_eq!(launch.args, ["app-server"]);
    }

    #[test]
    fn codex_handshake_then_first_input_starts_turn() {
        let mut codec = CodexCodec::new(Some("gpt-x".into()), Some("/w".into()), None);
        // 线程就绪前的输入先积压
        assert!(codec.send_input("第一条").is_empty());
        let writes = handshake(&mut codec);
        assert_eq!(parse(&writes[1])["params"]["model"], "gpt-x");
        assert_eq!(parse(&writes[1])["params"]["cwd"], "/w");

        let step = codec.on_line(r#"{"id":2,"result":{"thread":{"id":"th-1"}}}"#);
        assert_eq!(step.session_id.as_deref(), Some("th-1"));
        let turn = parse(&step.writes[0]);
        assert_eq!(turn["method"], "turn/start");
        assert_eq!(turn["params"]["threadId"], "th-1");
        assert_eq!(turn["params"]["input"][0]["text"], "第一条");
    }

    #[test]
    fn codex_resume_uses_thread_resume() {
        let mut codec = CodexCodec::new(None, None, Some("th-old".into()));
        codec.open();
        let step = codec.on_line(r#"{"id":1,"result":{}}"#);
        let resume = parse(&step.writes[1]);
        assert_eq!(resume["method"], "thread/resume");
        assert_eq!(resume["params"]["threadId"], "th-old");
    }

    fn started_codec() -> CodexCodec {
        let mut codec = CodexCodec::new(None, None, None);
        handshake(&mut codec);
        codec.on_line(r#"{"id":2,"result":{"thread":{"id":"th-1"}}}"#);
        codec
    }

    #[test]
    fn codex_steer_requires_turn_id_and_interrupt_targets_it() {
        let mut codec = started_codec();
        let start = parse(&codec.send_input("做点事")[0]);
        assert_eq!(start["method"], "turn/start");
        // turn id 未知时的追加先积压，拿到 id 后补发
        assert!(codec.send_input("再加一条").is_empty());
        assert!(codec.interrupt().is_empty(), "没有 turn id 无法中断");
        let step = codec.on_line(r#"{"id":101,"result":{"turn":{"id":"t-1"}}}"#);
        let steer = parse(&step.writes[0]);
        assert_eq!(steer["method"], "turn/steer");
        assert_eq!(steer["params"]["expectedTurnId"], "t-1");
        assert_eq!(steer["params"]["input"][0]["text"], "再加一条");
        // 已知 turn id 后追加直接 steer
        assert_eq!(
            parse(&codec.send_input("又一条")[0])["method"],
            "turn/steer"
        );
        let int = parse(&codec.interrupt()[0]);
        assert_eq!(int["method"], "turn/interrupt");
        assert_eq!(int["params"]["turnId"], "t-1");
    }

    #[test]
    fn codex_maps_items_and_turn_completion() {
        let mut codec = started_codec();
        codec.send_input("x");
        codec.on_line(r#"{"id":101,"result":{"turn":{"id":"t-1"}}}"#);

        let cmd = codec.on_line(
            r#"{"method":"item/started","params":{"item":{"type":"commandExecution","command":"ls"}}}"#,
        );
        assert!(matches!(cmd.events[0], AgentEvent::ToolCall(_)));
        let out = codec.on_line(
            r#"{"method":"item/completed","params":{"item":{"type":"commandExecution","exitCode":0,"aggregatedOutput":"a"}}}"#,
        );
        assert_eq!(out.events, vec![AgentEvent::Raw("exit_code=0: a".into())]);
        let msg = codec.on_line(
            r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"答复"}}}"#,
        );
        assert_eq!(msg.events, vec![AgentEvent::Text("答复".into())]);
        // 噪音通知不上报
        let noise = codec.on_line(r#"{"method":"thread/tokenUsage/updated","params":{}}"#);
        assert!(noise.events.is_empty() && noise.turn_end.is_none());

        let done = codec.on_line(
            r#"{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"completed"}}}"#,
        );
        assert_eq!(done.turn_end, Some(TurnEnd::Completed));
        assert_eq!(done.events, vec![AgentEvent::Done(Some("答复".into()))]);
        // 本轮结束后输入重新开启一轮
        assert_eq!(
            parse(&codec.send_input("下一轮")[0])["method"],
            "turn/start"
        );
    }

    #[test]
    fn codex_turn_interrupted_and_failed() {
        let mut codec = started_codec();
        codec.send_input("x");
        let interrupted = codec.on_line(
            r#"{"method":"turn/completed","params":{"turn":{"id":"t-1","status":"interrupted"}}}"#,
        );
        assert_eq!(interrupted.turn_end, Some(TurnEnd::Interrupted));
        codec.send_input("y");
        let failed = codec.on_line(
            r#"{"method":"turn/completed","params":{"turn":{"id":"t-2","status":"failed","error":{"message":"出错了"}}}}"#,
        );
        assert_eq!(failed.turn_end, Some(TurnEnd::Failed("出错了".into())));
        assert!(failed.events.contains(&AgentEvent::Error("出错了".into())));
    }

    #[test]
    fn codex_rejects_server_requests_and_fails_on_handshake_error() {
        let mut codec = CodexCodec::new(None, None, None);
        codec.open();
        // 服务端请求（如审批）一律回错误，避免挂死
        let req = codec.on_line(
            r#"{"id":"srv-1","method":"item/commandExecution/requestApproval","params":{}}"#,
        );
        let reply = parse(&req.writes[0]);
        assert_eq!(reply["id"], "srv-1");
        assert!(reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("requestApproval"));
        // 握手阶段失败 → 本轮失败
        let step = codec.on_line(r#"{"id":1,"error":{"message":"bad"}}"#);
        assert_eq!(step.turn_end, Some(TurnEnd::Failed("bad".into())));
    }
}
