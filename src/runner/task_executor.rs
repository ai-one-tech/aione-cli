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
//! 本变更（runner-conversation-execution）新增：
//! - 执行过程中按聚合窗口分片上报日志（`AgentExecutionLog`），处理 `AgentExecutionLogAck`，
//!   断线重连后补发未确认分片；
//! - 处理 `AgentTaskCancel`（运行中终止进程树 / 排队中直接移出队列），终态 `cancelled`；
//! - 支持 `work_dir`：目录不存在或非绝对路径时直接失败，错误含 runner_id 与完整路径。
//!
//! 简化约定（与 design.md 一致）：同一时刻只执行一个任务，后续下发进入
//! 内存队列串行执行；Runner 进程重启会丢失内存态，这是已接受的已知局限。
//! （并发限流在更底层的 `cli_invoker` 里统一做，这里的串行队列是业务语义
//! 约束，不是资源保护手段。）

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context};
use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::{mpsc, Mutex};
use tokio::time::Duration;
use tokio_tungstenite::tungstenite::Message;

use super::adapter::{self, AgentAdapter, AgentEvent, IntegrationMode, TurnEnd};
use super::cli_invoker::{AgentInvocation, CliInvoker, InvocationOutcome, InvocationStatus};
use super::exec_log::{into_batches, LogBuffer};
use super::process_runner::{check_work_dir, CancelToken, LineCallback, OutputStream};
use super::protocol::{
    AgentExecutionLogAckPayload, AgentExecutionLogPayload, AgentLogChunk, AgentTaskCancelPayload,
    AgentTaskDispatchPayload, AgentTaskInputPayload, RunnerEnvelope, AGENT_EXECUTION_LOG,
};
use super::session_runner::{EventSink, Session, TurnOutcome};
use super::signature;

/// 未确认结果的 HTTP 回传重试间隔。
const RESULT_RETRY_INTERVAL: Duration = Duration::from_secs(30);
/// result_summary 的最大字符数。
const SUMMARY_MAX_CHARS: usize = 500;
/// 会话在两轮之间保持存活的最长空闲时间；到点后结束进程，之后续聊改用 CLI 续接。
const SESSION_IDLE_TTL: Duration = Duration::from_secs(30 * 60);
/// 同时保留的空闲会话上限，超出时淘汰最久未用的。
const MAX_IDLE_SESSIONS: usize = 8;
const SESSION_REAP_INTERVAL: Duration = Duration::from_secs(30);
/// 日志聚合窗口：窗口内产生的输出合并为一条（或少数几条）上报消息。
const LOG_AGGREGATE_WINDOW: Duration = Duration::from_millis(150);

/// CLI 子进程执行结果状态；`timeout` 与 `success`/`failed` 并列。这是
/// monihub 协议上的三态，比 `cli_invoker::InvocationStatus` 粗——细分的失败
/// 原因折进 `error_message` 文本里，不改变对外协议。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionResultStatus {
    Success,
    Failed,
    Timeout,
    /// 被用户取消（服务端 `cancelled` 终态，不触发重试）。
    Cancelled,
}

impl ExecutionResultStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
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
    /// provider 会话 id（会话式执行）：服务端据此在后续一轮续聊。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// 适配器解析出的最终答复，用于生成结果摘要（比原始 stdout 更准确）。
#[derive(Debug, Default, Clone)]
pub struct OutputCapture {
    pub final_text: Option<String>,
    pub last_text: Option<String>,
}

impl OutputCapture {
    fn record(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::Text(text) => self.last_text = Some(text.clone()),
            AgentEvent::Done(Some(text)) if !text.trim().is_empty() => {
                self.final_text = Some(text.clone())
            }
            _ => {}
        }
    }

    /// 智能体最终答复：优先 `Done` 携带的结果，其次最后一条文本。
    fn answer(&self) -> Option<&str> {
        self.final_text.as_deref().or(self.last_text.as_deref())
    }
}

impl ExecutionResult {
    fn from_outcome(outcome: InvocationOutcome, capture: &OutputCapture) -> Self {
        let status = match outcome.status {
            InvocationStatus::Success => ExecutionResultStatus::Success,
            InvocationStatus::IdleTimeout | InvocationStatus::TotalTimeout => {
                ExecutionResultStatus::Timeout
            }
            InvocationStatus::Cancelled => ExecutionResultStatus::Cancelled,
            InvocationStatus::Failed
            | InvocationStatus::UnknownProvider
            | InvocationStatus::BinaryNotFound
            | InvocationStatus::SpawnFailed => ExecutionResultStatus::Failed,
        };
        // 结构化输出下 stdout 是事件流；摘要与 result_data.stdout 取智能体的最终答复。
        let output_text = capture
            .answer()
            .map(str::to_string)
            .unwrap_or_else(|| outcome.stdout.clone());
        let result_summary = summarize_output(&output_text, &outcome.stderr);
        ExecutionResult {
            status,
            result_summary,
            result_data: serde_json::json!({
                "stdout": output_text,
                "stderr": outcome.stderr,
            }),
            error_message: outcome.error_message,
            started_at: outcome.started_at,
            finished_at: outcome.finished_at,
            duration_ms: outcome.duration_ms,
            invocation_id: outcome.invocation_id,
            session_id: None,
        }
    }

