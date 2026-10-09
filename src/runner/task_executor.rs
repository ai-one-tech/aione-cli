//! 智能体任务执行器（对应 monihub `ai-agent-module` 变更任务 7.x）。
//!
//! 职责：
//! - 接收 `/runner_ws` 下行的 `AgentTaskDispatch`，按 `execution_id` 做本地
//!   幂等去重（三态：运行中 / 已完成未确认 / 未见过）。
//! - 按 `cli_provider` 选择本地 CLI（claude / codex 等），以
//!   `resolved_prompt` 作为 stdin 启动子进程。
//! - 基于“最后一次 stdout/stderr 输出时间”判定空闲超时（不是任务开始
//!   时间），超时强制终止进程并以 `status=timeout` 上报。
//! - 通过 HTTP `POST /runner/executions/{execution_id}/result` 回传结果；
//!   回传成功后清除本地缓存，失败则保留并周期性重试（不丢结果）。
//!
//! 简化约定（与 design.md 一致）：同一时刻只执行一个任务，后续下发进入
//! 内存队列串行执行；Runner 进程重启会丢失内存态，这是已接受的已知局限。

use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context};
use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::protocol::AgentTaskDispatchPayload;
use super::signature;

/// 未确认结果的 HTTP 回传重试间隔。
const RESULT_RETRY_INTERVAL: Duration = Duration::from_secs(30);
/// 空闲超时检查间隔。
const IDLE_CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// 进程退出轮询间隔。
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// 每条输出流最多保留的字节数（防止 result_data 无限膨胀）。
const OUTPUT_CAP_BYTES: usize = 256 * 1024;
/// result_summary 的最大字符数。
const SUMMARY_MAX_CHARS: usize = 500;

/// CLI 子进程执行结果状态；`timeout` 与 `success`/`failed` 并列。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionResultStatus {
    Success,
    Failed,
    Timeout,
}

impl ExecutionResultStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
        }
    }
}

impl Serialize for ExecutionResultStatus {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ExecutionResult {
    pub status: ExecutionResultStatus,
    pub result_summary: String,
    pub result_data: serde_json::Value,
    pub error_message: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub duration_ms: i64,
}

impl ExecutionResult {
    fn terminal_failure(message: String) -> Self {
        let now = Utc::now();
        Self {
            status: ExecutionResultStatus::Failed,
            result_summary: message.clone(),
            result_data: serde_json::json!({}),
            error_message: Some(message),
            started_at: now,
            finished_at: now,
            duration_ms: 0,
        }
    }
}

/// 本地三态状态机的显式两态；`map` 中不存在该 key 即“未见过”的隐式第三态。
#[derive(Debug, Clone)]
pub enum LocalExecutionState {
    Running,
    FinishedPendingAck { result: ExecutionResult },
}

/// 收到一次 AgentTaskDispatch 后的分支决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchAction {
    /// 正在执行：跳过，不重复 spawn 进程。
    SkipRunning,
    /// 已完成未确认：重发缓存结果，不重新执行。
    ResendCachedResult,
    /// 有其他任务在跑：进入内存队列，串行执行（单任务约束）。
    QueueForSerialExecution,
    /// 未见过且当前空闲：立即执行。
    StartExecution,
}

pub fn decide_dispatch_action(
    state: Option<&LocalExecutionState>,
    has_running_task: bool,
) -> DispatchAction {
    match state {
        Some(LocalExecutionState::Running) => DispatchAction::SkipRunning,
        Some(LocalExecutionState::FinishedPendingAck { .. }) => DispatchAction::ResendCachedResult,
        None => {
            if has_running_task {
                DispatchAction::QueueForSerialExecution
            } else {
                DispatchAction::StartExecution
            }
        }
    }
}

/// 空闲超时判定（纯函数，便于单测）：基于最后输出时间，而非任务开始时间。
pub fn is_idle_timed_out(last_output_ms: u64, now_ms: u64, idle_timeout_seconds: u64) -> bool {
    now_ms.saturating_sub(last_output_ms) > idle_timeout_seconds.saturating_mul(1000)
}

