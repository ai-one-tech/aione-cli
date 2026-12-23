//! 统一 CLI 调用层：收敛"怎么找到 / 校验 / 拉起 / 监控一个本地 CLI 子进程"
//! 这部分逻辑，供 [`super::task_executor`]（AgentTaskDispatch）与
//! [`super::model_test_executor`]（ModelTestDispatch）共用。
//!
//! 设计见 `docs/superpowers/specs/2026-10-09-cli-invoker-design.md`。
//!
//! 职责边界：本模块只管"怎么跑一个 CLI 并拿到结果"（注册表查找、二进制
//! 预检、全局并发上限、双重超时、结构化日志 + SQLite 历史落库）；调用方
//! 自己的业务语义（串行队列、断线重发、HTTP 结果回传协议）不在这里。

use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::adapter::{self, ExecContext};
use super::process_runner::{self, CancelToken, EndReason, LineCallback, RunSpec};
use super::session_runner::{Session, SessionSpec};
use crate::db::Database;

/// 落库 tail 字段的最大字符数（比内存里保留的全量输出更短，SQLite 行不需要存全量）。
const TAIL_MAX_CHARS: usize = 2_000;
/// 并发上限默认值（与用户确认），可用 `AIONE_CLI_MAX_CONCURRENCY` 整体覆盖。
const DEFAULT_MAX_CONCURRENCY: usize = 4;
/// 历史记录保留天数，对齐 `agent_provider::backups::cleanup_old_backups`。
const HISTORY_RETENTION_DAYS: i64 = 30;
/// 极简探测 prompt：要求模型短回复，控制 token 消耗与响应时长。
pub(crate) const PROBE_PROMPT: &str = "请只回复 ok 以确认你可以正常响应。";

/// 注册表条目：新增 CLI 只需在 [`CLI_REGISTRY`] 里加一条。
#[derive(Debug, Clone, Copy)]
pub struct CliSpec {
    pub id: &'static str,
    pub aliases: &'static [&'static str],
    pub binary: &'static str,
    pub base_args: &'static [&'static str],
    /// `Some(flag)` 表示支持用 `flag <model_id>` 覆盖默认模型；`None` 表示
    /// 不支持（[`InvocationRequest::model`] 为 `Some` 时会直接判失败，而不是
    /// 静默忽略——避免"声称测试了某模型，实际跑的是默认模型"这种误导结果）。
    pub model_flag: Option<&'static str>,
}

pub const CLI_REGISTRY: &[CliSpec] = &[
    CliSpec {
        id: "claude-code",
        aliases: &["claude"],
        binary: "claude",
        base_args: &["-p"],
        model_flag: Some("--model"),
    },
    CliSpec {
        id: "codex",
        aliases: &[],
        binary: "codex",
        // 模型测试不指定 cwd，继承 Runner 进程目录，未必是受信 git 仓库，
        // 缺该参数时 codex 会直接拒绝执行。
        base_args: &["exec", "--skip-git-repo-check"],
        model_flag: Some("--model"),
    },
    CliSpec {
        id: "gemini-cli",
        aliases: &["gemini"],
        binary: "gemini",
        base_args: &[],
        model_flag: Some("--model"),
    },
    CliSpec {
        id: "hermes",
        aliases: &[],
        binary: "hermes",
        base_args: &[],
        model_flag: Some("--model"),
    },
];

/// 按 `provider`（`cli_provider` 字段原文，大小写不敏感 trim 后精确匹配 id 或
/// alias）查找注册表条目。
pub fn lookup(provider: &str) -> Option<&'static CliSpec> {
    let needle = provider.trim();
    CLI_REGISTRY.iter().find(|spec| {
        spec.id.eq_ignore_ascii_case(needle)
            || spec.aliases.iter().any(|a| a.eq_ignore_ascii_case(needle))
    })
}

/// 调用方用途；未来新增一种下发类型时在此加一个变体即可。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvocationPurpose {
    AgentTask,
    ModelTest,
}

impl InvocationPurpose {
    fn as_str(&self) -> &'static str {
        match self {
            Self::AgentTask => "agent_task",
            Self::ModelTest => "model_test",
        }
    }
}

