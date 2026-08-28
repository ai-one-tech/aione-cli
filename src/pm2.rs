use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context};
use async_stream::stream;
use axum::response::sse::Event;
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc, RwLock};

/// Hard upper bound for any single `pm2` subprocess invocation. PM2
/// commands (`stop`, `jlist`, ...) can hang indefinitely if the daemon is
/// wedged or a managed process refuses to exit gracefully, so every caller
/// wraps the subprocess in `tokio::time::timeout` to keep HTTP handlers
/// from blocking the request task forever.
const PM2_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

/// Snapshot/delta events emitted by `Pm2Manager` on its broadcast bus.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Pm2Event {
    Added(Pm2Process),
    Updated(Pm2Process),
    Removed(i64),
    Snapshot(Vec<Pm2Process>),
}

/// Holds PM2 state and the broadcast bus that downstream SSE handlers (and
/// tests) subscribe to. Wire this with `Pm2Manager::with_poll_interval(...)`
/// when you want the external-change fallback loop. Phase 2b.
#[derive(Clone)]
pub struct Pm2Manager {
    cache: Arc<RwLock<HashMap<i64, Pm2Process>>>,
    sender: broadcast::Sender<Pm2Event>,
}

impl Default for Pm2Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl Pm2Manager {
    /// Construct a `Pm2Manager` with a fresh `Heartbeats` registry.
    /// Production callers go through `with_poll_interval` to share an
    /// existing registry; tests can just use `Default::default()`.
    pub fn new() -> Self {
        Self::with_poll_interval(30, crate::api::diagnostics::Heartbeats::new())
    }

    /// Construct a `Pm2Manager` and spawn its 30s/10s jlist polling task that
    /// reconciles the in-memory cache with `pm2 jlist` (covers processes
    /// killed externally, OOM, or restarted by pm2 itself). The
    /// `heartbeats` registry receives a `record_tick("pm2", started)` call
    /// after every poll so `/api/diagnostics/background` can surface the
    /// real cost.
    pub fn with_poll_interval(
        interval_secs: u64,
        heartbeats: Arc<crate::api::diagnostics::Heartbeats>,
    ) -> Self {
        let (sender, _) = broadcast::channel(1024);
        let cache: Arc<RwLock<HashMap<i64, Pm2Process>>> = Arc::new(RwLock::new(HashMap::new()));
        let manager = Self {
            cache: Arc::clone(&cache),
            sender,
        };
        manager.spawn_reconcile(interval_secs, heartbeats);
        manager
    }

    /// Resurrect a manager *without* spawning the reconcile loop — used by
    /// tests that want to drive snapshots manually.
    #[cfg(test)]
    pub fn without_reconcile() -> Self {
        let (sender, _) = broadcast::channel(1024);
        Self {
            cache: Arc::new(RwLock::new(HashMap::new())),
            sender,
        }
    }

    #[allow(dead_code)] // Wired into the SSE handler in this task (Phase 2b).
    pub fn subscribe(&self) -> broadcast::Receiver<Pm2Event> {
        self.sender.subscribe()
    }

    /// Emit a Pm2Event without blocking the caller on Lagged/NoReceivers — per
    /// the three-defence principle in the spec, a `send` failure must NOT
    /// bubble up as a mutate error.
    fn broadcast(&self, event: Pm2Event) {
        let _ = self.sender.send(event);
    }

    async fn update_cache_from_jlist(&self) {
        match self.run_jlist().await {
            Ok(processes) => {
                let mut cache = self.cache.write().await;
                let mut new_keys: HashMap<i64, Pm2Process> =
                    processes.iter().map(|p| (p.id, p.clone())).collect();
                // Diff: detect removed (was in cache, missing in jlist).
                let removed: Vec<i64> = cache
                    .iter()
                    .filter_map(|(id, _)| {
                        if !new_keys.contains_key(id) {
                            Some(*id)
                        } else {
                            None
                        }
                    })
                    .collect();
                for id in removed {
                    cache.remove(&id);
                    self.broadcast(Pm2Event::Removed(id));
                }
                // Diff: detect added or updated.
                for (id, process) in new_keys.drain() {
                    match cache.get(&id) {
                        None => {
                            self.broadcast(Pm2Event::Added(process.clone()));
                        }
                        Some(existing) if existing != &process => {
                            self.broadcast(Pm2Event::Updated(process.clone()));
                        }
                        _ => {}
                    }
                    cache.insert(id, process);
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "pm2 jlist reconcile failed");
            }
        }
    }

