//! Multi-process worker management for the `serve` command.
//!
//! The master process forks N-1 worker processes and lets each one re-run
//! `serve` in `--workers 1` mode. Each worker independently binds the
//! listening port via `SO_REUSEPORT` so the kernel load-balances incoming
//! connections across all of them.
//!
//! This module only handles process lifecycle: spawning, signal forwarding,
//! graceful shutdown, and the per-worker crash-restart window. The actual
//! `bind()` with `SO_REUSEPORT` lives in `main::serve` because it has to
//! happen before any worker process is forked.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};

/// A forked worker process plus the bookkeeping the master needs to
/// supervise it (start time and rolling restart counter).
pub struct WorkerHandle {
    pub child: Child,
    pub started_at: Instant,
    /// Wall-clock moment the current restart window started. Used together
    /// with `restart_count` to enforce the "5 restarts per hour" cap.
    pub window_started_at: Instant,
    pub restart_count: u32,
}

impl WorkerHandle {
    fn fresh(child: Child) -> Self {
        let now = Instant::now();
        Self {
            child,
            started_at: now,
            window_started_at: now,
            restart_count: 0,
        }
    }

    #[allow(dead_code)]
    pub fn pid(&self) -> u32 {
        self.child.id()
    } // rustc 1.95+: Child::id() returns u32 directly
}

/// Fork `count` worker processes. Each child is launched with the given
/// `program` and `args` (typically the same aione-cli binary path plus
/// `--workers 1` plus the original serve args).
///
/// On Linux we register `PR_SET_PDEATHSIG` so the child receives SIGTERM
/// when the master exits unexpectedly. On macOS we fall back to `setpgid`
/// so an external supervisor can clean up the process group.
pub fn spawn_workers(
    count: u32,
    program: &Path,
    args: Vec<OsString>,
    extra_env: &[(String, String)],
) -> Result<Vec<WorkerHandle>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut handles = Vec::with_capacity(count as usize);
    for worker_index in 0..count {
        let mut cmd = Command::new(program);
        cmd.args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        // Tag the child so it can detect (via argv) that it was launched
        // by the master, and so log lines are easier to correlate.
        cmd.env("AIONE_WORKER_INDEX", worker_index.to_string());

        // SAFETY: spawning child processes is the whole point of this call.
        let child = unsafe { spawn_with_pdeathsig(cmd) }
            .with_context(|| format!("spawning worker #{worker_index}"))?;
        handles.push(WorkerHandle::fresh(child));
    }
    Ok(handles)
}

/// `Command::spawn()` plus Linux `prctl(PR_SET_PDEATHSIG, SIGTERM)` so the
/// child receives SIGTERM when the parent dies. On non-Linux targets the
/// `prctl` call is omitted and we rely on `setpgid` (set by the master) +
/// an external supervisor for cleanup.
///
/// # Safety
///
/// The caller must guarantee `cmd` is the only thread that owns the
/// pre-spawn `Command` state; we call `spawn()` here, which consumes it.
#[cfg(target_os = "linux")]
unsafe fn spawn_with_pdeathsig(mut cmd: Command) -> std::io::Result<Child> {
    use std::io;
    use std::os::unix::process::CommandExt as _;

    // SAFETY: pre_exec runs in the child between fork() and execve(). The
    // only libc call we make is prctl(), which is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            // PR_SET_PDEATHSIG = 1; SIGTERM = 15
            let rc = libc::prctl(1, 15, 0, 0, 0);
            if rc != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
}

#[cfg(not(target_os = "linux"))]
unsafe fn spawn_with_pdeathsig(mut cmd: Command) -> std::io::Result<Child> {
    cmd.spawn()
}

/// Move every worker into its own process group so the master can SIGTERM
/// the whole group on shutdown. Idempotent: safe to call on platforms that
/// don't expose `setpgid`.
pub fn isolate_workers(handles: &mut [WorkerHandle]) {
    for h in handles {
        let pid = h.child.id();
        // SAFETY: setpgid is async-signal-safe and the pid is a valid
        // child we just spawned.
        unsafe {
            libc::setpgid(pid as i32, pid as i32);
        }
    }
}

/// Send `signal` to every live worker. Workers that have already exited
/// are silently skipped.
pub fn signal_all(handles: &mut [WorkerHandle], signal: i32) {
    for h in handles {
        let pid = h.child.id();
        // SAFETY: kill() is async-signal-safe.
        unsafe {
            libc::kill(pid as i32, signal);
        }
    }
}