#[derive(Debug, Clone)]
pub struct InvocationRequest {
    /// execution_id / test_id：贯穿日志与历史记录，便于按 ID 梳理一次调用的
    /// 完整链路。
    pub correlation_id: String,
    pub purpose: InvocationPurpose,
    pub provider: String,
    /// `Some(id)` → 要求覆盖为该模型；`None` → 使用 CLI 默认模型。
    pub model: Option<String>,
    pub prompt: String,
    pub idle_timeout_seconds: u64,
    /// 通用环境变量注入；日志中只记录 key，不记录 value（避免泄露密钥）。
    pub extra_env: Vec<(String, String)>,
}

/// 智能体任务调用参数（由适配器决定命令组装与输出解析）。
#[derive(Debug, Clone)]
pub struct AgentInvocation {
    pub correlation_id: String,
    pub provider: String,
    pub model: Option<String>,
    pub prompt: String,
    pub work_dir: Option<PathBuf>,
    pub idle_timeout_seconds: u64,
    /// 节点任务工具授权（MCP 配置由适配器生成，令牌经环境变量传给子进程）。
    pub task_tools: Option<super::protocol::TaskToolsGrant>,
    /// 额外可访问的应用目录（`--add-dir`）。
    pub extra_dirs: Vec<PathBuf>,
}

/// 调用结果状态；比旧版 `Success/Failed/Timeout` 三态更细——把失败原因在
/// 源头区分开，方便排查是"没装"还是"跑挂了"还是"空转超时"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvocationStatus {
    Success,
    Failed,
    IdleTimeout,
    TotalTimeout,
    UnknownProvider,
    BinaryNotFound,
    SpawnFailed,
    /// 被用户取消（仅智能体任务会出现）。
    Cancelled,
}

impl InvocationStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::IdleTimeout => "idle_timeout",
            Self::TotalTimeout => "total_timeout",
            Self::UnknownProvider => "unknown_provider",
            Self::BinaryNotFound => "binary_not_found",
            Self::SpawnFailed => "spawn_failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn is_success(&self) -> bool {
        matches!(self, Self::Success)
    }
}

#[derive(Debug, Clone)]
pub struct InvocationOutcome {
    pub status: InvocationStatus,
    pub exit_code: Option<i32>,
    /// 子进程 stdout/stderr 全量捕获（受 `OUTPUT_CAP_BYTES` 截断，不是
    /// "最后 N 字符"的 tail；真正的 tail 截断只发生在落库前）。
    pub stdout: String,
    pub stderr: String,
    pub error_message: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub duration_ms: i64,
    /// `cli_invocations` 表这一行的主键，由 [`CliInvoker::invoke`] 生成并
    /// 同步落库。调用方（`task_executor`/`model_test_executor`）在结果
    /// 回传成功/失败后用它调 [`CliInvoker::mark_report_accepted`]/
    /// [`CliInvoker::mark_report_failed`]，把"结果有没有传回 server"也记进
    /// 同一行，不必单独去翻日志。
    pub invocation_id: String,
}

impl InvocationOutcome {
    pub(crate) fn immediate_failure(status: InvocationStatus, message: String) -> Self {
        let now = Utc::now();
        Self {
            status,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            error_message: Some(message),
            started_at: now,
            finished_at: now,
            duration_ms: 0,
            invocation_id: String::new(),
        }
    }
}

/// 全局共享的调用器：并发信号量 + 历史落库连接。clone 便宜（内部 `Arc`）。
#[derive(Clone)]
pub struct CliInvoker {
    semaphore: Arc<Semaphore>,
    db: Database,
}

