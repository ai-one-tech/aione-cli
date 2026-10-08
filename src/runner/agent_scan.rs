//! Agent / Skills / MCP 只读发现（design.md D5）。
//!
//! 触发方式只有两种——启动后主动一次、服务端按需下发指令触发一次——
//! **不**实现任何本地定时循环扫描（见 D5 与 Non-Goals）。
//!
//! - Agent 版本：直接复用 [`crate::agent_provider::agents::AGENT_REGISTRY`] +
//!   [`crate::agent_provider::agents::probe_version`]。
//! - MCP：复用 [`crate::agent_provider::bindings`] 的已知 builtin 路径映射，
//!   只读提取每个 agent 自己配置文件里的 `mcpServers` / `mcp_servers` 字段。
//! - Skills：扫描 `~/.claude/skills/*/SKILL.md`（全局）与当前工作目录下
//!   `.claude/skills/*/SKILL.md`（项目级），解析 YAML frontmatter 的 `name`
//!   字段，只附加给 `claude-code` 这一个 agent（Skills 是 Claude Code 的
//!   概念，路径本身就是 `.claude/` 前缀）。
//!
//! 全程只读——不修改任何被读取的配置文件（见测试 `scanning_does_not_touch_files`）。

use std::path::Path;

use crate::agent_provider::agents::{probe_version, AGENT_REGISTRY};
use crate::agent_provider::bindings;
use crate::agent_provider::configs::ConfigFormat;

use super::protocol::{
    McpsServerInfo, RunnerAgentInfo, RunnerAgentScanPayload, SkillInfo, SkillScope,
};

/// 执行一次完整扫描，产出服务端 `RunnerAgentScanPayload` 结构。
/// 本地 `probe_version` 是阻塞调用，调用方（client.rs）负责包一层
/// `spawn_blocking`，本函数本身不关心异步运行时。
pub fn scan_once(runner_id: &str, machine_id: &str) -> RunnerAgentScanPayload {
    let global_skills = scan_skills_dir(&global_skills_dir(), SkillScope::Global);
    let project_skills = std::env::current_dir()
        .map(|cwd| scan_skills_dir(&cwd.join(".claude/skills"), SkillScope::Project))
        .unwrap_or_default();
    let mut claude_skills = global_skills;
    claude_skills.extend(project_skills);

    let agents = AGENT_REGISTRY
        .iter()
        .map(|spec| {
            let installed_version = probe_version(spec.binary_name, "--version");
            let mcps = extract_mcp_servers(spec.id);
            let skills = if spec.id == "claude-code" && !claude_skills.is_empty() {
                Some(claude_skills.clone())
            } else {
                None
            };
            RunnerAgentInfo {
                agent_type: spec.id.to_string(),
                installed: installed_version.is_some(),
                version: installed_version,
                plugins: None,
                skills,
                mcps: (!mcps.is_empty()).then_some(mcps),
            }
        })
        .collect();

    RunnerAgentScanPayload {
        runner_id: runner_id.to_string(),
        machine_id: machine_id.to_string(),
        agents,
    }
}

fn global_skills_dir() -> std::path::PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".claude")
        .join("skills")
}

fn scan_skills_dir(dir: &Path, scope: SkillScope) -> Vec<SkillInfo> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let skill_md = path.join("SKILL.md");
        if let Some(name) = parse_skill_name(&skill_md) {
            out.push(SkillInfo {
                name,
                scope: clone_scope(&scope),
            });
        }
    }
    out
}

fn clone_scope(scope: &SkillScope) -> SkillScope {
    match scope {
        SkillScope::Global => SkillScope::Global,
        SkillScope::Project => SkillScope::Project,
    }
}

/// 解析 `SKILL.md` 开头的 YAML frontmatter（`---` ... `---`），取 `name` 字段。
/// 不是合法 frontmatter / 没有 `name` 字段时返回 `None`，静默跳过该 skill。
fn parse_skill_name(path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let frontmatter = extract_frontmatter(&content)?;

    #[derive(serde::Deserialize)]
    struct Frontmatter {
        name: Option<String>,
    }
    let parsed: Frontmatter = serde_yaml::from_str(frontmatter).ok()?;
    parsed.name.filter(|name| !name.trim().is_empty())
}

