//! Codex 适配器：`codex exec --json`（JSONL 事件）。

use std::path::PathBuf;

use serde_json::Value;

use super::{
    probe_binary_version, probe_via_stdio, scan_skills_dir, tool_call_content, truncate_chars,
    AgentAdapter, AgentEvent, Detect, ExecContext, ModelInfo,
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
        assert!(args.windows(2).any(|w| w[0] == "-c"
            && w[1] == "mcp_servers.monihub_tasks.url=\"http://h/mcp-node\""));
        assert!(args.windows(2).any(|w| w[0] == "-c"
            && w[1] == "mcp_servers.monihub_tasks.bearer_token_env_var=\"MONIHUB_NODE_TOKEN\""));
        assert!(!args.join(" ").contains("mhnt_secret"), "令牌不得出现在命令行");
        assert_eq!(
            adapter.build_command(&ExecContext::default()),
            ["exec", "--json", "--skip-git-repo-check"]
        );
    }
}
