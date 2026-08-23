use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::task::JoinHandle;

use anyhow::{anyhow, Context};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{broadcast, oneshot, Mutex, RwLock};
use uuid::Uuid;

use crate::command::{render_command, RunResponse};
use crate::config::CommandDefinition;
use crate::db::Database;
use crate::env_file;
use crate::parser;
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
}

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
        match s.map(str::trim_ascii).map(str::to_ascii_lowercase).as_deref() {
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
    /// mirrored here so SSE handlers can subscribe to *all* runs at once.
    all_sender: broadcast::Sender<ActionRunEvent>,
    /// Optional sender for the runs-history SSE stream. Tests that don't need
    /// this bus pass `None` (or use the existing 2-arg constructor).
    runs_sender: Option<broadcast::Sender<crate::runs_event::RunsEvent>>,
    credentials: Arc<RwLock<Option<crate::credentials::CredentialsFile>>>,
    /// Coalescing window for the per-run flush loop. Each running run gets
    /// a background task that, every `FLUSH_INTERVAL`, drains its dirty
    /// stdout/stderr buffers into SQLite. Tunable at compile time via the
    /// `AIONE_FLUSH_INTERVAL_MS` env var; clamped to ≤1s per design.
    flush_interval: Duration,
    /// Tracks all per-run flush tasks we've spawned. We don't join on
    /// these — the whole manager is dropped when the process exits — but
    /// keeping them reachable lets us `abort()` on shutdown if we ever
    /// need to. Uses `std::sync::Mutex` so the manager can stay `Clone`
    /// without forcing every reader through an async lock.
    flush_handles: Arc<std::sync::Mutex<Vec<JoinHandle<()>>>>,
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

struct ManagedActionRun {
    meta: RwLock<ActionRunMeta>,
    logs: Mutex<VecDeque<ActionRunEvent>>,
    terminal_log_lines: Arc<AtomicUsize>,
    terminal_log_bytes_per_line: Arc<AtomicUsize>,
    terminal_log_bytes_per_run: Arc<AtomicUsize>,
    stdout: Mutex<String>,
    stderr: Mutex<String>,
    stop_tx: Mutex<Option<oneshot::Sender<()>>>,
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
        // Only `Running` is non-terminal. `Abandoned` is terminal because a
        // reconciled row will never transition out of it — the only follow-up
        // is for the user to start a new run.
        !matches!(self, Self::Running)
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
            db,
            all_sender,
            runs_sender: None,
            credentials: Arc::new(RwLock::new(None)),
            flush_interval: resolve_flush_interval(),
            flush_handles: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    /// Backward-compatible constructor used by tests that only care about the
    /// line cap. Equivalent to `new(db, LogRetention { lines, ..defaults })`.
    #[allow(dead_code)]
    pub fn new_with_lines(db: Database, terminal_log_lines: usize) -> Self {
        Self::new(
            db,
            LogRetention {
                lines: terminal_log_lines,
                bytes_per_line: 64 * 1024,
                bytes_per_run: 1024 * 1024,
                list_lines: 100,
            },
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
    /// receiver exists; the SSE handler is expected to grab the receiver
    /// *before* pushing its `snapshot` frame.
    #[allow(dead_code)] // Wired into the global SSE handler in Phase 1b (task #2).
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
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_action_process(&mut cmd);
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
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("action stdout unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("action stderr unavailable"))?;

        let run_id = Uuid::new_v4().to_string();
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
            }),
            logs: Mutex::new(VecDeque::new()),
            terminal_log_lines: Arc::clone(&self.terminal_log_lines),
            terminal_log_bytes_per_line: Arc::clone(&self.terminal_log_bytes_per_line),
            terminal_log_bytes_per_run: Arc::clone(&self.terminal_log_bytes_per_run),
            stdout: Mutex::new(String::new()),
            stderr: Mutex::new(String::new()),
            stop_tx: Mutex::new(Some(stop_tx)),
            flush_cancel: tokio::sync::Notify::new(),
            sender,
            all_sender: self.all_sender.clone(),
            runs_sender: self.runs_sender.clone(),
            dirty: AtomicBool::new(false),
            flush_started: AtomicBool::new(false),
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
                parsed: serde_json::json!({ "type": "raw", "text": "" }),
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

        self.runs
            .write()
            .await
            .insert(run_id.clone(), Arc::clone(&run));
        let action_id_for_active = action.id.clone();
        self.active_by_action
            .write()
            .await
            .insert(action_id_for_active, run_id.clone());

        // Let every open `/api/action-runs/stream` SSE see the new run
        // immediately instead of waiting up to 5s for the next heartbeat.
        push_created_event(&run).await;

        let manager = self.clone();
        manager.ensure_flush_loop(&run);
        let stdout_task = spawn_reader(
            Arc::clone(&run),
            manager.clone(),
            "stdout",
            stdout,
        );
        let stderr_task = spawn_reader(
            Arc::clone(&run),
            manager.clone(),
            "stderr",
            stderr,
        );
        spawn_waiter(
            Arc::clone(&run),
            child,
            stop_rx,
            stdout_task,
            stderr_task,
            self.db.clone(),
            Arc::clone(&self.active_by_action),
            Arc::clone(&self.runs),
        );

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
            guard
                .as_ref()
                .and_then(|file| file.find(cred_id).cloned())
        };
        let Some(cred) = cred else {
            return Err(anyhow!(
                "user credential not found: {cred_id}"
            ));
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
        let mut live_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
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
            db.list_runs_filtered(None, owned_ids.as_deref(), COMPLETED_HISTORY_LIMIT, log_lines_cap)
        })
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();

        for record in records {
            // Drop records that are still live in memory — the in-memory
            // copy is authoritative and has the most up-to-date logs.
            if live_ids.contains(&record.id) {
                continue;
            }
            snapshots.push(snapshot_from_record(&record, inclusion));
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
        let now = Utc::now();
        let runs = self.runs.read().await;
        let mut out = Vec::new();
        for run in runs.values() {
            let meta = run.meta.read().await;
            if meta.status != ActionRunStatus::Running {
                continue;
            }
            let uptime_secs = (now - meta.started_at).num_seconds().max(0);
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
            return Ok(snapshot_with_cursor(
                &run,
                inclusion,
                before_created_at,
                before_lines,
            )
            .await);
        }
        // Completed runs only live on disk; fall back to the SQLite record.
        let mut record = self
            .db
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("unknown action run `{run_id}`"))?;
        record.trim_logs(usize::MAX);
        Ok(snapshot_from_record_with_cursor(
            &record,
            inclusion,
            before_lines,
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
            if let Some(tx) = run.stop_tx.lock().await.take() {
                let _ = tx.send(());
            }
        }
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
            tokio::task::spawn_blocking(move || db.get_run(&run_id_for_get))
                .await??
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
            tokio::task::spawn_blocking(move || db.clear_run_logs(&run_id_for_clear))
                .await??;
        }
        if let Some(run) = in_memory {
            Ok(snapshot(&run, LogInclusion::Full).await)
        } else {
            // 仅磁盘分支：从 `get_run` 已 trim 到 usize::MAX 的记录上构建
            // snapshot（stdout/stderr 已是空字符串，logs 自然为空）。
            let mut record = on_disk.expect("checked above");
            record.trim_logs(usize::MAX);
            Ok(snapshot_from_record(&record, LogInclusion::Full))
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

    pub async fn subscribe(
        &self,
        run_id: &str,
    ) -> anyhow::Result<broadcast::Receiver<ActionRunEvent>> {
        let run = self
            .runs
            .read()
            .await
            .get(run_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown action run `{run_id}`"))?;
        Ok(run.sender.subscribe())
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

fn spawn_reader<R>(
    run: Arc<ManagedActionRun>,
    manager: ActionRunManager,
    stream: &'static str,
    reader: R,
) -> tokio::task::JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    if line.is_empty() {
                        // Skip empty lines: tokio's `BufReader::lines()`
                        // returns `Ok(Some(""))` whenever it sees a stray
                        // `\n`, `\r`, or `\r\n` boundary with nothing in
                        // between. Forwarding such an event to the SSE bus
                        // would render as a phantom `[stdout]` line with no
                        // payload on the frontend. Skipping here also keeps
                        // the in-memory stdout/stderr buffers and the SQLite
                        // `runs.stdout` / `runs.stderr` columns free of empty
                        // rows.
                        continue;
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
                    manager.ensure_flush_loop(&run);
                    push_event(&run, stream, line, None).await;
                }
                Ok(None) => break,
                Err(err) => {
                    {
                        let mut stderr = run.stderr.lock().await;
                        stderr.push_str(&err.to_string());
                        stderr.push('\n');
                    }
                    run.dirty.store(true, Ordering::Relaxed);
                    manager.ensure_flush_loop(&run);
                    push_event(&run, "error", err.to_string(), None).await;
                    break;
                }
            }
        }
    })
}

