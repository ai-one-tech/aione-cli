use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;

use anyhow::{anyhow, Context};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex, RwLock};
use uuid::Uuid;

use crate::command::{render_command, RunResponse};
use crate::config::CommandDefinition;
use crate::db::Database;
use crate::env_file;
use crate::shell;

const ACTION_STOP_GRACE_PERIOD: Duration = Duration::from_millis(500);

/// Bundle of all log retention knobs. Held by `ActionRunManager` as
/// `Arc<AtomicUsize>`s and shared with every `ManagedActionRun` so that
/// updates via `update_log_settings` take effect immediately for both new
/// events and the eviction of existing ones.
#[derive(Debug, Clone, Copy)]
pub struct LogRetention {
    pub lines: usize,
    pub bytes_per_line: usize,
    pub bytes_per_run: usize,
    pub list_lines: usize,
    /// 单 chunk 写入 `run_log_chunks` 的字节阈值. 默认 64KB, 与旧方案
    /// 行为保持一致: 即使 100MB 累积日志也只有约 1500 chunks, 内存拼装
    /// 与拉取分页都在秒级完成.
    ///
    /// 暂未在生产路径读取 (flush_run 当前直接读 `DEFAULT_CHUNK_BYTES` 常量),
    /// 字段保留是为后续 per-run 调优留口子, 故显式允许 dead_code 警告.
    #[allow(dead_code)]
    pub chunk_bytes: usize,
    /// 单 chunk 允许的最大行数, 防止单行超长 (例如 Protobuf Debug 输出)
    /// 把整行卡在一个 chunk 里导致下游 `load_run_logs` 切片耗时不可控.
    ///
    /// 同 `chunk_bytes`: 当前阶段未在生产路径读取, 保留字段为 per-run 调优留口子.
    #[allow(dead_code)]
    pub chunk_max_lines: usize,
}

impl LogRetention {
    /// 方案 B (PR 4) 工厂方法: 把 settings 里的 4 个日志保留参数加上
    /// chunk 默认值一起构造成 `LogRetention`. 老版本 `LogRetention { ... }`
    /// 字面量构造因为不带 `chunk_bytes` / `chunk_max_lines` 已被生产代码
    /// 替换, 测试里仍有遗留, 不影响运行.
    pub fn with_chunk_defaults(
        lines: usize,
        bytes_per_line: usize,
        bytes_per_run: usize,
        list_lines: usize,
    ) -> Self {
        Self {
            lines,
            bytes_per_line,
            bytes_per_run,
            list_lines,
            chunk_bytes: DEFAULT_CHUNK_BYTES,
            chunk_max_lines: DEFAULT_CHUNK_MAX_LINES,
        }
    }
}

/// 单 chunk 默认字节阈值 (64KB). 见 `LogRetention::chunk_bytes` 注释.
pub const DEFAULT_CHUNK_BYTES: usize = 64 * 1024;
/// 单 chunk 默认最大行数. 见 `LogRetention::chunk_max_lines` 注释.
pub const DEFAULT_CHUNK_MAX_LINES: usize = 4096;

/// Controls how many log events are embedded in a snapshot returned to the
/// client. `None` omits `logs` entirely; `Tail(n)` returns at most the last
/// `n` events; `Full` returns every retained event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogInclusion {
    None,
    Tail(usize),
    Full,
}

impl LogInclusion {
    /// Resolve from a query string value. Unknown / missing values fall back
    /// to `Tail(default_list_lines)` so list endpoints stay bounded by
    /// default while remaining backward-compatible (existing clients that
    /// expected full logs simply hit `/api/action-runs/:id` for detail).
    pub fn from_query(s: Option<&str>, default_list_lines: usize) -> Self {
        match s
            .map(str::trim_ascii)
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("none") | Some("off") | Some("0") => Self::None,
            Some("full") => Self::Full,
            _ => Self::Tail(default_list_lines.max(1)),
        }
    }
}

#[derive(Clone)]
pub struct ActionRunManager {
    runs: Arc<RwLock<HashMap<String, Arc<ManagedActionRun>>>>,
    active_by_action: Arc<RwLock<HashMap<String, String>>>,
    terminal_log_lines: Arc<AtomicUsize>,
    terminal_log_bytes_per_line: Arc<AtomicUsize>,
    terminal_log_bytes_per_run: Arc<AtomicUsize>,
    terminal_log_list_lines: Arc<AtomicUsize>,
    db: Database,
    /// Global event bus: every state change sent to a per-run `sender` is also
    /// mirrored here so realtime subscribers can subscribe to *all* runs at once.
    all_sender: broadcast::Sender<ActionRunEvent>,
    /// Optional sender for the runs-history realtime stream. Tests that don't
    /// need this bus pass `None` (or use the existing 2-arg constructor).
    runs_sender: Option<broadcast::Sender<crate::runs_event::RunsEvent>>,
    credentials: Arc<RwLock<Option<crate::credentials::CredentialsFile>>>,
    /// Coalescing window for the per-run flush loop. Each running run gets
    /// a background task that, every `FLUSH_INTERVAL`, drains its dirty
    /// stdout/stderr buffers into SQLite. Tunable at compile time via the
    /// `AIONE_FLUSH_INTERVAL_MS` env var; clamped to ≤1s per design.
    flush_interval: Duration,
    /// 跨重启存活：detached 子进程的 stdout/stderr 与生命周期事件写入
    /// 该目录下的 `<run_id>.log`，服务重启后由 `rehydrate` 重新 tail。
    /// `Arc<PathBuf>` 让 `ActionRunManager` 保持 `Clone` 同时让多个
    /// async 任务都能按引用读取同一个路径。
    log_dir: Arc<PathBuf>,
    /// Tracks all per-run flush tasks we've spawned. We don't join on
    /// these — the whole manager is dropped when the process exits — but
    /// keeping them reachable lets us `abort()` on shutdown if we ever
    /// need to. Uses `std::sync::Mutex` so the manager can stay `Clone`
    /// without forcing every reader through an async lock.
    flush_handles: Arc<std::sync::Mutex<Vec<JoinHandle<()>>>>,
    /// 行级异步落库的入口。`spawn_reader` 每读一行都尝试 send，
    /// 由 `ensure_chunk_writer` 启动的常驻 worker 拉批，调
    /// `Database::append_run_log_chunk`。整体目标是让写库延迟不再
    /// 阻塞 reader；按 mpsc 异步解耦, flush_run 不再做整段覆盖.
    chunk_sender: tokio::sync::mpsc::Sender<ChunkItem>,
}

/// Maximum flush interval we will accept. Set to 1s per the
/// `/api/auto-start` latency investigation: longer intervals leave more
/// time for stdout writes to build up inside the in-memory buffer before
/// they hit SQLite, and during that window a read can still see stale
/// data after the run has already terminated.
const MAX_FLUSH_INTERVAL: Duration = Duration::from_secs(1);

fn resolve_flush_interval() -> Duration {
    let ms = std::env::var("AIONE_FLUSH_INTERVAL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(500);
    let clamped = ms.clamp(50, MAX_FLUSH_INTERVAL.as_millis() as u64);
    Duration::from_millis(clamped)
}

/// 从 base 日志路径（`log_dir/{run_id}.log`，与 `runs.log_file` 列一致）
/// 派生出 stdout 实际落盘的文件路径。子进程的 stdout 直接重定向到这个
/// 文件（不再经过 aione-cli 持有的管道），所以 aione-cli 崩溃/重启都不会
/// 打断子进程写输出。
fn stdout_log_path(base: &std::path::Path) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(".stdout");
    PathBuf::from(name)
}

/// 见 `stdout_log_path`；stderr 版本。
fn stderr_log_path(base: &std::path::Path) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(".stderr");
    PathBuf::from(name)
}

