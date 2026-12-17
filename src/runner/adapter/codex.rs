//! Codex 适配器：`codex exec --json`（JSONL 事件）。

use std::path::PathBuf;

use serde_json::Value;

use super::{
    probe_binary_version, scan_skills_dir, tool_call_content, truncate_chars, AgentAdapter,
    AgentEvent, Detect, ExecContext, ModelInfo,
};
use crate::runner::protocol::{SkillInfo, SkillScope};

pub struct CodexAdapter;

const OUTPUT_MAX_CHARS: usize = 2000;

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
        // Codex 没有"列出模型"的本地命令；只上报 config.toml 里配置的默认模型。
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
}
