//! 智能体任务执行器（对应 monihub `ai-agent-module` 变更任务 7.x）。
//!
//! 职责：
//! - 接收 `/runner_ws` 下行的 `AgentTaskDispatch`，按 `execution_id` 做本地
//!   幂等去重（三态：运行中 / 已完成未确认 / 未见过）。
//! - 调用 [`super::cli_invoker`] 统一执行层按 `cli_provider` 跑本地 CLI
//!   （claude / codex 等），以 `resolved_prompt` 作为 stdin。
//! - 通过 HTTP `POST /runner/executions/{execution_id}/result` 回传结果；
//!   回传成功后清除本地缓存，失败则保留并周期性重试（不丢结果）。
//!
//! 简化约定（与 design.md 一致）：同一时刻只执行一个任务，后续下发进入
//! 内存队列串行执行；Runner 进程重启会丢失内存态，这是已接受的已知局限。
//! （并发限流在更底层的 `cli_invoker` 里统一做，这里的串行队列是业务语义
//! 约束，不是资源保护手段。）

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context};
use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::Mutex;
use tokio::time::Duration;

use super::cli_invoker::{
    CliInvoker, InvocationOutcome, InvocationPurpose, InvocationRequest, InvocationStatus,
};
use super::protocol::AgentTaskDispatchPayload;
use super::signature;

/// 未确认结果的 HTTP 回传重试间隔。
const RESULT_RETRY_INTERVAL: Duration = Duration::from_secs(30);
/// result_summary 的最大字符数。
const SUMMARY_MAX_CHARS: usize = 500;

/// CLI 子进程执行结果状态；`timeout` 与 `success`/`failed` 并列。这是
/// monihub 协议上的三态，比 `cli_invoker::InvocationStatus` 粗——细分的失败
/// 原因折进 `error_message` 文本里，不改变对外协议。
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
    /// `cli_invoker` 里这次调用对应的 `cli_invocations.id`，仅供本地在
    /// `report_result` 成功/失败后反查更新回传状态，不随 HTTP body 发给
    /// 服务端（协议不需要、也不应该知道这个内部实现细节）。
    #[serde(skip_serializing)]
    pub invocation_id: String,
}

impl From<InvocationOutcome> for ExecutionResult {
    fn from(outcome: InvocationOutcome) -> Self {
        let status = match outcome.status {
            InvocationStatus::Success => ExecutionResultStatus::Success,
            InvocationStatus::IdleTimeout | InvocationStatus::TotalTimeout => {
                ExecutionResultStatus::Timeout
            }
            InvocationStatus::Failed
            | InvocationStatus::UnknownProvider
            | InvocationStatus::BinaryNotFound
            | InvocationStatus::SpawnFailed => ExecutionResultStatus::Failed,
        };
        let result_summary = summarize_output(&outcome.stdout, &outcome.stderr);
        ExecutionResult {
            status,
            result_summary,
            result_data: serde_json::json!({
                "stdout": outcome.stdout,
                "stderr": outcome.stderr,
            }),
            error_message: outcome.error_message,
            started_at: outcome.started_at,
            finished_at: outcome.finished_at,
            duration_ms: outcome.duration_ms,
            invocation_id: outcome.invocation_id,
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
    cli_invoker: CliInvoker,
}

impl TaskExecutor {
    pub fn new(http_client: reqwest::Client, server_url: &str, cli_invoker: CliInvoker) -> Self {
        let executor = Self {
            core: Arc::new(Mutex::new(ExecutorCore::default())),
            http_client,
            server_url: server_url.trim().trim_end_matches('/').to_string(),
            identity: Arc::new(Mutex::new(None)),
            cli_invoker,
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
        // payload 会被 move 进下面的 async 闭包；先 clone 出 execution_id
        // 给 catch-all 错误日志用，否则这条最外层兜底日志会丢失关联 ID，
        // 早期失败时完全不知道是哪个任务出的问题。
        let execution_id = payload.execution_id.clone();
        tokio::spawn(async move {
            if let Err(error) = executor.handle_dispatch_inner(payload).await {
                tracing::warn!(
                    execution_id = %execution_id,
                    %error,
                    "agent task dispatch handling failed"
                );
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
        tracing::info!(
            execution_id = %execution_id,
            cli_provider = %payload.cli_provider,
            prompt_len = payload.resolved_prompt.len(),
            "starting agent task execution"
        );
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

        let outcome = self
            .cli_invoker
            .invoke(InvocationRequest {
                correlation_id: execution_id.clone(),
                purpose: InvocationPurpose::AgentTask,
                provider: payload.cli_provider.clone(),
                model: None,
                prompt: payload.resolved_prompt.clone(),
                idle_timeout_seconds: payload.idle_timeout_seconds,
                extra_env: Vec::new(),
            })
            .await;
        let result: ExecutionResult = outcome.into();
        tracing::info!(
            execution_id = %execution_id,
            status = result.status.as_str(),
            duration_ms = result.duration_ms,
            "agent task execution finished"
        );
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
            self.cli_invoker
                .mark_report_failed(&result.invocation_id, "runner identity not ready");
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
            self.cli_invoker.mark_report_failed(
                &result.invocation_id,
                &format!("HTTP {status}, body={body}"),
            );
            bail!("execution result rejected by server: HTTP {status}, body={body}");
        }
        self.cli_invoker.mark_report_accepted(&result.invocation_id);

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
            invocation_id: "test-invocation-id".to_string(),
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
}