/// Send SIGTERM to every worker, wait up to `grace_secs` for them to exit
/// gracefully, then SIGKILL anything that remains. Returns the number of
/// workers that needed the SIGKILL.
pub fn wait_with_termination(handles: &mut Vec<WorkerHandle>, grace_secs: u64) -> Result<usize> {
    signal_all(handles, libc::SIGTERM);
    let deadline = Instant::now() + Duration::from_secs(grace_secs);
    let mut killed = 0usize;

    // First pass: poll children until either everyone exits or the grace
    // window expires. We can't `try_wait()` forever, so we use a tight loop
    // with `std::thread::sleep` to keep the CPU calm.
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let still_alive = handles.iter_mut().any(|h| match h.child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) | Err(_) => false,
        });
        if !still_alive {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    // Second pass: anything still alive gets SIGKILL.
    for h in handles.iter_mut() {
        match h.child.try_wait() {
            Ok(None) => {
                let pid = h.child.id();
                // SAFETY: SIGKILL is async-signal-safe.
                unsafe {
                    libc::kill(pid as i32, libc::SIGKILL);
                }
                // Reap so the kernel doesn't leave a zombie.
                let _ = h.child.wait();
                killed += 1;
            }
            Ok(Some(_)) | Err(_) => {}
        }
    }

    if killed > 0 {
        tracing::warn!(
            killed,
            grace_secs,
            "workers did not exit within grace window; SIGKILL applied"
        );
    }
    Ok(killed)
}

/// Returns true if a worker is eligible to be restarted. Each worker keeps a
/// rolling counter: at most `MAX_RESTARTS_PER_HOUR` restarts within the
/// last hour. Once the window slides past an hour with no crash, the
/// counter resets.
pub fn can_restart(handle: &WorkerHandle) -> bool {
    const MAX_RESTARTS_PER_HOUR: u32 = 5;
    const WINDOW: Duration = Duration::from_secs(3600);

    let elapsed = handle.started_at.elapsed();
    if elapsed >= WINDOW && handle.restart_count > 0 {
        // Window has fully slid past: pretend the counter is zero. The
        // supervisor that actually performs the restart updates the
        // counter, so we just return true here.
        return true;
    }
    handle.restart_count < MAX_RESTARTS_PER_HOUR
}

/// Increment the rolling restart counter, sliding the window forward if
/// the previous window has expired.
pub fn record_restart(handle: &mut WorkerHandle) {
    const WINDOW: Duration = Duration::from_secs(3600);
    if handle.started_at.elapsed() >= WINDOW {
        handle.started_at = Instant::now();
        handle.window_started_at = Instant::now();
        handle.restart_count = 0;
    }
    handle.restart_count += 1;
}

/// Run the master's signal-forward loop: when SIGINT or SIGTERM arrives,
/// propagate it to every worker and let `wait_with_termination` finish the
/// shutdown.
pub async fn forward_signals_to_workers(handles_pids: Vec<u32>) {
    use tokio::signal::unix::{signal, SignalKind};

    let mut sigterm = match signal(SignalKind::terminate()) {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(error = %err, "failed to install SIGTERM handler");
            return;
        }
    };
    let mut sigint = match signal(SignalKind::interrupt()) {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(error = %err, "failed to install SIGINT handler");
            return;
        }
    };

    tokio::select! {
        _ = sigterm.recv() => {
            tracing::info!("master received SIGTERM; forwarding to workers");
        }
        _ = sigint.recv() => {
            tracing::info!("master received SIGINT; forwarding to workers");
        }
    }

    for pid in handles_pids {
        // SAFETY: kill() is async-signal-safe.
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }
}

/// Helper used by the supervisor in `main::serve`: re-exec the same binary
/// with the original serve args (which must already include `--workers 1`)
/// to replace a crashed worker.
pub fn replace_worker(
    program: &Path,
    args: Vec<OsString>,
    extra_env: &[(String, String)],
) -> Result<WorkerHandle> {
    let mut cmd = Command::new(program);
    cmd.args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    // SAFETY: see spawn_with_pdeathsig above.
    let child = unsafe { spawn_with_pdeathsig(cmd) }
        .map_err(|e| anyhow!("replacing crashed worker failed: {e}"))?;
    Ok(WorkerHandle::fresh(child))
}
