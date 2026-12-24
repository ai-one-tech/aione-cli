//! Claude Code 适配器：`claude -p --output-format stream-json --verbose`。

use std::path::PathBuf;

use serde_json::Value;

use super::{
    probe_binary_version, probe_via_stdio, scan_skills_dir, tool_call_content, truncate_chars,
    AgentAdapter, AgentEvent, CodecStep, Detect, ExecContext, IntegrationMode, ModelInfo,
    SessionCodec, SessionLaunch, TurnEnd,
};
use crate::runner::protocol::{SkillInfo, SkillScope};

pub struct ClaudeCodeAdapter;

const TOOL_RESULT_MAX_CHARS: usize = 2000;

fn probe_models_via_control_protocol(binary: &str) -> Result<Vec<ModelInfo>, String> {
    let request = serde_json::json!({
        "type": "control_request",
        "request_id": "aione-models",
        "request": { "subtype": "initialize" }
    });
    probe_via_stdio(
        binary,
        &[
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
        ],
        &[request],
        |value| {
            if value.get("type").and_then(Value::as_str) != Some("control_response") {
                return None;
            }
            let response = value.get("response")?;
            if response.get("request_id").and_then(Value::as_str) != Some("aione-models") {
                return None;
            }
            let models = response.get("response")?.get("models")?;
            Some(parse_claude_models(models))
        },
    )
}

/// 解析 initialize 响应里的 `models`：取 `--model` 可接受的别名（`value`），
/// 跳过 `default` 这类“跟随默认”的占位项，再按用户环境变量映射成真实模型 ID
/// （见 [`resolve_alias`]），最后去重（多个别名可能指向同一个真实模型）。
fn parse_claude_models(models: &Value) -> Vec<ModelInfo> {
    parse_claude_models_with_env(models, &claude_env())
}

fn parse_claude_models_with_env(
    models: &Value,
    env: &std::collections::HashMap<String, String>,
) -> Vec<ModelInfo> {
    let mut seen = std::collections::HashSet::new();
    models
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("value").and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != "default")
        .map(|alias| resolve_alias(alias, env))
        .filter(|id| seen.insert(id.clone()))
        .map(|id| ModelInfo { id })
        .collect()
}

/// `~/.claude/settings.json` 的 `env` 段与进程环境变量合并（settings 优先）。
fn claude_env() -> std::collections::HashMap<String, String> {
    let mut env: std::collections::HashMap<String, String> = std::env::vars().collect();
    let path = dirs::home_dir()
        .unwrap_or_default()
        .join(".claude/settings.json");
    if let Some(map) = std::fs::read_to_string(path)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .and_then(|v| v.get("env").and_then(Value::as_object).cloned())
    {
        for (k, v) in map {
            if let Some(v) = v.as_str() {
                env.insert(k, v.to_string());
            }
        }
    }
    env
}

/// 去掉模型 ID 末尾的上下文窗口后缀，如 `claude-sonnet-5-5[1m]` → `claude-sonnet-5-5`。
fn strip_ctx_suffix(id: &str) -> &str {
    id.split('[').next().unwrap_or(id).trim()
}

/// 把 `sonnet` / `opus` / `haiku` 等别名映射成用户实际配置的模型 ID：
/// 优先 `ANTHROPIC_DEFAULT_<ALIAS>_MODEL_NAME`，其次 `ANTHROPIC_DEFAULT_<ALIAS>_MODEL`
/// （去掉 `[1m]` 后缀）；都没有则保持别名不变。
fn resolve_alias(alias: &str, env: &std::collections::HashMap<String, String>) -> String {
    let base = strip_ctx_suffix(alias);
    let key = base.to_ascii_uppercase().replace('-', "_");
    for name in [
        format!("ANTHROPIC_DEFAULT_{key}_MODEL_NAME"),
        format!("ANTHROPIC_DEFAULT_{key}_MODEL"),
    ] {
        if let Some(v) = env
            .get(&name)
            .map(|v| strip_ctx_suffix(v))
            .filter(|v| !v.is_empty())
        {
            return v.to_string();
        }
    }
    alias.to_string()
}