fn spawn_waiter(
    run: Arc<ManagedActionRun>,
    mut child: tokio::process::Child,
    stop_rx: oneshot::Receiver<()>,
    stdout_task: tokio::task::JoinHandle<()>,
    stderr_task: tokio::task::JoinHandle<()>,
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

        // The child may exit before Tokio has drained all bytes already written to
        // stdout/stderr. Marking the run as finished before joining the readers can
        // make clients stop following the run and miss its final lines.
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
        push_removed_event(&run).await;
        release_run_buffers(&run).await;
        runs.write().await.remove(&meta.id);
    });
}

/// Drop the per-run stdout/stderr string buffers and the bounded log
/// `VecDeque`. Called from `spawn_waiter` after the run has been persisted
/// to SQLite and the SSE terminal event has been broadcast. Keeping the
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
fn configure_action_process(cmd: &mut Command) {
    cmd.process_group(0);
    configure_parent_death_signal(cmd);
}

#[cfg(target_os = "linux")]
fn configure_parent_death_signal(cmd: &mut Command) {
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() == 1 {
                libc::kill(libc::getpid(), libc::SIGTERM);
            }
            Ok(())
        });
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn configure_parent_death_signal(_cmd: &mut Command) {}

#[cfg(not(unix))]
fn configure_action_process(_cmd: &mut Command) {}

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
    let parsed = parser::parse_output(&crate::config::ParserDefinition::Raw, &stdout)
        .unwrap_or_else(|_| serde_json::json!({ "type": "raw", "text": stdout }));
    let status = meta.exit_code.unwrap_or(-1);
    let state = match meta.status {
        ActionRunStatus::Running => "running",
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
        stdout: stdout.clone(),
        stderr: stderr.clone(),
        status,
        parsed: parsed.clone(),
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
    if let Some(sender) = &run.runs_sender {
        let mut record = crate::db::RunRecord {
            id: meta.id.clone(),
            command_id: meta.action_id.clone(),
            action_name: Some(meta.action_name.clone()),
            group: Some(meta.group.clone()),
            rendered_command: meta.rendered_command.clone(),
            cwd: meta.cwd.as_ref().map(|p| p.display().to_string()),
            stdout,
            stderr,
            status,
            state: state.to_string(),
            created_at: meta.started_at,
            started_at: meta.started_at,
            finished_at: meta.finished_at,
            updated_at: Utc::now(),
            user_username: meta.user_username.clone(),
        };
        record.trim_logs(run.terminal_log_lines.load(Ordering::Relaxed));
        let _ = sender.send(crate::runs_event::RunsEvent::Added(record));
    }
    // Tell the per-run flush loop to exit. It will perform one last
    // best-effort flush before returning; if it has already exited (e.g.
    // because the run was never observed as dirty), `notify_one` is a
    // harmless no-op.
    run.flush_cancel.notify_one();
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
    let parsed = parser::parse_output(&crate::config::ParserDefinition::Raw, &stdout)
        .unwrap_or_else(|_| serde_json::json!({ "type": "raw", "text": stdout }));
    // Hand the SQL write to the blocking pool. The pool's connection
    // acquisition is the slow path here (multiple readers race for
    // pool slots under load), so keeping it off the worker is what
    // actually prevents `/api/auto-start` from queueing behind a
    // burst of flush ticks. `Database` is `Clone` (Arc internally);
    // we move owned strings into the closure.
    let db = db.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let _ = db.update_run_output(&id, &stdout, &stderr, &parsed);
    })
    .await;
    let terminal = run
        .meta
        .read()
        .await
        .status
        .is_terminal();
    let empty = run.stdout.lock().await.is_empty() && run.stderr.lock().await.is_empty();
    terminal && empty
}