fn extract_frontmatter(content: &str) -> Option<&str> {
    let trimmed = content.trim_start();
    let rest = trimmed.strip_prefix("---")?;
    let rest = rest.strip_prefix('\n').unwrap_or(rest);
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

/// 从 (agent_id) 已知 builtin 配置路径中只读提取 MCP server 列表。
/// JSON 配置找顶层 `mcpServers` 对象；TOML 配置（目前只有 codex/config）
/// 找顶层 `mcp_servers` 表——这是 codex 自己的 TOML schema 约定，与服务端
/// JSON 的 `mcpServers` 驼峰命名无关，只是两边 Runner 上报时统一塞进同一个
/// `McpsServerInfo{name, config}` 结构。
fn extract_mcp_servers(agent_id: &str) -> Vec<McpsServerInfo> {
    let mut out = Vec::new();
    for (role, format) in bindings::builtin_roles_for_agent(agent_id) {
        let Some(path) = bindings::builtin_target_paths(agent_id, &role) else {
            continue;
        };
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        match format {
            ConfigFormat::Json => extract_mcp_from_json(&content, &mut out),
            ConfigFormat::Toml => extract_mcp_from_toml(&content, &mut out),
        }
    }
    out
}

fn extract_mcp_from_json(content: &str, out: &mut Vec<McpsServerInfo>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(content) else {
        return;
    };
    let Some(servers) = value.get("mcpServers").and_then(|v| v.as_object()) else {
        return;
    };
    for (name, config) in servers {
        out.push(McpsServerInfo {
            name: name.clone(),
            config: config.clone(),
        });
    }
}

fn extract_mcp_from_toml(content: &str, out: &mut Vec<McpsServerInfo>) {
    let Ok(doc) = content.parse::<toml_edit::DocumentMut>() else {
        return;
    };
    let Some(table) = doc.get("mcp_servers").and_then(|item| item.as_table()) else {
        return;
    };
    for (name, item) in table.iter() {
        out.push(McpsServerInfo {
            name: name.to_string(),
            config: toml_item_to_json(item),
        });
    }
}

/// `toml_edit::Item` → `serde_json::Value` 的最小递归转换，覆盖 MCP server
/// 配置通常会出现的形态（字符串/数组/内联表/表）。不追求覆盖 TOML 全部
/// 类型（例如 datetime），遇到不支持的类型返回 `Value::Null`。
fn toml_item_to_json(item: &toml_edit::Item) -> serde_json::Value {
    use toml_edit::Item;
    match item {
        Item::None => serde_json::Value::Null,
        Item::Value(value) => toml_value_to_json(value),
        Item::Table(table) => {
            let mut map = serde_json::Map::new();
            for (key, value) in table.iter() {
                map.insert(key.to_string(), toml_item_to_json(value));
            }
            serde_json::Value::Object(map)
        }
        Item::ArrayOfTables(array) => serde_json::Value::Array(
            array
                .iter()
                .map(|table| {
                    let mut map = serde_json::Map::new();
                    for (key, value) in table.iter() {
                        map.insert(key.to_string(), toml_item_to_json(value));
                    }
                    serde_json::Value::Object(map)
                })
                .collect(),
        ),
    }
}

fn toml_value_to_json(value: &toml_edit::Value) -> serde_json::Value {
    use toml_edit::Value;
    match value {
        Value::String(s) => serde_json::Value::String(s.value().to_string()),
        Value::Integer(i) => serde_json::Value::Number((*i.value()).into()),
        Value::Float(f) => serde_json::Number::from_f64(*f.value())
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Value::Boolean(b) => serde_json::Value::Bool(*b.value()),
        Value::Array(array) => {
            serde_json::Value::Array(array.iter().map(toml_value_to_json).collect())
        }
        Value::InlineTable(table) => {
            let mut map = serde_json::Map::new();
            for (key, value) in table.iter() {
                map.insert(key.to_string(), toml_value_to_json(value));
            }
            serde_json::Value::Object(map)
        }
        Value::Datetime(dt) => serde_json::Value::String(dt.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_frontmatter_name() {
        let content = "---\nname: my-skill\ndescription: foo\n---\n\nBody text";
        let frontmatter = extract_frontmatter(content).expect("frontmatter");
        assert!(frontmatter.contains("name: my-skill"));
    }

    #[test]
    fn extracts_mcp_servers_from_json() {
        let json =
            r#"{"mcpServers": {"filesystem": {"command": "npx", "args": ["-y", "server"]}}}"#;
        let mut out = Vec::new();
        extract_mcp_from_json(json, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "filesystem");
    }

    #[test]
    fn missing_mcp_servers_key_yields_empty_list() {
        let json = r#"{"other": true}"#;
        let mut out = Vec::new();
        extract_mcp_from_json(json, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn extracts_mcp_servers_from_toml() {
        let toml = "[mcp_servers.filesystem]\ncommand = \"npx\"\nargs = [\"-y\", \"server\"]\n";
        let mut out = Vec::new();
        extract_mcp_from_toml(toml, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "filesystem");
        assert_eq!(out[0].config["command"], "npx");
    }

    #[test]
    fn scanning_does_not_touch_files() {
        let dir =
            std::env::temp_dir().join(format!("aione-cli-scan-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("demo-skill")).expect("mkdir");
        let skill_md = dir.join("demo-skill").join("SKILL.md");
        std::fs::write(&skill_md, "---\nname: demo-skill\n---\nBody").expect("write skill");
        let before = std::fs::metadata(&skill_md)
            .expect("metadata")
            .modified()
            .ok();

        let skills = scan_skills_dir(&dir, SkillScope::Global);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "demo-skill");

        let after = std::fs::metadata(&skill_md)
            .expect("metadata")
            .modified()
            .ok();
        assert_eq!(before, after);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