    /// 没有产生进程的取消终态（排队中取消 / Runner 已丢失该任务）。
    fn cancelled_without_run(message: &str) -> Self {
        let now = Utc::now();
        ExecutionResult {
            status: ExecutionResultStatus::Cancelled,
            result_summary: "（已取消）".to_string(),
            result_data: serde_json::json!({ "stdout": "", "stderr": "" }),
            error_message: Some(message.to_string()),
            started_at: now,
            finished_at: now,
            duration_ms: 0,
            invocation_id: String::new(),
            session_id: None,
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
    /// 运行中（含已占位尚未 spawn）任务的取消信号。
    tokens: HashMap<String, CancelToken>,
    /// 每个执行的日志序号与未确认分片。
    logs: HashMap<String, LogBuffer>,
}

/// 跨 WS 重连共享的任务执行器（状态保存在进程内存中）。
#[derive(Clone)]
pub struct TaskExecutor {
    core: Arc<Mutex<ExecutorCore>>,
    http_client: reqwest::Client,
    server_url: String,
    identity: Arc<Mutex<Option<ExecutorIdentity>>>,
    cli_invoker: CliInvoker,
    /// 当前 WS 连接的出站通道；断线期间为过期通道，发送失败的分片留在未确认缓冲里。
    outbound: Arc<Mutex<Option<mpsc::UnboundedSender<Message>>>>,
    /// 会话式执行的存活进程（按 execution_id）；两轮之间保持，空闲超时后回收。
    sessions: Arc<Mutex<HashMap<String, SessionEntry>>>,
}

struct SessionEntry {
    session: Arc<Session>,
    provider: String,
    last_used: tokio::time::Instant,
    /// 会话进程启动时授予的额外目录（排序去重）；`--add-dir` 只在启动时生效。
    extra_dirs: Vec<PathBuf>,
}

/// 额外目录集合（排序去重），用于判断存活会话能否复用。
/// 本轮应用代码目录的准备结果 → 执行日志条目（检出 / 更新仓库步骤）。
fn repo_step_entries(dirs: &[super::protocol::ExtraDir]) -> Vec<(&'static str, String)> {
    dirs.iter()
        .filter_map(|d| d.prepare.as_ref().map(|p| p.to_step_log(&d.name)))
        .collect()
}

fn normalized_dirs(dirs: &[super::protocol::ExtraDir]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = dirs.iter().map(|d| PathBuf::from(&d.dir)).collect();
    out.sort();
    out.dedup();
    out
}

impl TaskExecutor {
    pub fn new(http_client: reqwest::Client, server_url: &str, cli_invoker: CliInvoker) -> Self {
        let executor = Self {
            core: Arc::new(Mutex::new(ExecutorCore::default())),
            http_client,
            server_url: server_url.trim().trim_end_matches('/').to_string(),
            identity: Arc::new(Mutex::new(None)),
            cli_invoker,
            outbound: Arc::new(Mutex::new(None)),
            sessions: Arc::new(Mutex::new(HashMap::new())),
        };
        executor.start_result_retry_ticker();
        executor.start_session_reaper();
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
                    core.tokens
                        .insert(payload.execution_id.clone(), CancelToken::new());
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
                    core.tokens
                        .insert(payload.execution_id.clone(), CancelToken::new());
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
            work_dir = ?payload.work_dir,
            "starting agent task execution"
        );
        let token = {
            // 调用方（handle_dispatch_inner / drain_queue）已在锁内置为 Running，
            // 这里只做防御性校验。
            let mut core = self.core.lock().await;
            if !matches!(
                core.states.get(&execution_id),
                Some(LocalExecutionState::Running)
            ) {
                return Ok(());
            }
            match core.logs.get_mut(&execution_id) {
                // 续聊：沿用同一执行的序号，从服务端已落库的最大序号之后继续
                Some(buffer) => buffer.reopen(payload.log_base_seq),
                None => {
                    core.logs.insert(
                        execution_id.clone(),
                        LogBuffer::with_base(payload.log_base_seq),
                    );
                }
            }
            core.tokens.get(&execution_id).cloned().unwrap_or_default()
        };

        let runner_id = self
            .identity
            .lock()
            .await
            .as_ref()
            .map(|i| i.runner_id.clone())
            .unwrap_or_default();
        let pipeline = LogPipeline::start(self.clone(), execution_id.clone());
        let capture = Arc::new(std::sync::Mutex::new(OutputCapture::default()));

        let outcome = match resolve_work_dir(&runner_id, payload.work_dir.as_deref()) {
            Err(message) => {
                pipeline.send("error", &message);
                let mut outcome =
                    InvocationOutcome::immediate_failure(InvocationStatus::Failed, message);
                outcome.invocation_id = String::new();
                outcome
            }
            Ok(work_dir) => match adapter::find(&payload.cli_provider) {
                None => {
                    let message = format!(
                        "Runner {runner_id} 不支持 cli_provider：{}（未内置该智能体的适配器）",
                        payload.cli_provider
                    );
                    pipeline.send("error", &message);
                    InvocationOutcome::immediate_failure(InvocationStatus::UnknownProvider, message)
                }
                Some(adapter) => match prepare_prompt(adapter, &runner_id, &payload) {
                    Err(message) => {
                        pipeline.send("error", &message);
                        InvocationOutcome::immediate_failure(InvocationStatus::Failed, message)
                    }
                    Ok(prompt) if adapter.integration() == IntegrationMode::Stream => {
                        let outcome = self
                            .run_session_turn(
                                &payload,
                                work_dir,
                                prompt,
                                &pipeline,
                                capture.clone(),
                                token,
                            )
                            .await;
                        if outcome.status != InvocationStatus::Success {
                            if let Some(message) = &outcome.error_message {
                                pipeline.send("error", message);
                            }
                        }
                        outcome
                    }
                    Ok(prompt) => {
                        let on_line =
                            build_line_callback(adapter, pipeline.sender(), capture.clone());
                        let outcome = self
                            .cli_invoker
                            .invoke_agent(
                                AgentInvocation {
                                    correlation_id: execution_id.clone(),
                                    provider: payload.cli_provider.clone(),
                                    model: payload.model_id.clone(),
                                    prompt,
                                    work_dir,
                                    idle_timeout_seconds: payload.idle_timeout_seconds,
                                    task_tools: payload.task_tools.clone(),
                                    extra_dirs: normalized_dirs(&payload.extra_dirs),
                                },
                                on_line,
                                token,
                            )
                            .await;
                        if outcome.status != InvocationStatus::Success {
                            if let Some(message) = &outcome.error_message {
                                pipeline.send("error", message);
                            }
                        }
                        outcome
                    }
                },
            },
        };
        // 最终分片入缓冲并发出后，再回传终态，保证"历史日志完整"。
        pipeline.finish().await;
        // 本轮图片已交给智能体，临时文件不再需要
        super::rich_input::cleanup(&execution_id);

        let capture = capture.lock().map(|c| c.clone()).unwrap_or_default();
        let mut result = ExecutionResult::from_outcome(outcome, &capture);
        result.session_id = self.session_id_of(&execution_id, &payload).await;
        tracing::info!(
            execution_id = %execution_id,
            status = result.status.as_str(),
            duration_ms = result.duration_ms,
            "agent task execution finished"
        );
        {
            let mut core = self.core.lock().await;
            core.tokens.remove(&execution_id);
            core.states.insert(
                execution_id.clone(),
                LocalExecutionState::FinishedPendingAck {
                    result: result.clone(),
                },
            );
        }

        // 回传在后台执行，失败由重试 ticker 兜底；队列推进不等待回传成功。
        self.spawn_report(execution_id, result);
        Ok(())
    }

    /// 会话式执行的一轮：复用存活进程；进程已丢失且有 `session_id` 时用 CLI 续接。
    #[allow(clippy::too_many_arguments)]
    async fn run_session_turn(
        &self,
        payload: &AgentTaskDispatchPayload,
        work_dir: Option<PathBuf>,
        prompt: String,
        pipeline: &LogPipeline,
        capture: Arc<std::sync::Mutex<OutputCapture>>,
        token: CancelToken,
    ) -> InvocationOutcome {
        let execution_id = payload.execution_id.as_str();
        let invocation = AgentInvocation {
            correlation_id: execution_id.to_string(),
            provider: payload.cli_provider.clone(),
            model: payload.model_id.clone(),
            prompt: prompt.clone(),
            work_dir,
            idle_timeout_seconds: payload.idle_timeout_seconds,
            task_tools: payload.task_tools.clone(),
            extra_dirs: normalized_dirs(&payload.extra_dirs),
        };
        // 清除记忆：丢弃存活的会话进程，下面按「无 resume」新开一个 CLI 会话
        if payload.fresh_session {
            let stale = self.sessions.lock().await.remove(execution_id);
            if let Some(entry) = stale {
                pipeline.send("raw", "已清除记忆，关闭旧会话进程并开启新会话");
                entry.session.close().await;
            }
        }
        let live = {
            let mut sessions = self.sessions.lock().await;
            match sessions.get(execution_id) {
                Some(entry) if entry.session.is_alive() => {
                    if entry.extra_dirs == invocation.extra_dirs {
                        Some(entry.session.clone())
                    } else {
                        // 额外目录变了：`--add-dir` 只在进程启动时生效，关闭旧会话后按会话 id 续接重开
                        let stale = entry.session.clone();
                        sessions.remove(execution_id);
                        drop(sessions);
                        pipeline.send("raw", "可访问目录已变化，重启会话进程并续接");
                        stale.close().await;
                        None
                    }
                }
                Some(_) => {
                    sessions.remove(execution_id);
                    None
                }
                None => None,
            }
        };
        let (session, args) = match live {
            Some(session) => (session, vec!["（复用存活会话）".to_string()]),
            None => {
                // 清除记忆时不 resume 旧会话
                let resume = if payload.fresh_session {
                    None
                } else {
                    payload.session_id.as_deref()
                };
                if resume.is_some() {
                    pipeline.send("raw", "会话进程已结束，按 CLI 会话续接");
                }
                match self.cli_invoker.open_agent_session(&invocation, resume) {
                    Ok(opened) => opened,
                    Err(outcome) => return outcome,
                }
            }
        };
        // 续聊的用户输入是对话的一部分，记入日志（首轮的 prompt 含上下文，不展示）
        if payload.session_id.is_some() {
            let shown = payload
                .display_text
                .as_deref()
                .unwrap_or(&payload.resolved_prompt);
            pipeline.send("user", shown);
        }
        // 紧跟在用户输入之后，归入本轮的执行过程
        for (kind, content) in repo_step_entries(&payload.extra_dirs) {
            pipeline.send(kind, &content);
        }
        // 轮开始前先登记会话，进行中追加输入才能找到它（含新开会话的首轮）
        self.sessions.lock().await.insert(
            execution_id.to_string(),
            SessionEntry {
                session: session.clone(),
                provider: payload.cli_provider.clone(),
                last_used: tokio::time::Instant::now(),
                extra_dirs: invocation.extra_dirs.clone(),
            },
        );
        let _permit = self.cli_invoker.permit().await;
        let started_at = Utc::now();
        let sink = build_event_sink(pipeline.sender(), capture);
        let turn = session
            .run_turn(&prompt, sink, token, payload.idle_timeout_seconds)
            .await;
        let finished_at = Utc::now();

        let alive = session.is_alive();
        {
            let mut sessions = self.sessions.lock().await;
            if alive {
                sessions.insert(
                    execution_id.to_string(),
                    SessionEntry {
                        session: session.clone(),
                        provider: payload.cli_provider.clone(),
                        last_used: tokio::time::Instant::now(),
                        extra_dirs: invocation.extra_dirs.clone(),
                    },
                );
                evict_idle_sessions(&mut sessions, MAX_IDLE_SESSIONS);
            } else {
                sessions.remove(execution_id);
            }
        }
        // 会话已不可用时确保进程树被清理。
        if !alive {
            session.close().await;
        }

        let (status, error_message) = turn_outcome_status(&turn);
        let mut outcome = InvocationOutcome {
            status,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            error_message,
            started_at,
            finished_at,
            duration_ms: (finished_at - started_at).num_milliseconds(),
            invocation_id: String::new(),
        };
        self.cli_invoker
            .record_session_turn(&invocation, &args, &mut outcome);
        outcome
    }

    async fn session_id_of(
        &self,
        execution_id: &str,
        payload: &AgentTaskDispatchPayload,
    ) -> Option<String> {
        let live = self
            .sessions
            .lock()
            .await
            .get(execution_id)
            .and_then(|entry| entry.session.session_id());
        // 进程已不在时沿用下发时带来的会话 id，保证后续仍可续接；
        // 开了新会话（清除记忆）就不能回退到旧会话 id，否则旧记忆会在下一轮复活
        if payload.fresh_session {
            return live;
        }
        live.or_else(|| payload.session_id.clone())
    }

    /// WS 主循环收到 `AgentTaskInput` 时调用：向执行中的会话追加输入。
    pub fn handle_input(&self, payload: AgentTaskInputPayload) {
        let executor = self.clone();
        tokio::spawn(async move {
            executor.handle_input_inner(payload).await;
        });
    }

    async fn handle_input_inner(&self, payload: AgentTaskInputPayload) {
        let execution_id = payload.execution_id.clone();
        let entry = self
            .sessions
            .lock()
            .await
            .get(&execution_id)
            .map(|entry| (entry.session.clone(), entry.provider.clone()));
        let (session, provider) = match entry {
            Some((session, provider)) => (Some(session), provider),
            None => (None, String::new()),
        };
        let running = matches!(
            self.core.lock().await.states.get(&execution_id),
            Some(LocalExecutionState::Running)
        );
        let Some(session) = session.filter(|s| running && s.turn_active()) else {
            tracing::warn!(execution_id = %execution_id, "agent task input ignored: no active turn");
            self.append_logs(
                &execution_id,
                vec![(
                    "error",
                    format!(
                        "追加输入失败：该执行当前没有进行中的轮（execution_id={execution_id}）"
                    ),
                )],
                false,
            )
            .await;
            return;
        };
        // 进行中的轮无法再新增可访问目录（`--add-dir` 只在进程启动时生效）
        let granted = self
            .sessions
            .lock()
            .await
            .get(&execution_id)
            .map(|entry| entry.extra_dirs.clone())
            .unwrap_or_default();
        if let Some(missing) = normalized_dirs(&payload.extra_dirs)
            .into_iter()
            .find(|dir| !granted.contains(dir))
        {
            self.append_logs(
                &execution_id,
                vec![(
                    "error",
                    format!(
                        "追加输入失败：本轮正在执行，无法新增可访问目录 {}，请等本轮结束后再发送（execution_id={execution_id}）",
                        missing.display()
                    ),
                )],
                false,
            )
            .await;
            return;
        }
        let text = match self.prepare_input(&provider, &payload).await {
            Ok(text) => text,
            Err(message) => {
                self.append_logs(&execution_id, vec![("error", message)], false)
                    .await;
                return;
            }
        };
        let images = match super::rich_input::save_images(&execution_id, &payload.images) {
            Ok(paths) => paths,
            Err(message) => {
                self.append_logs(
                    &execution_id,
                    vec![("error", format!("追加输入失败：处理图片出错：{message}"))],
                    false,
                )
                .await;
                return;
            }
        };
        let text = super::rich_input::append_image_paths(&text, &images);
        let shown = payload
            .display_text
            .clone()
            .unwrap_or_else(|| payload.text.clone());
        let mut entries = vec![("user", shown)];
        entries.extend(repo_step_entries(&payload.extra_dirs));
        self.append_logs(&execution_id, entries, false).await;
        if !session.steer(&text) {
            self.append_logs(
                &execution_id,
                vec![(
                    "error",
                    format!("追加输入失败：本轮已在写入前结束（execution_id={execution_id}）"),
                )],
                false,
            )
            .await;
        }
    }

    /// 追加输入的技能前缀处理（与首轮一致）。
    async fn prepare_input(
        &self,
        provider: &str,
        payload: &AgentTaskInputPayload,
    ) -> Result<String, String> {
        if payload.skills.is_empty() {
            return Ok(payload.text.clone());
        }
        let runner_id = self
            .identity
            .lock()
            .await
            .as_ref()
            .map(|i| i.runner_id.clone())
            .unwrap_or_default();
        let Some(adapter) = adapter::find(provider) else {
            return Err(format!(
                "追加输入失败：Runner {runner_id} 找不到执行 {} 的智能体适配器",
                payload.execution_id
            ));
        };
        let installed: Vec<String> = adapter.list_skills().into_iter().map(|s| s.name).collect();
        adapter::apply_skills(
            adapter,
            &runner_id,
            &payload.skills,
            &installed,
            &payload.text,
        )
    }

    /// 周期回收超过空闲上限的会话（正在执行轮的不回收）。
    fn start_session_reaper(&self) {
        let executor = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(SESSION_REAP_INTERVAL).await;
                executor.reap_idle_sessions(SESSION_IDLE_TTL).await;
            }
        });
    }

    async fn reap_idle_sessions(&self, ttl: Duration) {
        let running: Vec<String> = {
            let core = self.core.lock().await;
            core.states
                .iter()
                .filter(|(_, s)| matches!(s, LocalExecutionState::Running))
                .map(|(id, _)| id.clone())
                .collect()
        };
        let expired: Vec<(String, Arc<Session>)> = {
            let mut sessions = self.sessions.lock().await;
            let ids: Vec<String> = sessions
                .iter()
                .filter(|(id, entry)| {
                    !running.contains(id)
                        && (entry.last_used.elapsed() >= ttl || !entry.session.is_alive())
                })
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter()
                .filter_map(|id| sessions.remove(&id).map(|e| (id, e.session)))
                .collect()
        };
        for (execution_id, session) in expired {
            tracing::info!(execution_id = %execution_id, "closing idle agent session");
            session.close().await;
        }
    }

    fn spawn_report(&self, execution_id: String, result: ExecutionResult) {
        let executor = self.clone();
        tokio::spawn(async move {
            if let Err(error) = executor.report_result(&execution_id, &result).await {
                tracing::warn!(
                    execution_id = %execution_id,
                    %error,
                    "agent task result report failed; will retry"
                );
            }
        });
    }

    // ---------------------------------------------------------------- 取消

    /// WS 主循环收到 `AgentTaskCancel` 时调用。
    pub fn handle_cancel(&self, payload: AgentTaskCancelPayload) {
        let executor = self.clone();
        tokio::spawn(async move {
            executor.handle_cancel_inner(&payload.execution_id).await;
        });
    }

    async fn handle_cancel_inner(&self, execution_id: &str) {
        let action = {
            let mut core = self.core.lock().await;
            apply_cancel(&mut core, execution_id)
        };
        tracing::info!(execution_id, action = ?action, "agent task cancel handled");
        match action {
            CancelAction::SignalledRunning => {}
            CancelAction::AlreadyFinished => {
                if let Err(error) = self.resend_cached_result(execution_id).await {
                    tracing::warn!(execution_id, %error, "resend result for cancel failed");
                }
            }
            CancelAction::CancelledQueued | CancelAction::CancelledUnknown => {
                self.append_logs(
                    execution_id,
                    vec![("error", "任务已被用户取消".to_string())],
                    true,
                )
                .await;
                let result = {
                    let core = self.core.lock().await;
                    match core.states.get(execution_id) {
                        Some(LocalExecutionState::FinishedPendingAck { result }) => {
                            Some(result.clone())
                        }
                        _ => None,
                    }
                };
                if let Some(result) = result {
                    self.spawn_report(execution_id.to_string(), result);
                }
            }
        }
    }

    // ---------------------------------------------------------------- 日志上报

    /// 每次 WS 连接建立（Register 成功）后调用：换上新的出站通道并补发未确认分片。
    pub async fn set_outbound(&self, sender: mpsc::UnboundedSender<Message>) {
        *self.outbound.lock().await = Some(sender);
        self.resend_unacked_logs().await;
    }

    /// 处理服务端的日志确认：丢弃已确认分片，已结束且全部确认的缓冲随之释放。
    pub async fn handle_log_ack(&self, payload: AgentExecutionLogAckPayload) {
        let mut core = self.core.lock().await;
        if let Some(buffer) = core.logs.get_mut(&payload.execution_id) {
            buffer.ack(payload.acked_seq);
            if buffer.is_finished() {
                core.logs.remove(&payload.execution_id);
            }
        }
    }

    /// 把一批日志写入缓冲并上报（用于没有进程流可聚合的场景，如排队中取消）。
    async fn append_logs(&self, execution_id: &str, entries: Vec<(&str, String)>, close: bool) {
        let chunks = {
            let mut core = self.core.lock().await;
            let buffer = core
                .logs
                .entry(execution_id.to_string())
                .or_insert_with(LogBuffer::new);
            let mut chunks = Vec::new();
            for (kind, content) in &entries {
                chunks.extend(buffer.push(kind, content, Utc::now()));
            }
            if close {
                buffer.close();
            }
            chunks
        };
        self.send_chunks(execution_id, chunks).await;
    }

    /// 补发全部未确认分片（重连后、以及 ticker 兜底丢失的 Ack）。
    async fn resend_unacked_logs(&self) {
        let pending: Vec<(String, Vec<AgentLogChunk>)> = {
            let mut core = self.core.lock().await;
            core.logs.retain(|_, buffer| !buffer.is_finished());
            core.logs
                .iter()
                .map(|(id, buffer)| (id.clone(), buffer.pending()))
                .filter(|(_, chunks)| !chunks.is_empty())
                .collect()
        };
        for (execution_id, chunks) in pending {
            self.send_chunks(&execution_id, chunks).await;
        }
    }

    /// 签名并经当前 WS 连接发送；通道不可用时静默放弃，分片仍留在未确认缓冲里。
    async fn send_chunks(&self, execution_id: &str, chunks: Vec<AgentLogChunk>) {
        if chunks.is_empty() {
            return;
        }
        let secret = match self.identity.lock().await.as_ref() {
            Some(identity) => identity.runner_secret.clone(),
            None => return,
        };
        let Some(sender) = self.outbound.lock().await.clone() else {
            return;
        };
        for batch in into_batches(chunks) {
            let payload = AgentExecutionLogPayload {
                execution_id: execution_id.to_string(),
                chunks: batch,
            };
            let Ok(value) = serde_json::to_value(&payload) else {
                continue;
            };
            let mut envelope = RunnerEnvelope::new(AGENT_EXECUTION_LOG, Some(value));
            let secret_hash = signature::hash_secret(&secret);
            envelope.signature =
                signature::sign(&secret_hash, &envelope.msg_id, &envelope.timestamp);
            let Ok(json) = envelope.to_json() else {
                continue;
            };
            if sender.send(Message::Text(json)).is_err() {
                tracing::debug!(
                    execution_id,
                    "log chunks not sent: websocket outbound closed"
                );
                return;
            }
        }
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
                executor.resend_unacked_logs().await;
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

/// 校验并解析工作目录：必须是绝对路径且存在。错误信息带 runner_id 与完整路径。
fn resolve_work_dir(runner_id: &str, work_dir: Option<&str>) -> Result<Option<PathBuf>, String> {
    let Some(raw) = work_dir.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(format!("Runner {runner_id} 工作目录必须为绝对路径：{raw}"));
    }
    check_work_dir(&path).map_err(|message| format!("Runner {runner_id} {message}"))?;
    Ok(Some(path))
}