/// 按 cli_provider 映射本地 CLI 命令。命名对齐 AGENT_REGISTRY：
/// claude-code / codex / gemini-cli / hermes。
pub fn cli_command_for_provider(provider: &str) -> Option<(String, Vec<String>)> {
    match provider.trim() {
        "claude-code" | "claude" => Some(("claude".to_string(), vec!["-p".to_string()])),
        "codex" => Some(("codex".to_string(), vec!["exec".to_string()])),
        "gemini-cli" | "gemini" => Some(("gemini".to_string(), Vec::new())),
        "hermes" => Some(("hermes".to_string(), Vec::new())),
        _ => None,
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
struct ExecutorIdentity {
    runner_id: String,
    runner_secret: String,
}

#[derive(Debug, Default)]
struct ExecutorCore {
    states: HashMap<String, LocalExecutionState>,
    queue: VecDeque<AgentTaskDispatchPayload>,
}

/// 跨 WS 重连共享的任务执行器（状态保存在进程内存中）。
#[derive(Clone)]
pub struct TaskExecutor {
    core: Arc<Mutex<ExecutorCore>>,
    http_client: reqwest::Client,
    server_url: String,
    identity: Arc<Mutex<Option<ExecutorIdentity>>>,
}

impl TaskExecutor {
    pub fn new(http_client: reqwest::Client, server_url: &str) -> Self {
        let executor = Self {
            core: Arc::new(Mutex::new(ExecutorCore::default())),
            http_client,
            server_url: server_url.trim().trim_end_matches('/').to_string(),
            identity: Arc::new(Mutex::new(None)),
        };
        executor.start_result_retry_ticker();
        executor
    }

    /// Register 成功后设置身份（runner_id + runner_secret）。
    /// secret 只在本地保存明文，HTTP 签名时先取 SHA256 摘要作为 HMAC key。
    pub async fn set_identity(&self, runner_id: &str, runner_secret: &str) {
        *self.identity.lock().await = Some(ExecutorIdentity {
            runner_id: runner_id.to_string(),
            runner_secret: runner_secret.to_string(),
        });
    }

    /// WS 主循环收到 AgentTaskDispatch 时调用；内部 spawn 异步处理，不阻塞
    /// WS 读循环。
    pub fn handle_dispatch(&self, payload: AgentTaskDispatchPayload) {
        let executor = self.clone();
        tokio::spawn(async move {
            if let Err(error) = executor.handle_dispatch_inner(payload).await {
                tracing::warn!(%error, "agent task dispatch handling failed");
            }
        });
    }

    async fn handle_dispatch_inner(&self, payload: AgentTaskDispatchPayload) -> anyhow::Result<()> {
        let action = {
            let mut core = self.core.lock().await;
            let has_running_task = core
                .states
                .values()
                .any(|state| matches!(state, LocalExecutionState::Running));
            let current_state = core.states.get(&payload.execution_id);
            match decide_dispatch_action(current_state, has_running_task) {
                DispatchAction::StartExecution => {
                    // 在锁内先占位为 Running，避免两个并发 dispatch 竞争启动。
                    core.states
                        .insert(payload.execution_id.clone(), LocalExecutionState::Running);
                    DispatchAction::StartExecution
                }
                DispatchAction::QueueForSerialExecution => {
                    core.queue.push_back(payload.clone());
                    DispatchAction::QueueForSerialExecution
                }
                other => other,
            }
        };

        match action {
            DispatchAction::SkipRunning => {
                tracing::info!(
                    execution_id = %payload.execution_id,
                    "agent task already running; ignoring duplicate dispatch"
                );
            }
            DispatchAction::ResendCachedResult => {
                self.resend_cached_result(&payload.execution_id).await?;
            }
            DispatchAction::QueueForSerialExecution => {
                tracing::info!(
                    execution_id = %payload.execution_id,
                    "agent task queued behind running execution"
                );
            }
            DispatchAction::StartExecution => {
                self.execute_payload(payload).await?;
                self.drain_queue().await?;
            }
        }
        Ok(())
    }

    async fn drain_queue(&self) -> anyhow::Result<()> {
        loop {
            let next = self.core.lock().await.queue.pop_front();
            let Some(payload) = next else {
                break;
            };
            let should_start = {
                let mut core = self.core.lock().await;
                if core.states.contains_key(&payload.execution_id) {
                    false
                } else {
                    core.states
                        .insert(payload.execution_id.clone(), LocalExecutionState::Running);
                    true
                }
            };
            if !should_start {
                continue;
            }
            tracing::info!(
                execution_id = %payload.execution_id,
                "starting queued agent task"
            );
            self.execute_payload(payload).await?;
        }
        Ok(())
    }

    async fn resend_cached_result(&self, execution_id: &str) -> anyhow::Result<()> {
        let result = {
            let core = self.core.lock().await;
            match core.states.get(execution_id) {
                Some(LocalExecutionState::FinishedPendingAck { result }) => Some(result.clone()),
                _ => None,
            }
        };
        let Some(result) = result else {
            return Ok(());
        };
        tracing::info!(execution_id, "resending cached agent task result");
        self.report_result(execution_id, &result).await
    }

    async fn execute_payload(&self, payload: AgentTaskDispatchPayload) -> anyhow::Result<()> {
        let execution_id = payload.execution_id.clone();
        {
            // 调用方（handle_dispatch_inner / drain_queue）已在锁内置为 Running，
            // 这里只做防御性校验。
            let core = self.core.lock().await;
            if !matches!(
                core.states.get(&execution_id),
                Some(LocalExecutionState::Running)
            ) {
                return Ok(());
            }
        }

        let result = run_cli_process(&payload).await;
        {
            let mut core = self.core.lock().await;
            core.states.insert(
                execution_id.clone(),
                LocalExecutionState::FinishedPendingAck {
                    result: result.clone(),
                },
            );
        }

        // 回传在后台执行，失败由重试 ticker 兜底；队列推进不等待回传成功。
        let executor = self.clone();
        let report_execution_id = execution_id.clone();
        tokio::spawn(async move {
            if let Err(error) = executor.report_result(&report_execution_id, &result).await {
                tracing::warn!(
                    execution_id = %report_execution_id,
                    %error,
                    "agent task result report failed; will retry"
                );
            }
        });
        Ok(())
    }

    async fn report_result(
        &self,
        execution_id: &str,
        result: &ExecutionResult,
    ) -> anyhow::Result<()> {
        let identity = self.identity.lock().await.clone();
        let Some(identity) = identity else {
            bail!("runner identity not ready; cannot report execution result");
        };

        let secret_hash = signature::hash_secret(&identity.runner_secret);
        let timestamp = Utc::now();
        // 与服务端 runners/http_auth.rs 完全一致的签名串：
        // HMAC-SHA256(secret_hash, "{execution_id}|{timestamp}")
        let signature_value = signature::sign(&secret_hash, execution_id, &timestamp)
            .ok_or_else(|| anyhow!("failed to sign runner http request"))?;
        let url = format!(
            "{}/runner/executions/{}/result",
            self.server_url, execution_id
        );

        let response = self
            .http_client
            .post(&url)
            .header("X-Runner-Id", identity.runner_id)
            .header("X-Timestamp", timestamp.to_rfc3339())
            .header("X-Signature", signature_value)
            .json(result)
            .send()
            .await
            .with_context(|| format!("posting execution result to {url}"))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            bail!("execution result rejected by server: HTTP {status}, body={body}");
        }

        // 回传成功后清除本地 FinishedPendingAck 缓存。
        let mut core = self.core.lock().await;
        if matches!(
            core.states.get(execution_id),
            Some(LocalExecutionState::FinishedPendingAck { .. })
        ) {
            core.states.remove(execution_id);
        }
        tracing::info!(execution_id, "agent task result accepted by server");
        Ok(())
    }

    fn start_result_retry_ticker(&self) {
        let executor = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(RESULT_RETRY_INTERVAL).await;
                if let Err(error) = executor.retry_pending_acks().await {
                    tracing::warn!(%error, "agent task result retry ticker failed");
                }
            }
        });
    }

    async fn retry_pending_acks(&self) -> anyhow::Result<()> {
        let pending: Vec<(String, ExecutionResult)> = {
            let core = self.core.lock().await;
            core.states
                .iter()
                .filter_map(|(execution_id, state)| match state {
                    LocalExecutionState::FinishedPendingAck { result } => {
                        Some((execution_id.clone(), result.clone()))
                    }
                    LocalExecutionState::Running => None,
                })
                .collect()
        };

        for (execution_id, result) in pending {
            if let Err(error) = self.report_result(&execution_id, &result).await {
                tracing::warn!(
                    execution_id = %execution_id,
                    %error,
                    "retrying agent task result report later"
                );
            }
        }
        Ok(())
    }
}

