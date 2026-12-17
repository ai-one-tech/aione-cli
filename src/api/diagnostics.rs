//! Runtime diagnostics: per-task heartbeat registry and ring buffer sampling.
//!
//! The handlers (`snapshot_handler` / `history_handler` / `background_handler`)
//! are wired into the public router in `crate::api::router` and back the
//! `GET /api/diagnostics*` endpoint family.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::api::AppState;
use axum::extract::{Query, State};
use axum::Json;

/// Per-task tick statistics surfaced by `/api/diagnostics/background`.
/// Fields are deliberately flat so JSON consumers can pick what they need.
#[derive(Debug, Clone)]
pub struct BackgroundTaskStats {
    pub name: String,
    pub tick_count: u64,
    pub total_cpu_ms: u64,
    pub avg_tick_ms: f64,
    pub recent_10_ticks_ms: Vec<u64>,
    pub interval_secs: u64,
    pub last_tick_unix_ms: u64,
    pub last_tick_duration_ms: u64,
    pub last_error: Option<String>,
}

impl BackgroundTaskStats {
    pub fn new(name: &'static str, interval_secs: u64) -> Self {
        Self {
            name: name.to_string(),
            tick_count: 0,
            total_cpu_ms: 0,
            avg_tick_ms: 0.0,
            recent_10_ticks_ms: Vec::with_capacity(10),
            interval_secs,
            last_tick_unix_ms: 0,
            last_tick_duration_ms: 0,
            last_error: None,
        }
    }

    /// Record a completed tick that started at `started` and ended now.
    pub fn record_tick(&mut self, started: Instant) {
        let elapsed_ms = started.elapsed().as_millis() as u64;
        self.tick_count += 1;
        self.total_cpu_ms += elapsed_ms;
        self.avg_tick_ms = self.total_cpu_ms as f64 / self.tick_count as f64;
        if self.recent_10_ticks_ms.len() == 10 {
            self.recent_10_ticks_ms.remove(0);
        }
        self.recent_10_ticks_ms.push(elapsed_ms);
        self.last_tick_duration_ms = elapsed_ms;
        self.last_tick_unix_ms = unix_now_ms();
        self.last_error = None;
    }