/// 回退：只读用户在 `~/.claude/settings.json` 里配置的默认模型
/// （`model` 字段，其次 `env.ANTHROPIC_MODEL`）。
fn configured_model() -> Vec<ModelInfo> {
    let path = dirs::home_dir()
        .unwrap_or_default()
        .join(".claude/settings.json");
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&content) else {
        return Vec::new();
    };
    let env = claude_env();
    value
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| env.get("ANTHROPIC_MODEL").cloned())
        .map(|m| resolve_alias(strip_ctx_suffix(&m), &env))
        .filter(|m| !m.trim().is_empty())
        .map(|id| vec![ModelInfo { id }])
        .unwrap_or_default()
}

/// 一次性与会话模式共用的参数：模型与任务工具 MCP。
fn common_args(ctx: &ExecContext) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(model) = ctx.model.as_deref().filter(|m| !m.trim().is_empty()) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(grant) = &ctx.task_tools {
        // 令牌用 ${VAR} 引用环境变量，不写入命令行
        let config = serde_json::json!({
            "mcpServers": {
                super::TASK_TOOLS_SERVER_NAME: {
                    "type": "http",
                    "url": grant.mcp_url,
                    "headers": {
                        "Authorization": format!("Bearer ${{{}}}", super::TASK_TOOLS_TOKEN_ENV)
                    }
                }
            }
        });
        args.push("--mcp-config".to_string());
        args.push(config.to_string());
    }
    for dir in &ctx.extra_dirs {
        args.push("--add-dir".to_string());
        args.push(dir.display().to_string());
    }
    args
}

/// claude 的流式会话 codec：stdin 写 user 消息 / control_request，stdout 读事件。
#[derive(Default)]
pub struct ClaudeCodec {
    interrupt_seq: u32,
    /// 已请求中断、尚未收到本轮结束事件。
    interrupting: bool,
    /// 已写入 stdin、尚未收到 `result` 的用户消息数。claude 把轮进行中收到的消息排到
    /// 下一轮处理（每轮一个 `result`），这里把它们合并成同一个「轮」，全部处理完才算结束。
    outstanding: u32,
    /// 中断时被丢弃的排队消息仍会各产生一个 `result`，到达时直接吞掉。
    stale_results: u32,
}

impl SessionCodec for ClaudeCodec {
    fn open(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn send_input(&mut self, text: &str) -> Vec<String> {
        self.outstanding += 1;
        vec![serde_json::json!({
            "type": "user",
            "message": { "role": "user", "content": [{ "type": "text", "text": text }] }
        })
        .to_string()]
    }

    fn interrupt(&mut self) -> Vec<String> {
        self.interrupt_seq += 1;
        self.interrupting = true;
        // 当前轮之外排队的消息不再属于这一轮：其结果到达时吞掉
        self.stale_results += self.outstanding.saturating_sub(1);
        self.outstanding = 1;
        vec![serde_json::json!({
            "type": "control_request",
            "request_id": format!("aione-interrupt-{}", self.interrupt_seq),
            "request": { "subtype": "interrupt" }
        })
        .to_string()]
    }

    fn on_line(&mut self, line: &str) -> CodecStep {
        let mut step = CodecStep::default();
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            step.events.push(AgentEvent::Raw(line.to_string()));
            return step;
        };
        if let Some(id) = value.get("session_id").and_then(Value::as_str) {
            if !id.is_empty() {
                step.session_id = Some(id.to_string());
            }
        }
        match value.get("type").and_then(Value::as_str) {
            // 控制通道的应答对用户无意义。
            Some("control_response") => {}
            Some("result") => {
                let is_error = value
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let text = value
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if self.interrupting {
                    // 被打断的一轮：不当作错误，也不带最终答复。
                    self.interrupting = false;
                    self.outstanding = 0;
                    step.events.push(AgentEvent::Done(None));
                    step.turn_end = Some(TurnEnd::Interrupted);
                } else if self.stale_results > 0 {
                    self.stale_results -= 1;
                } else if self.outstanding > 1 {
                    // 还有排队中的追加输入：本轮继续，等它们处理完
                    self.outstanding -= 1;
                    if is_error {
                        step.events.push(AgentEvent::Error(
                            text.unwrap_or_else(|| "执行出错".to_string()),
                        ));
                    }
                } else if is_error {
                    self.outstanding = 0;
                    let message = text.clone().unwrap_or_else(|| "执行出错".to_string());
                    step.events.push(AgentEvent::Error(message.clone()));
                    step.events.push(AgentEvent::Done(text));
                    step.turn_end = Some(TurnEnd::Failed(message));
                } else {
                    self.outstanding = 0;
                    step.events.push(AgentEvent::Done(text));
                    step.turn_end = Some(TurnEnd::Completed);
                }
            }
            _ => step.events = ClaudeCodeAdapter.parse_output(line),
        }
        step
    }
}