/// 启动 CLI 子进程并运行到终态。空闲超时基于 last_output_ts 判定。
async fn run_cli_process(payload: &AgentTaskDispatchPayload) -> ExecutionResult {
    let started_at = Utc::now();

    let Some((binary, args)) = cli_command_for_provider(&payload.cli_provider) else {
        let message = format!("不支持的 cli_provider：{}", payload.cli_provider);
        return ExecutionResult::terminal_failure(message);
    };

    let mut command = Command::new(&binary);
    command
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use tokio::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let message = format!("启动 CLI 子进程失败：{binary}，错误：{error}");
            return ExecutionResult::terminal_failure(message);
        }
    };

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));

    if let Some(mut stdin) = stdin {
        let prompt = payload.resolved_prompt.clone();
        tokio::spawn(async move {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }

    let last_output_ms = Arc::new(AtomicU64::new(now_millis()));
    let timed_out = Arc::new(AtomicBool::new(false));

    let stdout_handle = spawn_output_reader(stdout, last_output_ms.clone());
    let stderr_handle = spawn_output_reader(stderr, last_output_ms.clone());
    let watchdog = spawn_idle_watchdog(
        child.clone(),
        last_output_ms.clone(),
        payload.idle_timeout_seconds,
        timed_out.clone(),
    );

    let exit_status = loop {
        let status = {
            let mut guard = child.lock().await;
            match guard.try_wait() {
                Ok(status) => status,
                Err(error) => break Err(error),
            }
        };
        match status {
            Some(exit_status) => break Ok(exit_status),
            None => tokio::time::sleep(EXIT_POLL_INTERVAL).await,
        }
    };
    watchdog.abort();

    let stdout_text = stdout_handle.await.unwrap_or_default();
    let stderr_text = stderr_handle.await.unwrap_or_default();

    let finished_at = Utc::now();
    let duration_ms = (finished_at - started_at).num_milliseconds();

    let status = if timed_out.load(Ordering::Relaxed) {
        ExecutionResultStatus::Timeout
    } else if matches!(exit_status, Ok(status) if status.success()) {
        ExecutionResultStatus::Success
    } else {
        ExecutionResultStatus::Failed
    };

    let (result_summary, error_message) = match status {
        ExecutionResultStatus::Timeout => {
            let message = format!(
                "任务空闲超过 {} 秒无新输出，已强制终止子进程",
                payload.idle_timeout_seconds
            );
            (summarize_output(&stdout_text, &stderr_text), Some(message))
        }
        ExecutionResultStatus::Failed => {
            let exit_detail = match &exit_status {
                Ok(status) => format!("退出码：{status}"),
                Err(error) => format!("等待进程退出失败：{error}"),
            };
            let message = format!(
                "CLI 子进程未成功退出（{exit_detail}）；stderr：{}",
                tail_chars(&stderr_text, 200)
            );
            (summarize_output(&stdout_text, &stderr_text), Some(message))
        }
        ExecutionResultStatus::Success => (summarize_output(&stdout_text, &stderr_text), None),
    };

    ExecutionResult {
        status,
        result_summary,
        result_data: serde_json::json!({
            "stdout": stdout_text,
            "stderr": stderr_text,
        }),
        error_message,
        started_at,
        finished_at,
        duration_ms,
    }
}

fn spawn_output_reader<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    reader: Option<R>,
    last_output_ms: Arc<AtomicU64>,
) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        let mut text = String::new();
        let Some(mut reader) = reader else {
            return text;
        };
        let mut buffer = [0u8; 4096];
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read_bytes) => {
                    last_output_ms.store(now_millis(), Ordering::Relaxed);
                    append_capped(&mut text, &buffer[..read_bytes]);
                }
            }
        }
        text
    })
}