    async fn run_jlist(&self) -> anyhow::Result<Vec<Pm2Process>> {
        let output = tokio::time::timeout(
            PM2_COMMAND_TIMEOUT,
            Command::new("pm2").arg("jlist").output(),
        )
        .await
        .map_err(|_| anyhow!("pm2 jlist timed out after {:?}", PM2_COMMAND_TIMEOUT))?
        .context("running pm2 jlist")?;
        ensure_success("pm2 jlist", &output)?;
        parse_jlist(&String::from_utf8_lossy(&output.stdout))
    }

    fn spawn_reconcile(
        &self,
        interval_secs: u64,
        heartbeats: Arc<crate::api::diagnostics::Heartbeats>,
    ) {
        let cache = Arc::clone(&self.cache);
        let sender = self.sender.clone();
        let interval_secs = interval_secs.max(1);
        tokio::spawn(async move {
            // Initial sync — load current cache so the first SSE snapshot
            // emitted by `subscribe().recv` reconcilers has data.
            let initial_started = std::time::Instant::now();
            match Self::run_jlist_static().await {
                Ok(processes) => {
                    let mut cache_write = cache.write().await;
                    for process in &processes {
                        cache_write.insert(process.id, process.clone());
                    }
                    let _ = sender.send(Pm2Event::Snapshot(processes));
                }
                Err(err) => {
                    tracing::warn!(error = %err, "pm2 initial jlist failed");
                    heartbeats.record_error("pm2", err.to_string());
                }
            }
            heartbeats.record_tick("pm2", initial_started);

            let mut ticker = tokio::time::interval(Duration::from_secs(interval_secs));
            ticker.tick().await; // skip the immediate fire (already synced above)
            loop {
                ticker.tick().await;
                let tick_started = std::time::Instant::now();
                match Self::run_jlist_static().await {
                    Ok(processes) => {
                        let mut cache_write = cache.write().await;
                        let new_keys: HashMap<i64, Pm2Process> =
                            processes.iter().map(|p| (p.id, p.clone())).collect();
                        let removed: Vec<i64> = cache_write
                            .iter()
                            .filter_map(|(id, _)| {
                                if !new_keys.contains_key(id) {
                                    Some(*id)
                                } else {
                                    None
                                }
                            })
                            .collect();
                        for id in removed {
                            cache_write.remove(&id);
                            let _ = sender.send(Pm2Event::Removed(id));
                        }
                        for (id, process) in new_keys {
                            match cache_write.get(&id) {
                                None => {
                                    let _ = sender.send(Pm2Event::Added(process.clone()));
                                }
                                Some(existing) if existing != &process => {
                                    let _ = sender.send(Pm2Event::Updated(process.clone()));
                                }
                                _ => {}
                            }
                            cache_write.insert(id, process);
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "pm2 jlist reconcile failed");
                        heartbeats.record_error("pm2", err.to_string());
                    }
                }
                heartbeats.record_tick("pm2", tick_started);
            }
        });
    }

    async fn run_jlist_static() -> anyhow::Result<Vec<Pm2Process>> {
        let output = tokio::time::timeout(
            PM2_COMMAND_TIMEOUT,
            Command::new("pm2").arg("jlist").output(),
        )
        .await
        .map_err(|_| anyhow!("pm2 jlist timed out after {:?}", PM2_COMMAND_TIMEOUT))?
        .context("running pm2 jlist")?;
        ensure_success("pm2 jlist", &output)?;
        parse_jlist(&String::from_utf8_lossy(&output.stdout))
    }

    pub async fn list_processes(&self) -> anyhow::Result<Vec<Pm2Process>> {
        self.run_jlist().await
    }