impl AgentAdapter for ClaudeCodeAdapter {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["claude"]
    }

    fn binary(&self) -> &'static str {
        "claude"
    }

    fn detect(&self) -> Detect {
        probe_binary_version(self.binary())
    }

    fn list_models(&self) -> Vec<ModelInfo> {
        // 通过 stream-json 控制协议发一条 `initialize`，响应里的 `models` 即 CLI
        // 自己解析出的可用模型（含别名 → 真实模型映射），不产生任何模型调用。
        // 失败时回退为只上报 settings.json 里配置的默认模型。
        match probe_models_via_control_protocol(self.binary()) {
            Ok(models) if !models.is_empty() => models,
            Ok(_) => configured_model(),
            Err(err) => {
                eprintln!("[agent_scan] claude-code 模型探测失败，回退读取 settings.json：{err}");
                configured_model()
            }
        }
    }

    fn list_skills(&self) -> Vec<SkillInfo> {
        let mut skills = scan_skills_dir(&global_skills_dir(), SkillScope::Global);
        if let Ok(cwd) = std::env::current_dir() {
            skills.extend(scan_skills_dir(
                &cwd.join(".claude/skills"),
                SkillScope::Project,
            ));
        }
        // 全局与项目目录可能存在同名技能；按名称去重，保留先出现的（全局优先），
        // 避免服务端 (provider_id, name) 唯一索引冲突导致整份扫描结果被拒收。
        let mut seen = std::collections::HashSet::new();
        skills.retain(|skill| seen.insert(skill.name.clone()));
        skills
    }

    fn skills_dir(&self) -> Option<PathBuf> {
        Some(global_skills_dir())
    }

    fn skill_invocation(&self, names: &[String]) -> Result<String, String> {
        // claude 通过 `/<技能名>` 解析技能（见 `claude --help`）；多个技能时无法同时作为斜杠命令，
        // 改为在提示词里点名，由模型自行调用。
        Ok(match names {
            [] => String::new(),
            [one] => format!("/{one} "),
            many => format!(
                "请使用以下技能完成任务：{}\n\n",
                many.iter()
                    .map(|n| format!("/{n}"))
                    .collect::<Vec<_>>()
                    .join("、")
            ),
        })
    }

    fn build_command(&self, ctx: &ExecContext) -> Vec<String> {
        let mut args = vec![
            "-p".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
            "--include-partial-messages".to_string(),
        ];
        args.extend(common_args(ctx));
        args
    }

    fn integration(&self) -> IntegrationMode {
        IntegrationMode::Stream
    }

    fn session(&self, ctx: &ExecContext, resume: Option<&str>) -> Option<SessionLaunch> {
        let mut args = vec![
            "-p".to_string(),
            "--input-format".to_string(),
            "stream-json".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
            "--include-partial-messages".to_string(),
        ];
        args.extend(common_args(ctx));
        if let Some(id) = resume.map(str::trim).filter(|v| !v.is_empty()) {
            args.push("--resume".to_string());
            args.push(id.to_string());
        }
        Some(SessionLaunch {
            args,
            codec: Box::new(ClaudeCodec::default()),
        })
    }

    fn parse_output(&self, line: &str) -> Vec<AgentEvent> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return vec![AgentEvent::Raw(line.to_string())];
        };
        match value.get("type").and_then(Value::as_str) {
            // 启动/钩子等会话元信息，对用户无意义。
            Some("system") => Vec::new(),
            // 逐字增量（`--include-partial-messages`）：只取文本增量，其余流事件无需上报。
            Some("stream_event") => parse_stream_event(&value),
            Some("assistant") => {
                // 主会话的文本已由增量事件上报，完整消息里的文本不再重复；
                // 子 agent（parent_tool_use_id 非空）没有增量，保留文本。
                let streamed = value.get("parent_tool_use_id").is_some_and(Value::is_null);
                parse_content_blocks(&value, false, streamed)
            }
            Some("user") => parse_content_blocks(&value, true, false),
            Some("result") => {
                let text = value
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let is_error = value
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut events = Vec::new();
                if is_error {
                    events.push(AgentEvent::Error(
                        text.clone().unwrap_or_else(|| "执行出错".to_string()),
                    ));
                }
                events.push(AgentEvent::Done(text));
                events
            }
            _ => vec![AgentEvent::Raw(line.to_string())],
        }
    }
}