impl CliInvoker {
    pub fn new(db: Database) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(max_concurrency())),
            db,
        }
    }

    /// 启动期清理超过保留期的历史记录；best-effort，失败只记日志。
    pub fn cleanup_old_history(&self) {
        if let Err(error) = delete_history_older_than(&self.db, HISTORY_RETENTION_DAYS) {
            tracing::warn!(%error, "cli_invocations cleanup failed");
        }
    }

    pub async fn invoke(&self, request: InvocationRequest) -> InvocationOutcome {
        // 提前生成，贯穿本次调用的日志、落库主键、以及调用方后续回传结果时
        // 用来反查/更新这一行——三处必须是同一个值。
        let invocation_id = Uuid::new_v4().to_string();

        let Some(spec) = lookup(&request.provider) else {
            let mut outcome = InvocationOutcome::immediate_failure(
                InvocationStatus::UnknownProvider,
                format!("不支持的 cli_provider：{}", request.provider),
            );
            outcome.invocation_id = invocation_id.clone();
            self.log_and_persist(&invocation_id, &request, &[], &outcome);
            return outcome;
        };

        if request.model.is_some() && spec.model_flag.is_none() {
            let mut outcome = InvocationOutcome::immediate_failure(
                InvocationStatus::Failed,
                format!("{} 不支持指定模型覆盖，无法测试", spec.id),
            );
            outcome.invocation_id = invocation_id.clone();
            self.log_and_persist(&invocation_id, &request, &[], &outcome);
            return outcome;
        }

        let Ok(binary_path) = resolve_binary_path(spec.binary) else {
            let mut outcome = InvocationOutcome::immediate_failure(
                InvocationStatus::BinaryNotFound,
                format!("未找到可执行文件：{}（PATH 中不存在）", spec.binary),
            );
            outcome.invocation_id = invocation_id.clone();
            self.log_and_persist(&invocation_id, &request, &[], &outcome);
            return outcome;
        };

        let mut args: Vec<String> = spec.base_args.iter().map(|a| a.to_string()).collect();
        if let (Some(flag), Some(model)) = (spec.model_flag, request.model.as_deref()) {
            args.push(flag.to_string());
            args.push(model.to_string());
        }

        // 并发闸门：预检通过、真正 spawn 前才占用许可，避免"查不到/没装"这种
        // 本来就该快速失败的调用占着排队名额。
        let _permit = self.semaphore.acquire().await;

        let mut outcome = run_process(
            RunSpec {
                program: binary_path,
                args: args.clone(),
                stdin_text: request.prompt.clone(),
                cwd: None,
                env: request.extra_env.clone(),
                idle_timeout_seconds: request.idle_timeout_seconds,
            },
            None,
            None,
        )
        .await;
        outcome.invocation_id = invocation_id.clone();

        self.log_and_persist(&invocation_id, &request, &args, &outcome);
        outcome
    }

    /// 智能体任务执行：经适配器组装命令，逐行回调输出、可取消、可指定工作目录。
    /// 与 [`Self::invoke`] 共用并发闸门、结果映射与历史落库。
    pub async fn invoke_agent(
        &self,
        request: AgentInvocation,
        on_line: LineCallback,
        cancel: CancelToken,
    ) -> InvocationOutcome {
        let invocation_id = Uuid::new_v4().to_string();
        let log_request = InvocationRequest {
            correlation_id: request.correlation_id.clone(),
            purpose: InvocationPurpose::AgentTask,
            provider: request.provider.clone(),
            model: request.model.clone(),
            prompt: request.prompt.clone(),
            idle_timeout_seconds: request.idle_timeout_seconds,
            extra_env: Vec::new(),
        };

        let Some(adapter) = adapter::find(&request.provider) else {
            let mut outcome = InvocationOutcome::immediate_failure(
                InvocationStatus::UnknownProvider,
                format!(
                    "不支持的 cli_provider：{}（Runner 未内置该智能体的适配器）",
                    request.provider
                ),
            );
            outcome.invocation_id = invocation_id.clone();
            self.log_and_persist(&invocation_id, &log_request, &[], &outcome);
            return outcome;
        };
        let Ok(binary_path) = resolve_binary_path(adapter.binary()) else {
            let mut outcome = InvocationOutcome::immediate_failure(
                InvocationStatus::BinaryNotFound,
                format!("未找到可执行文件：{}（PATH 中不存在）", adapter.binary()),
            );
            outcome.invocation_id = invocation_id.clone();
            self.log_and_persist(&invocation_id, &log_request, &[], &outcome);
            return outcome;
        };

        let args = adapter.build_command(&ExecContext {
            model: request.model.clone(),
            work_dir: request.work_dir.clone(),
            task_tools: request.task_tools.clone(),
            extra_dirs: request.extra_dirs.clone(),
        });
        // 令牌只放子进程环境变量（日志只记录 key，见 log_and_persist 对 extra_env 的处理）
        let env: Vec<(String, String)> = request
            .task_tools
            .iter()
            .map(|g| (adapter::TASK_TOOLS_TOKEN_ENV.to_string(), g.token.clone()))
            .collect();
        let _permit = self.semaphore.acquire().await;
        let mut outcome = run_process(
            RunSpec {
                program: binary_path,
                args: args.clone(),
                stdin_text: request.prompt.clone(),
                cwd: request.work_dir.clone(),
                env,
                idle_timeout_seconds: request.idle_timeout_seconds,
            },
            Some(on_line),
            Some(cancel),
        )
        .await;
        outcome.invocation_id = invocation_id.clone();
        self.log_and_persist(&invocation_id, &log_request, &args, &outcome);
        outcome
    }

    /// 占用一个全局并发许可（会话的一轮执行期间持有）。
    pub async fn permit(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.semaphore.clone().acquire_owned().await.ok()
    }

    #[allow(clippy::result_large_err)]
    /// 为智能体任务启动会话式（stream）进程。`resume` 为 provider 会话 id 时续接该会话。
    /// 失败时返回带原因的 [`InvocationOutcome`]（已落库），调用方直接据此回传终态。
    pub fn open_agent_session(
        &self,
        request: &AgentInvocation,
        resume: Option<&str>,
    ) -> Result<(Arc<Session>, Vec<String>), InvocationOutcome> {
        let invocation_id = Uuid::new_v4().to_string();
        let log_request = self.agent_log_request(request);
        let fail = |this: &Self, status: InvocationStatus, message: String| {
            let mut outcome = InvocationOutcome::immediate_failure(status, message);
            outcome.invocation_id = invocation_id.clone();
            this.log_and_persist(&invocation_id, &log_request, &[], &outcome);
            outcome
        };
        let Some(adapter) = adapter::find(&request.provider) else {
            return Err(fail(
                self,
                InvocationStatus::UnknownProvider,
                format!(
                    "不支持的 cli_provider：{}（Runner 未内置该智能体的适配器）",
                    request.provider
                ),
            ));
        };
        let ctx = ExecContext {
            model: request.model.clone(),
            work_dir: request.work_dir.clone(),
            task_tools: request.task_tools.clone(),
            extra_dirs: request.extra_dirs.clone(),
        };
        let Some(launch) = adapter.session(&ctx, resume) else {
            return Err(fail(
                self,
                InvocationStatus::Failed,
                format!("{} 不支持会话式（stream）集成", adapter.id()),
            ));
        };
        let Ok(binary_path) = resolve_binary_path(adapter.binary()) else {
            return Err(fail(
                self,
                InvocationStatus::BinaryNotFound,
                format!("未找到可执行文件：{}（PATH 中不存在）", adapter.binary()),
            ));
        };
        let env: Vec<(String, String)> = request
            .task_tools
            .iter()
            .map(|g| (adapter::TASK_TOOLS_TOKEN_ENV.to_string(), g.token.clone()))
            .collect();
        let args = launch.args.clone();
        match Session::spawn(
            SessionSpec {
                program: binary_path,
                args: launch.args,
                cwd: request.work_dir.clone(),
                env,
            },
            launch.codec,
        ) {
            Ok(session) => Ok((session, args)),
            Err(error) => Err(fail(self, InvocationStatus::SpawnFailed, error.0)),
        }
    }

    /// 记录会话一轮的历史（与一次性调用共用 `cli_invocations`），并写入 `outcome.invocation_id`。
    pub fn record_session_turn(
        &self,
        request: &AgentInvocation,
        args: &[String],
        outcome: &mut InvocationOutcome,
    ) {
        let invocation_id = Uuid::new_v4().to_string();
        outcome.invocation_id = invocation_id.clone();
        self.log_and_persist(
            &invocation_id,
            &self.agent_log_request(request),
            args,
            outcome,
        );
    }

    fn agent_log_request(&self, request: &AgentInvocation) -> InvocationRequest {
        InvocationRequest {
            correlation_id: request.correlation_id.clone(),
            purpose: InvocationPurpose::AgentTask,
            provider: request.provider.clone(),
            model: request.model.clone(),
            prompt: request.prompt.clone(),
            idle_timeout_seconds: request.idle_timeout_seconds,
            extra_env: Vec::new(),
        }
    }

    /// 结果已成功回传给 monihub server；更新 `cli_invocations.report_status`
    /// 为 `accepted`。落库失败只警告，不影响调用方主流程（与
    /// `log_and_persist` 现有的"落库失败不阻断业务"原则一致）。
    pub fn mark_report_accepted(&self, invocation_id: &str) {
        self.mark_report_result(invocation_id, "accepted", None);
    }

    /// 结果回传失败（HTTP 非 2xx、网络错误、或 identity 未就绪等）；更新
    /// `cli_invocations.report_status` 为 `failed` 并记录错误信息。
    pub fn mark_report_failed(&self, invocation_id: &str, error_message: &str) {
        self.mark_report_result(invocation_id, "failed", Some(error_message.to_string()));
    }

    fn mark_report_result(&self, invocation_id: &str, status: &'static str, error: Option<String>) {
        if invocation_id.is_empty() {
            // immediate_failure 分支之外的异常路径理论上不会出现空 id；
            // 防御性跳过而不是 panic，避免可观测性代码反过来影响主流程。
            return;
        }
        let db = self.db.clone();
        let id = invocation_id.to_string();
        tokio::spawn(async move {
            // spawn_blocking 的闭包要 move 走一份 id；外层的 id 之后还要用在
            // 两条 warn 日志里，所以这里专门 clone 一份给内部闭包用。
            let task_id = id.clone();
            let result = tokio::task::spawn_blocking(move || {
                update_invocation_report_status(&db, &task_id, status, error)
            })
            .await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, invocation_id = %id, "cli_invocations report-status update failed")
                }
                Err(error) => {
                    tracing::warn!(%error, invocation_id = %id, "cli_invocations report-status update task panicked")
                }
            }
        });
    }

    fn log_and_persist(
        &self,
        invocation_id: &str,
        request: &InvocationRequest,
        args: &[String],
        outcome: &InvocationOutcome,
    ) {
        let env_keys: Vec<&str> = request
            .extra_env
            .iter()
            .map(|(key, _value)| key.as_str())
            .collect();

        if outcome.status.is_success() {
            tracing::info!(
                correlation_id = %request.correlation_id,
                purpose = request.purpose.as_str(),
                provider = %request.provider,
                args = ?args,
                env_keys = ?env_keys,
                status = outcome.status.as_str(),
                exit_code = outcome.exit_code,
                duration_ms = outcome.duration_ms,
                "cli invocation finished"
            );
        } else {
            tracing::warn!(
                correlation_id = %request.correlation_id,
                purpose = request.purpose.as_str(),
                provider = %request.provider,
                args = ?args,
                env_keys = ?env_keys,
                status = outcome.status.as_str(),
                exit_code = outcome.exit_code,
                duration_ms = outcome.duration_ms,
                error = ?outcome.error_message,
                "cli invocation finished"
            );
        }

        let record = HistoryRecord {
            // 与 outcome.invocation_id 是同一个值（invoke() 里生成并统一写回
            // outcome），调用方后续 mark_report_accepted/failed 按这个 id 反查。
            id: invocation_id.to_string(),
            correlation_id: request.correlation_id.clone(),
            purpose: request.purpose.as_str().to_string(),
            provider: request.provider.clone(),
            binary: lookup(&request.provider)
                .map(|spec| spec.binary.to_string())
                .unwrap_or_default(),
            args: serde_json::to_string(args).unwrap_or_else(|_| "[]".to_string()),
            env_keys: serde_json::to_string(&env_keys).unwrap_or_else(|_| "[]".to_string()),
            model_id: request.model.clone(),
            status: outcome.status.as_str().to_string(),
            exit_code: outcome.exit_code,
            duration_ms: outcome.duration_ms,
            stdout_tail: tail_chars(&outcome.stdout, TAIL_MAX_CHARS),
            stderr_tail: tail_chars(&outcome.stderr, TAIL_MAX_CHARS),
            error_message: outcome.error_message.clone(),
            started_at: outcome.started_at,
            finished_at: outcome.finished_at,
            idle_timeout_seconds: request.idle_timeout_seconds,
        };
        let db = self.db.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || insert_history(&db, &record)).await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "cli_invocations insert failed")
                }
                Err(error) => {
                    tracing::warn!(%error, "cli_invocations insert task panicked")
                }
            }
        });
    }
}