struct ManagedActionRun {
    meta: RwLock<ActionRunMeta>,
    logs: Mutex<VecDeque<ActionRunEvent>>,
    terminal_log_lines: Arc<AtomicUsize>,
    terminal_log_bytes_per_line: Arc<AtomicUsize>,
    terminal_log_bytes_per_run: Arc<AtomicUsize>,
    stdout: Mutex<String>,
    stderr: Mutex<String>,
    /// 跨重启存活：detached 子进程的 PID。`None` 表示这条 run
    /// 是 rehydrate 时没有 PID 信息的旧记录（走 grace 回收路径）。
    pid: Mutex<Option<i32>>,
    /// 日志文件绝对路径，与 `runs.log_file` 同步。rehydrate 阶段
    /// 用它来 tail 已经写过的输出并继续追写新输出。
    log_file: Mutex<Option<PathBuf>>,
    /// 保留 stop_tx 以兼容现有 `spawn_waiter` 的等待-通知逻辑；
    /// 真正的 stop 走 `process::stop_process_group(pid)`。
    stop_tx: Mutex<Option<oneshot::Sender<()>>>,
    /// `stop()` 在发出 PID 信号前设置为 true。`spawn_reattach_watcher`
    /// （rehydrate 后没有 `spawn_waiter`/`stop_rx` 可用）靠这个标志区分
    /// "用户主动 stop 导致进程退出" 与 "进程自然退出/崩溃"，从而把最终
    /// 状态正确落到 `Stopped` 而不是 `Failed`。
    stop_requested: AtomicBool,
    /// Monotonic chunk sequence per stream. Readers `fetch_add(1)` to claim
    /// the next `(stream, seq)` slot for `run_log_chunks`. Independent for
    /// stdout / stderr so deleting one stream's chunks on conflict does
    /// not renumber the other.
    seq_stdout: AtomicI64,
    seq_stderr: AtomicI64,
    /// Dirty flag set by readers whenever stdout/stderr gain new bytes.
    /// A per-run flush task wakes every `FLUSH_INTERVAL` (≤1s) and only
    /// touches SQLite when this flag is set, collapsing the per-line
    /// write storm that previously blocked every other DB reader behind
    /// the global `Database::conn` mutex. See `ActionRunManager::ensure_flush_loop`.
    dirty: AtomicBool,
    /// One-shot guard so the per-run flush task is spawned at most once
    /// even when the stdout and stderr readers race.
    flush_started: AtomicBool,
    /// Signals the per-run flush loop to exit. Set by `finish_persist_run`
    /// after the final write so the background task can drop its `Arc<Self>`
    /// reference and free the run cleanly.
    flush_cancel: tokio::sync::Notify,
    /// Per-run subscriber channel (used by `/api/action-runs/:id/events`).
    sender: broadcast::Sender<ActionRunEvent>,
    /// Back-reference to `ActionRunManager::all_sender` so `push_event` can
    /// mirror the event on the global bus without going through the manager.
    all_sender: broadcast::Sender<ActionRunEvent>,
    /// Optional sender for the runs-history broadcast bus; carried by every
    /// run so `finish_persist_run` can publish a record on the same bus.
    runs_sender: Option<broadcast::Sender<crate::runs_event::RunsEvent>>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActionRunStatus {
    Running,
    /// Transitional state emitted right after the user clicks `stop` so
    /// the WebSocket can synchronously flip the card to a "停止中" pill
    /// without waiting for the child to actually exit (which may take
    /// `DEFAULT_STOP_GRACE` seconds). `finish_run` then resolves this to
    /// `Stopped` on the next status event.
    ///
    /// 仅供 `push_op_event` 等实时通道使用，不参与 SQLite 落库 —— 所以
    /// `#[allow(dead_code)]` 让 rustc 不要因为 "variant never constructed"
    /// 在本地 debug build 产生噪音；线上 broadcast 路径会构造它。
    #[allow(dead_code)]
    Stopping,
    Exited,
    Failed,
    Stopped,
    /// The `runs` row was left in `state='running'` because the previous
    /// aione-cli process died (panic, OOM, SIGKILL) before `finish_run`
    /// could record a terminal status. Reconciled to this status on the
    /// next service start so the frontend can render it distinctly from a
    /// live run. See `db::Database::reconcile_running_runs`.
    Abandoned,
}

impl ActionRunStatus {
    pub fn is_terminal(&self) -> bool {
        // Only `Running` / `Stopping` are non-terminal. `Abandoned` is terminal
        // because a `runs` row reconciled to that state during startup will
        // never transition out of it — the only follow-up is for the user to
        // start a new run.
        !matches!(self, Self::Running | Self::Stopping)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionRunMeta {
    pub id: String,
    pub action_id: String,
    pub action_name: String,
    pub group: String,
    pub rendered_command: String,
    pub cwd: Option<PathBuf>,
    pub status: ActionRunStatus,
    pub exit_code: Option<i32>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// 已运行时长（秒），仅在 `status == Running` 时由 snapshot/heartbeat 实时
    /// 计算填充。前端直接读取展示，避免依赖本地 setInterval 计算。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub uptime_secs: Option<i64>,
    /// OS username the child was switched to, if any. `None` means the
    /// Action ran as the service process user. Surfaced in the Web UI
    /// and in the runs-history list so operators can audit which actions
    /// ran with elevated identity.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub user_username: Option<String>,
    /// 跨重启存活：detached 子进程的 PID。旧版本客户端忽略该字段。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub pid: Option<i32>,
    /// 跨重启存活：日志文件绝对路径。供前端调试 / 排障用。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub log_file: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionRunSnapshot {
    #[serde(flatten)]
    pub meta: ActionRunMeta,
    /// `None` means the client asked for the list endpoint without logs and
    /// should fetch full logs via `GET /api/action-runs/:id`. `Some(vec)`
    /// returns at most the requested number of trailing events.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub logs: Option<Vec<ActionRunEvent>>,
}

/// 轻量级 heartbeat 帧：仅携带运行中 run 的元数据，**不**携带 logs。WS
/// delta 流可周期性 yield 此帧，让前端"已运行 X"标签的秒级显示不需要依赖
/// 本地 setInterval。
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize)]
pub struct ActionRunHeartbeat {
    pub run_id: String,
    pub action_id: String,
    pub status: ActionRunStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub uptime_secs: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionRunEvent {
    pub run_id: String,
    pub action_id: String,
    pub kind: String,
    pub stream: String,
    pub data: String,
    pub status: Option<ActionRunStatus>,
    pub created_at: DateTime<Utc>,
    /// 该事件发送瞬间的已运行时长(秒)。仅在事件发送瞬间 run 处于 `Running`
    /// 状态时由发送方（push_event / push_op_event / push_created_event
    /// 共用的 compute_uptime_secs）填入；其它状态（Stopping / Exited /
    /// Failed / Stopped / Abandoned）保持 None。
    ///
    /// 这样不论事件 kind 是 `created` / `status` / `log` / `op_stop_requested`
    /// / `op_logs_cleared` 哪一种，只要 run 当前还活着，前端就能从 cache
    /// 拿到当下真实秒数；终态帧不携带该字段，避免把前端"最新已知"uptime
    /// 误覆盖。
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub uptime_secs: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ActionRunRequest {
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

impl Default for ActionRunRequest {
    fn default() -> Self {
        Self {
            params: BTreeMap::new(),
            cwd: None,
            env: BTreeMap::new(),
        }
    }
}

impl ActionRunManager {
    /// Construct with explicit `LogRetention` knobs. Tests use this directly.
    pub fn new(db: Database, retention: LogRetention) -> Self {
        // Global bus shared by every run (see `push_event`). Sized larger
        // than the per-run channel because it fans in log lines from every
        // concurrently running action at once — a burst from one noisy
        // action must not evict a quieter action's events before the single
        // realtime WS consumer can drain them (see `src/realtime.rs`'s
        // `RecvError::Lagged` resync for the correctness backstop).
        let (all_sender, _) = broadcast::channel(4096);
        Self {
            runs: Arc::new(RwLock::new(HashMap::new())),
            active_by_action: Arc::new(RwLock::new(HashMap::new())),
            terminal_log_lines: Arc::new(AtomicUsize::new(retention.lines)),
            terminal_log_bytes_per_line: Arc::new(AtomicUsize::new(retention.bytes_per_line)),
            terminal_log_bytes_per_run: Arc::new(AtomicUsize::new(retention.bytes_per_run)),
            terminal_log_list_lines: Arc::new(AtomicUsize::new(retention.list_lines)),
            chunk_sender: ensure_chunk_writer(db.clone()),
            db,
            all_sender,
            runs_sender: None,
            credentials: Arc::new(RwLock::new(None)),
            flush_interval: resolve_flush_interval(),
            log_dir: Arc::new(std::env::temp_dir().join("aione-cli-runs")),
            flush_handles: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    /// 设置 detached 子进程日志文件目录。生产侧传 `<data_dir>/runs`。
    /// 测试可以传 `tempdir()` 以隔离。
    pub fn with_log_dir(mut self, log_dir: PathBuf) -> Self {
        self.log_dir = Arc::new(log_dir);
        self
    }

    /// Backward-compatible constructor used by tests that only care about the
    /// line cap. Equivalent to `new(db, LogRetention { lines, ..defaults })`.
    #[allow(dead_code)]
    pub fn new_with_lines(db: Database, terminal_log_lines: usize) -> Self {
        Self::new(
            db,
            LogRetention::with_chunk_defaults(terminal_log_lines, 64 * 1024, 1024 * 1024, 100),
        )
    }

    /// Construct an `ActionRunManager` that also publishes lifecycle events
    /// onto the runs-history broadcast bus. Used by the production app state
    /// to wire `/api/runs/stream`; tests keep using `new` to avoid the dep.
    pub fn with_runs_sender(
        db: Database,
        retention: LogRetention,
        runs_sender: broadcast::Sender<crate::runs_event::RunsEvent>,
    ) -> Self {
        let mut manager = Self::new(db, retention);
        manager.runs_sender = Some(runs_sender);
        manager
    }

    /// Inject the shared credentials handle from `AppStateInner`. Set
    /// once during `AppState::new`; the run path reads it under the
    /// credentials lock to resolve a `user_credential_id`.
    pub fn with_credentials(
        mut self,
        credentials: Arc<RwLock<Option<crate::credentials::CredentialsFile>>>,
    ) -> Self {
        self.credentials = credentials;
        self
    }

    /// Subscribe to status/log events from **every** action run managed by this
    /// `ActionRunManager`. The first call to `subscribe_all` after a fresh
    /// `broadcast::channel` always yields lag-free events from the moment the
    /// receiver exists; the realtime handler is expected to grab the receiver
    /// *before* pushing its `snapshot` frame.
    #[allow(dead_code)] // Wired into the global realtime handler (`/api/realtime` topic action_runs).
    pub fn subscribe_all(&self) -> broadcast::Receiver<ActionRunEvent> {
        self.all_sender.subscribe()
    }

    /// Atomically swap all log retention knobs and re-evict existing buffers
    /// that exceed the new caps. Old single-knob setter kept for back-compat
    /// with code paths that only update the line count.
    pub async fn update_log_settings(&self, retention: LogRetention) {
        self.terminal_log_lines
            .store(retention.lines, Ordering::Relaxed);
        self.terminal_log_bytes_per_line
            .store(retention.bytes_per_line, Ordering::Relaxed);
        self.terminal_log_bytes_per_run
            .store(retention.bytes_per_run, Ordering::Relaxed);
        self.terminal_log_list_lines
            .store(retention.list_lines, Ordering::Relaxed);
        let runs = self.runs.read().await.values().cloned().collect::<Vec<_>>();
        for run in runs {
            run.logs.lock().await.truncate(retention.lines);
        }
    }

    /// Legacy single-knob setter retained for back-compat with code paths
    /// that don't yet construct a full `LogRetention`. Prefer
    /// `update_log_settings` for new callers.
    #[allow(dead_code)]
    pub async fn set_terminal_log_lines(&self, terminal_log_lines: usize) {
        self.terminal_log_lines
            .store(terminal_log_lines, Ordering::Relaxed);
        let runs = self.runs.read().await.values().cloned().collect::<Vec<_>>();
        for run in runs {
            run.logs.lock().await.truncate(terminal_log_lines);
        }
    }

    pub async fn run(
        &self,
        action: CommandDefinition,
        request: ActionRunRequest,
    ) -> anyhow::Result<ActionRunSnapshot> {
        if let Some(run_id) = self.active_by_action.read().await.get(&action.id).cloned() {
            if let Some(existing) = self.runs.read().await.get(&run_id).cloned() {
                if existing.meta.read().await.status == ActionRunStatus::Running {
                    return Ok(snapshot(&existing, LogInclusion::Full).await);
                }
            }
        }

        let rendered_command = render_command(&action, &request.params)?;
        let cwd = request.cwd.or_else(|| action.cwd.clone());
        let mut env = env_file::load_env_files(&action.env_files, cwd.as_deref())?;
        env.extend(env_file::load_env_file(
            action.env_file.as_deref(),
            cwd.as_deref(),
        )?);
        env.extend(action.env.clone());
        env.extend(request.env);

        let mut cmd = shell::command(&shell::supervised_script(&rendered_command));

        let run_id = Uuid::new_v4().to_string();
        // 跨重启存活：每个 run 一个独立日志文件 base path；stdout/stderr
        // 分别重定向到从它派生出的两个磁盘文件（不再是 Stdio::piped()）。
        // 子进程的输出 fd 完全不依赖 aione-cli 进程持有的任何句柄——
        // aione-cli 崩溃或重启都不会让子进程在写输出时收到
        // SIGPIPE/EPIPE。之后 aione-cli 只靠 tail 这两个文件 + 按 PID
        // 探活/发信号来管理这个 run，不再把它的 stdio 或 wait() 结果当
        // 作唯一真相来源。
        let log_file = self.log_dir.join(format!("{run_id}.log"));
        // 提前把字符串保存一份；后续 update_run_pid 等都需要这个 base
        // 路径，但 `log_file` 自己会被 move 进 ManagedActionRun。
        let log_file_path = log_file.clone();
        let stdout_log = stdout_log_path(&log_file);
        let stderr_log = stderr_log_path(&log_file);
        if let Err(err) = crate::process::ensure_parent_dir(&log_file).await {
            tracing::warn!(run_id = %run_id, error = %err, "failed to prepare log dir");
        }
        let (stdout_file, stderr_file) = {
            let stdout_log = stdout_log.clone();
            let stderr_log = stderr_log.clone();
            tokio::task::spawn_blocking(
                move || -> std::io::Result<(std::fs::File, std::fs::File)> {
                    let stdout_file = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&stdout_log)?;
                    let stderr_file = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&stderr_log)?;
                    Ok((stdout_file, stderr_file))
                },
            )
            .await
            .context("opening action log files task panicked")?
            .context("opening action log files")?
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));
        // 跨重启存活：把子进程从 aione-cli 的进程组剥离，并取消
        // `PR_SET_PDEATHSIG`（`process::make_detached` 内部不再注册它），
        // 这样 aione 重启不会带走子进程。
        crate::process::make_detached(&mut cmd);
        if let Some(cwd) = &cwd {
            cmd.current_dir(cwd);
        }
        cmd.envs(&env);
        // Resolve the user_credential_id (if any) BEFORE we start
        // building the Command so a missing credential surfaces as a
        // clean run failure rather than a half-spawned child.
        let resolved_user = self.resolve_user_for_action(&action)?;
        if let Some(user) = &resolved_user {
            tracing::info!(
                action_id = %action.id,
                username = %user.username,
                uid = user.uid,
                "action will run as OS user from credentials"
            );
        }

        let mut child = cmd.spawn().context("starting action")?;

        let (sender, _) = broadcast::channel(1024);
        let (stop_tx, stop_rx) = oneshot::channel();
        let run = Arc::new(ManagedActionRun {
            meta: RwLock::new(ActionRunMeta {
                id: run_id.clone(),
                action_id: action.id.clone(),
                action_name: action.name.clone(),
                group: action.group.clone(),
                rendered_command,
                cwd,
                status: ActionRunStatus::Running,
                exit_code: None,
                started_at: Utc::now(),
                finished_at: None,
                uptime_secs: None,
                user_username: resolved_user.as_ref().map(|u| u.username.clone()),
                pid: None,
                log_file: None,
            }),
            logs: Mutex::new(VecDeque::new()),
            terminal_log_lines: Arc::clone(&self.terminal_log_lines),
            terminal_log_bytes_per_line: Arc::clone(&self.terminal_log_bytes_per_line),
            terminal_log_bytes_per_run: Arc::clone(&self.terminal_log_bytes_per_run),
            stdout: Mutex::new(String::new()),
            stderr: Mutex::new(String::new()),
            pid: Mutex::new(None),
            log_file: Mutex::new(Some(log_file)),
            stop_tx: Mutex::new(Some(stop_tx)),
            stop_requested: AtomicBool::new(false),
            flush_cancel: tokio::sync::Notify::new(),
            sender,
            all_sender: self.all_sender.clone(),
            runs_sender: self.runs_sender.clone(),
            dirty: AtomicBool::new(false),
            flush_started: AtomicBool::new(false),
            seq_stdout: AtomicI64::new(0),
            seq_stderr: AtomicI64::new(0),
        });

        let started_response = {
            let meta = run.meta.read().await;
            RunResponse {
                id: meta.id.clone(),
                command_id: meta.action_id.clone(),
                rendered_command: meta.rendered_command.clone(),
                cwd: meta.cwd.clone(),
                stdout: String::new(),
                stderr: String::new(),
                status: -1,
            }
        };
        let started_at = run.meta.read().await.started_at;
        // `Database::insert_started_run_for_user` runs synchronous SQL
        // against the r2d2 pool. Without `spawn_blocking` it would stall
        // the tokio worker for the duration of the INSERT — under load
        // (e.g. several concurrent action starts + the dev tooling that
        // hits `/api/auto-start`) those stalls queue and the global db
        // mutex surfaces as the 21s tail latency we saw on the original
        // symptom. Moving the call onto tokio's blocking pool lets the
        // worker keep servicing other handlers while SQLite is busy.
        // `started_response` is moved into the closure because nothing
        // else in this scope needs it after the INSERT succeeds.
        let db = self.db.clone();
        let user_username = resolved_user.as_ref().map(|u| u.username.clone());
        let insert_result = tokio::task::spawn_blocking(move || {
            db.insert_started_run_for_user(
                &started_response,
                &action.name,
                &action.group,
                started_at,
                user_username.as_deref(),
            )
        })
        .await?;
        if let Err(err) = insert_result {
            let _ = child.kill().await;
            return Err(err).context("persisting started action run");
        }

        // 跨重启存活：把 detached 子进程的 PID 与日志文件路径持久化。
        // 这里失败不能影响 run 本身的成功，所以 best-effort：失败仅记录
        // warning，重启后这条记录会回到"无 PID"路径走 grace 回收。
        let pid = child.id();
        if let Some(pid) = pid {
            *run.pid.lock().await = Some(pid as i32);
        }
        if let Some(pid) = pid {
            let db = self.db.clone();
            let run_id_for_pid = run_id.clone();
            let log_file_str = log_file_path.display().to_string();
            let pid_result = tokio::task::spawn_blocking(move || {
                db.update_run_pid(&run_id_for_pid, pid as i32, &log_file_str)
            })
            .await;
            match pid_result {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    tracing::warn!(run_id = %run_id, error = %err, "failed to persist run pid");
                }
                Err(err) => {
                    tracing::warn!(run_id = %run_id, error = %err, "update_run_pid task panicked");
                }
            }
        }

        self.runs
            .write()
            .await
            .insert(run_id.clone(), Arc::clone(&run));
        let action_id_for_active = action.id.clone();
        self.active_by_action
            .write()
            .await
            .insert(action_id_for_active, run_id.clone());

        // Let every open `/api/realtime` subscriber (topic: action_runs)
        // see the new run immediately instead of waiting up to 5s for the
        // next heartbeat.
        push_created_event(&run).await;

        let manager = self.clone();
        manager.ensure_flush_loop(&run);
        let (stdout_task, stdout_stop_tx) =
            spawn_tail_reader(Arc::clone(&run), manager.clone(), "stdout", stdout_log);
        let (stderr_task, stderr_stop_tx) =
            spawn_tail_reader(Arc::clone(&run), manager.clone(), "stderr", stderr_log);
        spawn_waiter(
            Arc::clone(&run),
            child,
            stop_rx,
            stdout_task,
            stdout_stop_tx,
            stderr_task,
            stderr_stop_tx,
            self.db.clone(),
            Arc::clone(&self.active_by_action),
            Arc::clone(&self.runs),
        );

        // run 操作已落库 + 子进程已 spawn，立刻推一个带 status=running 的
        // run_started 回执，确保前端点击后 ms 级拿到权威 run_id/snapshot，
        // 不必等下一次 status / heartbeat 帧。
        push_op_event(&run, "run_started", ActionRunStatus::Running, "").await;

        Ok(snapshot(&run, LogInclusion::Full).await)
    }

    /// 返回该 action_id 当前在 `active_by_action` 里持有的 run_id；
    /// 仅读取，不修改任何状态。给 MCP/LLM 工具在"运行/重启"前判定是否在跑。
    /// Resolve the OS user described by `action.user_credential_id`.
    ///
    /// Returns:
    /// * `Ok(None)` when the action does not request a credential switch.
    /// * `Ok(Some(user))` when a credential was found AND it resolved on
    ///   the local system.
    /// * `Err(...)` when the credential id is missing, the OS user is
    ///   unknown, or the switch-to-root rule fires. The error message is
    ///   suitable for surfacing directly to the operator.
    fn resolve_user_for_action(
        &self,
        action: &CommandDefinition,
    ) -> anyhow::Result<Option<crate::switch_user::ResolvedUser>> {
        let Some(cred_id) = action.user_credential_id.as_deref() else {
            return Ok(None);
        };
        // On non-unix platforms resolve_user is a stub that returns an
        // error. We translate that into a clear warning + Ok(None) so
        // Windows deployments don't break — the warning surfaces in the
        // log; the run proceeds as the service user.
        if !cfg!(unix) {
            tracing::warn!(
                action_id = %action.id,
                credential_id = %cred_id,
                "user switching is not supported on Windows; running as service user"
            );
            return Ok(None);
        }
        let cred = {
            let guard = self.credentials.blocking_read();
            guard.as_ref().and_then(|file| file.find(cred_id).cloned())
        };
        let Some(cred) = cred else {
            return Err(anyhow!("user credential not found: {cred_id}"));
        };
        crate::switch_user::resolve_user(&cred.username).map(Some)
    }

    pub async fn active_run_id(&self, action_id: &str) -> Option<String> {
        self.active_by_action.read().await.get(action_id).cloned()
    }

    /// 判定某 action_id 当前是否正在运行（含 term_grid cell，因为它们也走同一份
    /// `active_by_action` 表）。给自启动钩子和 MCP 工具做幂等保护。
    pub async fn is_action_running(&self, action_id: &str) -> bool {
        if let Some(run_id) = self.active_run_id(action_id).await {
            let runs = self.runs.read().await;
            if let Some(run) = runs.get(&run_id) {
                return run.meta.read().await.status == ActionRunStatus::Running;
            }
        }
        false
    }

    /// Snapshot every known run. `inclusion` controls how many log events are
    /// embedded in each snapshot; the default for the list HTTP endpoint is
    /// `LogInclusion::Tail(list_lines)` to keep payloads bounded.
    ///
    /// The in-memory `self.runs` HashMap only holds *running* runs — once a
    /// run reaches a terminal state we persist it via `finish_persist_run`,
    /// release the buffered stdout/stderr/logs, and remove the entry. To
    /// keep `/api/action-runs` showing recent history, this method merges
    /// the live in-memory runs with the most recent
    /// `COMPLETED_HISTORY_LIMIT` rows from the `runs` table.
    /// Snapshot runs, optionally filtered by `action_ids`. When
    /// `action_ids` is `None` or empty, every known run is returned (the
    /// legacy behaviour). When `Some` with at least one id, only runs whose
    /// `action_id` matches one of the supplied ids are returned. Used by the
    /// HTTP list endpoint to scope payloads to the currently active panel
    /// (e.g. only the actions whose `group` checkbox is selected).
    pub async fn list(
        &self,
        inclusion: LogInclusion,
        action_ids: Option<&[String]>,
    ) -> Vec<ActionRunSnapshot> {
        let mut snapshots: Vec<ActionRunSnapshot> = Vec::new();
        let mut live_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let id_filter: Option<std::collections::HashSet<&str>> = action_ids
            .filter(|ids| !ids.is_empty())
            .map(|ids| ids.iter().map(|s| s.as_str()).collect());
        {
            let runs = self.runs.read().await;
            for run in runs.values() {
                let meta = run.meta.read().await;
                if let Some(ref allowed) = id_filter {
                    if !allowed.contains(meta.action_id.as_str()) {
                        continue;
                    }
                }
                live_ids.insert(meta.id.clone());
                let snap = snapshot(run, inclusion).await;
                snapshots.push(snap);
            }
        }

        // Pull recent history from SQLite. When `action_ids` is provided we
        // pass them through to `list_runs_filtered` so the `WHERE command_id IN (...)`
        // clause runs server-side instead of fetching every row and trimming
        // in Rust — keeps the JSON payload bounded when many groups of
        // actions exist. Every production caller passes `Tail(n)` (n derived
        // from the configured terminal display line count); ask the DB layer
        // to trim to that cap up front instead of always pulling the full
        // stdout/stderr text — those columns are unbounded on write and a
        // long-lived action can accumulate tens of MB. The query itself is
        // handed to `spawn_blocking` because it's synchronous SQLite I/O plus
        // per-row string trimming; running it inline would stall the tokio
        // worker for however long that takes.
        let log_lines_cap = match inclusion {
            LogInclusion::None => 0,
            LogInclusion::Tail(n) => n,
            LogInclusion::Full => usize::MAX,
        };
        let db = self.db.clone();
        let owned_ids: Option<Vec<String>> = action_ids
            .filter(|ids| !ids.is_empty())
            .map(|ids| ids.to_vec());
        let records = tokio::task::spawn_blocking(move || {
            db.list_runs_filtered(
                None,
                owned_ids.as_deref(),
                COMPLETED_HISTORY_LIMIT,
                log_lines_cap,
            )
        })
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();

        // 方案 B (PR 4): RunRecord 不再带 stdout/stderr. list 路径为避免
        // 对每条 record 都触发 load_run_logs (N 次 SQL), 这里统一传空
        // RunLogSlice — 仅返回 meta. 若 inclusion != None, 调用方按需
        // 走 `/api/action-runs/:id/logs` 单独拉取 (走 run_log_chunks 分页).
        let empty_slice = crate::db::RunLogSlice {
            run_id: String::new(),
            total_lines: 0,
            has_more: false,
            stdout_lines: Vec::new(),
            stderr_lines: Vec::new(),
        };
        for record in records {
            // Drop records that are still live in memory — the in-memory
            // copy is authoritative and has the most up-to-date logs.
            if live_ids.contains(&record.id) {
                continue;
            }
            snapshots.push(snapshot_from_record(&record, inclusion, &empty_slice));
        }

        snapshots.sort_by(|a, b| b.meta.started_at.cmp(&a.meta.started_at));
        snapshots
    }

    /// Collect a lightweight heartbeat frame for every currently running run.
    /// Used by `/api/realtime` to optionally push a `running_tick` delta
    /// event on a fixed cadence, so the frontend's "已运行 X" label can
    /// refresh without spinning a client-side interval. `None` returned
    /// when there are no running runs so callers can skip
    /// serializing/paying for an empty payload.
    #[allow(dead_code)]
    pub async fn running_heartbeat(&self) -> Vec<ActionRunHeartbeat> {
        let runs = self.runs.read().await;
        let mut out = Vec::new();
        for run in runs.values() {
            let meta = run.meta.read().await;
            // 复用 push_event 系列的 compute_uptime_secs 以保持单一真相源；
            // 该 helper 在 status==Running 时返回 Some(elapsed),其它状态返回 None,
            // 这里用 match 把 None 直接 continue 跳过非 Running 记录,与原 if continue 行为一致。
            let uptime_secs = match compute_uptime_secs(&meta) {
                Some(v) => v,
                None => continue,
            };
            out.push(ActionRunHeartbeat {
                run_id: meta.id.clone(),
                action_id: meta.action_id.clone(),
                status: meta.status.clone(),
                started_at: meta.started_at,
                finished_at: meta.finished_at,
                uptime_secs,
            });
        }
        out
    }

    /// 跨重启存活：在服务启动时由 `main::serve` 调用，遍历所有 `running`
    /// 记录并按子进程是否仍存活决定 `attach` 或 `abandoned`。
    ///
    /// - 活的 PID → 在 `runs` map 与 `active_by_action` 里重新挂载，
    ///   启动 `spawn_reattach_watcher` 任务负责 tail 日志文件与
    ///   周期性 `is_alive` 探活；
    /// - 死的 PID → 走 `db.mark_run_abandoned`，不动内存；
    /// - 没有 PID 的旧记录 → 交给 `db.reconcile_running_runs_by_pid` 用
    ///   grace 窗口判定（与旧 `reconcile_running_runs` 行为一致）。
    ///
    /// 返回 `(reattached, abandoned)` 计数，仅用于启动日志。
    pub async fn rehydrate(&self) -> anyhow::Result<(usize, usize)> {
        // 第一步：让 db 层用 PID 探活 + grace 兜底，把所有应 abandon 的
        // run 一并 mark_run_abandoned（覆盖无 PID 旧记录与已死 PID 两种
        // 情况）。这一步同时让 `db.reconcile_running_runs_by_pid` 在
        // 生产路径里有调用方，消掉"未使用"警告。
        let grace_secs = 0u64;
        let abandoned_ids = self
            .db
            .reconcile_running_runs_by_pid(grace_secs, crate::process::is_alive)?;
        let mut reattached = 0usize;
        let abandoned = abandoned_ids.len();
        let handles = self.db.get_running_runs_with_pid()?;
        for handle in handles {
            // 走到这里的 handle 都是 is_alive(pid) == true 的 live run。
            // 重新构造 ManagedActionRun；stdout/stderr 先空，等
            // reattach_watcher 从 log_file tail 回来。
            let log_file = handle.log_file.as_deref().map(std::path::PathBuf::from);
            let pid_value = handle.pid.unwrap_or(0);
            let (sender, _) = broadcast::channel(1024);
            let run = Arc::new(ManagedActionRun {
                meta: RwLock::new(ActionRunMeta {
                    id: handle.id.clone(),
                    action_id: handle.command_id.clone(),
                    action_name: handle.action_name.clone().unwrap_or_default(),
                    group: handle.group.clone().unwrap_or_default(),
                    rendered_command: handle.rendered_command.clone(),
                    cwd: handle.cwd.as_ref().map(std::path::PathBuf::from),
                    status: ActionRunStatus::Running,
                    exit_code: None,
                    started_at: handle.started_at,
                    finished_at: None,
                    uptime_secs: None,
                    user_username: None,
                    pid: handle.pid,
                    log_file: handle.log_file.clone(),
                }),
                logs: Mutex::new(VecDeque::new()),
                terminal_log_lines: Arc::clone(&self.terminal_log_lines),
                terminal_log_bytes_per_line: Arc::clone(&self.terminal_log_bytes_per_line),
                terminal_log_bytes_per_run: Arc::clone(&self.terminal_log_bytes_per_run),
                stdout: Mutex::new(String::new()),
                stderr: Mutex::new(String::new()),
                pid: Mutex::new(Some(pid_value)),
                log_file: Mutex::new(log_file.clone()),
                stop_tx: Mutex::new(None),
                stop_requested: AtomicBool::new(false),
                flush_cancel: tokio::sync::Notify::new(),
                sender: sender.clone(),
                all_sender: self.all_sender.clone(),
                runs_sender: self.runs_sender.clone(),
                dirty: std::sync::atomic::AtomicBool::new(false),
                flush_started: std::sync::atomic::AtomicBool::new(false),
                seq_stdout: AtomicI64::new(0),
                seq_stderr: AtomicI64::new(0),
            });
            self.runs
                .write()
                .await
                .insert(handle.id.clone(), Arc::clone(&run));
            self.active_by_action
                .write()
                .await
                .insert(handle.command_id.clone(), handle.id.clone());

            if let (Some(pid), Some(path)) = (handle.pid, log_file.as_ref()) {
                spawn_reattach_watcher(
                    Arc::clone(&run),
                    self.clone(),
                    pid,
                    path.clone(),
                    self.db.clone(),
                );
            }
            reattached += 1;
        }
        tracing::info!(reattached, abandoned, "action runs rehydrated");
        Ok((reattached, abandoned))
    }

    pub async fn get(
        &self,
        run_id: &str,
        inclusion: LogInclusion,
    ) -> anyhow::Result<ActionRunSnapshot> {
        self.get_with_cursor(run_id, inclusion, None, 0).await
    }

    /// Variant of `get` that supports pagination cursors for "load older
    /// history" requests from the frontend. See
    /// `snapshot_with_cursor` / `snapshot_from_record_with_cursor` for the
    /// cursor semantics; both `before_created_at` and `before_lines` are
    /// only meaningful when `inclusion` is `Tail(_)`.
    pub async fn get_with_cursor(
        &self,
        run_id: &str,
        inclusion: LogInclusion,
        before_created_at: Option<chrono::DateTime<chrono::Utc>>,
        before_lines: usize,
    ) -> anyhow::Result<ActionRunSnapshot> {
        if let Some(run) = self.runs.read().await.get(run_id).cloned() {
            return Ok(
                snapshot_with_cursor(&run, inclusion, before_created_at, before_lines).await,
            );
        }
        // Completed runs only live on disk; fall back to the SQLite record.
        // 方案 B (PR 4): 通过 `Database::load_run_logs` 从 `run_log_chunks`
        // 拉取该 run 的日志分片, 不再依赖 record.stdout/stderr.
        let record = self
            .db
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("unknown action run `{run_id}`"))?;
        let limit = match inclusion {
            LogInclusion::None => 0,
            LogInclusion::Full => usize::MAX,
            LogInclusion::Tail(n) => n.max(1) + before_lines,
        };
        let log_slice = self.db.load_run_logs(run_id, None, limit.max(1))?;
        Ok(snapshot_from_record_with_cursor(
            &record,
            inclusion,
            before_lines,
            &log_slice,
        ))
    }