/// 取消决策（在核心状态上原地生效）：运行中发信号；排队中移出队列；
/// 已结束则等待重发缓存结果；Runner 已不认识的任务按取消终态收敛。
fn apply_cancel(core: &mut ExecutorCore, execution_id: &str) -> CancelAction {
    match core.states.get(execution_id) {
        Some(LocalExecutionState::Running) => {
            if let Some(token) = core.tokens.get(execution_id) {
                token.cancel();
            }
            CancelAction::SignalledRunning
        }
        Some(LocalExecutionState::FinishedPendingAck { .. }) => CancelAction::AlreadyFinished,
        None => {
            let queued = core
                .queue
                .iter()
                .position(|p| p.execution_id == execution_id);
            let (message, kind) = if let Some(index) = queued {
                core.queue.remove(index);
                (
                    "任务在排队中被用户取消，尚未启动",
                    CancelAction::CancelledQueued,
                )
            } else {
                // 进程重启等原因导致 Runner 已丢失该任务：按取消终态回传，让服务端收敛。
                (
                    "Runner 未找到该任务（可能已重启），按用户取消处理",
                    CancelAction::CancelledUnknown,
                )
            };
            core.states.insert(
                execution_id.to_string(),
                LocalExecutionState::FinishedPendingAck {
                    result: ExecutionResult::cancelled_without_run(message),
                },
            );
            kind
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelAction {
    SignalledRunning,
    AlreadyFinished,
    CancelledQueued,
    CancelledUnknown,
}

type LogDraft = (&'static str, String);

/// 单个执行的日志管道：输出行 → 聚合窗口 → 序号分片 → WS 上报。
struct LogPipeline {
    tx: mpsc::UnboundedSender<LogDraft>,
    task: tokio::task::JoinHandle<()>,
}

impl LogPipeline {
    fn start(executor: TaskExecutor, execution_id: String) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<LogDraft>();
        let task = tokio::spawn(async move {
            loop {
                let Some(first) = rx.recv().await else {
                    break;
                };
                let mut drafts = vec![first];
                let mut closed = false;
                let deadline = tokio::time::Instant::now() + LOG_AGGREGATE_WINDOW;
                loop {
                    match tokio::time::timeout_at(deadline, rx.recv()).await {
                        Ok(Some(draft)) => drafts.push(draft),
                        Ok(None) => {
                            closed = true;
                            break;
                        }
                        Err(_) => break,
                    }
                }
                let entries = merge_adjacent_text(drafts);
                executor.append_logs(&execution_id, entries, false).await;
                if closed {
                    break;
                }
            }
            // 产生端已结束：标记缓冲已关闭，全部确认后即可释放。
            let mut core = executor.core.lock().await;
            if let Some(buffer) = core.logs.get_mut(&execution_id) {
                buffer.close();
            }
        });
        Self { tx, task }
    }

    fn sender(&self) -> mpsc::UnboundedSender<LogDraft> {
        self.tx.clone()
    }

    fn send(&self, kind: &'static str, content: &str) {
        let _ = self.tx.send((kind, content.to_string()));
    }

    /// 关闭输入并等待最后一批分片发出。
    async fn finish(self) {
        drop(self.tx);
        let _ = self.task.await;
    }
}

/// 聚合窗口内相邻的 `text` 草稿合并为一条：逐字增量不会让分片数暴涨，
/// 前端按序号拼接后的内容不变。
fn merge_adjacent_text(drafts: Vec<LogDraft>) -> Vec<LogDraft> {
    let mut merged: Vec<LogDraft> = Vec::with_capacity(drafts.len());
    for (kind, content) in drafts {
        match merged.last_mut() {
            Some((last_kind, last_content)) if kind == "text" && *last_kind == "text" => {
                last_content.push_str(&content);
            }
            _ => merged.push((kind, content)),
        }
    }
    merged
}

/// 构造输出行回调：stdout 经适配器解析为统一事件，stderr 原样作为 `raw`。
fn build_line_callback(
    adapter: &'static dyn AgentAdapter,
    tx: mpsc::UnboundedSender<LogDraft>,
    capture: Arc<std::sync::Mutex<OutputCapture>>,
) -> LineCallback {
    Arc::new(move |stream, line| match stream {
        OutputStream::Stdout => {
            for event in adapter.parse_output(&line) {
                if let Ok(mut capture) = capture.lock() {
                    capture.record(&event);
                }
                let _ = tx.send(event_to_draft(&event));
            }
        }
        OutputStream::Stderr => {
            let _ = tx.send(("raw", line));
        }
    })
}

/// 把统一事件转为日志草稿（kind, content）。
fn event_to_draft(event: &AgentEvent) -> LogDraft {
    let content = match event {
        AgentEvent::Text(c)
        | AgentEvent::ToolCall(c)
        | AgentEvent::Error(c)
        | AgentEvent::Raw(c) => c.clone(),
        // 结束标记本身不带正文（最终答复已作为文本上报过）。
        AgentEvent::Done(_) => String::new(),
    };
    (event.kind(), content)
}

/// 会话式执行的事件出口：记录最终答复并写入日志管道。
fn build_event_sink(
    tx: mpsc::UnboundedSender<LogDraft>,
    capture: Arc<std::sync::Mutex<OutputCapture>>,
) -> EventSink {
    Arc::new(move |event| {
        if let Ok(mut capture) = capture.lock() {
            capture.record(&event);
        }
        let _ = tx.send(event_to_draft(&event));
    })
}

/// 一轮的结果 → 调用状态与错误说明。
fn turn_outcome_status(turn: &TurnOutcome) -> (InvocationStatus, Option<String>) {
    match turn {
        TurnOutcome::Ended(TurnEnd::Completed) => (InvocationStatus::Success, None),
        TurnOutcome::Ended(TurnEnd::Interrupted) => (
            InvocationStatus::Cancelled,
            Some("本轮已被中断".to_string()),
        ),
        TurnOutcome::Ended(TurnEnd::Failed(message)) => {
            (InvocationStatus::Failed, Some(message.clone()))
        }
        TurnOutcome::Cancelled { .. } => (
            InvocationStatus::Cancelled,
            Some("任务已被用户取消".to_string()),
        ),
        TurnOutcome::IdleTimeout => (
            InvocationStatus::IdleTimeout,
            Some("会话长时间无输出，已超时终止".to_string()),
        ),
        TurnOutcome::TotalTimeout => (
            InvocationStatus::TotalTimeout,
            Some("本轮执行总时长超限，已终止".to_string()),
        ),
        TurnOutcome::ProcessExited(detail) => (
            InvocationStatus::Failed,
            Some(format!("CLI 会话进程在执行中退出：{detail}")),
        ),
    }
}

/// 空闲会话超过上限时淘汰最久未用的（只移出表，进程随 `Session` 丢弃时由 kill_on_drop 清理）。
fn evict_idle_sessions(sessions: &mut HashMap<String, SessionEntry>, max: usize) {
    while sessions.len() > max {
        let oldest = sessions
            .iter()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(id, _)| id.clone());
        match oldest {
            Some(id) => {
                sessions.remove(&id);
            }
            None => break,
        }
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

/// 启动前处理所选技能：本机缺失则失败，通过则返回带技能前缀的 prompt。
fn prepare_prompt(
    adapter: &dyn AgentAdapter,
    runner_id: &str,
    payload: &AgentTaskDispatchPayload,
) -> Result<String, String> {
    let images =
        super::rich_input::save_images(&payload.execution_id, &payload.images).map_err(|e| {
            format!(
                "Runner {runner_id} 处理执行 {} 的图片失败：{e}",
                payload.execution_id
            )
        })?;
    let base = if payload.skills.is_empty() {
        payload.resolved_prompt.clone()
    } else {
        let installed: Vec<String> = adapter.list_skills().into_iter().map(|s| s.name).collect();
        adapter::apply_skills(
            adapter,
            runner_id,
            &payload.skills,
            &installed,
            &payload.resolved_prompt,
        )?
    };
    Ok(super::rich_input::append_image_paths(&base, &images))
}

#[cfg(test)]
mod tests {
    #[test]
    fn merges_only_adjacent_text_drafts() {
        let merged = merge_adjacent_text(vec![
            ("text", "月".into()),
            ("text", "亮".into()),
            ("tool_call", "{}".into()),
            ("text", "好".into()),
            ("done", String::new()),
        ]);
        assert_eq!(
            merged,
            vec![
                ("text", "月亮".to_string()),
                ("tool_call", "{}".to_string()),
                ("text", "好".to_string()),
                ("done", String::new()),
            ]
        );
    }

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
            session_id: None,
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

    fn queued_payload(id: &str) -> AgentTaskDispatchPayload {
        AgentTaskDispatchPayload {
            execution_id: id.to_string(),
            cli_provider: "codex".to_string(),
            model_id: None,
            resolved_prompt: "p".to_string(),
            idle_timeout_seconds: 1,
            work_dir: None,
            skills: vec![],
            task_tools: None,
            session_id: None,
            log_base_seq: 0,
            display_text: None,
            images: vec![],
            extra_dirs: vec![],
            fresh_session: false,
        }
    }

    #[test]
    fn cancel_removes_queued_task_and_marks_cancelled() {
        let mut core = ExecutorCore::default();
        core.queue.push_back(queued_payload("q1"));
        core.queue.push_back(queued_payload("q2"));
        assert_eq!(apply_cancel(&mut core, "q1"), CancelAction::CancelledQueued);
        assert_eq!(core.queue.len(), 1);
        assert_eq!(core.queue[0].execution_id, "q2");
        match core.states.get("q1") {
            Some(LocalExecutionState::FinishedPendingAck { result }) => {
                assert_eq!(result.status, ExecutionResultStatus::Cancelled)
            }
            other => panic!("期望已取消终态，实际 {other:?}"),
        }
    }

    #[test]
    fn cancel_running_signals_token_and_unknown_task_converges() {
        let mut core = ExecutorCore::default();
        core.states
            .insert("r1".to_string(), LocalExecutionState::Running);
        let token = CancelToken::new();
        core.tokens.insert("r1".to_string(), token.clone());
        assert_eq!(
            apply_cancel(&mut core, "r1"),
            CancelAction::SignalledRunning
        );
        assert!(token.is_cancelled());
        assert_eq!(
            apply_cancel(&mut core, "ghost"),
            CancelAction::CancelledUnknown
        );
    }

    #[test]
    fn missing_or_relative_work_dir_fails_with_runner_and_absolute_path() {
        assert_eq!(resolve_work_dir("r1", None), Ok(None));
        let error = resolve_work_dir("r1", Some("/definitely/not/exist/xyz")).unwrap_err();
        assert!(
            error.contains("r1") && error.contains("/definitely/not/exist/xyz"),
            "{error}"
        );
        let error = resolve_work_dir("r1", Some("relative/dir")).unwrap_err();
        assert!(
            error.contains("绝对路径") && error.contains("relative/dir"),
            "{error}"
        );
        assert!(resolve_work_dir("r1", Some("/tmp")).unwrap().is_some());
    }

    #[test]
    fn turn_outcomes_map_to_invocation_status() {
        use super::InvocationStatus as S;
        let status = |t: TurnOutcome| turn_outcome_status(&t).0;
        assert_eq!(status(TurnOutcome::Ended(TurnEnd::Completed)), S::Success);
        assert_eq!(
            status(TurnOutcome::Ended(TurnEnd::Interrupted)),
            S::Cancelled
        );
        assert_eq!(
            status(TurnOutcome::Ended(TurnEnd::Failed("x".into()))),
            S::Failed
        );
        assert_eq!(
            status(TurnOutcome::Cancelled {
                session_alive: true
            }),
            S::Cancelled
        );
        assert_eq!(status(TurnOutcome::IdleTimeout), S::IdleTimeout);
        assert_eq!(status(TurnOutcome::TotalTimeout), S::TotalTimeout);
        let (s, message) = turn_outcome_status(&TurnOutcome::ProcessExited("退出码：1".into()));
        assert_eq!(s, S::Failed);
        assert!(message.unwrap().contains("退出码：1"));
    }

    #[test]
    fn event_to_draft_keeps_kind_and_blanks_done_content() {
        assert_eq!(
            event_to_draft(&AgentEvent::Text("a".into())),
            ("text", "a".into())
        );
        assert_eq!(
            event_to_draft(&AgentEvent::Done(Some("最终".into()))),
            ("done", String::new())
        );
    }
}