fn max_concurrency() -> usize {
    std::env::var("AIONE_CLI_MAX_CONCURRENCY")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value >= 1)
        .unwrap_or(DEFAULT_MAX_CONCURRENCY)
}

/// 纯文件系统级 PATH 扫描；不真的尝试 spawn，找不到就是找不到。
fn resolve_binary_path(binary: &str) -> Result<PathBuf, ()> {
    let Some(path_var) = std::env::var_os("PATH") else {
        return Err(());
    };
    #[cfg(windows)]
    let candidates: &[&str] = &["", ".exe", ".cmd", ".bat"];
    #[cfg(not(windows))]
    let candidates: &[&str] = &[""];

    for dir in std::env::split_paths(&path_var) {
        for suffix in candidates {
            let candidate = dir.join(format!("{binary}{suffix}"));
            if is_executable_file(&candidate) {
                return Ok(candidate);
            }
        }
    }
    Err(())
}

#[cfg(unix)]
fn is_executable_file(path: &PathBuf) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn is_executable_file(path: &PathBuf) -> bool {
    path.is_file()
}

/// 调用通用进程内核并把结果映射为 [`InvocationOutcome`]。
async fn run_process(
    spec: RunSpec,
    on_line: Option<LineCallback>,
    cancel: Option<CancelToken>,
) -> InvocationOutcome {
    let idle_timeout_seconds = spec.idle_timeout_seconds;
    let program = spec.program.clone();
    let output = match process_runner::run(spec, on_line, cancel).await {
        Ok(output) => output,
        Err(error) => {
            tracing::warn!(program = %program.display(), error = %error.0, "cli spawn failed");
            return InvocationOutcome::immediate_failure(InvocationStatus::SpawnFailed, error.0);
        }
    };

    let status = match output.reason {
        EndReason::IdleTimeout => InvocationStatus::IdleTimeout,
        EndReason::TotalTimeout => InvocationStatus::TotalTimeout,
        EndReason::Cancelled => InvocationStatus::Cancelled,
        EndReason::Exited if output.exit_success => InvocationStatus::Success,
        EndReason::Exited => InvocationStatus::Failed,
    };
    let error_message = match status {
        InvocationStatus::IdleTimeout => Some(format!(
            "任务空闲超过 {idle_timeout_seconds} 秒无新输出，已强制终止子进程"
        )),
        InvocationStatus::TotalTimeout => Some(format!(
            "任务总时长超过 {} 秒硬顶，已强制终止子进程",
            idle_timeout_seconds.saturating_mul(process_runner::TOTAL_TIMEOUT_MULTIPLIER)
        )),
        InvocationStatus::Cancelled => Some("任务已被用户取消，已终止子进程及其子进程".to_string()),
        InvocationStatus::Failed => Some(format!(
            "CLI 子进程未成功退出（{}）；stderr：{}",
            output.exit_detail,
            summarize_failure_output(&output.stderr, &output.stdout)
        )),
        _ => None,
    };
    InvocationOutcome {
        status,
        exit_code: output.exit_code,
        stdout: output.stdout,
        stderr: output.stderr,
        error_message,
        started_at: output.started_at,
        finished_at: output.finished_at,
        duration_ms: (output.finished_at - output.started_at).num_milliseconds(),
        // invoke()/invoke_agent() 拿到返回值后统一写回真实 id。
        invocation_id: String::new(),
    }
}