    pub async fn stop(&self, run_id: &str) -> anyhow::Result<ActionRunSnapshot> {
        let run = self
            .runs
            .read()
            .await
            .get(run_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown action run `{run_id}`"))?;
        if run.meta.read().await.status == ActionRunStatus::Running {
            // 标记这是一次主动 stop：`spawn_reattach_watcher`（rehydrate
            // 后没有 `spawn_waiter`/`stop_rx` 可用）靠这个标志区分"进程
            // 是被 stop 杀掉的"还是"自己退出/崩溃的"，从而把最终状态落到
            // `Stopped` 而不是 `Failed`。
            run.stop_requested.store(true, Ordering::Relaxed);
            // 跨重启存活：先按 PID 直接发信号。rehydrate 之后内存里的
            // `stop_tx` 为 None（旧 `spawn_waiter` 没被重建），这条
            // 路径就是唯一通路。正常启动路径下这条只是双保险，
            // `spawn_waiter` 同时也会被 `stop_tx` 唤醒。
            if let Some(pid) = *run.pid.lock().await {
                let pid_for_signal = pid;
                tokio::spawn(async move {
                    if let Err(err) = crate::process::stop_process_group(
                        pid_for_signal,
                        crate::process::DEFAULT_STOP_GRACE,
                    )
                    .await
                    {
                        tracing::warn!(pid = pid_for_signal, error = %err, "stop_process_group failed");
                    }
                });
            }
            if let Some(tx) = run.stop_tx.lock().await.take() {
                let _ = tx.send(());
            }
        }
        // stop 请求已受理，立刻推 op_stop_requested：前端点击后 ms 级得到
        // 反馈，子进程真正终结的 status 帧稍后由 spawn_waiter 落地。
        let current = run.meta.read().await.status.clone();
        push_op_event(&run, "op_stop_requested", current, "").await;
        Ok(snapshot(&run, LogInclusion::Full).await)
    }

    pub async fn clear_logs(&self, run_id: &str) -> anyhow::Result<ActionRunSnapshot> {
        // 清空动作既覆盖内存中的实时缓冲区，也覆盖 SQLite 持久化记录，
        // 这样运行中的 run 与已停止但只在磁盘上留有日志的 run 都能被
        // 清理。运行中分支下次 `update_run_output` / `finish_run` 落库时
        // 会用内存里（已清空）的字符串覆盖此处写入的空值，不会破坏语义。
        let in_memory = {
            let runs = self.runs.read().await;
            runs.get(run_id).cloned()
        };
        // `get_run` is a synchronous SELECT; run it on the blocking pool
        // so it doesn't pin the worker while SQLite walks the runs table.
        // `run_id` is `&str`, so clone for the 'static closure.
        let run_id_owned = run_id.to_string();
        let on_disk = {
            let db = self.db.clone();
            let run_id_for_get = run_id_owned.clone();
            tokio::task::spawn_blocking(move || db.get_run(&run_id_for_get)).await??
        };
        if in_memory.is_none() && on_disk.is_none() {
            return Err(anyhow!("unknown action run `{run_id}`"));
        }
        if let Some(run) = in_memory.as_ref() {
            run.logs.lock().await.clear();
            run.stdout.lock().await.clear();
            run.stderr.lock().await.clear();
        }
        if on_disk.is_some() {
            let db = self.db.clone();
            let run_id_for_clear = run_id_owned.clone();
            tokio::task::spawn_blocking(move || db.clear_run_logs_v2(&run_id_for_clear)).await??;
        }
        if let Some(run) = in_memory.as_ref() {
            // clear_logs 成功，立刻推 op_logs_cleared；前端点击后 ms 级
            // 清空日志面板，不需要等下一次 status / log 帧或 5s heartbeat。
            let current = run.meta.read().await.status.clone();
            push_op_event(run, "op_logs_cleared", current, "").await;
            Ok(snapshot(run, LogInclusion::Full).await)
        } else {
            // 仅磁盘分支: clear_run_logs_v2 已经清空了 `run_log_chunks`,
            // 这里读到的 log_slice 必为空, snapshot 的 logs 自然为空.
            // 该 run 已不在内存，没有 ManagedActionRun sender 可用 broadcast；
            // 但前端依赖 WS 的 op_logs_cleared 事件来清空日志 UI，
            // 所以这里用 ActionRunManager 的 all_sender 广播事件。
            let record = on_disk.expect("checked above");
            let log_slice = self.db.load_run_logs(&record.id, None, 1)?;
            let snapshot = snapshot_from_record(&record, LogInclusion::Full, &log_slice);
            // 为已停止的 run 也广播 op_logs_cleared 事件，确保前端 UI 同步。
            let event = ActionRunEvent {
                run_id: record.id.clone(),
                action_id: record.command_id.clone(),
                kind: "op_logs_cleared".to_string(),
                stream: String::new(),
                data: String::new(),
                status: Some(parse_status(&record.state)),
                created_at: Utc::now(),
                uptime_secs: None,
            };
            let _ = self.all_sender.send(event);
            Ok(snapshot)
        }
    }

    pub async fn stop_action(&self, action_id: &str) -> anyhow::Result<()> {
        if let Some(run_id) = self.active_by_action.read().await.get(action_id).cloned() {
            let _ = self.stop(&run_id).await?;
        }
        Ok(())
    }

    pub async fn stop_actions_and_wait(&self, action_ids: &[String]) -> anyhow::Result<()> {
        let active = self.active_by_action.read().await;
        let run_ids = action_ids
            .iter()
            .filter_map(|action_id| active.get(action_id).cloned())
            .collect::<Vec<_>>();
        drop(active);
        self.stop_run_ids_and_wait(&run_ids).await
    }

    /// 批量停掉所有 action run。仅供测试代码清理自身启动的子进程使用；
    /// 生产代码路径不再调用此方法，以避免在服务关闭时误杀用户已启动的
    /// 其他服务进程。
    #[cfg(test)]
    pub async fn stop_all(&self) {
        let run_ids = self
            .active_by_action
            .read()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let _ = self.stop_run_ids_and_wait(&run_ids).await;
    }

    async fn stop_run_ids_and_wait(&self, run_ids: &[String]) -> anyhow::Result<()> {
        for run_id in run_ids {
            let _ = self.stop(run_id).await;
        }
        for _ in 0..100 {
            let mut all_terminal = true;
            for run_id in run_ids {
                if let Some(run) = self.runs.read().await.get(run_id).cloned() {
                    if !run.meta.read().await.status.is_terminal() {
                        all_terminal = false;
                        break;
                    }
                }
            }
            if all_terminal {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::bail!("timed out waiting for actions to stop");
    }

    /// Spawn (idempotently) the per-run flush loop for `run`. Readers set
    /// `run.dirty` whenever stdout/stderr grows; this loop wakes every
    /// `flush_interval` (≤1s, configurable via `AIONE_FLUSH_INTERVAL_MS`)
    /// and only touches SQLite when `dirty` is set. The loop exits when
    /// `finish_persist_run` calls `flush_cancel.notify_one()` after the
    /// terminal write has landed. Without this coalescing, every line of
    /// output was a `Database::conn.lock()` round-trip and any other DB
    /// reader (e.g. `/api/auto-start`) would queue behind them.
    fn ensure_flush_loop(&self, run: &Arc<ManagedActionRun>) {
        // Idempotent: only spawn once per run, even if stdout + stderr
        // readers race to call us on the very first line.
        if run.flush_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let manager = self.clone();
        let manager_for_task = manager.clone();
        let run = Arc::clone(run);
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(manager_for_task.flush_interval);
            // The first tick fires immediately; skip it so we never do a
            // pointless empty write right after spawn.
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        if flush_run(&run, &manager_for_task.db).await {
                            // `flush_run` returned true ⇒ the run has
                            // already terminated AND its buffers are
                            // empty, so there is nothing more to do.
                            // Break to drop our Arc and free the task.
                            break;
                        }
                    }
                    _ = run.flush_cancel.notified() => {
                        // Drain one last time so anything that arrived
                        // between the last tick and the cancel signal is
                        // persisted before we exit.
                        let _ = flush_run(&run, &manager_for_task.db).await;
                        break;
                    }
                }
            }
        });
        manager
            .flush_handles
            .lock()
            .expect("flush_handles mutex poisoned")
            .push(handle);
    }
}