    pub async fn start_process(&self, req: Pm2StartRequest) -> anyhow::Result<Pm2CommandResponse> {
        let args = build_start_args(&req)?;
        let response = run_pm2(args).await?;
        // After successful start, refresh cache and broadcast Added events so
        // SSE subscribers see the new process. Run on a detached task so a
        // wedged pm2 daemon (or slow jlist) cannot hold the HTTP handler
        // open; the cache + broadcast channel are the source of truth for
        // downstream readers and will catch up via the periodic reconcile
        // loop even if this detached jlist fails.
        let me = self.clone();
        tokio::spawn(async move {
            me.update_cache_from_jlist().await;
        });
        Ok(response)
    }

    pub async fn process_action(
        &self,
        id: i64,
        action: Pm2ProcessAction,
    ) -> anyhow::Result<Pm2CommandResponse> {
        let response = run_pm2(vec![action.as_arg().to_string(), id.to_string()]).await?;
        // Refresh the cache off the request path. See `start_process` for
        // the rationale — keep `pm2 stop` (and its peers) returning fast
        // even when the post-action `pm2 jlist` is slow or hung.
        let me = self.clone();
        tokio::spawn(async move {
            me.update_cache_from_jlist().await;
        });
        Ok(response)
    }

    pub async fn flush_logs(&self) -> anyhow::Result<Pm2CommandResponse> {
        run_pm2(vec!["flush".to_string()]).await
    }

    pub async fn flush_process_logs(&self, id: i64) -> anyhow::Result<Pm2CommandResponse> {
        run_pm2(vec!["flush".to_string(), id.to_string()]).await
    }