/// 失败摘要最多保留的错误行数与总字符数。
const SUMMARY_MAX_LINES: usize = 3;
const SUMMARY_MAX_CHARS: usize = 600;

/// 从 stderr/stdout 提取失败原因。CLI（如 codex）常在真正的错误之后还打
/// 遥测 WARN/DEBUG 日志，只截末尾会把根因挤掉，所以优先取错误行：
/// 1. 以 `ERROR` 开头的行（CLI 自己的最终报错，如 `ERROR: Scene 不存在…`）；
/// 2. 其次是带 ` ERROR ` 级别的日志行；
/// 3. 都没有则回退为 stderr 末尾 200 字符。
fn summarize_failure_output(stderr: &str, stdout: &str) -> String {
    for text in [stderr, stdout] {
        let mut picked: Vec<&str> = Vec::new();
        for pass in 0..2 {
            for line in text.lines().map(str::trim) {
                let hit = if pass == 0 {
                    line.starts_with("ERROR")
                } else {
                    line.contains(" ERROR ")
                };
                if hit && !picked.contains(&line) {
                    picked.push(line);
                }
            }
            if !picked.is_empty() {
                break;
            }
        }
        if !picked.is_empty() {
            let start = picked.len().saturating_sub(SUMMARY_MAX_LINES);
            return tail_chars(&picked[start..].join(" | "), SUMMARY_MAX_CHARS);
        }
    }
    tail_chars(stderr, 200)
}