/// Process one already-read line of action output: append to the in-memory
/// stdout/stderr buffer, mark the run dirty (for the flush loop), enqueue it
/// for async SQLite persistence via `chunk_sender`, and broadcast a realtime
/// event. Shared by `spawn_tail_reader`'s freshly-started-run and
/// rehydrate-after-restart tails, so both behave identically.
async fn handle_log_line(
    run: &Arc<ManagedActionRun>,
    manager: &ActionRunManager,
    stream: &'static str,
    line: String,
) {
    if line.is_empty() {
        // 裸 `\n`/`\r`/`\r\n` 边界会产出空行；转发到实时总线会在前端渲染
        // 出一条无内容的 `[stdout]` 幽灵行，内存/SQLite 缓冲也不需要这种
        // 空行，直接丢弃。
        return;
    }
    if stream == "stdout" {
        let mut stdout = run.stdout.lock().await;
        stdout.push_str(&line);
        stdout.push('\n');
    } else {
        let mut stderr = run.stderr.lock().await;
        stderr.push_str(&line);
        stderr.push('\n');
    }
    run.dirty.store(true, Ordering::Relaxed);
    // 异步入队 chunk: chunk_writer worker 拉批后调
    // Database::append_run_log_chunk (走 r2d2 阻塞池). reader 不在这里
    // await DB, 因此读者延迟与 SQLite 写入完全解耦. try_send 失败
    // (channel 满) 时降级直接 spawn_blocking 同步写, 不丢日志.
    let run_id_for_chunk = run.meta.read().await.id.clone();
    let seq_counter = if stream == "stdout" {
        &run.seq_stdout
    } else {
        &run.seq_stderr
    };
    let seq = seq_counter.fetch_add(1, Ordering::Relaxed);
    // created_at 在一处计算后同时塞给 ChunkItem 与 push_event, 保证落库
    // 字符串与 WS 帧 created_at 完全一致 —— 前端拿 liveLogs 里的最小
    // created_at 当 before_created_at 时, SQL 严格小于比较不会把这一行
    // 又返回一次 (避免 WS 推送与 SQLite 落库之间几微秒的时钟偏差造成重复
    // 拉取; 也避免靠 stream+data 内容去重失效时把重复行渲染出来).
    let created_at_string = Utc::now().to_rfc3339();
    let item = ChunkItem {
        run_id: run_id_for_chunk.clone(),
        stream,
        seq,
        content: line.clone(),
        created_at: created_at_string.clone(),
    };
    if manager.chunk_sender.try_send(item).is_err() {
        // 通道满: 退化为同步 spawn_blocking 写, 仍走 r2d2 阻塞池,
        // 决不在 reader 内同步 DB 调用. 这里 line 是 String,
        // 取 owned 副本进闭包, 后续 push_event 仍能继续使用 line.
        let db = manager.db.clone();
        let run_id = run_id_for_chunk.clone();
        let fallback_line = line.clone();
        let fallback_stream = stream;
        let fallback_created_at = created_at_string.clone();
        tokio::task::spawn_blocking(move || {
            let line_count = fallback_line.bytes().filter(|b| *b == b'\n').count() as i64;
            let byte_size = fallback_line.len();
            if let Err(err) = db.append_run_log_chunk(
                &run_id,
                fallback_stream,
                seq,
                &fallback_line,
                line_count,
                byte_size,
                &fallback_created_at,
            ) {
                tracing::warn!(run_id = %run_id, error = %err, "fallback append_run_log_chunk failed");
            }
        });
    }
    manager.ensure_flush_loop(run);
    let created_at_dt: DateTime<Utc> = DateTime::parse_from_rfc3339(&created_at_string)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());
    push_event_with_created_at(run, stream, line, None, created_at_dt).await;
}

/// Tail `path` (the action's stdout or stderr log file, produced by direct
/// `Stdio` redirection in `run()` — never a pipe aione-cli itself holds) and
/// route each complete line through `handle_log_line`, strictly in file
/// order. Used both when a run is freshly started (tail from byte 0 of a
/// brand new file) and when rehydrating after an aione-cli restart (tail
/// from byte 0 of a file that may already contain history —
/// `Database::append_run_log_chunk` upserts idempotently on
/// `(run_id, stream, seq)`, and recomputing `seq` by re-counting lines from
/// the top of the file on replay reproduces the same sequence, so
/// re-processing already-persisted lines is safe).
///
/// Returns the tail task's `JoinHandle` plus a `oneshot::Sender` the caller
/// signals once the producer has exited, so the task performs one final
/// drain — there is no "pipe EOF" anymore to mark completion — before it
/// actually stops.
fn spawn_tail_reader(
    run: Arc<ManagedActionRun>,
    manager: ActionRunManager,
    stream: &'static str,
    path: PathBuf,
) -> (tokio::task::JoinHandle<()>, oneshot::Sender<()>) {
    let (stop_tx, stop_rx) = oneshot::channel();
    let handle = crate::log_tail::spawn_tail(
        path,
        move |line: String| {
            let run = Arc::clone(&run);
            let manager = manager.clone();
            async move {
                handle_log_line(&run, &manager, stream, line).await;
            }
        },
        stop_rx,
    );
    (handle, stop_tx)
}

fn spawn_waiter(
    run: Arc<ManagedActionRun>,
    mut child: tokio::process::Child,
    stop_rx: oneshot::Receiver<()>,
    stdout_task: tokio::task::JoinHandle<()>,
    stdout_stop_tx: oneshot::Sender<()>,
    stderr_task: tokio::task::JoinHandle<()>,
    stderr_stop_tx: oneshot::Sender<()>,
    db: Database,
    active_by_action: Arc<RwLock<HashMap<String, String>>>,
    runs: Arc<RwLock<HashMap<String, Arc<ManagedActionRun>>>>,
) {
    tokio::spawn(async move {
        let (exit_code, stopped) = tokio::select! {
            status = child.wait() => {
                let code = status.ok().and_then(|status| status.code()).unwrap_or(-1);
                (code, false)
            }
            _ = stop_rx => {
                terminate_action_process(&mut child).await;
                let code = child.wait().await.ok().and_then(|status| status.code()).unwrap_or(-1);
                (code, true)
            }
        };

        // 子进程已退出，但 tail 任务的 notify 事件/兜底轮询可能还没来得及
        // 读到最后写入的字节——没有 pipe EOF 这个天然的"读完了"信号，改成
        // 显式通知两个 tail 任务再做最后一次 drain，join 完成后才判定 run
        // 结束，保证不丢子进程退出前写的最后几行。
        let _ = stdout_stop_tx.send(());
        let _ = stderr_stop_tx.send(());
        let _ = stdout_task.await;
        let _ = stderr_task.await;
        finish_run(&run, exit_code, stopped).await;
        finish_persist_run(&run, db).await;

        let meta = run.meta.read().await.clone();
        {
            let mut active = active_by_action.write().await;
            if active.get(&meta.action_id) == Some(&meta.id) {
                active.remove(&meta.action_id);
            }
        }

        if stopped {
            push_event(
                &run,
                "status",
                "stopped".to_string(),
                Some(ActionRunStatus::Stopped),
            )
            .await;
        }

        // 释放大字段并从 in-memory map 移除。后续读请求通过 `list` / `get`
        // 会 fallback 到 `runs` SQLite 表读取完整 stdout/stderr/logs。
        // 这是方案 C 的核心修复点：之前这两个 String 缓冲区会在每次 run 完
        // 成后永久驻留内存，长时间运行后导致 OOM。
        //
        // Note: the `removed` lifecycle event is fired BEFORE we drop the
        // in-memory entry so subscribers that receive it can immediately
        // fall back to SQLite for full stdout/stderr without racing with
        // map cleanup. The `Arc` keeps the run alive for any in-flight
        // broadcast send regardless.
        //
        // 顺序很关键：先从 `runs` map 移除，再清空 buffers。反过来会有一个
        // 可被观察到的中间态——`run` 仍在 map 里（`get()` 因此走内存分支）
        // 但 `logs`/`stdout`/`stderr` 已经被清空，任何在这个窗口内调用
        // `get()` 的调用方会看到"日志丢失"的假象。先移除再清空后，
        // `get()` 要么在移除前读到完整的内存态，要么在移除后 fallback
        // 到已经落库的 SQLite，不会再有这个中间态。
        push_removed_event(&run).await;
        runs.write().await.remove(&meta.id);
        release_run_buffers(&run).await;
    });
}