/// `stream_event`：仅主会话的 `text_delta` 转为文本事件。
fn parse_stream_event(value: &Value) -> Vec<AgentEvent> {
    if value
        .get("parent_tool_use_id")
        .is_some_and(|v| !v.is_null())
    {
        return Vec::new();
    }
    let event = value.get("event");
    let is_text_delta = event.and_then(|e| e.get("type")).and_then(Value::as_str)
        == Some("content_block_delta")
        && event
            .and_then(|e| e.pointer("/delta/type"))
            .and_then(Value::as_str)
            == Some("text_delta");
    if !is_text_delta {
        return Vec::new();
    }
    match event
        .and_then(|e| e.pointer("/delta/text"))
        .and_then(Value::as_str)
    {
        Some(text) if !text.is_empty() => vec![AgentEvent::Text(text.to_string())],
        _ => Vec::new(),
    }
}

fn parse_content_blocks(value: &Value, from_user: bool, skip_text: bool) -> Vec<AgentEvent> {
    let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) else {
        return vec![AgentEvent::Raw(value.to_string())];
    };
    let mut events = Vec::new();
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
            Some("text") if !from_user && skip_text => {}
            Some("text") if !from_user => {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        events.push(AgentEvent::Text(text.to_string()));
                    }
                }
            }
            Some("tool_use") => {
                let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                let input = block.get("input").cloned().unwrap_or(Value::Null);
                events.push(AgentEvent::ToolCall(tool_call_content(name, &input)));
            }
            Some("tool_result") => {
                let text = tool_result_text(block);
                let is_error = block
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let text = truncate_chars(&text, TOOL_RESULT_MAX_CHARS);
                events.push(if is_error {
                    AgentEvent::Error(text)
                } else {
                    AgentEvent::Raw(format!("tool_result: {text}"))
                });
            }
            // 思考过程等：不上报。
            Some("thinking") | Some("redacted_thinking") => {}
            _ => events.push(AgentEvent::Raw(block.to_string())),
        }
    }
    events
}

fn tool_result_text(block: &Value) -> String {
    match block.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn global_skills_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".claude")
        .join("skills")
}