fn tail_chars(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    chars[chars.len() - max_chars..].iter().collect()
}

struct HistoryRecord {
    id: String,
    correlation_id: String,
    purpose: String,
    provider: String,
    binary: String,
    args: String,
    env_keys: String,
    model_id: Option<String>,
    status: String,
    exit_code: Option<i32>,
    duration_ms: i64,
    stdout_tail: String,
    stderr_tail: String,
    error_message: Option<String>,
    started_at: DateTime<Utc>,
    finished_at: DateTime<Utc>,
    idle_timeout_seconds: u64,
}

fn insert_history(db: &Database, record: &HistoryRecord) -> anyhow::Result<()> {
    let conn = db.conn()?;
    conn.execute(
        "insert into cli_invocations (
            id, correlation_id, purpose, provider, binary, args, env_keys,
            model_id, status, exit_code, duration_ms, stdout_tail, stderr_tail,
            error_message, started_at, finished_at, created_at, idle_timeout_seconds
        ) values (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
        rusqlite::params![
            record.id,
            record.correlation_id,
            record.purpose,
            record.provider,
            record.binary,
            record.args,
            record.env_keys,
            record.model_id,
            record.status,
            record.exit_code,
            record.duration_ms,
            record.stdout_tail,
            record.stderr_tail,
            record.error_message,
            record.started_at.to_rfc3339(),
            record.finished_at.to_rfc3339(),
            Utc::now().to_rfc3339(),
            record.idle_timeout_seconds,
        ],
    )?;
    Ok(())
}