/// 跨重启存活：`rehydrate` 阶段挂在每条仍然活着的 run 上的 watcher。
///
/// 职责：
/// 1. 周期性 `is_alive(pid)`（默认 250ms）探测 detached 子进程；
/// 2. 进程退出时调用 `finish_run`（exit_code=-1, stopped=false），
///    写 SQLite 并从 `runs` map 移除，让前端收到 `failed` 终态；
/// 3. tail 日志文件、把新增行作为实时事件推给前端订阅者。
///
/// 第 3 条的精确实现（行级 cursor、stdout/stderr 前缀解析、实时
/// broadcast）将在任务 5.1 / 5.2 阶段补齐；本函数先把骨架立起来，
/// 保证 rehydrate 之后的 run 能被 stop、被观察为 `running`。
/// 跨重启存活：`rehydrate` 阶段挂在每条仍然活着的 run 上的 watcher。
///
/// 职责：
/// 1. 对 stdout/stderr 两个日志文件各起一个与「新启动 run」完全相同的
///    `spawn_tail_reader`（offset 从 0 开始）——一次性把文件里已有的内容
///    当增量处理一遍（回填内存 `run.logs` / SQLite），再继续 tail 后续
///    新写入的内容。新启动路径与重启后 reattach 路径至此统一成同一份
///    tail 代码，aione-cli 对一个运行中 action 的职责就只剩下「读它的
///    日志文件」和「按 PID 探活/发信号」。
/// 2. 周期性 `is_alive(pid)`（默认 250ms）探测 detached 子进程；
/// 3. 进程退出时先通知两个 tail 任务做最后一次 drain 并 join，再
///    `finish_run`/`finish_persist_run`，写 SQLite 并从 `runs` map
///    移除，让前端收到 `failed` 终态。
fn spawn_reattach_watcher(
    run: Arc<ManagedActionRun>,
    manager: ActionRunManager,
    pid: i32,
    log_file: std::path::PathBuf,
    db: crate::db::Database,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let stdout_log = stdout_log_path(&log_file);
        let stderr_log = stderr_log_path(&log_file);
        let has_new_format = tokio::fs::metadata(&stdout_log).await.is_ok()
            || tokio::fs::metadata(&stderr_log).await.is_ok();

        let mut tail_tasks: Vec<(tokio::task::JoinHandle<()>, oneshot::Sender<()>)> = Vec::new();
        if has_new_format {
            tail_tasks.push(spawn_tail_reader(
                Arc::clone(&run),
                manager.clone(),
                "stdout",
                stdout_log,
            ));
            tail_tasks.push(spawn_tail_reader(
                Arc::clone(&run),
                manager.clone(),
                "stderr",
                stderr_log,
            ));
        } else {
            // 兼容升级前遗留的旧版单文件格式（`stream\t<line>` 前缀混排
            // 在一个文件里）。这批 run 的子进程本就是用老版本
            // `Stdio::piped()` 启动的，不会再往新格式文件写任何内容——
            // 一次性只读回放历史即可，不需要也无法继续 tail。
            if let Err(err) = replay_log_file(&run, log_file.clone()).await {
                let run_id = run.meta.read().await.id.clone();
                tracing::warn!(
                    run_id = %run_id,
                    error = %err,
                    "legacy log_file replay failed; snapshot will be empty"
                );
            }
        }

        let poll_interval = std::time::Duration::from_millis(250);
        loop {
            tokio::time::sleep(poll_interval).await;
            if !crate::process::is_alive(pid) {
                for (task, stop_tx) in tail_tasks {
                    let _ = stop_tx.send(());
                    let _ = task.await;
                }
                // 区分"被 stop() 杀掉"与"自己退出/崩溃"，否则重启后的
                // stop 永远会把状态落成 Failed 而不是 Stopped。
                let stopped = run.stop_requested.load(Ordering::Relaxed);
                finish_run(&run, -1, stopped).await;
                finish_persist_run(&run, db.clone()).await;
                let meta = run.meta.read().await.clone();
                let _ = db.mark_run_abandoned(&meta.id);
                tracing::info!(run_id = %meta.id, pid, "reattached run exited");
                return;
            }
        }
    })
}

/// 把磁盘日志文件按 `stdout\t<line>` / `stderr\t<line>` 前缀解析，
/// 还原成 stdout/stderr 缓冲与 logs 事件队列。仅用于兼容升级前遗留的
/// 旧版单文件日志格式；新 run 的日志已拆成 `stdout_log_path` /
/// `stderr_log_path` 两个文件，走 `spawn_tail_reader` 持续 tail。
async fn replay_log_file(
    run: &Arc<ManagedActionRun>,
    log_file: std::path::PathBuf,
) -> std::io::Result<()> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let file = match tokio::fs::File::open(log_file).await {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let reader = BufReader::new(file);
    let mut lines = reader.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        // 行格式：`stdout\t<data>` 或 `stderr\t<data>`。
        // 解析失败（无前缀）按 stdout 兜底，避免历史文件 schema 不一致
        // 时整段回放失败。
        let (stream, data) = match line.find('\t') {
            Some(idx) => (&line[..idx], line[idx + 1..].to_string()),
            None => ("stdout", line.clone()),
        };
        if stream == "stdout" {
            run.stdout.lock().await.push_str(&data);
            run.stdout.lock().await.push('\n');
        } else if stream == "stderr" {
            run.stderr.lock().await.push_str(&data);
            run.stderr.lock().await.push('\n');
        }
        push_event(run, stream, data, None).await;
    }
    Ok(())
}

/// Drop the per-run stdout/stderr string buffers and the bounded log
/// `VecDeque`. Called from `spawn_waiter` after the run has been persisted
/// to SQLite and the terminal event has been broadcast. Keeping the
/// `meta` `RwLock` alive is fine — it's just a handful of small strings.
async fn release_run_buffers(run: &Arc<ManagedActionRun>) {
    run.stdout.lock().await.clear();
    run.stdout.lock().await.shrink_to_fit();
    run.stderr.lock().await.clear();
    run.stderr.lock().await.shrink_to_fit();
    let mut logs = run.logs.lock().await;
    logs.clear();
    logs.shrink_to_fit();
}

#[cfg(unix)]
async fn terminate_action_process(child: &mut tokio::process::Child) {
    let Some(pid) = child.id() else {
        let _ = child.kill().await;
        return;
    };

    let process_group = -(pid as libc::pid_t);
    signal_process_group(process_group, libc::SIGTERM);

    let deadline = tokio::time::Instant::now() + ACTION_STOP_GRACE_PERIOD;
    while tokio::time::Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    signal_process_group(process_group, libc::SIGKILL);
    let _ = child.kill().await;
}

#[cfg(unix)]
fn signal_process_group(process_group: libc::pid_t, signal: libc::c_int) {
    unsafe {
        libc::kill(process_group, signal);
    }
}

#[cfg(not(unix))]
async fn terminate_action_process(child: &mut tokio::process::Child) {
    let _ = child.kill().await;
}

async fn finish_run(run: &Arc<ManagedActionRun>, exit_code: i32, stopped: bool) {
    let status = if stopped {
        ActionRunStatus::Stopped
    } else if exit_code == 0 {
        ActionRunStatus::Exited
    } else {
        ActionRunStatus::Failed
    };

    {
        let mut meta = run.meta.write().await;
        meta.status = status.clone();
        meta.exit_code = Some(exit_code);
        meta.finished_at = Some(Utc::now());
    }
    push_event(run, "status", format!("{status:?}"), Some(status)).await;
}

async fn finish_persist_run(run: &Arc<ManagedActionRun>, db: Database) {
    let meta = run.meta.read().await.clone();
    // Drain anything the coalescing flush loop might still owe SQLite:
    // `finish_persist_run` is the only path that writes the terminal
    // record, so we want the final `stdout`/`stderr` snapshot we hand to
    // `finish_run` to include every byte the readers ever produced. This
    // is a no-op when the loop already flushed in the last ≤1s.
    let _ = flush_run(run, &db).await;
    // Take the in-memory buffers by value instead of cloning — `stdout` /
    // `stderr` can be tens of MB for verbose actions and cloning just to
    // hand them off to SQLite wastes both time and RSS. The caller is
    // responsible for not re-reading the buffers after this point.
    let stdout = std::mem::take(&mut *run.stdout.lock().await);
    let stderr = std::mem::take(&mut *run.stderr.lock().await);
    let status = meta.exit_code.unwrap_or(-1);
    let state = match meta.status {
        ActionRunStatus::Running => "running",
        // Stopping 仅用于实时推送的暂态，不写 SQLite；落库 fallback 到 running。
        ActionRunStatus::Stopping => "running",
        ActionRunStatus::Exited => "exited",
        ActionRunStatus::Failed => "failed",
        ActionRunStatus::Stopped => "stopped",
        // `Abandoned` is only ever written by the startup reconciler, not
        // from `finish_run`, so it's listed here defensively to keep the
        // match exhaustive.
        ActionRunStatus::Abandoned => "abandoned",
    };
    let response = RunResponse {
        id: meta.id.clone(),
        command_id: meta.action_id.clone(),
        rendered_command: meta.rendered_command.clone(),
        cwd: meta.cwd.clone(),
        stdout,
        stderr,
        status,
    };
    // `Database::finish_run` writes the terminal row (with possibly
    // large stdout/stderr blobs) on the blocking pool so the worker
    // keeps handling in-flight `/api/auto-start` polls while SQLite is
    // mid-transaction. The `state` slice is cloned once for the
    // 'static closure.
    let state_owned: String = state.to_string();
    let finished_at = meta.finished_at.unwrap_or_else(Utc::now);
    let _ = tokio::task::spawn_blocking(move || {
        let _ = db.finish_run(&response, &state_owned, finished_at);
    })
    .await;
    // Phase 4: emit a runs-history event so `/api/runs/stream` subscribers see
    // the new row. Lagged/NoReceivers is intentionally swallowed per the
    // three-defence principle — next reconnect's snapshot will reconcile.
    // 方案 B (PR 4): RunRecord 不再携带 stdout/stderr, 这里也不再 trim. WS
    // 订阅者按需通过 `/api/action-runs/:id/logs` (走 run_log_chunks) 拉取
    // 完整日志; RunRecord 仅作元信息载体 (id / status / started_at 等).
    if let Some(sender) = &run.runs_sender {
        let record = crate::db::RunRecord {
            id: meta.id.clone(),
            command_id: meta.action_id.clone(),
            action_name: Some(meta.action_name.clone()),
            group: Some(meta.group.clone()),
            rendered_command: meta.rendered_command.clone(),
            cwd: meta.cwd.as_ref().map(|p| p.display().to_string()),
            status,
            state: state.to_string(),
            created_at: meta.started_at,
            started_at: meta.started_at,
            finished_at: meta.finished_at,
            updated_at: Utc::now(),
            user_username: meta.user_username.clone(),
        };
        let _ = sender.send(crate::runs_event::RunsEvent::Added(record));
    }
    // Tell the per-run flush loop to exit. It will perform one last
    // best-effort flush before returning; if it has already exited (e.g.
    // because the run was never observed as dirty), `notify_one` is a
    // harmless no-op.
    run.flush_cancel.notify_one();
}

/// 单条日志行的入队载荷. `spawn_reader` 把刚读到的一行 (无换行) 加
/// run_id / stream / seq 一起打包塞进 mpsc; chunk_writer worker 拉到
/// 阈值后批量调 `Database::append_run_log_chunk`. 整个链路都在
/// tokio 的 executor + r2d2 阻塞池之间切换, reader 自己永不阻塞
/// 在 SQLite 写上.
#[derive(Debug)]
struct ChunkItem {
    run_id: String,
    stream: &'static str,
    seq: i64,
    content: String,
    /// rfc3339 时间戳, 与同行的 ActionRunEvent.created_at 共用同一份字面量,
    /// 保证前端用 liveLogs.created_at 当 before_created_at 游标时不会因为
    /// WS 推送与 SQLite 落库时刻的微小偏差把同一行又重复拉回来。
    created_at: String,
}

#[cfg(test)]
const CHUNK_BATCH_LINES: usize = 200;
#[cfg(not(test))]
const CHUNK_BATCH_LINES: usize = 200;
/// 批量 worker flush 间隔上限 (ms). 即便累积不到 CHUNK_BATCH_LINES,
/// 到时间也会强制 flush, 避免运行中查询 tail 延迟过高.
const CHUNK_BATCH_INTERVAL_MS: u64 = 100;
/// mpsc channel 容量. 200 行缓冲足够吞下绝大多数 burst, 且
/// 满了 `try_send` 失败时 reader 退化为同步 `spawn_blocking` 写,
/// 不会丢日志.
const CHUNK_CHANNEL_CAPACITY: usize = 4096;