fn spawn_idle_watchdog(
    child: Arc<Mutex<Child>>,
    last_output_ms: Arc<AtomicU64>,
    idle_timeout_seconds: u64,
    timed_out: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(IDLE_CHECK_INTERVAL).await;
            if is_idle_timed_out(
                last_output_ms.load(Ordering::Relaxed),
                now_millis(),
                idle_timeout_seconds,
            ) {
                timed_out.store(true, Ordering::Relaxed);
                if let Ok(mut guard) = child.try_lock() {
                    let _ = guard.kill().await;
                } else {
                    let mut guard = child.lock().await;
                    let _ = guard.kill().await;
                }
                tracing::warn!(
                    idle_timeout_seconds,
                    "agent task idle timeout reached; killed CLI process"
                );
                return;
            }
        }
    })
}

fn append_capped(text: &mut String, bytes: &[u8]) {
    if text.len() >= OUTPUT_CAP_BYTES {
        return;
    }
    let available = OUTPUT_CAP_BYTES - text.len();
    let slice = &bytes[..available.min(bytes.len())];
    // 容忍多字节 UTF-8 被截断：用 from_utf8_lossy 兜底。
    text.push_str(&String::from_utf8_lossy(slice));
    if text.len() >= OUTPUT_CAP_BYTES {
        text.push_str("\n...（输出已截断）");
    }
}

