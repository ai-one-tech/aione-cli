//! Claude Code 适配器：`claude -p --output-format stream-json --verbose`。

use std::path::PathBuf;

use serde_json::Value;

use super::{
    probe_binary_version, scan_skills_dir, tool_call_content, truncate_chars, AgentAdapter,
    AgentEvent, Detect, ExecContext, ModelInfo,
};
use crate::runner::protocol::{SkillInfo, SkillScope};

pub struct ClaudeCodeAdapter;

const TOOL_RESULT_MAX_CHARS: usize = 2000;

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
        // Claude Code 没有"列出模型"的本地命令；只上报用户在 settings.json 里配置的默认模型。
        let path = dirs::home_dir()
            .unwrap_or_default()
            .join(".claude/settings.json");
        let Ok(content) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        serde_json::from_str::<Value>(&content)
            .ok()
            .and_then(|v| v.get("model").and_then(Value::as_str).map(str::to_string))
            .filter(|m| !m.trim().is_empty())
            .map(|id| vec![ModelInfo { id }])
            .unwrap_or_default()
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
        ];
        if let Some(model) = ctx.model.as_deref().filter(|m| !m.trim().is_empty()) {
            args.push("--model".to_string());
            args.push(model.to_string());
        }
        args
    }

    fn parse_output(&self, line: &str) -> Vec<AgentEvent> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return vec![AgentEvent::Raw(line.to_string())];
        };
        match value.get("type").and_then(Value::as_str) {
            // 启动/钩子等会话元信息，对用户无意义。
            Some("system") => Vec::new(),
            Some("assistant") => parse_content_blocks(&value, false),
            Some("user") => parse_content_blocks(&value, true),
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

fn parse_content_blocks(value: &Value, from_user: bool) -> Vec<AgentEvent> {
    let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) else {
        return vec![AgentEvent::Raw(value.to_string())];
    };
    let mut events = Vec::new();
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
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
    fn builds_command_with_model_only_when_given() {
        let adapter = ClaudeCodeAdapter;
        let args = adapter.build_command(&ExecContext::default());
        assert_eq!(args, ["-p", "--output-format", "stream-json", "--verbose"]);
        let args = adapter.build_command(&ExecContext {
            model: Some("opus".into()),
            work_dir: None,
        });
        assert_eq!(&args[4..], ["--model", "opus"]);
    }
}