/// 启动 (或复用) chunk_writer 后台 worker. 由 `ActionRunManager::new`
/// 调用一次, 返回 `mpsc::Sender`. worker 拉批后调
/// `Database::append_run_log_chunk_batch` (批量接口, 见 db.rs). 设计
/// 上 worker 是进程级单例 (每 ActionRunManager 一个), 所有 run 共用
/// 一个 r2d2 阻塞池入口 — `Database` 内部已经把 SQLite 串行化,
/// 没必要再分 run 维度的 worker.
fn ensure_chunk_writer(db: Database) -> mpsc::Sender<ChunkItem> {
    let (tx, mut rx) = mpsc::channel::<ChunkItem>(CHUNK_CHANNEL_CAPACITY);
    tokio::spawn(async move {
        // batch: 按 run_id+stream 分桶累积, 满 N 行或超时则 flush.
        let mut bucket_stdout: HashMap<String, Vec<(i64, String, String)>> = HashMap::new();
        let mut bucket_stderr: HashMap<String, Vec<(i64, String, String)>> = HashMap::new();
        let mut interval = tokio::time::interval(Duration::from_millis(CHUNK_BATCH_INTERVAL_MS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // 跳过立即触发的 tick.
        interval.tick().await;
        loop {
            tokio::select! {
                maybe = rx.recv() => {
                    match maybe {
                        Some(item) => {
                            let bucket = if item.stream == "stdout" {
                                &mut bucket_stdout
                            } else {
                                &mut bucket_stderr
                            };
                            let entry = bucket.entry(item.run_id).or_insert_with(Vec::new);
                            entry.push((item.seq, item.content, item.created_at));
                            // 任一桶满即触发 flush; 避免单 run 暴涨占用整个 worker.
                            if entry.len() >= CHUNK_BATCH_LINES {
                                flush_chunk_buckets(
                                    &db,
                                    &mut bucket_stdout,
                                    &mut bucket_stderr,
                                ).await;
                            }
                        }
                        None => {
                            // 所有 sender 已 drop, 把残留 batch 落盘后退出.
                            flush_chunk_buckets(&db, &mut bucket_stdout, &mut bucket_stderr).await;
                            break;
                        }
                    }
                }
                _ = interval.tick() => {
                    if !bucket_stdout.is_empty() || !bucket_stderr.is_empty() {
                        flush_chunk_buckets(&db, &mut bucket_stdout, &mut bucket_stderr).await;
                    }
                }
            }
        }
    });
    tx
}

async fn flush_chunk_buckets(
    db: &Database,
    stdout_buckets: &mut HashMap<String, Vec<(i64, String, String)>>,
    stderr_buckets: &mut HashMap<String, Vec<(i64, String, String)>>,
) {
    if stdout_buckets.is_empty() && stderr_buckets.is_empty() {
        return;
    }
    // 一次性把两边的 (run_id, stream, seq, content) 列表打包丢到
    // blocking pool, 减少 r2d2 借连接次数. seq 已经由 reader 端
    // fetch_add 单调分配, 直接走 Database::append_run_log_chunk 累加.
    let mut stdout_jobs: Vec<(String, Vec<(i64, String, String)>)> =
        stdout_buckets.drain().map(|(k, v)| (k, v)).collect();
    let mut stderr_jobs: Vec<(String, Vec<(i64, String, String)>)> =
        stderr_buckets.drain().map(|(k, v)| (k, v)).collect();
    let db = db.clone();
    let _ = tokio::task::spawn_blocking(move || {
        for (run_id, items) in stdout_jobs.drain(..) {
            for (seq, content, created_at) in items {
                let line_count = content.bytes().filter(|b| *b == b'\n').count() as i64;
                let byte_size = content.len();
                if let Err(err) = db.append_run_log_chunk(
                    &run_id,
                    "stdout",
                    seq,
                    &content,
                    line_count,
                    byte_size,
                    &created_at,
                ) {
                    tracing::warn!(run_id = %run_id, error = %err, "append_run_log_chunk failed");
                }
            }
        }
        for (run_id, items) in stderr_jobs.drain(..) {
            for (seq, content, created_at) in items {
                let line_count = content.bytes().filter(|b| *b == b'\n').count() as i64;
                let byte_size = content.len();
                if let Err(err) = db.append_run_log_chunk(
                    &run_id,
                    "stderr",
                    seq,
                    &content,
                    line_count,
                    byte_size,
                    &created_at,
                ) {
                    tracing::warn!(run_id = %run_id, error = %err, "append_run_log_chunk failed");
                }
            }
        }
    })
    .await;
}

/// Coalesced flush for a single run. Called by the per-run flush loop on
/// every tick (or by `finish_persist_run` once, at terminal state).
///
/// Behaviour:
/// - If `run.dirty` is clear, returns immediately — no SQLite round-trip.
/// - Otherwise swaps `dirty` to false, clones the current buffers, and
///   writes them under the global db lock. The clone happens *after* the
///   swap so a reader racing with us sees a consistent "this line is the
///   boundary" snapshot (anything written after our swap will set `dirty`
///   again and be picked up on the next tick).
///
/// Returns `true` when the run has reached a terminal status *and* the
/// buffers are empty after our write, so the background flush loop can
/// exit cleanly without a separate cancel signal.
async fn flush_run(run: &Arc<ManagedActionRun>, db: &Database) -> bool {
    if !run.dirty.swap(false, Ordering::AcqRel) {
        return false;
    }
    let id = run.meta.read().await.id.clone();
    let stdout = run.stdout.lock().await.clone();
    let stderr = run.stderr.lock().await.clone();
    // 行级落库路径已切到 spawn_reader → chunk_writer, 走 r2d2 阻塞
    // 池异步追加. flush_run 不再覆盖 chunks, 只把内存里的累计
    // stdout/stderr 同步到 runs_log_meta (line/byte total + tail),
    // 供 list 接口秒显示末尾片段. 这样整段 UPDATE 不再发生,
    // dev server 100MB 日志也不会把 WAL 写爆.
    let tail_lines = run.terminal_log_lines.load(Ordering::Relaxed);
    let db = db.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let _ = db.update_run_output_meta(&id, &stdout, &stderr, tail_lines);
    })
    .await;
    let terminal = run.meta.read().await.status.is_terminal();
    let empty = run.stdout.lock().await.is_empty() && run.stderr.lock().await.is_empty();
    terminal && empty
}

/// Lifecycle control events broadcast on the global `all_sender` so that
/// any `/api/realtime` subscriber (topic: action_runs) sees the run appear
/// or disappear in real time, not only after the next 5s heartbeat. We piggy-
/// back on the existing `ActionRunEvent` envelope so the frontend can use
/// the same `switch (kind)` dispatch it already has for `status` / `log` /
/// `running_tick` — the per-event payload fields below carry just enough
/// info for the client to add/remove the run from its cache without
/// re-querying the list endpoint.
async fn push_created_event(run: &Arc<ManagedActionRun>) {
    let meta = run.meta.read().await;
    // created 帧带上出生瞬间的 uptime_secs,让 WS 已连后启动的 run 在
    // 首帧就能渲染"已运行 X 秒";只在 Running 状态算,非 Running 保持 None,
    // 与 push_event / push_op_event 共用 compute_uptime_secs 的语义一致。
    let uptime_secs = compute_uptime_secs(&meta);
    let event = ActionRunEvent {
        run_id: meta.id.clone(),
        action_id: meta.action_id.clone(),
        kind: "created".to_string(),
        stream: String::new(),
        data: String::new(),
        status: Some(meta.status.clone()),
        created_at: Utc::now(),
        uptime_secs,
    };
    drop(meta);
    // Mirror the lifecycle event on the global bus. No per-run subscribers
    // exist yet at this point (we just inserted the run), so we skip the
    // per-run `sender` and only publish to `all_sender`.
    let _ = run.all_sender.send(event);
}

async fn push_removed_event(run: &Arc<ManagedActionRun>) {
    let meta = run.meta.read().await;
    let event = ActionRunEvent {
        run_id: meta.id.clone(),
        action_id: meta.action_id.clone(),
        kind: "removed".to_string(),
        stream: String::new(),
        data: String::new(),
        status: Some(meta.status.clone()),
        created_at: Utc::now(),
        uptime_secs: None,
    };
    drop(meta);
    // Publish to BOTH buses: per-run subscribers (e.g. an open
    // ActionLogsDialog) get a terminal `removed` signal so they can stop
    // listening, and global subscribers (the action list) drop the run.
    let _ = run.sender.send(event.clone());
    let _ = run.all_sender.send(event);
}

/// 计算"事件发送瞬间"的 run 已运行时长（秒）。
///
/// 仅在 run 仍处于 `Running` 状态时返回 `Some(elapsed)`；其它状态
/// （Stopping / Exited / Failed / Stopped / Abandoned）返回 `None`，
/// 让 `ActionRunEvent::uptime_secs` 的 `skip_serializing_if` 把该字段
/// 从 JSON 中省略掉，前端因此不会拿终态帧覆盖 cache 中的"最新已知"
/// 运行时长值。
///
/// 三个 push 函数（push_event / push_op_event / push_created_event）
/// 共享这一段，避免出现"一处按 status 算，另一处忘了"漂移；
/// `running_heartbeat` 也复用同一个函数（去重）。
fn compute_uptime_secs(meta: &ActionRunMeta) -> Option<i64> {
    if meta.status == ActionRunStatus::Running {
        let elapsed = (Utc::now() - meta.started_at).num_seconds();
        Some(elapsed.max(0))
    } else {
        None
    }
}

/// Push a "操作结果" 回执到全局 bus，让前端点击 run/stop/restart/clear_logs
/// 之后立刻拿到权威 snapshot，不必依赖 5s heartbeat 或后续 `status` 帧。
///
/// `kind` 是新增的指令类型，前端的 useRealtime delta handler 会按 `kind`
/// 路由到对应处理函数；`data` 留空时事件仅携带 run_id / action_id / status，
/// `data` 非空时携带一段用于前端展示/调试的说明文字。
async fn push_op_event(
    run: &Arc<ManagedActionRun>,
    kind: &str,
    status: ActionRunStatus,
    data: &str,
) {
    let meta = run.meta.read().await;
    let event = ActionRunEvent {
        run_id: meta.id.clone(),
        action_id: meta.action_id.clone(),
        kind: kind.to_string(),
        stream: String::new(),
        data: data.to_string(),
        status: Some(status),
        created_at: Utc::now(),
        uptime_secs: compute_uptime_secs(&meta),
    };
    drop(meta);
    let _ = run.sender.send(event.clone());
    let _ = run.all_sender.send(event);
}

async fn push_event(
    run: &Arc<ManagedActionRun>,
    stream: &str,
    data: String,
    status: Option<ActionRunStatus>,
) {
    push_event_with_created_at(run, stream, data, status, Utc::now()).await
}

/// 与 `push_event` 行为一致, 但允许调用方显式传入 created_at.
/// 主要用于 `spawn_reader`: WS 帧与 run_log_chunks 共用同一个字符串,
/// 前端拿 liveLogs.created_at 当 before_created_at 游标时不会因为
/// 几微秒的写入时差把同一行又重复拉回来。
async fn push_event_with_created_at(
    run: &Arc<ManagedActionRun>,
    stream: &str,
    data: String,
    status: Option<ActionRunStatus>,
    created_at: DateTime<Utc>,
) {
    let meta = run.meta.read().await;
    // Truncate the per-line payload if it exceeds the configured cap. Without
    // this a single pathological stdout line (e.g. a Protobuf `Debug` dump) can
    // blow past every other cap and inflate list payloads to tens of MB.
    let bytes_per_line = run.terminal_log_bytes_per_line.load(Ordering::Relaxed);
    let (data, was_truncated) = truncate_log_data(data, bytes_per_line);
    let event = ActionRunEvent {
        run_id: meta.id.clone(),
        action_id: meta.action_id.clone(),
        kind: if status.is_some() { "status" } else { "log" }.to_string(),
        stream: stream.to_string(),
        data,
        status,
        created_at,
        uptime_secs: compute_uptime_secs(&meta),
    };
    drop(meta);
    // Status events terminate live subscriptions, but they are control messages
    // rather than command output and should not appear as a `[status]` log line.
    if event.status.is_none() {
        let terminal_log_lines = run.terminal_log_lines.load(Ordering::Relaxed);
        let bytes_per_run = run.terminal_log_bytes_per_run.load(Ordering::Relaxed);
        let mut logs = run.logs.lock().await;
        logs.push_back(event.clone());
        while logs.len() > terminal_log_lines {
            logs.pop_front();
        }
        // Evict oldest events until total bytes fit under the cap. Skipped
        // when the cap is 0 (disabled) or the run is under the cap already.
        if bytes_per_run > 0 {
            let mut total: usize = logs.iter().map(event_byte_size).sum();
            while total > bytes_per_run && !logs.is_empty() {
                let evicted = logs.pop_front().expect("non-empty by guard");
                total = total.saturating_sub(event_byte_size(&evicted));
            }
        }
    }
    let _ = run.sender.send(event.clone());
    // Mirror the event on the global bus so subscribers listening to *all* runs
    // see it too. Both channels are independent `broadcast::Sender`s backed by
    // cheap `Arc`s, so the double `send` is O(1).
    let _ = run.all_sender.send(event);
    let _ = was_truncated; // future-proof: surface to subscribers when desired
}

/// UTF-8-safe hard cap. Returns the original string when it already fits,
/// otherwise truncates to `cap` bytes on a char boundary and appends a marker.
fn truncate_log_data(data: String, cap: usize) -> (String, bool) {
    if cap == 0 || data.len() <= cap {
        return (data, false);
    }
    let marker_len = TRUNCATE_MARKER.len();
    if cap <= marker_len {
        // Cap is so small that the marker alone does not fit — just hand back
        // as many bytes as we can from a valid char boundary, no marker.
        let mut end = cap;
        while end > 0 && !data.is_char_boundary(end) {
            end -= 1;
        }
        return (data[..end].to_string(), true);
    }
    let mut end = cap - marker_len;
    while end > 0 && !data.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + marker_len);
    out.push_str(&data[..end]);
    out.push_str(TRUNCATE_MARKER);
    (out, true)
}

const TRUNCATE_MARKER: &str = "\n…[truncated]";

fn event_byte_size(event: &ActionRunEvent) -> usize {
    // Only the user-visible payload counts toward the per-run byte budget.
    // Metadata (run_id / action_id / stream / kind / status) is part of the
    // event envelope, not the operator-controllable "log volume".
    event.data.len()
}

/// Default cap on how many completed runs `ActionRunManager::list` pulls
/// from SQLite per call. Picked to comfortably cover the typical "recent
/// activity" panel without dragging the full history into memory.
const COMPLETED_HISTORY_LIMIT: i64 = 100;

async fn snapshot(run: &Arc<ManagedActionRun>, inclusion: LogInclusion) -> ActionRunSnapshot {
    snapshot_with_cursor(run, inclusion, None, 0).await
}

