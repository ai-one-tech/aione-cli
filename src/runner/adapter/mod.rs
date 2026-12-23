//! 智能体适配层：把各智能体 CLI 的差异（探测、模型/技能枚举、命令组装、
//! 输出解析）收敛到 [`AgentAdapter`]，通用执行层
//! （[`super::process_runner`]、[`super::task_executor`]）只依赖这组能力。
//!
//! 新增一个智能体只需：实现 [`AgentAdapter`]、加入 [`ADAPTERS`]；
//! 与服务端之间的协议保持智能体无关（只有 `cli_provider` 字符串）。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::protocol::{SkillInfo, SkillScope};

mod claude_code;
mod codex;
mod session;

pub use claude_code::ClaudeCodeAdapter;
pub use codex::CodexAdapter;
pub use session::{CodecStep, IntegrationMode, SessionCodec, SessionLaunch, TurnEnd};

/// 统一输出事件：适配器把各智能体的原始输出行解析为这几类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEvent {
    /// 智能体的文本回复。
    Text(String),
    /// 工具调用（内容为 JSON 字符串 `{"name":..., "input":...}`）。
    ToolCall(String),
    Error(String),
    /// 本轮结束；`Some` 时携带最终答复文本。
    Done(Option<String>),
    /// 无法识别或仅作辅助的原始输出，原样保留不丢弃。
    Raw(String),
}

impl AgentEvent {
    /// 对应服务端日志分片的 `kind`。
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text(_) => "text",
            Self::ToolCall(_) => "tool_call",
            Self::Error(_) => "error",
            Self::Done(_) => "done",
            Self::Raw(_) => "raw",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detect {
    Installed { version: String },
    NotInstalled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
}

/// 组装命令所需的执行上下文。
#[derive(Debug, Clone, Default)]
pub struct ExecContext {
    pub model: Option<String>,
    pub work_dir: Option<PathBuf>,
    /// 节点任务工具授权；`Some` 时适配器把它配置成 MCP（令牌走环境变量 [`TASK_TOOLS_TOKEN_ENV`]）。
    pub task_tools: Option<super::protocol::TaskToolsGrant>,
    /// 额外可访问的目录（CLI 的 `--add-dir`）；只在进程启动时生效。
    pub extra_dirs: Vec<PathBuf>,
}

/// 任务工具令牌的环境变量名；命令行与日志里只出现这个名字，不出现令牌本身。
pub const TASK_TOOLS_TOKEN_ENV: &str = "MONIHUB_NODE_TOKEN";
/// 任务工具在 CLI 里的 MCP 服务名。
pub const TASK_TOOLS_SERVER_NAME: &str = "monihub_tasks";

pub trait AgentAdapter: Send + Sync {
    /// 与服务端 `cli_provider` 对齐的标识，如 `claude-code`。
    fn id(&self) -> &'static str;
    /// 额外可接受的 `cli_provider` 写法。
    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }
    /// 可执行文件名（在 PATH 中解析）。
    fn binary(&self) -> &'static str;
    /// 安装探测与版本。
    fn detect(&self) -> Detect;
    /// 本机能确定的可用模型；无法枚举时返回空。
    fn list_models(&self) -> Vec<ModelInfo>;
    /// 本机已安装的技能。
    fn list_skills(&self) -> Vec<SkillInfo>;
    /// 技能目录（为后续技能安装预留）。
    #[allow(dead_code)]
    fn skills_dir(&self) -> Option<PathBuf>;
    /// 按所选技能启用：返回应拼在 prompt 之前的前缀；该智能体不支持时返回明确错误。
    fn skill_invocation(&self, names: &[String]) -> Result<String, String>;
    /// 组装命令行参数（不含可执行文件）；prompt 通过 stdin 传入。
    fn build_command(&self, ctx: &ExecContext) -> Vec<String>;
    /// 把一行 stdout 解析为统一事件；无法识别的行必须落为 [`AgentEvent::Raw`]。
    fn parse_output(&self, line: &str) -> Vec<AgentEvent>;
    /// 集成方式：默认 stream（长驻进程 + 双向流）；不支持的智能体回退为一次性执行。
    fn integration(&self) -> IntegrationMode {
        IntegrationMode::OneShot
    }
    /// stream 模式的启动方案；`resume` 为 provider 会话 id 时续接该会话（进程已丢失时的回退）。
    fn session(&self, _ctx: &ExecContext, _resume: Option<&str>) -> Option<SessionLaunch> {
        None
    }
}

/// 内置适配器注册表。未在此注册的智能体不会被上报为可执行。
pub static ADAPTERS: &[&dyn AgentAdapter] = &[&ClaudeCodeAdapter, &CodexAdapter];

pub fn find(provider: &str) -> Option<&'static dyn AgentAdapter> {
    let needle = provider.trim();
    ADAPTERS.iter().copied().find(|adapter| {
        adapter.id().eq_ignore_ascii_case(needle)
            || adapter
                .aliases()
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(needle))
    })
}

/// 把 JSON 值截成不超过 `max` 字符的字符串（工具入参 / 结果可能很大）。
pub(crate) fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head}…（已截断）")
}

/// 工具调用事件内容：`{"name":..., "input":...}`；入参过大时降级为截断字符串。
pub(crate) fn tool_call_content(name: &str, input: &serde_json::Value) -> String {
    const MAX_INPUT_CHARS: usize = 4000;
    let serialized = input.to_string();
    let input_value = if serialized.chars().count() > MAX_INPUT_CHARS {
        serde_json::Value::String(truncate_chars(&serialized, MAX_INPUT_CHARS))
    } else {
        input.clone()
    };
    serde_json::json!({ "name": name, "input": input_value }).to_string()
}

