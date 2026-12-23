//! 用本机智能体 CLI 根据 diff 生成 Conventional Commits 提交信息。

use std::path::Path;
use std::sync::{Arc, Mutex};

use super::adapter::{self, AgentEvent};
use super::cli_invoker::{AgentInvocation, CliInvoker, InvocationStatus};
use super::process_runner::{CancelToken, LineCallback, OutputStream};

/// 优先级：先 Claude Code，再 Codex（以适配器 id 为准）。
const PROVIDERS: [&str; 2] = ["claude-code", "codex"];
const IDLE_TIMEOUT_SECONDS: u64 = 120;

pub fn build_prompt(diff: &str) -> String {
    format!(
        "请根据下面的代码变更，生成一条 Git 提交信息。\n\
要求：\n\
1. 遵循 Conventional Commits：首行 `type(scope): 简要描述`，type 只能是 feat/fix/refactor/docs/chore/test/style/perf/build/ci 之一，scope 可省略；\n\
2. 使用中文，首行不超过 72 个字符；\n\
3. 首行后空一行，正文用 `- ` 列出 2-5 条要点；\n\
4. 只输出提交信息本身，不要解释、不要代码围栏、不要执行任何命令或修改文件。\n\n\
{diff}\n"
    )
}

/// 取智能体最终答复：优先 `Done(Some)`，其次最后一段文本；去掉首尾空白。
pub fn extract_message(events: &[AgentEvent]) -> Option<String> {
    let mut last_text: Option<String> = None;
    let mut done: Option<String> = None;
    for e in events {
        match e {
            AgentEvent::Text(t) if !t.trim().is_empty() => last_text = Some(t.clone()),
            AgentEvent::Done(Some(t)) if !t.trim().is_empty() => done = Some(t.clone()),
            _ => {}
        }
    }
    done.or(last_text)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn installed_provider() -> Option<&'static str> {
    PROVIDERS.iter().copied().find(|p| {
        adapter::find(p).is_some_and(|a| matches!(a.detect(), adapter::Detect::Installed { .. }))
    })
}

pub async fn generate_commit_message(
    invoker: &CliInvoker,
    dir: &Path,
    diff: &str,
) -> Result<String, String> {
    let provider = installed_provider().ok_or_else(|| {
        format!(
            "生成提交信息失败：本机未检测到可用智能体（需要 {}），目录 {}",
            PROVIDERS.join(" 或 "),
            dir.display()
        )
    })?;
    let adapter = adapter::find(provider)
        .ok_or_else(|| format!("生成提交信息失败：未内置智能体适配器 {provider}"))?;
    let events: Arc<Mutex<Vec<AgentEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let on_line: LineCallback = Arc::new(move |stream, line| {
        if matches!(stream, OutputStream::Stdout) {
            if let Ok(mut guard) = sink.lock() {
                guard.extend(adapter.parse_output(&line));
            }
        }
    });
    let outcome = invoker
        .invoke_agent(
            AgentInvocation {
                correlation_id: format!("commit-msg-{}", uuid::Uuid::new_v4()),
                provider: provider.to_string(),
                model: None,
                prompt: build_prompt(diff),
                work_dir: Some(dir.to_path_buf()),
                idle_timeout_seconds: IDLE_TIMEOUT_SECONDS,
                task_tools: None,
                extra_dirs: Vec::new(),
            },
            on_line,
            CancelToken::new(),
        )
        .await;
    if outcome.status != InvocationStatus::Success {
        return Err(format!(
            "生成提交信息失败（智能体 {provider}，目录 {}）：{}",
            dir.display(),
            outcome
                .error_message
                .unwrap_or_else(|| outcome.status.as_str().to_string())
        ));
    }
    let collected = events.lock().map(|g| g.clone()).unwrap_or_default();
    extract_message(&collected).ok_or_else(|| {
        format!(
            "生成提交信息失败：智能体 {provider} 输出为空（目录 {}）",
            dir.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_contains_diff_and_format_rules() {
        let p = build_prompt("DIFFBODY");
        assert!(p.contains("DIFFBODY"));
        assert!(p.contains("Conventional Commits"));
        assert!(p.contains("中文"));
    }

    #[test]
    fn extract_prefers_done_then_last_text_and_rejects_empty() {
        let evs = vec![
            AgentEvent::Text("思考".into()),
            AgentEvent::Done(Some(" feat: 新增 ".into())),
        ];
        assert_eq!(extract_message(&evs).as_deref(), Some("feat: 新增"));
        let evs = vec![
            AgentEvent::Text("a".into()),
            AgentEvent::Text("fix: b".into()),
        ];
        assert_eq!(extract_message(&evs).as_deref(), Some("fix: b"));
        assert!(extract_message(&[AgentEvent::Raw("x".into())]).is_none());
    }
}