/// Same as [`snapshot`] but lets the caller slice the ring buffer with an
/// extra `before_created_at` cursor. When the cursor is `Some(ts)`, only
/// events whose `created_at < ts` are eligible; combined with `Tail(n)` we
/// return the trailing `n` events among those. `Full` / `None` ignore the
/// cursor (Full is bounded by the ring buffer anyway).
async fn snapshot_with_cursor(
    run: &Arc<ManagedActionRun>,
    inclusion: LogInclusion,
    before_created_at: Option<chrono::DateTime<chrono::Utc>>,
    before_lines: usize,
) -> ActionRunSnapshot {
    let mut meta = run.meta.read().await.clone();
    // 仅 running 状态的 snapshot 计算 uptime；终态 finished_at 已经把总时长
    // 暴露给前端 / 历史记录，这里再带 uptime_secs 会冗余。
    if meta.status == ActionRunStatus::Running {
        let elapsed = (Utc::now() - meta.started_at).num_seconds();
        meta.uptime_secs = Some(elapsed.max(0));
    }
    // 跨重启存活：把 detached 子进程的 PID 与日志文件路径从 in-memory
    // 句柄同步到 snapshot。前端用这两个字段判断 run 是"刚启动"还是
    // "已 attach 的历史 run"。
    meta.pid = run.pid.lock().await.clone();
    meta.log_file = run
        .log_file
        .lock()
        .await
        .clone()
        .map(|p| p.display().to_string());
    let logs = match inclusion {
        LogInclusion::None => None,
        LogInclusion::Full => Some(run.logs.lock().await.iter().cloned().collect()),
        LogInclusion::Tail(n) => {
            let guard = run.logs.lock().await;
            // The two cursors are independent slices of the same buffer.
            // When both are supplied (or the ring buffer has been trimmed),
            // `before_created_at` is the authoritative cursor; `before_lines`
            // is the fallback for on-disk runs whose rows share
            // `started_at` and thus have no per-event timestamp to slice on.
            let filtered: Vec<ActionRunEvent> = match before_created_at {
                Some(ts) => guard
                    .iter()
                    .filter(|event| event.created_at < ts)
                    .cloned()
                    .collect(),
                None => {
                    let total = guard.len();
                    // `before_lines` is a pagination cursor that means
                    // "skip this many trailing lines". The default value
                    // (`before_lines == 0`) therefore means "skip nothing"
                    // and return the full buffer — `total.saturating_sub(0)`
                    // accidentally returned `total` and produced an empty
                    // snapshot, dropping every historical log from
                    // `/api/action-runs` and its realtime WS snapshot.
                    let after_cursor = before_lines.min(total);
                    guard.iter().skip(after_cursor).cloned().collect()
                }
            };
            let start = filtered.len().saturating_sub(n.max(1));
            Some(filtered.into_iter().skip(start).collect())
        }
    };
    ActionRunSnapshot { meta, logs }
}

/// Build an `ActionRunSnapshot` for a completed run that already lives on
/// disk in the `runs` table. We only keep lightweight meta in memory for
/// running runs; once `finish_persist_run` lands and the in-memory entry is
/// released, the source of truth for the snapshot moves to SQLite. Logs are
/// reconstructed from `run_log_chunks` via `Database::load_run_logs` —
/// `RunRecord` no longer carries stdout/stderr columns after 方案 B PR 4.
fn snapshot_from_record(
    record: &crate::db::RunRecord,
    inclusion: LogInclusion,
    log_slice: &crate::db::RunLogSlice,
) -> ActionRunSnapshot {
    snapshot_from_record_with_cursor(record, inclusion, 0, log_slice)
}

/// Same as [`snapshot_from_record`] but supports `before_lines`, a "skip the
/// trailing N lines of stdout+stderr before slicing the tail" cursor. Useful
/// for paginating history on disk: each successive call drops more recent
/// lines until everything has been read.
fn snapshot_from_record_with_cursor(
    record: &crate::db::RunRecord,
    inclusion: LogInclusion,
    before_lines: usize,
    log_slice: &crate::db::RunLogSlice,
) -> ActionRunSnapshot {
    let total = log_slice.stdout_lines.len() + log_slice.stderr_lines.len();
    let status = parse_status(&record.state);
    let logs = match inclusion {
        LogInclusion::None => None,
        LogInclusion::Full => Some(build_events_from_record(record, log_slice)),
        LogInclusion::Tail(n) => {
            // Drop the trailing `before_lines` from the slice first so the
            // "load older history" cursor moves further back into the log,
            // then take the trailing `n` from the remainder.
            let after_cursor = total.saturating_sub(before_lines);
            let take = after_cursor.min(n.max(1));
            let skip = after_cursor.saturating_sub(take);
            Some(build_events_from_record_skipping(
                record, log_slice, skip, take,
            ))
        }
    };
    ActionRunSnapshot {
        meta: ActionRunMeta {
            id: record.id.clone(),
            action_id: record.command_id.clone(),
            action_name: record.action_name.clone().unwrap_or_default(),
            group: record.group.clone().unwrap_or_default(),
            rendered_command: record.rendered_command.clone(),
            cwd: record.cwd.as_ref().map(std::path::PathBuf::from),
            status,
            exit_code: Some(record.status),
            started_at: record.started_at,
            finished_at: record.finished_at,
            uptime_secs: None,
            user_username: None,
            pid: None,
            log_file: None,
        },
        logs,
    }
}

fn build_events_from_record(
    record: &crate::db::RunRecord,
    log_slice: &crate::db::RunLogSlice,
) -> Vec<ActionRunEvent> {
    let mut events: Vec<ActionRunEvent> =
        Vec::with_capacity(log_slice.stdout_lines.len() + log_slice.stderr_lines.len());
    for line in log_slice.stdout_lines.iter() {
        events.push(build_event_from_line(record, "stdout", line));
    }
    for line in log_slice.stderr_lines.iter() {
        events.push(build_event_from_line(record, "stderr", line));
    }
    events
}

/// 把 RunLogLine 翻成 ActionRunEvent, created_at 用行真实写入时间戳
/// (不再硬编码 record.started_at — 否则 useLogPagination 拿不到分页游标).
/// record 仅用来填 run_id / action_id 两个 id 字段.
fn build_event_from_line(
    record: &crate::db::RunRecord,
    stream: &'static str,
    line: &crate::db::RunLogLine,
) -> ActionRunEvent {
    let created_at = chrono::DateTime::parse_from_rfc3339(&line.created_at)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .unwrap_or(record.started_at);
    ActionRunEvent {
        run_id: record.id.clone(),
        action_id: record.command_id.clone(),
        kind: "log".to_string(),
        stream: stream.to_string(),
        data: line.data.clone(),
        status: None,
        created_at,
        uptime_secs: None,
    }
}

fn build_events_from_record_skipping(
    record: &crate::db::RunRecord,
    log_slice: &crate::db::RunLogSlice,
    skip: usize,
    take: usize,
) -> Vec<ActionRunEvent> {
    let mut events: Vec<ActionRunEvent> = Vec::with_capacity(take);
    let mut cursor = 0usize;
    let end = skip.saturating_add(take);
    for line in log_slice.stdout_lines.iter() {
        if cursor >= end {
            break;
        }
        if cursor >= skip {
            events.push(build_event_from_line(record, "stdout", line));
        }
        cursor += 1;
    }
    for line in log_slice.stderr_lines.iter() {
        if cursor >= end {
            break;
        }
        if cursor >= skip {
            events.push(build_event_from_line(record, "stderr", line));
        }
        cursor += 1;
    }
    events
}