fn delete_history_older_than(db: &Database, days: i64) -> anyhow::Result<()> {
    let cutoff = (Utc::now() - chrono::Duration::days(days)).to_rfc3339();
    let conn = db.conn()?;
    conn.execute(
        "delete from cli_invocations where created_at < ?1",
        rusqlite::params![cutoff],
    )?;
    Ok(())
}

/// `report_status`/`reported_at`/`report_error` 的统一写入点：无论回传
/// 成功还是失败都更新 `reported_at`（"最近一次回传尝试完成的时间"），
/// 配合 `report_status` 判断这次尝试的结果；失败时 `report_error` 记最近
/// 一次错误，成功时清空（避免残留上一次失败的错误信息造成误判）。
fn update_invocation_report_status(
    db: &Database,
    invocation_id: &str,
    status: &str,
    error_message: Option<String>,
) -> anyhow::Result<()> {
    let conn = db.conn()?;
    conn.execute(
        "update cli_invocations
         set report_status = ?1, reported_at = ?2, report_error = ?3
         where id = ?4",
        rusqlite::params![
            status,
            Utc::now().to_rfc3339(),
            error_message,
            invocation_id
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod summarize_tests {
    use super::summarize_failure_output;

    #[test]
    fn prefers_cli_error_line_over_trailing_telemetry_warn() {
        let stderr = "ERROR: Scene 不存在或没有生效版本\n2026 DEBUG reqwest::connect: x\n2026 WARN codex_analytics::client: failed to send events\n";
        assert_eq!(
            summarize_failure_output(stderr, ""),
            "ERROR: Scene 不存在或没有生效版本"
        );
    }

    #[test]
    fn falls_back_to_level_error_then_tail() {
        let with_level = "2026 INFO a\n2026-12-19T08:02:53Z ERROR rmcp::x: boom\n2026 WARN b\n";
        assert!(summarize_failure_output(with_level, "").contains("boom"));
        assert_eq!(
            summarize_failure_output("plain failure", ""),
            "plain failure"
        );
    }
}