pub(crate) fn extract_frontmatter(content: &str) -> Option<&str> {
    let trimmed = content.trim_start();
    let rest = trimmed.strip_prefix("---")?;
    let rest = rest.strip_prefix('\n').unwrap_or(rest);
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    // 样例取自本机 claude 2.1.x 的真实 `--output-format stream-json --verbose` 输出（精简）。
    #[test]
    fn parses_recorded_stream_json_and_keeps_unknown_as_raw() {
        let adapter = ClaudeCodeAdapter;
        assert!(adapter
            .parse_output(r#"{"type":"system","subtype":"hook_started","hook_id":"x"}"#)
            .is_empty());
        assert_eq!(
            adapter.parse_output(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"ok"}]}}"#
            ),
            vec![AgentEvent::Text("ok".into())]
        );
        let events = adapter.parse_output(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"ls"}}]}}"#,
        );
        assert!(matches!(&events[0], AgentEvent::ToolCall(c) if c.contains("\"Bash\"")));
        assert_eq!(
            adapter.parse_output(
                r#"{"type":"result","subtype":"success","is_error":false,"result":"ok"}"#
            ),
            vec![AgentEvent::Done(Some("ok".into()))]
        );
        assert_eq!(
            adapter.parse_output("not json at all"),
            vec![AgentEvent::Raw("not json at all".into())]
        );
        assert!(matches!(
            adapter.parse_output(r#"{"type":"brand_new"}"#).as_slice(),
            [AgentEvent::Raw(_)]
        ));
    }

    #[test]
    fn skill_scan_reads_frontmatter_name_without_touching_files() {
        let dir =
            std::env::temp_dir().join(format!("aione-cli-skill-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("demo-skill")).expect("mkdir");
        let skill_md = dir.join("demo-skill").join("SKILL.md");
        std::fs::write(&skill_md, "---\nname: demo-skill\n---\nBody").expect("write");
        let before = std::fs::metadata(&skill_md).expect("meta").modified().ok();
        let skills = scan_skills_dir(&dir, SkillScope::Global);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "demo-skill");
        assert_eq!(
            before,
            std::fs::metadata(&skill_md).expect("meta").modified().ok()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_claude_models_skips_default_and_dedups() {
        let models = serde_json::json!([
            {"value": "default"},
            {"value": "opus", "resolvedModel": "x"},
            {"value": "sonnet"},
            {"value": "opus"},
            {"value": " "}
        ]);
        let ids: Vec<String> = parse_claude_models_with_env(&models, &Default::default())
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, ["opus", "sonnet"]);
    }

    #[test]
    fn resolves_aliases_to_configured_models_and_dedups() {
        let env: std::collections::HashMap<String, String> = [
            (
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "claude-code/claude-sonnet-5-5[1m]",
            ),
            (
                "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME",
                "claude-code/claude-sonnet-5-5",
            ),
            (
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                "claude-code/claude-sonnet-5-5[1m]",
            ),
            (
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "claude-code/claude-opus-4-8[1m]",
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let models = serde_json::json!([
            {"value": "opus"}, {"value": "sonnet"}, {"value": "haiku"}, {"value": "fable"}
        ]);
        let ids: Vec<String> = parse_claude_models_with_env(&models, &env)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(
            ids,
            [
                "claude-code/claude-opus-4-8",
                "claude-code/claude-sonnet-5-5",
                "fable"
            ]
        );
    }

    #[test]
    fn builds_command_with_model_only_when_given() {
        let adapter = ClaudeCodeAdapter;
        let args = adapter.build_command(&ExecContext::default());
        assert_eq!(
            args,
            [
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages"
            ]
        );
        let args = adapter.build_command(&ExecContext {
            model: Some("opus".into()),
            ..Default::default()
        });
        assert_eq!(&args[5..], ["--model", "opus"]);
    }

    #[test]
    fn adds_mcp_config_only_when_task_tools_present() {
        let adapter = ClaudeCodeAdapter;
        let args = adapter.build_command(&ExecContext {
            task_tools: Some(crate::runner::protocol::TaskToolsGrant {
                mcp_url: "http://h/mcp-node".into(),
                token: "mhnt_secret".into(),
            }),
            ..Default::default()
        });
        let i = args
            .iter()
            .position(|a| a == "--mcp-config")
            .expect("--mcp-config");
        let cfg: Value = serde_json::from_str(&args[i + 1]).expect("合法 JSON");
        let server = &cfg["mcpServers"]["monihub_tasks"];
        assert_eq!(server["type"], "http");
        assert_eq!(server["url"], "http://h/mcp-node");
        assert_eq!(
            server["headers"]["Authorization"],
            "Bearer ${MONIHUB_NODE_TOKEN}"
        );
        assert!(
            !args.join(" ").contains("mhnt_secret"),
            "令牌不得出现在命令行"
        );
        // 没有任务工具时命令与原来完全一致
        assert_eq!(
            adapter.build_command(&ExecContext::default()),
            [
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages"
            ]
        );
    }

    #[test]
    fn partial_messages_stream_text_once_and_keep_tool_calls() {
        let a = ClaudeCodeAdapter;
        let delta = r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"月亮"}}}"#;
        assert_eq!(a.parse_output(delta), vec![AgentEvent::Text("月亮".into())]);
        // 其他流事件（开始/结束/思考/工具入参增量）不上报
        for line in [
            r#"{"type":"stream_event","event":{"type":"message_start"}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"x"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{"}}}"#,
        ] {
            assert!(a.parse_output(line).is_empty(), "{line}");
        }
        // 子 agent 的增量忽略；其完整消息仍上报文本
        let sub_delta = r#"{"type":"stream_event","parent_tool_use_id":"t1","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"子"}}}"#;
        assert!(a.parse_output(sub_delta).is_empty());
        let sub_msg = r#"{"type":"assistant","parent_tool_use_id":"t1","message":{"content":[{"type":"text","text":"子回答"}]}}"#;
        assert_eq!(
            a.parse_output(sub_msg),
            vec![AgentEvent::Text("子回答".into())]
        );
        // 主会话完整消息：文本已由增量上报，只保留工具调用
        let msg = r#"{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"月亮"},{"type":"tool_use","name":"Bash","input":{"command":"ls"}}]}}"#;
        let events = a.parse_output(msg);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], AgentEvent::ToolCall(c) if c.contains("Bash")));
    }

    // ---- 会话（stream）codec ----

    #[test]
    fn claude_session_command_uses_stream_input_and_resume() {
        let adapter = ClaudeCodeAdapter;
        assert_eq!(adapter.integration(), IntegrationMode::Stream);
        let ctx = ExecContext::default();
        let fresh = adapter.session(&ctx, None).unwrap();
        assert!(fresh
            .args
            .windows(2)
            .any(|w| w == ["--input-format", "stream-json"]));
        assert!(!fresh.args.contains(&"--resume".to_string()));
        let resumed = adapter.session(&ctx, Some("sess-9")).unwrap();
        assert!(resumed.args.windows(2).any(|w| w == ["--resume", "sess-9"]));
        // 空白会话 id 不触发续接
        assert!(!adapter
            .session(&ctx, Some("  "))
            .unwrap()
            .args
            .contains(&"--resume".to_string()));
    }

    #[test]
    fn claude_codec_encodes_user_message_and_interrupt() {
        let mut codec = ClaudeCodec::default();
        assert!(codec.open().is_empty());
        let input = codec.send_input("你好");
        let v: Value = serde_json::from_str(&input[0]).unwrap();
        assert_eq!(v["type"], "user");
        assert_eq!(v["message"]["role"], "user");
        assert_eq!(v["message"]["content"][0]["text"], "你好");
        let int = codec.interrupt();
        let v: Value = serde_json::from_str(&int[0]).unwrap();
        assert_eq!(v["type"], "control_request");
        assert_eq!(v["request"]["subtype"], "interrupt");
    }

    #[test]
    fn claude_codec_turn_end_and_session_id() {
        let mut codec = ClaudeCodec::default();
        let init = codec.on_line(r#"{"type":"system","subtype":"init","session_id":"s-1"}"#);
        assert_eq!(init.session_id.as_deref(), Some("s-1"));
        assert!(init.turn_end.is_none() && init.events.is_empty());

        let text = codec
            .on_line(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}"#);
        assert_eq!(text.events, vec![AgentEvent::Text("hi".into())]);
        assert!(text.turn_end.is_none());

        let done = codec
            .on_line(r#"{"type":"result","result":"完成","is_error":false,"session_id":"s-1"}"#);
        assert_eq!(done.turn_end, Some(TurnEnd::Completed));
        assert_eq!(done.events, vec![AgentEvent::Done(Some("完成".into()))]);

        let failed = codec.on_line(r#"{"type":"result","result":"boom","is_error":true}"#);
        assert_eq!(failed.turn_end, Some(TurnEnd::Failed("boom".into())));
        assert!(failed.events.contains(&AgentEvent::Error("boom".into())));
    }

    #[test]
    fn claude_codec_marks_interrupted_turn_and_ignores_control_response() {
        let mut codec = ClaudeCodec::default();
        codec.interrupt();
        let ack = codec.on_line(r#"{"type":"control_response","response":{"subtype":"success"}}"#);
        assert!(ack.events.is_empty() && ack.turn_end.is_none());
        // 中断后到达的 result 视为「被打断」，不是错误，也不带最终答复
        let end = codec.on_line(r#"{"type":"result","result":"x","is_error":false}"#);
        assert_eq!(end.turn_end, Some(TurnEnd::Interrupted));
        assert_eq!(end.events, vec![AgentEvent::Done(None)]);
        // 打断标记只作用于那一轮
        let next = codec.on_line(r#"{"type":"result","result":"ok","is_error":false}"#);
        assert_eq!(next.turn_end, Some(TurnEnd::Completed));
    }

    #[test]
    fn claude_codec_merges_queued_inputs_into_one_turn() {
        let mut codec = ClaudeCodec::default();
        codec.send_input("第一条");
        codec.send_input("轮进行中追加的第二条");
        // 第一个 result 只是第一条处理完，本轮尚未结束
        let first = codec.on_line(r#"{"type":"result","result":"a","is_error":false}"#);
        assert!(first.turn_end.is_none(), "还有排队的追加输入时不应结束本轮");
        assert!(!first
            .events
            .iter()
            .any(|e| matches!(e, AgentEvent::Done(_))));
        // 第二个 result 才是整轮结束，最终答复取最后一个
        let second = codec.on_line(r#"{"type":"result","result":"b","is_error":false}"#);
        assert_eq!(second.turn_end, Some(TurnEnd::Completed));
        assert_eq!(second.events, vec![AgentEvent::Done(Some("b".into()))]);
    }

    #[test]
    fn claude_codec_interrupt_discards_queued_turns() {
        let mut codec = ClaudeCodec::default();
        codec.send_input("一");
        codec.send_input("二（排队）");
        codec.interrupt();
        let end = codec.on_line(r#"{"type":"result","result":"x","is_error":false}"#);
        assert_eq!(end.turn_end, Some(TurnEnd::Interrupted));
        // 被丢弃的排队消息产生的 result 被吞掉，不会提前结束下一轮
        codec.send_input("三");
        let stale = codec.on_line(r#"{"type":"result","result":"stale","is_error":false}"#);
        assert!(stale.turn_end.is_none() && stale.events.is_empty());
        let real = codec.on_line(r#"{"type":"result","result":"ok","is_error":false}"#);
        assert_eq!(real.turn_end, Some(TurnEnd::Completed));
    }
}