    pub fn record_error(&mut self, err: impl Into<String>) {
        self.last_error = Some(err.into());
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Centralized heartbeat registry, shared via `Arc<Heartbeats>` from
/// `AppStateInner::heartbeats`. Each background task registers itself at
/// startup and calls `record_tick` after every polling cycle.
pub struct Heartbeats {
    map: Mutex<HashMap<&'static str, BackgroundTaskStats>>,
}

impl Heartbeats {
    pub fn new() -> Arc<Self> {
        let h = Arc::new(Self {
            map: Mutex::new(HashMap::new()),
        });
        // Pre-register the five tasks we track so they show up in the
        // snapshot even before their first tick.
        for (name, interval) in [
            ("cleanup", 3600u64),
            ("probe", 30),
            ("pm2", 30),
            ("term_grid", 10),
            ("sampler", 5),
        ] {
            h.map
                .lock()
                .unwrap()
                .insert(name, BackgroundTaskStats::new(name, interval));
        }
        h
    }

    /// Record a successful tick for the named task that started at
    /// `started`. No-op if the task was never registered.
    pub fn record_tick(&self, name: &'static str, started: Instant) {
        let mut map = self.map.lock().unwrap();
        if let Some(stats) = map.get_mut(name) {
            stats.record_tick(started);
        }
    }

    /// Record the most recent error for the named task without bumping
    /// the tick counter. Used by tasks that retry on the next pass.
    pub fn record_error(&self, name: &'static str, err: impl Into<String>) {
        let mut map = self.map.lock().unwrap();
        if let Some(stats) = map.get_mut(name) {
            stats.record_error(err);
        }
    }

    /// Snapshot of every registered task's stats, sorted by
    /// `total_cpu_ms` descending so the most expensive task comes first.
    pub fn snapshot(&self) -> Vec<BackgroundTaskStats> {
        let mut out: Vec<BackgroundTaskStats> =
            self.map.lock().unwrap().values().cloned().collect();
        out.sort_by(|a, b| b.total_cpu_ms.cmp(&a.total_cpu_ms));
        out
    }

    /// Compact heartbeat view for the `/api/diagnostics` snapshot payload.
    pub fn heartbeats_summary(&self) -> Vec<HeartbeatSummary> {
        let map = self.map.lock().unwrap();
        map.values()
            .map(|s| HeartbeatSummary {
                name: s.name.to_string(),
                last_tick_unix_ms: s.last_tick_unix_ms,
                interval_secs: s.interval_secs,
            })
            .collect()
    }

    /// Convenience for callers that want a `Vec` view of the last
    /// N ticks for a single task.
    #[allow(dead_code)]
    pub fn recent_ticks(&self, name: &str) -> Option<Vec<u64>> {
        self.map
            .lock()
            .unwrap()
            .get(name)
            .map(|s| s.recent_10_ticks_ms.clone())
    }

    pub fn _unused_marker(&self) {
        // keep `Duration`/`Instant` imports used even when no other method
        // touches them; helps avoid dead-import warnings under aggressive
        // lint configs.
        let _: Duration = Duration::from_secs(0);
        let _ = Instant::now();
    }
}

/// Lightweight `(name, last_tick_unix_ms, interval_secs)` projection
/// included in the main `/api/diagnostics` snapshot under
/// `background_heartbeats` as a `BTreeMap<name, HeartbeatSummary>`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HeartbeatSummary {
    pub name: String,
    pub last_tick_unix_ms: u64,
    pub interval_secs: u64,
}

// -------------------------------------------------------------------------
// Snapshot structures (`/api/diagnostics`)
// -------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProcessInfo {
    pub pid: Option<u32>,
    pub parent_pid: Option<u32>,
    pub command: Option<String>,
    pub started_at_unix_ms: Option<u64>,
    pub uptime_secs: Option<u64>,
    pub rss_bytes: Option<u64>,
    pub vsz_bytes: Option<u64>,
    pub threads: Option<u32>,
    pub open_fds: Option<u32>,
    pub cpu_user_secs: Option<f64>,
    pub cpu_system_secs: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MemoryMapEntry {
    pub label: String,
    pub bytes: u64,
    pub percent_of_rss: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MemoryInfo {
    pub rss_bytes: Option<u64>,
    pub vsz_bytes: Option<u64>,
    pub vm_data_bytes: Option<u64>,
    pub maps: Vec<MemoryMapEntry>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CpuInfo {
    pub usage_percent: f64,
    pub usage_method: String,
    pub total_secs: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TokioRuntimeInfo {
    pub worker_count: u64,
    pub num_alive_tasks: u64,
    pub blocking_queue_depth: u64,
    pub blocking_threads: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiagnosticsConfig {
    pub workers: u32,
    pub sample_interval_secs: u64,
    pub history_capacity: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiagnosticsSnapshot {
    pub process: ProcessInfo,
    pub memory: MemoryInfo,
    pub cpu: CpuInfo,
    pub tokio: TokioRuntimeInfo,
    pub background_heartbeats: std::collections::BTreeMap<String, HeartbeatSummary>,
    pub config: DiagnosticsConfig,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HistorySnapshot {
    pub interval_secs: u64,
    pub capacity: usize,
    pub samples: Vec<crate::runtime::sampler::Sample>,
}

// -------------------------------------------------------------------------
// Cached state shared between handlers (CPU sampling needs a "previous
// sample" to compute usage).
// -------------------------------------------------------------------------

static CPU_PREV: OnceLock<std::sync::Mutex<Option<(Instant, f64)>>> = OnceLock::new();

fn cpu_prev_cell() -> &'static std::sync::Mutex<Option<(Instant, f64)>> {
    CPU_PREV.get_or_init(|| std::sync::Mutex::new(None))
}

/// Public re-export of CPU-usage sampling so the sampler (and tests) can
/// call into the same logic that backs the snapshot endpoint. Returns the
/// instantaneous CPU usage in `[0.0, 100.0]` for the current process.
pub fn collect_cpu_usage() -> Option<f64> {
    let (utime, stime, _started_unix) = read_proc_stat()?;
    let total_clock_ticks = utime + stime;
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let cell = cpu_prev_cell();
    let mut guard = cell.lock().unwrap();
    if let Some((prev_inst, prev_total)) = *guard {
        let dt_inst = prev_inst.elapsed().as_secs_f64();
        if dt_inst < 0.2 {
            // Throttle to 200 ms so a busy handler does not become a
            // sampling hotspot.
            return Some(prev_total);
        }
        // `clock_ticks` is in clock-ticks (USER_HZ on Linux, usually
        // 100). Without SC_CLK_TCK we approximate as 100 ticks/sec.
        let dt_ticks = total_clock_ticks - prev_total;
        let usage = (dt_ticks / 100.0 / dt_inst) * 100.0;
        let clamped = usage.clamp(0.0, 100.0 * num_cpus_logical() as f64);
        *guard = Some((Instant::now(), total_clock_ticks));
        let _ = wall;
        return Some(clamped);
    }
    *guard = Some((Instant::now(), total_clock_ticks));
    Some(0.0)
}

fn num_cpus_logical() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
}

/// Parse `/proc/self/stat` returning (utime, stime, started_unix_seconds)
/// or `None` on non-Linux / parse failure.
fn read_proc_stat() -> Option<(f64, f64, u64)> {
    let content = std::fs::read_to_string("/proc/self/stat").ok()?;
    // `/proc/self/stat` has the form `pid (comm) state ...`. The comm
    // field can contain spaces and parens, so find the LAST `)`.
    let after_comm = content.rfind(')')? + 1;
    let rest = &content[after_comm..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // Field 12 (1-based) is utime, 13 is stime, 22 is starttime in
    // clock ticks since boot. After we strip the comm part, indices
    // shift by -3 (pid + comm + state are gone).
    if fields.len() < 17 {
        return None;
    }
    let utime: f64 = fields[11].parse().ok()?;
    let stime: f64 = fields[12].parse().ok()?;
    Some((utime, stime, 0))
}

// -------------------------------------------------------------------------
// Collection helpers (each may fail gracefully)
// -------------------------------------------------------------------------

pub fn collect_process() -> ProcessInfo {
    let pid = std::process::id();
    let parent_pid = read_parent_pid();
    let command = read_command_line();
    let started_at_unix_ms = read_started_at_unix_ms();
    let uptime_secs = started_at_unix_ms.map(|t| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        now.saturating_sub(t) / 1000
    });
    let (rss_bytes, vsz_bytes, threads, open_fds, cpu_user_secs, cpu_system_secs) =
        read_proc_status();
    ProcessInfo {
        pid: Some(pid),
        parent_pid,
        command,
        started_at_unix_ms,
        uptime_secs,
        rss_bytes,
        vsz_bytes,
        threads,
        open_fds,
        cpu_user_secs,
        cpu_system_secs,
    }
}

fn read_parent_pid() -> Option<u32> {
    let content = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("PPid:") {
            return rest.trim().parse().ok();
        }
    }
    None
}

fn read_command_line() -> Option<String> {
    let content = std::fs::read_to_string("/proc/self/cmdline").ok()?;
    // cmdline is NUL-separated.
    Some(
        content
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn read_started_at_unix_ms() -> Option<u64> {
    // /proc/self/stat field 22 (starttime) is in clock ticks since boot.
    // Without SC_CLK_TCK we approximate 100 ticks/sec.
    let content = std::fs::read_to_string("/proc/self/stat").ok()?;
    let after_comm = content.rfind(')')? + 1;
    let rest = &content[after_comm..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let starttime_ticks: f64 = fields.get(19)?.parse().ok()?;
    let uptime_secs = read_uptime_secs().unwrap_or(0.0);
    let boot_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
        - uptime_secs;
    let started = boot_unix + starttime_ticks / 100.0;
    Some((started * 1000.0) as u64)
}

fn read_uptime_secs() -> Option<f64> {
    let content = std::fs::read_to_string("/proc/uptime").ok()?;
    content.split_whitespace().next()?.parse().ok()
}

fn read_proc_status() -> (
    Option<u64>,
    Option<u64>,
    Option<u32>,
    Option<u32>,
    Option<f64>,
    Option<f64>,
) {
    let content = match std::fs::read_to_string("/proc/self/status") {
        Ok(c) => c,
        Err(_) => return (None, None, None, None, None, None),
    };
    let mut rss = None;
    let mut vsz = None;
    let mut threads = None;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss = parse_kib_value(rest);
        } else if let Some(rest) = line.strip_prefix("VmSize:") {
            vsz = parse_kib_value(rest);
        } else if let Some(rest) = line.strip_prefix("Threads:") {
            threads = rest.trim().parse().ok();
        }
    }
    let open_fds = read_open_fds();
    let (user, system) = read_cpu_times().unwrap_or((None, None));
    (rss, vsz, threads, open_fds, user, system)
}

fn parse_kib_value(rest: &str) -> Option<u64> {
    let mut parts = rest.split_whitespace();
    let value: u64 = parts.next()?.parse().ok()?;
    let unit = parts.next().unwrap_or("KiB");
    let multiplier: u64 = match unit {
        "KiB" | "kB" => 1024,
        "MiB" | "MB" => 1024 * 1024,
        "GiB" | "GB" => 1024 * 1024 * 1024,
        _ => 1,
    };
    Some(value * multiplier)
}

fn read_open_fds() -> Option<u32> {
    let dir = std::fs::read_dir("/proc/self/fd").ok()?;
    Some(dir.count() as u32)
}

fn read_cpu_times() -> Option<(Option<f64>, Option<f64>)> {
    let (utime, stime, _) = read_proc_stat()?;
    Some((Some(utime / 100.0), Some(stime / 100.0)))
}

pub fn collect_memory() -> MemoryInfo {
    let (rss_bytes, vsz_bytes, _, _, _, _) = read_proc_status();
    let vm_data_bytes = read_vm_data_bytes();
    let maps = read_memory_maps_top_n(rss_bytes.unwrap_or(0), 10);
    MemoryInfo {
        rss_bytes,
        vsz_bytes,
        vm_data_bytes,
        maps,
    }
}

fn read_vm_data_bytes() -> Option<u64> {
    let content = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("VmData:") {
            return parse_kib_value(rest);
        }
    }
    None
}

fn read_memory_maps_top_n(rss_total: u64, limit: usize) -> Vec<MemoryMapEntry> {
    let content = match std::fs::read_to_string("/proc/self/maps") {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let mut aggregate: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    let mut truncated_bytes: u64 = 0;
    let mut total_seen: usize = 0;
    for line in content.lines() {
        total_seen += 1;
        // Format: `start-end perms offset dev inode pathname`
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let range = parts[0];
        let bytes = parse_range_bytes(range);
        let label = parts
            .get(5)
            .map(|s| s.to_string())
            .unwrap_or_else(|| "[anon]".to_string());
        let short_label: String = label.chars().take(64).collect();
        *aggregate.entry(short_label).or_insert(0) += bytes;
        // We don't actually truncate, but we report an aggregate total of
        // entries scanned so the caller can sanity check.
        let _ = &mut truncated_bytes;
    }
    let _ = total_seen;
    let _ = truncated_bytes;
    let mut entries: Vec<(String, u64)> = aggregate.into_iter().collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1));
    entries.truncate(limit);
    let rss_for_pct = rss_total.max(1);
    entries
        .into_iter()
        .map(|(label, bytes)| MemoryMapEntry {
            label,
            bytes,
            percent_of_rss: ((bytes as f64 / rss_for_pct as f64) * 100.0 * 100.0).round() / 100.0,
        })
        .collect()
}

fn parse_range_bytes(range: &str) -> u64 {
    let mut parts = range.split('-');
    let start_str = parts.next().unwrap_or("0");
    let end_str = parts.next().unwrap_or("0");
    let start = u64::from_str_radix(start_str, 16).unwrap_or(0);
    let end = u64::from_str_radix(end_str, 16).unwrap_or(0);
    end.saturating_sub(start)
}

pub fn collect_tokio() -> TokioRuntimeInfo {
    let metrics = tokio::runtime::Handle::current().metrics();
    // `blocking_queue_depth` / `num_blocking_threads` 需要 `tokio_unstable`，
    // 而 `.cargo/config.toml` 只在 unix 目标上开启该 cfg；Windows 上回退为 0。
    #[cfg(unix)]
    let (blocking_queue_depth, blocking_threads) = (
        metrics.blocking_queue_depth() as u64,
        metrics.num_blocking_threads() as u64,
    );
    #[cfg(not(unix))]
    let (blocking_queue_depth, blocking_threads) = (0u64, 0u64);
    TokioRuntimeInfo {
        worker_count: metrics.num_workers() as u64,
        num_alive_tasks: metrics.num_alive_tasks() as u64,
        blocking_queue_depth,
        blocking_threads,
    }
}

// -------------------------------------------------------------------------
// axum handlers
// -------------------------------------------------------------------------

/// `GET /api/diagnostics` — current process / tokio / memory snapshot.
pub async fn snapshot_handler(State(state): State<AppState>) -> Json<DiagnosticsSnapshot> {
    let process = collect_process();
    let memory = collect_memory();
    let cpu = CpuInfo {
        usage_percent: collect_cpu_usage().unwrap_or(0.0),
        usage_method: "sample".to_string(),
        total_secs: process.cpu_user_secs.unwrap_or(0.0) + process.cpu_system_secs.unwrap_or(0.0),
    };
    let tokio_info = collect_tokio();
    let mut background_heartbeats = std::collections::BTreeMap::new();
    for summary in state.inner.heartbeats.heartbeats_summary() {
        background_heartbeats.insert(summary.name.to_string(), summary);
    }
    let config = {
        let cfg = state.inner.config.read().await;
        DiagnosticsConfig {
            workers: cfg.server.workers,
            sample_interval_secs: cfg.settings.sample_interval_secs,
            history_capacity: cfg.settings.history_capacity,
        }
    };
    Json(DiagnosticsSnapshot {
        process,
        memory,
        cpu,
        tokio: tokio_info,
        background_heartbeats,
        config,
    })
}

/// `GET /api/diagnostics/history?since_unix_ms=&limit=` — ring-buffer snapshot.
pub async fn history_handler(
    State(state): State<AppState>,
    Query(params): Query<HistoryQuery>,
) -> Json<HistorySnapshot> {
    let (interval_secs, capacity) = {
        let cfg = state.inner.config.read().await;
        (
            cfg.settings.sample_interval_secs,
            cfg.settings.history_capacity,
        )
    };
    let buffer = state.inner.sampler.read().unwrap();
    let samples = buffer.since(params.since_unix_ms.unwrap_or(0), params.limit.unwrap_or(0));
    Json(HistorySnapshot {
        interval_secs,
        capacity,
        samples,
    })
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct HistoryQuery {
    pub since_unix_ms: Option<u64>,
    pub limit: Option<usize>,
}

/// `GET /api/diagnostics/background` — per-task tick stats sorted by
/// `total_cpu_ms` descending.
pub async fn background_handler(State(state): State<AppState>) -> Json<Vec<serde_json::Value>> {
    let stats = state.inner.heartbeats.snapshot();
    let values: Vec<serde_json::Value> = stats
        .into_iter()
        .map(|s| {
            serde_json::json!({
                "name": s.name,
                "tick_count": s.tick_count,
                "total_cpu_ms": s.total_cpu_ms,
                "avg_tick_ms": s.avg_tick_ms,
                "recent_10_ticks_ms": s.recent_10_ticks_ms,
                "interval_secs": s.interval_secs,
                "last_tick_unix_ms": s.last_tick_unix_ms,
                "last_tick_duration_ms": s.last_tick_duration_ms,
                "last_error": s.last_error,
            })
        })
        .collect();
    Json(values)
}