/// Lifecycle control events broadcast on the global `all_sender` so that
/// any SSE subscriber (`/api/action-runs/stream`) sees the run appear or
/// disappear in real time, not only after the next 5s heartbeat. We piggy-
/// back on the existing `ActionRunEvent` envelope so the frontend can use
/// the same `switch (kind)` dispatch it already has for `status` / `log` /
/// `running_tick` — the per-event payload fields below carry just enough
/// info for the client to add/remove the run from its cache without
/// re-querying the list endpoint.
async fn push_created_event(run: &Arc<ManagedActionRun>) {
    let meta = run.meta.read().await;
    let event = ActionRunEvent {
        run_id: meta.id.clone(),
        action_id: meta.action_id.clone(),
        kind: "created".to_string(),
        stream: String::new(),
        data: String::new(),
        status: Some(meta.status.clone()),
        created_at: Utc::now(),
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
    };
    drop(meta);
    // Publish to BOTH buses: per-run subscribers (e.g. an open
    // ActionLogsDialog) get a terminal `removed` signal so they can stop
    // listening, and global subscribers (the action list) drop the run.
    let _ = run.sender.send(event.clone());
    let _ = run.all_sender.send(event);
}

async fn push_event(
    run: &Arc<ManagedActionRun>,
    stream: &str,
    data: String,
    status: Option<ActionRunStatus>,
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
        created_at: Utc::now(),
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
/// reconstructed by splitting the persisted `stdout`/`stderr` columns on
/// `\n` boundaries — the `spawn_reader` writer always emits one log event
/// per line, so a round-trip through SQLite is lossless except for the
/// per-event `created_at` timestamp.
fn snapshot_from_record(
    record: &crate::db::RunRecord,
    inclusion: LogInclusion,
) -> ActionRunSnapshot {
    snapshot_from_record_with_cursor(record, inclusion, 0)
}

/// Same as [`snapshot_from_record`] but supports `before_lines`, a "skip the
/// trailing N lines of stdout+stderr before slicing the tail" cursor. Useful
/// for paginating history on disk: each successive call drops more recent
/// lines until everything has been read.
fn snapshot_from_record_with_cursor(
    record: &crate::db::RunRecord,
    inclusion: LogInclusion,
    before_lines: usize,
) -> ActionRunSnapshot {
    let stdout_lines: Vec<&str> = record.stdout.lines().collect();
    let stderr_lines: Vec<&str> = record.stderr.lines().collect();
    let total = stdout_lines.len() + stderr_lines.len();
    let status = parse_status(&record.state);
    let logs = match inclusion {
        LogInclusion::None => None,
        LogInclusion::Full => Some(build_events_from_record(record, &stdout_lines, &stderr_lines)),
        LogInclusion::Tail(n) => {
            // Drop the trailing `before_lines` from the slice first so the
            // "load older history" cursor moves further back into the log,
            // then take the trailing `n` from the remainder.
            let after_cursor = total.saturating_sub(before_lines);
            let take = after_cursor.min(n.max(1));
            let skip = after_cursor.saturating_sub(take);
            Some(build_events_from_record_skipping(
                record,
                &stdout_lines,
                &stderr_lines,
                skip,
                take,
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
        },
        logs,
    }
}

fn build_events_from_record(
    record: &crate::db::RunRecord,
    stdout_lines: &[&str],
    stderr_lines: &[&str],
) -> Vec<ActionRunEvent> {
    let mut events: Vec<ActionRunEvent> = Vec::with_capacity(stdout_lines.len() + stderr_lines.len());
    for line in stdout_lines.iter() {
        events.push(ActionRunEvent {
            run_id: record.id.clone(),
            action_id: record.command_id.clone(),
            kind: "log".to_string(),
            stream: "stdout".to_string(),
            data: (*line).to_string(),
            status: None,
            created_at: record.started_at,
        });
    }
    for line in stderr_lines.iter() {
        events.push(ActionRunEvent {
            run_id: record.id.clone(),
            action_id: record.command_id.clone(),
            kind: "log".to_string(),
            stream: "stderr".to_string(),
            data: (*line).to_string(),
            status: None,
            created_at: record.started_at,
        });
    }
    events
}

fn build_events_from_record_skipping(
    record: &crate::db::RunRecord,
    stdout_lines: &[&str],
    stderr_lines: &[&str],
    skip: usize,
    take: usize,
) -> Vec<ActionRunEvent> {
    let mut events: Vec<ActionRunEvent> = Vec::with_capacity(take);
    let mut cursor = 0usize;
    let end = skip.saturating_add(take);
    for line in stdout_lines.iter() {
        if cursor >= end {
            break;
        }
        if cursor >= skip {
            events.push(ActionRunEvent {
                run_id: record.id.clone(),
                action_id: record.command_id.clone(),
                kind: "log".to_string(),
                stream: "stdout".to_string(),
                data: (*line).to_string(),
                status: None,
                created_at: record.started_at,
            });
        }
        cursor += 1;
    }
    for line in stderr_lines.iter() {
        if cursor >= end {
            break;
        }
        if cursor >= skip {
            events.push(ActionRunEvent {
                run_id: record.id.clone(),
                action_id: record.command_id.clone(),
                kind: "log".to_string(),
                stream: "stderr".to_string(),
                data: (*line).to_string(),
                status: None,
                created_at: record.started_at,
            });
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

        // Subscribe *before* running anything; per spec-delta, the SSE handler
        // must grab the receiver prior to emitting its snapshot frame to avoid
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
            LogRetention {
                lines: 5000,
                bytes_per_line: 64 * 1024,
                bytes_per_run: 1024 * 1024,
                list_lines: 100,
            },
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
                Ok(_) => continue,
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
        assert_eq!(LogInclusion::from_query(Some("none"), 50), LogInclusion::None);
        assert_eq!(LogInclusion::from_query(Some("FULL"), 50), LogInclusion::Full);
        assert_eq!(LogInclusion::from_query(Some("off"), 50), LogInclusion::None);
    }

    #[tokio::test]
    async fn list_respects_log_inclusion() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new(
            Database::open(&dir.path().join("db.sqlite")).unwrap(),
            LogRetention {
                lines: 100,
                bytes_per_line: 1024,
                bytes_per_run: 64 * 1024,
                list_lines: 100,
            },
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
        assert!(none[0].logs.is_none(), "None inclusion must omit logs field");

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
            LogRetention {
                lines: 100,
                bytes_per_line: 32,
                bytes_per_run: 1024 * 1024,
                list_lines: 100,
            },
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
            LogRetention {
                lines: 1000,
                bytes_per_line: 1024 * 1024,
                bytes_per_run: 64, // very small to force eviction
                list_lines: 100,
            },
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
        let snap = manager.get(&started.meta.id, LogInclusion::Full).await.unwrap();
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
            LogRetention {
                lines: 100,
                bytes_per_line: 64 * 1024,
                bytes_per_run: 1024 * 1024,
                list_lines: 100,
            },
        );
        let started = manager
            .run(action("echo done"), ActionRunRequest::default())
            .await
            .unwrap();
        let id = started.meta.id.clone();
        let _ = wait_for_status(&manager, &id, ActionRunStatus::Exited).await;

        // `wait_for_status` returns once `get` reports a terminal status, but
        // `spawn_waiter` releases the in-memory entry slightly later (after
        // the SQLite `finish_run` write and the SSE terminal event). Poll a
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
            LogRetention {
                lines: 100,
                bytes_per_line: 64 * 1024,
                bytes_per_run: 1024 * 1024,
                list_lines: 100,
            },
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