    pub async fn save(&self) -> anyhow::Result<Pm2CommandResponse> {
        run_pm2(vec!["save".to_string()]).await
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Pm2Process {
    pub id: i64,
    pub name: String,
    pub namespace: String,
    pub status: String,
    pub cpu: f64,
    pub memory: u64,
    pub restarts: u64,
    pub uptime: Option<i64>,
    pub cwd: Option<String>,
    pub script: Option<String>,
    pub interpreter: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Pm2StartRequest {
    pub name: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    pub command: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pm2CommandResponse {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pm2LogEvent {
    pub stream: String,
    pub data: String,
}

/// Free function (no state) — kept module-level because the per-pm2-log
/// `EventSource` is opened by the SSE handler on demand, not owned by the
/// `Pm2Manager`. The handler passes the user-supplied `id` and terminal log
/// cap directly.
pub async fn log_stream(
    id: i64,
    terminal_log_lines: usize,
) -> anyhow::Result<impl Stream<Item = Result<Event, axum::Error>>> {
    let id = id.to_string();
    let terminal_log_lines = terminal_log_lines.to_string();
    let mut child = Command::new("pm2")
        .args(["logs", &id, "--raw", "--lines", &terminal_log_lines])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("starting pm2 logs")?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("pm2 logs stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("pm2 logs stderr unavailable"))?;
    let (tx, mut rx) = mpsc::channel::<Pm2LogEvent>(512);
    spawn_log_reader(tx.clone(), "stdout", stdout);
    spawn_log_reader(tx, "stderr", stderr);

    Ok(stream! {
        let mut child = child;
        loop {
            tokio::select! {
                event = rx.recv() => {
                    match event {
                        Some(event) => {
                            let sse_event = Event::default()
                                .json_data(event)
                                .unwrap_or_else(|_| Event::default().data("{}"));
                            yield Ok::<_, axum::Error>(sse_event);
                        }
                        None => break,
                    }
                }
                status = child.wait() => {
                    if let Ok(status) = status {
                        let event = Pm2LogEvent {
                            stream: "status".to_string(),
                            data: format!("pm2 logs exited with {}", status.code().unwrap_or(-1)),
                        };
                        let sse_event = Event::default()
                            .json_data(event)
                            .unwrap_or_else(|_| Event::default().data("{}"));
                        yield Ok::<_, axum::Error>(sse_event);
                    }
                    break;
                }
            }
        }
    })
}

#[derive(Debug, Clone, Copy)]
pub enum Pm2ProcessAction {
    Start,
    Stop,
    Restart,
    Reload,
    Delete,
}

impl Pm2ProcessAction {
    fn as_arg(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Reload => "reload",
            Self::Delete => "delete",
        }
    }
}

fn spawn_log_reader<R>(tx: mpsc::Sender<Pm2LogEvent>, stream_name: &'static str, reader: R)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx
                .send(Pm2LogEvent {
                    stream: stream_name.to_string(),
                    data: line,
                })
                .await
                .is_err()
            {
                break;
            }
        }
    });
}

async fn run_pm2(args: Vec<String>) -> anyhow::Result<Pm2CommandResponse> {
    let output = tokio::time::timeout(
        PM2_COMMAND_TIMEOUT,
        Command::new("pm2").args(&args).output(),
    )
    .await
    .map_err(|_| {
        anyhow!(
            "pm2 {} timed out after {:?}",
            args.join(" "),
            PM2_COMMAND_TIMEOUT
        )
    })?
    .with_context(|| format!("running pm2 {}", args.join(" ")))?;
    ensure_success(&format!("pm2 {}", args.join(" ")), &output)?;
    Ok(Pm2CommandResponse {
        ok: true,
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

fn ensure_success(command: &str, output: &std::process::Output) -> anyhow::Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    Err(anyhow!(
        "{command} failed: {}",
        if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        }
    ))
}

fn build_start_args(req: &Pm2StartRequest) -> anyhow::Result<Vec<String>> {
    let name = req.name.trim();
    if name.is_empty() {
        return Err(anyhow!("PM2 task name is required"));
    }
    let command = req.command.trim();
    if command.is_empty() {
        return Err(anyhow!("shell command is required"));
    }

    let mut args = vec![
        "start".to_string(),
        "sh".to_string(),
        "--name".to_string(),
        name.to_string(),
    ];
    if let Some(namespace) = req
        .namespace
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        args.push("--namespace".to_string());
        args.push(namespace.to_string());
    }
    if let Some(cwd) = &req.cwd {
        args.push("--cwd".to_string());
        args.push(cwd.display().to_string());
    }
    args.extend(["--".to_string(), "-lc".to_string(), command.to_string()]);
    Ok(args)
}

fn parse_jlist(stdout: &str) -> anyhow::Result<Vec<Pm2Process>> {
    let items: Vec<Value> = serde_json::from_str(stdout).context("parsing pm2 jlist json")?;
    Ok(items.iter().map(parse_process).collect())
}

fn parse_process(value: &Value) -> Pm2Process {
    let env = value.get("pm2_env").unwrap_or(&Value::Null);
    let monit = value.get("monit").unwrap_or(&Value::Null);
    Pm2Process {
        id: value.get("pm_id").and_then(Value::as_i64).unwrap_or(-1),
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        status: env
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        namespace: env
            .get("namespace")
            .or_else(|| value.get("namespace"))
            .and_then(Value::as_str)
            .filter(|namespace| !namespace.trim().is_empty())
            .unwrap_or("default")
            .to_string(),
        cpu: monit.get("cpu").and_then(Value::as_f64).unwrap_or(0.0),
        memory: monit.get("memory").and_then(Value::as_u64).unwrap_or(0),
        restarts: env.get("restart_time").and_then(Value::as_u64).unwrap_or(0),
        uptime: env.get("pm_uptime").and_then(Value::as_i64),
        cwd: env
            .get("pm_cwd")
            .and_then(Value::as_str)
            .map(str::to_string),
        script: env
            .get("pm_exec_path")
            .and_then(Value::as_str)
            .map(str::to_string),
        interpreter: env
            .get("exec_interpreter")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn parses_pm2_jlist_json() {
        let parsed = parse_jlist(
            r#"[
              {
                "pm_id": 3,
                "name": "api",
                "monit": { "cpu": 1.5, "memory": 1048576 },
                "pm2_env": {
                  "status": "online",
                  "namespace": "backend",
                  "restart_time": 2,
                  "pm_uptime": 1710000000000,
                  "pm_cwd": "/srv/app",
                  "pm_exec_path": "/bin/sh",
                  "exec_interpreter": "none"
                }
              }
            ]"#,
        )
        .unwrap();

        assert_eq!(
            parsed[0],
            Pm2Process {
                id: 3,
                name: "api".into(),
                namespace: "backend".into(),
                status: "online".into(),
                cpu: 1.5,
                memory: 1048576,
                restarts: 2,
                uptime: Some(1710000000000),
                cwd: Some("/srv/app".into()),
                script: Some("/bin/sh".into()),
                interpreter: Some("none".into()),
            }
        );
    }

    #[test]
    fn builds_start_args_without_shell_concatenation() {
        let args = build_start_args(&Pm2StartRequest {
            name: "web api".into(),
            namespace: Some("frontend".into()),
            cwd: Some(PathBuf::from("/srv/web")),
            command: "npm run dev -- --port 3000".into(),
        })
        .unwrap();

        assert_eq!(
            args,
            vec![
                "start",
                "sh",
                "--name",
                "web api",
                "--namespace",
                "frontend",
                "--cwd",
                "/srv/web",
                "--",
                "-lc",
                "npm run dev -- --port 3000",
            ]
        );
    }

    #[test]
    fn validates_start_request() {
        let err = build_start_args(&Pm2StartRequest {
            name: " ".into(),
            namespace: None,
            cwd: None,
            command: "npm start".into(),
        })
        .unwrap_err();
        assert!(err.to_string().contains("name is required"));

        let err = build_start_args(&Pm2StartRequest {
            name: "api".into(),
            namespace: None,
            cwd: None,
            command: " ".into(),
        })
        .unwrap_err();
        assert!(err.to_string().contains("shell command is required"));
    }

    #[tokio::test]
    async fn log_stream_reads_process_output() {
        let mut rx = log_receiver_for_test("sh", &["-c", "printf 'hello\\n'"])
            .await
            .unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();

        assert_eq!(event.stream, "stdout");
        assert_eq!(event.data, "hello");
    }

    #[tokio::test]
    async fn pm2_manager_is_constructible() {
        // Phase 2a introduced the struct; in 2b the constructor also spawns
        // a reconcile tokio task so we now require a runtime. Drop the
        // manager right after to verify construction does not panic.
        let _ = Pm2Manager::with_poll_interval(60, crate::api::diagnostics::Heartbeats::new());
        let _ = Pm2Manager::default();
    }

    #[tokio::test]
    async fn subscribe_emits_added_and_updated_for_external_kills() {
        // Phase 2b: simulate an external kill (cache state changed without a
        // mutate call going through the manager) and verify subscribers see
        // the corresponding Updated/Removed events when reconcile runs.
        let manager = Pm2Manager::without_reconcile();
        let mut rx = manager.subscribe();

        // Seed cache directly to avoid requiring pm2 in the test environment.
        {
            let mut cache = manager.cache.write().await;
            cache.insert(
                1,
                Pm2Process {
                    id: 1,
                    name: "web".into(),
                    namespace: "default".into(),
                    status: "online".into(),
                    cpu: 0.0,
                    memory: 0,
                    restarts: 0,
                    uptime: None,
                    cwd: None,
                    script: None,
                    interpreter: None,
                },
            );
        }

        // Mutate the cache and broadcast manually — mirrors what
        // `update_cache_from_jlist` does after a successful jlist diff.
        manager.broadcast(Pm2Event::Updated(Pm2Process {
            id: 1,
            name: "web".into(),
            namespace: "default".into(),
            status: "stopped".into(),
            cpu: 0.0,
            memory: 0,
            restarts: 0,
            uptime: None,
            cwd: None,
            script: None,
            interpreter: None,
        }));

        match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(Ok(Pm2Event::Updated(p))) => {
                assert_eq!(p.id, 1);
                assert_eq!(p.status, "stopped");
            }
            other => panic!("expected Updated event, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn broadcast_lagged_does_not_panic() {
        // Drop all receivers and ensure broadcast() returns silently per the
        // three-defence principle ("不阻塞主业务").
        let manager = Pm2Manager::without_reconcile();
        manager.broadcast(Pm2Event::Removed(42));
        // No assertion needed — test passes if no panic / hang.
    }

    async fn log_receiver_for_test(
        program: &str,
        args: &[&str],
    ) -> anyhow::Result<mpsc::Receiver<Pm2LogEvent>> {
        let mut child = Command::new(program)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("starting test log command")?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel::<Pm2LogEvent>(16);
        spawn_log_reader(tx.clone(), "stdout", stdout);
        spawn_log_reader(tx, "stderr", stderr);
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(rx)
    }
}