/// 探测二进制版本：`<binary> --version` 的首行输出。
/// 本地子进程模型探测的总超时。
const MODEL_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// 拉起 `binary args…`（工作目录为系统临时目录，避免触发项目级 hooks / 配置），
/// 依次向 stdin 写入 `requests`（每条一行 JSON），读取 stdout 直到 `pick` 从某一行
/// JSON 中提取到结果，随后终止子进程。超时、启动失败或 `pick` 一直不命中均返回
/// `Err`，错误信息包含完整命令与阶段，便于直接定位。
pub(crate) fn probe_via_stdio<T: Send + 'static>(
    binary: &str,
    args: &[&str],
    requests: &[Value],
    pick: impl Fn(&Value) -> Option<T> + Send + 'static,
) -> Result<T, String> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    let cmdline = format!("{binary} {}", args.join(" "));
    let mut child = Command::new(binary)
        .args(args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动模型探测进程失败（命令 `{cmdline}`）：{e}"))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| format!("模型探测进程无 stdin（命令 `{cmdline}`）"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("模型探测进程无 stdout（命令 `{cmdline}`）"))?;

    let (tx, rx) = std::sync::mpsc::channel::<T>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(found) = pick(&value) {
                let _ = tx.send(found);
                return;
            }
        }
    });

    let result = (|| {
        for request in requests {
            writeln!(stdin, "{request}")
                .map_err(|e| format!("向模型探测进程写入请求失败（命令 `{cmdline}`）：{e}"))?;
        }
        stdin
            .flush()
            .map_err(|e| format!("向模型探测进程写入请求失败（命令 `{cmdline}`）：{e}"))?;
        rx.recv_timeout(MODEL_PROBE_TIMEOUT).map_err(|_| {
            format!(
                "等待模型探测响应超时或进程提前退出（命令 `{cmdline}`，超时 {}s）",
                MODEL_PROBE_TIMEOUT.as_secs()
            )
        })
    })();

    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    result
}

pub(crate) fn probe_binary_version(binary: &str) -> Detect {
    match crate::agent_provider::agents::probe_version(binary, "--version") {
        Some(version) => Detect::Installed { version },
        None => Detect::NotInstalled,
    }
}

/// 扫描技能目录：每个含 `SKILL.md` 的子目录（软链接会被跟随）对应一个技能。
pub(crate) fn scan_skills_dir(dir: &Path, scope: SkillScope) -> Vec<SkillInfo> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if let Some((name, description)) = parse_skill_meta(&path.join("SKILL.md")) {
            out.push(SkillInfo {
                name,
                scope: match scope {
                    SkillScope::Global => SkillScope::Global,
                    SkillScope::Project => SkillScope::Project,
                },
                description,
                path: Some(path.to_string_lossy().into_owned()),
            });
        }
    }
    out
}

/// 解析 `SKILL.md` 开头的 YAML frontmatter，取 `name` 与 `description`。
pub(crate) fn parse_skill_meta(path: &Path) -> Option<(String, Option<String>)> {
    let content = std::fs::read_to_string(path).ok()?;
    let frontmatter = claude_code::extract_frontmatter(&content)?;

    #[derive(serde::Deserialize)]
    struct Frontmatter {
        name: Option<String>,
        description: Option<String>,
    }
    let parsed: Frontmatter = serde_yaml::from_str(frontmatter).ok()?;
    let name = parsed.name.filter(|n| !n.trim().is_empty())?;
    let description = parsed.description.filter(|d| !d.trim().is_empty());
    Some((name, description))
}

/// 启动前确认所选技能本机均已安装，缺失时报错并带技能名与 Runner 标识；
/// 通过则返回拼好技能前缀的 prompt。`installed` 为本机该智能体已安装的技能名。
pub fn apply_skills(
    adapter: &dyn AgentAdapter,
    runner_id: &str,
    names: &[String],
    installed: &[String],
    prompt: &str,
) -> Result<String, String> {
    if names.is_empty() {
        return Ok(prompt.to_string());
    }
    let missing: Vec<&str> = names
        .iter()
        .filter(|n| !installed.iter().any(|i| i == *n))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "Runner {runner_id} 的智能体 {} 未安装所选技能：{}",
            adapter.id(),
            missing.join("、")
        ));
    }
    let prefix = adapter
        .skill_invocation(names)
        .map_err(|e| format!("Runner {runner_id}：{e}"))?;
    Ok(format!("{prefix}{prompt}"))
}

#[cfg(test)]
mod skill_tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn missing_skill_fails_with_names_and_runner() {
        let e = apply_skills(
            &ClaudeCodeAdapter,
            "r-1",
            &names(&["a", "b"]),
            &names(&["a"]),
            "task",
        )
        .unwrap_err();
        assert!(e.contains("r-1") && e.contains("b") && !e.contains("a、"));
    }

    #[test]
    fn present_skill_prefixes_prompt_and_empty_is_noop() {
        assert_eq!(
            apply_skills(&ClaudeCodeAdapter, "r", &[], &[], "task").unwrap(),
            "task"
        );
        let out = apply_skills(
            &ClaudeCodeAdapter,
            "r",
            &names(&["a"]),
            &names(&["a"]),
            "task",
        )
        .unwrap();
        assert!(out.starts_with("/a") && out.ends_with("task"));
    }

    #[test]
    fn codex_reports_unsupported() {
        let e = apply_skills(&CodexAdapter, "r", &names(&["a"]), &names(&["a"]), "t").unwrap_err();
        assert!(e.contains("不支持"));
    }

    #[test]
    fn legacy_skill_info_without_new_fields_deserializes() {
        let v: SkillInfo = serde_json::from_str(r#"{"name":"x","scope":"global"}"#).unwrap();
        assert!(v.description.is_none() && v.path.is_none());
    }
}
