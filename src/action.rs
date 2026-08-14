use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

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

#[derive(Clone)]
pub struct ActionRunManager {
    runs: Arc<RwLock<HashMap<String, Arc<ManagedActionRun>>>>,
    active_by_action: Arc<RwLock<HashMap<String, String>>>,
    terminal_log_lines: Arc<AtomicUsize>,
    db: Database,
    /// Global event bus: every state change sent to a per-run `sender` is also
    /// mirrored here so SSE handlers can subscribe to *all* runs at once.
    all_sender: broadcast::Sender<ActionRunEvent>,
    /// Optional sender for the runs-history SSE stream. Tests that don't need
    /// this bus pass `None` (or use the existing 2-arg constructor).
    runs_sender: Option<broadcast::Sender<crate::runs_event::RunsEvent>>,
}

struct ManagedActionRun {
    meta: RwLock<ActionRunMeta>,
    logs: Mutex<VecDeque<ActionRunEvent>>,
    terminal_log_lines: Arc<AtomicUsize>,
    stdout: Mutex<String>,
    stderr: Mutex<String>,
    stop_tx: Mutex<Option<oneshot::Sender<()>>>,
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
}

impl ActionRunStatus {
    pub fn is_terminal(&self) -> bool {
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
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionRunSnapshot {
    #[serde(flatten)]
    pub meta: ActionRunMeta,
    pub logs: Vec<ActionRunEvent>,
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
    pub fn new(db: Database, terminal_log_lines: usize) -> Self {
        let (all_sender, _) = broadcast::channel(1024);
        Self {
            runs: Arc::new(RwLock::new(HashMap::new())),
            active_by_action: Arc::new(RwLock::new(HashMap::new())),
            terminal_log_lines: Arc::new(AtomicUsize::new(terminal_log_lines)),
            db,
            all_sender,
            runs_sender: None,
        }
    }

    /// Construct an `ActionRunManager` that also publishes lifecycle events
    /// onto the runs-history broadcast bus. Used by the production app state
    /// to wire `/api/runs/stream`; tests keep using `new` to avoid the dep.
    pub fn with_runs_sender(
        db: Database,
        terminal_log_lines: usize,
        runs_sender: broadcast::Sender<crate::runs_event::RunsEvent>,
    ) -> Self {
        let mut manager = Self::new(db, terminal_log_lines);
        manager.runs_sender = Some(runs_sender);
        manager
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

    pub async fn set_terminal_log_lines(&self, terminal_log_lines: usize) {
        self.terminal_log_lines
            .store(terminal_log_lines, Ordering::Relaxed);
        let runs = self.runs.read().await.values().cloned().collect::<Vec<_>>();
        for run in runs {
            let mut logs = run.logs.lock().await;
            while logs.len() > terminal_log_lines {
                logs.pop_front();
            }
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
                    return Ok(snapshot(&existing).await);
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
            }),
            logs: Mutex::new(VecDeque::new()),
            terminal_log_lines: Arc::clone(&self.terminal_log_lines),
            stdout: Mutex::new(String::new()),
            stderr: Mutex::new(String::new()),
            stop_tx: Mutex::new(Some(stop_tx)),
            sender,
            all_sender: self.all_sender.clone(),
            runs_sender: self.runs_sender.clone(),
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
        if let Err(err) =
            self.db
                .insert_started_run(&started_response, &action.name, &action.group, started_at)
        {
            let _ = child.kill().await;
            return Err(err).context("persisting started action run");
        }

        self.runs
            .write()
            .await
            .insert(run_id.clone(), Arc::clone(&run));
        self.active_by_action
            .write()
            .await
            .insert(action.id.clone(), run_id.clone());

        let stdout_task = spawn_reader(Arc::clone(&run), self.db.clone(), "stdout", stdout);
        let stderr_task = spawn_reader(Arc::clone(&run), self.db.clone(), "stderr", stderr);
        spawn_waiter(
            Arc::clone(&run),
            child,
            stop_rx,
            stdout_task,
            stderr_task,
            self.db.clone(),
            Arc::clone(&self.active_by_action),
        );

        Ok(snapshot(&run).await)
    }

    pub async fn list(&self) -> Vec<ActionRunSnapshot> {
        let runs = self.runs.read().await;
        let mut snapshots = Vec::new();
        for run in runs.values() {
            snapshots.push(snapshot(run).await);
        }
        snapshots.sort_by(|a, b| b.meta.started_at.cmp(&a.meta.started_at));
        snapshots
    }

    pub async fn get(&self, run_id: &str) -> anyhow::Result<ActionRunSnapshot> {
        let run = self
            .runs
            .read()
            .await
            .get(run_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown action run `{run_id}`"))?;
        Ok(snapshot(&run).await)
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
        Ok(snapshot(&run).await)
    }

    pub async fn clear_logs(&self, run_id: &str) -> anyhow::Result<ActionRunSnapshot> {
        let run = self
            .runs
            .read()
            .await
            .get(run_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown action run `{run_id}`"))?;
        run.logs.lock().await.clear();
        run.stdout.lock().await.clear();
        run.stderr.lock().await.clear();
        Ok(snapshot(&run).await)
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
}

fn spawn_reader<R>(
    run: Arc<ManagedActionRun>,
    db: Database,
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
                    persist_output(&run, &db).await;
                    push_event(&run, stream, line, None).await;
                }
                Ok(None) => break,
                Err(err) => {
                    {
                        let mut stderr = run.stderr.lock().await;
                        stderr.push_str(&err.to_string());
                        stderr.push('\n');
                    }
                    persist_output(&run, &db).await;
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
        let mut active = active_by_action.write().await;
        if active.get(&meta.action_id) == Some(&meta.id) {
            active.remove(&meta.action_id);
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
    });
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
    let stdout = run.stdout.lock().await.clone();
    let stderr = run.stderr.lock().await.clone();
    let parsed = parser::parse_output(&crate::config::ParserDefinition::Raw, &stdout)
        .unwrap_or_else(|_| serde_json::json!({ "type": "raw", "text": stdout }));
    let status = meta.exit_code.unwrap_or(-1);
    let state = match meta.status {
        ActionRunStatus::Running => "running",
        ActionRunStatus::Exited => "exited",
        ActionRunStatus::Failed => "failed",
        ActionRunStatus::Stopped => "stopped",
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
    let _ = db.finish_run(&response, state, meta.finished_at.unwrap_or_else(Utc::now));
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
        };
        record.trim_logs(run.terminal_log_lines.load(Ordering::Relaxed));
        let _ = sender.send(crate::runs_event::RunsEvent::Added(record));
    }
}

async fn persist_output(run: &Arc<ManagedActionRun>, db: &Database) {
    let id = run.meta.read().await.id.clone();
    let stdout = run.stdout.lock().await.clone();
    let stderr = run.stderr.lock().await.clone();
    let parsed = parser::parse_output(&crate::config::ParserDefinition::Raw, &stdout)
        .unwrap_or_else(|_| serde_json::json!({ "type": "raw", "text": stdout }));
    let _ = db.update_run_output(&id, &stdout, &stderr, &parsed);
}

async fn push_event(
    run: &Arc<ManagedActionRun>,
    stream: &str,
    data: String,
    status: Option<ActionRunStatus>,
) {
    let meta = run.meta.read().await;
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
        let mut logs = run.logs.lock().await;
        logs.push_back(event.clone());
        while logs.len() > terminal_log_lines {
            logs.pop_front();
        }
    }
    let _ = run.sender.send(event.clone());
    // Mirror the event on the global bus so subscribers listening to *all* runs
    // see it too. Both channels are independent `broadcast::Sender`s backed by
    // cheap `Arc`s, so the double `send` is O(1).
    let _ = run.all_sender.send(event);
}

async fn snapshot(run: &Arc<ManagedActionRun>) -> ActionRunSnapshot {
    ActionRunSnapshot {
        meta: run.meta.read().await.clone(),
        logs: run.logs.lock().await.iter().cloned().collect(),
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
        let manager = ActionRunManager::new(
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
        assert!(finished.logs.iter().any(|event| event.data == "hello"));
    }

    #[tokio::test]
    async fn stops_running_action() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new(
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
        let manager = ActionRunManager::new(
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
            let snapshot = manager.get(run_id).await.unwrap();
            if snapshot.meta.status == status {
                return snapshot;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        manager.get(run_id).await.unwrap()
    }

    #[tokio::test]
    async fn subscribe_all_receives_status_events_for_every_run() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ActionRunManager::new(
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
        let manager = ActionRunManager::with_runs_sender(db.clone(), 5000, runs.sender_clone());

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
}