fn summarize_output(stdout: &str, stderr: &str) -> String {
    let source = if !stdout.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let mut summary: String = source
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string();
    if summary.chars().count() > SUMMARY_MAX_CHARS {
        summary = tail_chars(&summary, SUMMARY_MAX_CHARS);
    }
    if summary.is_empty() {
        summary = "（无输出）".to_string();
    }
    summary
}

fn tail_chars(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    chars[chars.len() - max_chars..].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished_result() -> ExecutionResult {
        ExecutionResult {
            status: ExecutionResultStatus::Success,
            result_summary: "done".to_string(),
            result_data: serde_json::json!({}),
            error_message: None,
            started_at: Utc::now(),
            finished_at: Utc::now(),
            duration_ms: 10,
        }
    }

    #[test]
    fn dispatch_to_running_execution_is_skipped() {
        let state = LocalExecutionState::Running;
        assert_eq!(
            decide_dispatch_action(Some(&state), true),
            DispatchAction::SkipRunning
        );
        assert_eq!(
            decide_dispatch_action(Some(&state), false),
            DispatchAction::SkipRunning
        );
    }

    #[test]
    fn dispatch_to_finished_pending_ack_resends_cached_result() {
        let state = LocalExecutionState::FinishedPendingAck {
            result: finished_result(),
        };
        assert_eq!(
            decide_dispatch_action(Some(&state), false),
            DispatchAction::ResendCachedResult
        );
        assert_eq!(
            decide_dispatch_action(Some(&state), true),
            DispatchAction::ResendCachedResult
        );
    }

    #[test]
    fn unseen_dispatch_starts_when_idle_and_queues_when_busy() {
        assert_eq!(
            decide_dispatch_action(None, false),
            DispatchAction::StartExecution
        );
        assert_eq!(
            decide_dispatch_action(None, true),
            DispatchAction::QueueForSerialExecution
        );
    }

    #[test]
    fn idle_timeout_uses_last_output_time_not_start_time() {
        // 距最后输出 1.2s，阈值 1s → 判定超时。
        assert!(is_idle_timed_out(1000, 2200, 1));
        // 距最后输出 0.8s，阈值 1s → 未超时（即使总耗时更久也不误杀）。
        assert!(!is_idle_timed_out(1000, 1800, 1));
        // 持续有输出：每次检查点都刚刷新过。
        assert!(!is_idle_timed_out(5000, 5400, 1));
    }

    #[test]
    fn maps_known_providers_to_local_cli_commands() {
        assert_eq!(
            cli_command_for_provider("claude-code"),
            Some(("claude".to_string(), vec!["-p".to_string()]))
        );
        assert_eq!(
            cli_command_for_provider("codex"),
            Some(("codex".to_string(), vec!["exec".to_string()]))
        );
        assert!(cli_command_for_provider("unknown").is_none());
    }

    #[tokio::test]
    async fn idle_timeout_kills_silent_process() {
        // 直接调用 run_cli_process 的内部路径不可行（其按 provider 选命令），
        // 这里绕过 provider 映射，用相同执行内核验证超时行为。
        // exec 让 sh 被替换为 sleep，kill 直接命中目标进程，管道随之关闭。
        let result =
            run_test_process("sh", &["-c", "echo start; exec sleep 10"], "unused", 1).await;
        assert_eq!(result.status, ExecutionResultStatus::Timeout);
        assert!(result.error_message.unwrap().contains("强制终止"));
        assert!(result.duration_ms < 5000, "should be killed quickly");
    }

    #[tokio::test]
    async fn continuous_output_is_not_killed() {
        // 每 0.3s 输出一次，总时长约 1.8s，超过 1s 的空闲阈值，
        // 但输出间隔始终小于阈值 → 不应被判定超时。
        let script = "for i in 1 2 3 4 5 6; do echo tick-$i; sleep 0.3; done";
        let result = run_test_process("sh", &["-c", script], "unused", 1).await;
        assert_eq!(result.status, ExecutionResultStatus::Success);
        assert!(result.error_message.is_none());
        assert!(
            result.duration_ms >= 1500,
            "process should run to completion"
        );
    }

    #[tokio::test]
    async fn prompt_is_written_to_child_stdin() {
        let result = run_test_process("sh", &["-c", "read line; echo got:$line"], "hello", 5).await;
        assert_eq!(result.status, ExecutionResultStatus::Success);
        assert_eq!(result.result_summary, "got:hello");
        assert!(result.duration_ms < 5000);
    }

    /// 与 run_cli_process 相同的执行内核，但允许测试注入任意命令。
    async fn run_test_process(
        binary: &str,
        args: &[&str],
        prompt: &str,
        idle_timeout_seconds: u64,
    ) -> ExecutionResult {
        let started_at = Utc::now();
        let mut command = Command::new(binary);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("spawn test child");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child = Arc::new(Mutex::new(child));

        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.shutdown().await;
        }

        let last_output_ms = Arc::new(AtomicU64::new(now_millis()));
        let timed_out = Arc::new(AtomicBool::new(false));
        let stdout_handle = spawn_output_reader(stdout, last_output_ms.clone());
        let stderr_handle = spawn_output_reader(stderr, last_output_ms.clone());
        let watchdog = spawn_idle_watchdog(
            child.clone(),
            last_output_ms.clone(),
            idle_timeout_seconds,
            timed_out.clone(),
        );

        let exit_status = loop {
            let status = {
                let mut guard = child.lock().await;
                guard.try_wait().expect("try_wait")
            };
            match status {
                Some(exit_status) => break exit_status,
                None => tokio::time::sleep(EXIT_POLL_INTERVAL).await,
            }
        };
        watchdog.abort();
        let stdout_text = stdout_handle.await.unwrap_or_default();
        let stderr_text = stderr_handle.await.unwrap_or_default();
        let finished_at = Utc::now();

        let status = if timed_out.load(Ordering::Relaxed) {
            ExecutionResultStatus::Timeout
        } else if exit_status.success() {
            ExecutionResultStatus::Success
        } else {
            ExecutionResultStatus::Failed
        };

        let error_message = if status == ExecutionResultStatus::Timeout {
            Some(format!(
                "任务空闲超过 {idle_timeout_seconds} 秒无新输出，已强制终止子进程"
            ))
        } else {
            None
        };

        ExecutionResult {
            status,
            result_summary: summarize_output(&stdout_text, &stderr_text),
            result_data: serde_json::json!({
                "stdout": stdout_text,
                "stderr": stderr_text,
            }),
            error_message,
            started_at,
            finished_at,
            duration_ms: (finished_at - started_at).num_milliseconds(),
        }
    }
}