fn parse_status(state: &str) -> ActionRunStatus {
    match state {
        "running" => ActionRunStatus::Running,
        "stopped" => ActionRunStatus::Stopped,
        "failed" => ActionRunStatus::Failed,
        "abandoned" => ActionRunStatus::Abandoned,
        // Treat any unknown terminal state as `exited` — the persistence
        // layer only ever writes one of
        // {running, exited, failed, stopped, abandoned}.
        _ => ActionRunStatus::Exited,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ActionType, ParserDefinition};

    fn action(command: &str) -> CommandDefinition {
        CommandDefinition {
            id: "test-action".into(),
            name: "Test Action".into(),
            group: "test".into(),
            action_type: ActionType::Shell,
            description: String::new(),
            cwd: None,
            env: BTreeMap::new(),
            env_file: None,
            env_files: Vec::new(),
            command: command.into(),
            params: BTreeMap::new(),
            parser: ParserDefinition::Raw,
            user_credential_id: None,
        }
    }

    #[tokio::test]
    async fn runs_shell_action_and_captures_logs() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new_with_lines(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            5000,
        );
        let started = manager
            .run(action("echo hello"), ActionRunRequest::default())
            .await
            .unwrap();

        let finished = wait_for_status(&manager, &started.meta.id, ActionRunStatus::Exited).await;
        assert_eq!(
            finished.meta.status,
            ActionRunStatus::Exited,
            "exit={:?} logs={:?}",
            finished.meta.exit_code,
            finished.logs
        );
        let logs = finished.logs.as_ref().expect("full inclusion returns logs");
        assert!(logs.iter().any(|event| event.data == "hello"));
    }

    /// 行级落库回归测试: 跑一条会输出多行 stdout 的命令, 等待 chunk
    /// writer 异步落库后用裸 sql 验证 run_log_chunks 有 3 条 stdout 行,
    /// 且 runs_log_meta.stdout_line_total == 3. 不依赖任何 list API.
    #[tokio::test]
    async fn spawn_reader_drains_chunks_into_run_log_chunks() {
        use rusqlite::Connection;
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("db.sqlite");
        let manager = ActionRunManager::new_with_lines(Database::open(&db_path).unwrap(), 5000);

        let started = manager
            .run(
                action("printf 'alpha\\nbeta\\ngamma\\n'"),
                ActionRunRequest::default(),
            )
            .await
            .unwrap();
        let _ = wait_for_status(&manager, &started.meta.id, ActionRunStatus::Exited).await;

        // chunk_writer 是异步 worker, 给它一点时间 flush.
        for _ in 0..100 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let conn = Connection::open(&db_path).unwrap();
            let n: i64 = conn
                .query_row(
                    "select count(*) from run_log_chunks
                     where run_id = ?1 and stream = 'stdout'",
                    rusqlite::params![&started.meta.id],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if n >= 3 {
                break;
            }
        }
        let conn = Connection::open(&db_path).unwrap();
        let (n_stdout, n_stderr, line_total, content_concat): (i64, i64, i64, String) = conn
            .query_row(
                "select
                    (select count(*) from run_log_chunks where run_id = ?1 and stream = 'stdout'),
                    (select count(*) from run_log_chunks where run_id = ?1 and stream = 'stderr'),
                    coalesce((select stdout_line_total from runs_log_meta where run_id = ?1), 0),
                    coalesce((select group_concat(content, X'0A') from run_log_chunks where run_id = ?1 and stream = 'stdout'), '')",
                rusqlite::params![&started.meta.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert!(n_stdout >= 3, "expected >= 3 stdout chunks, got {n_stdout}");
        assert_eq!(n_stderr, 0, "no stderr expected");
        // 登录 shell 包装会让 stdout 附带 PS1 / bashrc 输出, 因此只断言
        // 命令的 3 个固定 token 出现在 chunk 内容里, 不限定 chunk 数.
        for token in ["alpha", "beta", "gamma"] {
            assert!(
                content_concat.contains(token),
                "stdout chunks should contain {token}, got: {content_concat:?}"
            );
        }
        assert!(
            line_total >= 3,
            "meta total lines should accumulate, got {line_total}"
        );
    }

    #[tokio::test]
    async fn stops_running_action() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new_with_lines(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            5000,
        );
        let started = manager
            .run(action("sleep 5"), ActionRunRequest::default())
            .await
            .unwrap();

        manager.stop(&started.meta.id).await.unwrap();
        let stopped = wait_for_status(&manager, &started.meta.id, ActionRunStatus::Stopped).await;
        assert_eq!(stopped.meta.status, ActionRunStatus::Stopped);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stops_action_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let heartbeat = dir.path().join("heartbeat");
        let pidfile = dir.path().join("pid");
        let command = format!(
            "while true; do echo tick >> '{}'; sleep 0.1; done & echo $! > '{}'; wait",
            heartbeat.display(),
            pidfile.display()
        );
        let manager = ActionRunManager::new_with_lines(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            5000,
        );
        let started = manager
            .run(action(&command), ActionRunRequest::default())
            .await
            .unwrap();

        for _ in 0..50 {
            if std::fs::metadata(&heartbeat)
                .map(|metadata| metadata.len() > 0)
                .unwrap_or(false)
                && pidfile.exists()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        manager.stop(&started.meta.id).await.unwrap();
        let stopped = wait_for_status(&manager, &started.meta.id, ActionRunStatus::Stopped).await;
        assert_eq!(stopped.meta.status, ActionRunStatus::Stopped);

        let size_after_stop = std::fs::metadata(&heartbeat).unwrap().len();
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let final_size = std::fs::metadata(&heartbeat).unwrap().len();
        assert_eq!(final_size, size_after_stop);
    }

    /// 跨重启存活：spawn 一条长跑命令、确认 PID 已持久化，再构造一个新
    /// manager（模拟 aione-cli 重启）调用 `rehydrate`，attach 之后能
    /// 通过 stop 信号杀掉子进程。
    #[cfg(unix)]
    #[tokio::test]
    async fn stop_survives_restart_after_rehydrate() {
        let dir = tempfile::tempdir().unwrap();
        let heartbeat = dir.path().join("heartbeat");
        let command = format!(
            "while true; do echo tick >> '{}'; sleep 0.1; done",
            heartbeat.display()
        );
        let db_path = dir.path().join("db.sqlite");
        let log_dir = dir.path().join("runs");

        let started = {
            let manager = ActionRunManager::new_with_lines(Database::open(&db_path).unwrap(), 5000)
                .with_log_dir(log_dir.clone());
            manager
                .run(action(&command), ActionRunRequest::default())
                .await
                .unwrap()
        };

        // 等 PID 写入数据库 + 子进程真正起来。
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            if std::fs::metadata(&heartbeat)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
            {
                break;
            }
        }
        let pid_row = started.meta.id.clone();
        let db_after_spawn = Database::open(&db_path).unwrap();
        let handle = db_after_spawn.get_running_runs_with_pid().unwrap();
        let persisted = handle
            .iter()
            .find(|h| h.id == pid_row)
            .expect("running row present");
        let pid = persisted.pid.expect("pid persisted");

        // 模拟 aione-cli 重启：丢掉 manager，新 manager 走 rehydrate。
        let manager2 = ActionRunManager::new_with_lines(Database::open(&db_path).unwrap(), 5000)
            .with_log_dir(log_dir);
        let (reattached, abandoned) = manager2.rehydrate().await.unwrap();
        assert_eq!(reattached, 1, "live run should be reattached");
        assert_eq!(abandoned, 0);

        // rehydrate 后 stop：走 PID 信号路径。
        manager2.stop(&started.meta.id).await.unwrap();

        // 子进程应当被信号杀掉，watcher 周期 is_alive 之后写 finish_run。
        let stopped = wait_for_status(&manager2, &started.meta.id, ActionRunStatus::Stopped).await;
        assert_eq!(stopped.meta.status, ActionRunStatus::Stopped);
        assert!(!crate::process::is_alive(pid), "child pid should be gone");
    }

    /// rehydrate_replays_log_file_into_snapshot：把磁盘日志回放进 snapshot。
    #[cfg(unix)]
    #[tokio::test]
    async fn rehydrate_replays_log_file_into_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let log_dir = dir.path().join("runs");
        std::fs::create_dir_all(&log_dir).unwrap();
        let log_file = log_dir.join("manual-run.log");
        std::fs::write(
            &log_file,
            "stdout\thello from before restart\nstdout\tline two\n",
        )
        .unwrap();
        let db_path = dir.path().join("db.sqlite");
        let db = Database::open(&db_path).unwrap();
        let started_at = chrono::Utc::now();
        let response = RunResponse {
            id: "manual-run".into(),
            command_id: "manual".into(),
            rendered_command: "echo hello from before restart".into(),
            cwd: None,
            stdout: String::new(),
            stderr: String::new(),
            status: -1,
        };
        db.insert_started_run_for_user(&response, "manual", "test", started_at, None)
            .unwrap();
        db.update_run_pid(
            "manual-run",
            std::process::id() as i32,
            &log_file.display().to_string(),
        )
        .unwrap();

        let manager = ActionRunManager::new_with_lines(Database::open(&db_path).unwrap(), 5000)
            .with_log_dir(log_dir);
        manager.rehydrate().await.unwrap();

        for _ in 0..50 {
            let snap = manager.get("manual-run", LogInclusion::Full).await.unwrap();
            if snap.meta.pid.is_some() && snap.logs.as_ref().map(|l| !l.is_empty()).unwrap_or(false)
            {
                let combined: String = snap
                    .logs
                    .as_ref()
                    .unwrap()
                    .iter()
                    .map(|e| e.data.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(
                    combined.contains("hello from before restart"),
                    "replayed log: {combined}"
                );
                assert!(snap.meta.pid.is_some(), "pid should be exposed");
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("log replay did not surface in snapshot");
    }

    /// 跨重启存活：start → rehydrate → 第二次 start 同一 action 仍应
    /// 命中"single active run per action"语义，不会启动新 run。
    #[cfg(unix)]
    #[tokio::test]
    async fn rehydrate_keeps_single_active_run_per_action() {
        let dir = tempfile::tempdir().unwrap();
        let heartbeat = dir.path().join("heartbeat");
        let command = format!(
            "while true; do echo tick >> '{}'; sleep 0.1; done",
            heartbeat.display()
        );
        let db_path = dir.path().join("db.sqlite");
        let log_dir = dir.path().join("runs");

        let started = {
            let manager = ActionRunManager::new_with_lines(Database::open(&db_path).unwrap(), 5000)
                .with_log_dir(log_dir.clone());
            manager
                .run(action(&command), ActionRunRequest::default())
                .await
                .unwrap()
        };

        // 等子进程起来。
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            if std::fs::metadata(&heartbeat)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
            {
                break;
            }
        }

        let manager2 = ActionRunManager::new_with_lines(Database::open(&db_path).unwrap(), 5000)
            .with_log_dir(log_dir);
        manager2.rehydrate().await.unwrap();

        // 第二次 start 应返回原 run 的 snapshot，不开新进程。
        let again = manager2
            .run(action(&command), ActionRunRequest::default())
            .await
            .unwrap();
        assert_eq!(again.meta.id, started.meta.id);
    }

    async fn wait_for_status(
        manager: &ActionRunManager,
        run_id: &str,
        status: ActionRunStatus,
    ) -> ActionRunSnapshot {
        for _ in 0..50 {
            let snapshot = manager.get(run_id, LogInclusion::Full).await.unwrap();
            if snapshot.meta.status == status {
                return snapshot;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        manager.get(run_id, LogInclusion::Full).await.unwrap()
    }

    #[tokio::test]
    async fn subscribe_all_receives_status_events_for_every_run() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new_with_lines(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            5000,
        );

        // Subscribe *before* running anything; per spec-delta, the realtime
        // handler must grab the receiver prior to emitting its snapshot frame to avoid
        // missing events that fire during the snapshot window.
        let mut all_rx = manager.subscribe_all();

        let started = manager
            .run(action("echo hello"), ActionRunRequest::default())
            .await
            .unwrap();

        // We expect at least one status event for our run id (running -> exited).
        let mut saw_finished = false;
        for _ in 0..100 {
            match all_rx.try_recv() {
                Ok(event) => {
                    assert_eq!(event.run_id, started.meta.id);
                    if event.kind == "status" {
                        assert_eq!(event.status, Some(ActionRunStatus::Exited));
                        saw_finished = true;
                        break;
                    }
                }
                Err(broadcast::error::TryRecvError::Empty) => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(broadcast::error::TryRecvError::Closed) => break,
            }
        }
        assert!(
            saw_finished,
            "subscribe_all never observed the exited status event"
        );
    }

    #[tokio::test]
    async fn finish_run_publishes_to_runs_sender_when_attached() {
        use crate::runs_event::{RunsEvent, RunsManager};
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("db.sqlite")).unwrap();
        let runs = RunsManager::new();
        let mut rx = runs.subscribe();
        let manager = ActionRunManager::with_runs_sender(
            db.clone(),
            LogRetention::with_chunk_defaults(5000, 64 * 1024, 1024 * 1024, 100),
            runs.sender_clone(),
        );

        let started = manager
            .run(action("echo runs-event"), ActionRunRequest::default())
            .await
            .unwrap();

        // Wait for the finish_persist_run broadcast to land.
        let mut saw_added = false;
        for _ in 0..200 {
            match rx.try_recv() {
                Ok(RunsEvent::Added(record)) => {
                    assert_eq!(record.id, started.meta.id);
                    assert_eq!(record.command_id, started.meta.action_id);
                    assert_eq!(record.action_name.as_deref(), Some("Test Action"));
                    assert_eq!(record.state, "exited");
                    saw_added = true;
                    break;
                }
                Err(broadcast::error::TryRecvError::Empty) => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(broadcast::error::TryRecvError::Closed) => break,
            }
        }
        assert!(saw_added, "runs_sender never received Added event");
    }

    #[test]
    fn truncate_log_data_is_noop_when_under_cap() {
        let (out, truncated) = truncate_log_data("hello".into(), 64);
        assert_eq!(out, "hello");
        assert!(!truncated);
    }

    #[test]
    fn truncate_log_data_marks_oversize_lines() {
        let huge = "a".repeat(10_000);
        let (out, truncated) = truncate_log_data(huge, 100);
        assert!(truncated);
        assert!(out.len() <= 100 + TRUNCATE_MARKER.len());
        assert!(out.ends_with(TRUNCATE_MARKER));
    }

    #[test]
    fn truncate_log_data_is_utf8_safe() {
        // Each "�" is 4 bytes. With cap=5 we'd slice mid-codepoint; verify
        // we land on a char boundary instead.
        let emoji = "🦀".repeat(10); // 40 bytes
        let (out, truncated) = truncate_log_data(emoji, 5);
        assert!(truncated);
        assert!(out.starts_with("🦀"));
    }

    #[test]
    fn log_inclusion_from_query_defaults_to_tail() {
        let inclusion = LogInclusion::from_query(None, 50);
        assert_eq!(inclusion, LogInclusion::Tail(50));
    }

    #[test]
    fn log_inclusion_from_query_recognises_none_and_full() {
        assert_eq!(
            LogInclusion::from_query(Some("none"), 50),
            LogInclusion::None
        );
        assert_eq!(
            LogInclusion::from_query(Some("FULL"), 50),
            LogInclusion::Full
        );
        assert_eq!(
            LogInclusion::from_query(Some("off"), 50),
            LogInclusion::None
        );
    }

    #[tokio::test]
    async fn list_respects_log_inclusion() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            LogRetention::with_chunk_defaults(100, 1024, 64 * 1024, 100),
        );
        // Push a handful of events directly into a managed run by going through
        // `run` to create the meta, then `push_event` to fill logs. We use
        // a long-running command so the entry stays in `self.runs` while we
        // mutate it (a `true`-only command races against the cleanup path).
        let started = manager
            .run(action("sleep 5"), ActionRunRequest::default())
            .await
            .unwrap();
        let live_run = manager
            .runs
            .read()
            .await
            .get(&started.meta.id)
            .cloned()
            .expect("sleep run stays in self.runs until stopped");
        for i in 0..10 {
            push_event(&live_run, "stdout", format!("line-{i}"), None).await;
        }
        let none = manager.list(LogInclusion::None, None).await;
        let tail = manager.list(LogInclusion::Tail(3), None).await;
        let full = manager.list(LogInclusion::Full, None).await;
        // Stop the run so the spawned child doesn't leak into other tests.
        let _ = manager.stop(&started.meta.id).await;

        assert_eq!(none.len(), 1);
        assert!(
            none[0].logs.is_none(),
            "None inclusion must omit logs field"
        );

        let logs = tail[0].logs.as_ref().expect("tail returns logs");
        assert_eq!(logs.len(), 3);
        assert_eq!(logs.first().unwrap().data, "line-7");
        assert_eq!(logs.last().unwrap().data, "line-9");

        let logs = full[0].logs.as_ref().expect("full returns logs");
        assert_eq!(logs.len(), 10);
    }

    #[tokio::test]
    async fn push_event_truncates_oversize_lines() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            LogRetention::with_chunk_defaults(100, 32, 1024 * 1024, 100),
        );
        // Long-running so the in-memory entry stays put while we mutate it.
        let started = manager
            .run(action("sleep 5"), ActionRunRequest::default())
            .await
            .unwrap();
        let huge = "x".repeat(2048);
        let live_run = manager
            .runs
            .read()
            .await
            .get(&started.meta.id)
            .cloned()
            .expect("sleep run stays in self.runs until stopped");
        push_event(&live_run, "stdout", huge.clone(), None).await;
        // Stop the run to free the manager and avoid leaking the spawned
        // child into other tests sharing the process.
        let _ = manager.stop(&started.meta.id).await;
        let snap = manager
            .get(&started.meta.id, LogInclusion::Full)
            .await
            .unwrap();
        let logs = snap.logs.expect("logs present");
        assert_eq!(logs.len(), 1);
        assert!(logs[0].data.len() < huge.len());
        assert!(logs[0].data.ends_with(TRUNCATE_MARKER));
    }

    #[tokio::test]
    async fn push_event_evicts_oldest_when_run_bytes_exceeded() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            LogRetention::with_chunk_defaults(
                1000,
                1024 * 1024,
                64, // very small to force eviction
                100,
            ),
        );
        // Use a long-running command so the run stays in `self.runs` long
        // enough for the test to push events into it. The `true`-only form
        // raced against `spawn_waiter` removing the entry.
        let started = manager
            .run(action("sleep 5"), ActionRunRequest::default())
            .await
            .unwrap();
        let run = manager
            .runs
            .read()
            .await
            .get(&started.meta.id)
            .cloned()
            .expect("sleep run stays in self.runs until stopped");
        for i in 0..5 {
            push_event(&run, "stdout", format!("line-{i}-payload"), None).await;
        }
        // Stop the run to free the manager and avoid leaking the spawned
        // child into other tests sharing the process.
        let _ = manager.stop(&started.meta.id).await;
        let snap = manager
            .get(&started.meta.id, LogInclusion::Full)
            .await
            .unwrap();
        let logs = snap.logs.expect("logs present");
        assert!(logs.len() < 5, "eviction should drop oldest lines");
        assert_eq!(
            logs.last().unwrap().data,
            "line-4-payload",
            "newest line must be retained"
        );
    }

    /// Regression for the OOM observed after several days of uptime: a
    /// completed run must NOT stay resident in `self.runs`. The SQLite row
    /// remains the source of truth for `list`/`get`.
    #[tokio::test]
    async fn completed_run_is_released_from_memory() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            LogRetention::with_chunk_defaults(100, 64 * 1024, 1024 * 1024, 100),
        );
        let started = manager
            .run(action("echo done"), ActionRunRequest::default())
            .await
            .unwrap();
        let id = started.meta.id.clone();
        let _ = wait_for_status(&manager, &id, ActionRunStatus::Exited).await;

        // `wait_for_status` returns once `get` reports a terminal status, but
        // `spawn_waiter` releases the in-memory entry slightly later (after
        // the SQLite `finish_run` write and the terminal event). Poll a
        // few more times so we observe the steady state rather than racing
        // the cleanup task.
        let mut released = false;
        for _ in 0..50 {
            if manager.runs.read().await.get(&id).is_none() {
                released = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(
            released,
            "completed run should be removed from in-memory map"
        );

        // The SQLite-backed fallback must still surface the run with logs.
        let snap = manager
            .get(&id, LogInclusion::Full)
            .await
            .expect("completed run should still be queryable via SQLite");
        assert_eq!(snap.meta.status, ActionRunStatus::Exited);
        let logs = snap.logs.expect("logs reconstructed from SQLite");
        assert!(
            logs.iter().any(|event| event.data == "done"),
            "log line must round-trip through SQLite"
        );
    }

    /// `list` merges the live in-memory running runs with the most recent
    /// completed runs from SQLite, sorted by `started_at` desc.
    #[tokio::test]
    async fn list_merges_running_with_recent_completed() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            LogRetention::with_chunk_defaults(100, 64 * 1024, 1024 * 1024, 100),
        );

        // Kick off two short-lived runs and wait for both to finish.
        let first = manager
            .run(action("echo first"), ActionRunRequest::default())
            .await
            .unwrap();
        let _ = wait_for_status(&manager, &first.meta.id, ActionRunStatus::Exited).await;
        let second = manager
            .run(action("echo second"), ActionRunRequest::default())
            .await
            .unwrap();
        let _ = wait_for_status(&manager, &second.meta.id, ActionRunStatus::Exited).await;

        let listed = manager.list(LogInclusion::None, None).await;
        let ids: Vec<String> = listed.iter().map(|s| s.meta.id.clone()).collect();
        assert!(
            ids.contains(&first.meta.id),
            "completed run from SQLite must appear"
        );
        assert!(
            ids.contains(&second.meta.id),
            "completed run from SQLite must appear"
        );

        // Both must be in a terminal state (regression: live-only listing
        // would drop these after `runs.write().await.remove`).
        for snap in &listed {
            assert_ne!(snap.meta.status, ActionRunStatus::Running);
        }
    }
}
