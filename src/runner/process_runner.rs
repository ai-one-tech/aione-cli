//! 智能体无关的通用进程执行内核（`ProcessRunner`）。
//!
//! 职责：启动子进程（可指定 cwd）、向 stdin 写入 prompt、按行读取 stdout/stderr 并
//! 回调、空闲超时 + 总时长硬顶、收到取消信号或超时时终止**整个进程树**。
//!
//! 本模块不包含任何具体智能体名称的分支逻辑——命令怎么拼、输出怎么解析
//! 全部由 [`super::adapter::AgentAdapter`] 负责，调用方把结果传进来即可。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, Notify};

/// 每条输出流在内存中最多保留的字节数（防止无限膨胀）。
const OUTPUT_CAP_BYTES: usize = 256 * 1024;
/// 单行最大字节数；超出部分会被切成多行回调，避免无换行输出撑爆内存。
const LINE_CAP_BYTES: usize = 64 * 1024;
const IDLE_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// 总时长硬顶 = 空闲超时 × 该倍数。
pub const TOTAL_TIMEOUT_MULTIPLIER: u64 = 4;
/// 终止进程树时 SIGTERM 之后等待自行退出的时长，超时后 SIGKILL。
#[cfg(unix)]
const TERMINATE_GRACE: Duration = Duration::from_secs(3);

/// 取消信号：可 clone，`cancel()` 之后所有持有者都能观察到。
#[derive(Clone, Default, Debug)]
pub struct CancelToken {
    inner: Arc<CancelInner>,
}

#[derive(Default, Debug)]
struct CancelInner {
    cancelled: AtomicBool,
    notify: Notify,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        self.inner.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    /// 等待取消；已取消时立即返回。
    pub async fn cancelled(&self) {
        loop {
            let notified = self.inner.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// 逐行输出回调；在读流任务中同步调用，实现必须轻量且不阻塞。
pub type LineCallback = Arc<dyn Fn(OutputStream, String) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct RunSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub stdin_text: String,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub idle_timeout_seconds: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Exited,
    IdleTimeout,
    TotalTimeout,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct RunOutput {
    pub reason: EndReason,
    pub exit_success: bool,
    pub exit_code: Option<i32>,
    /// 等待/读取进程退出状态时的错误描述。
    pub exit_detail: String,
    pub stdout: String,
    pub stderr: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
}

/// 启动失败（目录不存在、二进制无法拉起等），此时没有任何进程产生。
#[derive(Debug, Clone)]
pub struct SpawnError(pub String);

/// 校验工作目录存在且是目录；错误信息包含完整绝对路径。
pub fn check_work_dir(dir: &Path) -> Result<(), String> {
    match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(format!("工作目录不是目录：{}", dir.display())),
        Err(error) => Err(format!(
            "工作目录不存在或不可访问：{}（{error}）",
            dir.display()
        )),
    }
}

pub async fn run(
    spec: RunSpec,
    on_line: Option<LineCallback>,
    cancel: Option<CancelToken>,
) -> Result<RunOutput, SpawnError> {
    let started_at = Utc::now();

    if let Some(dir) = &spec.cwd {
        check_work_dir(dir).map_err(SpawnError)?;
    }
    // 已在启动前被取消：不拉起进程。
    if cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
        return Ok(RunOutput {
            reason: EndReason::Cancelled,
            exit_success: false,
            exit_code: None,
            exit_detail: "启动前已取消".to_string(),
            stdout: String::new(),
            stderr: String::new(),
            started_at,
            finished_at: Utc::now(),
        });
    }

    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .envs(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Runner 自身被终止时，不留下孤儿子进程。
        .kill_on_drop(true);
    if let Some(dir) = &spec.cwd {
        command.current_dir(dir);
    }
    #[cfg(unix)]
    {
        // 独立进程组：终止时可以整组发信号，覆盖 CLI 拉起的子进程。
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command.spawn().map_err(|error| {
        SpawnError(format!(
            "启动 CLI 子进程失败：{}，工作目录：{}，错误：{error}",
            spec.program.display(),
            spec.cwd
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "（默认）".to_string())
        ))
    })?;

    let pid = child.id();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));

    if let Some(mut stdin) = stdin {
        let prompt = spec.stdin_text.clone();
        tokio::spawn(async move {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }

    let last_output_ms = Arc::new(AtomicU64::new(now_millis()));
    let end_reason = Arc::new(Mutex::new(None::<EndReason>));

    let stdout_handle = spawn_output_reader(
        stdout,
        OutputStream::Stdout,
        last_output_ms.clone(),
        on_line.clone(),
    );
    let stderr_handle = spawn_output_reader(
        stderr,
        OutputStream::Stderr,
        last_output_ms.clone(),
        on_line.clone(),
    );

    let idle_watchdog = {
        let child = child.clone();
        let last_output_ms = last_output_ms.clone();
        let end_reason = end_reason.clone();
        let idle_ms = spec.idle_timeout_seconds.saturating_mul(1000);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(IDLE_CHECK_INTERVAL).await;
                let idle = now_millis().saturating_sub(last_output_ms.load(Ordering::Relaxed));
                if idle > idle_ms {
                    mark_reason(&end_reason, EndReason::IdleTimeout).await;
                    terminate_tree(&child, pid).await;
                    return;
                }
            }
        })
    };
    let total_watchdog = {
        let child = child.clone();
        let end_reason = end_reason.clone();
        let total = spec
            .idle_timeout_seconds
            .saturating_mul(TOTAL_TIMEOUT_MULTIPLIER);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(total)).await;
            mark_reason(&end_reason, EndReason::TotalTimeout).await;
            terminate_tree(&child, pid).await;
        })
    };
    let cancel_watcher = cancel.clone().map(|token| {
        let child = child.clone();
        let end_reason = end_reason.clone();
        tokio::spawn(async move {
            token.cancelled().await;
            mark_reason(&end_reason, EndReason::Cancelled).await;
            terminate_tree(&child, pid).await;
        })
    });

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
    idle_watchdog.abort();
    total_watchdog.abort();
    if let Some(handle) = &cancel_watcher {
        handle.abort();
    }
    // 进程已退出：清理可能遗留的同组子进程。
    #[cfg(unix)]
    if let Some(pid) = pid {
        signal_group(pid, libc::SIGKILL);
    }

    let stdout_text = stdout_handle.await.unwrap_or_default();
    let stderr_text = stderr_handle.await.unwrap_or_default();
    let reason = end_reason.lock().await.take().unwrap_or(EndReason::Exited);

    let (exit_success, exit_code, exit_detail) = match &exit_status {
        Ok(status) => (status.success(), status.code(), format!("退出码：{status}")),
        Err(error) => (false, None, format!("等待进程退出失败：{error}")),
    };
    Ok(RunOutput {
        reason,
        exit_success,
        exit_code,
        exit_detail,
        stdout: stdout_text,
        stderr: stderr_text,
        started_at,
        finished_at: Utc::now(),
    })
}

/// 只记录第一个终止原因（取消 / 超时竞态时先到先得）。
async fn mark_reason(slot: &Arc<Mutex<Option<EndReason>>>, reason: EndReason) {
    let mut guard = slot.lock().await;
    if guard.is_none() {
        *guard = Some(reason);
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: libc::c_int) {
    // 负 pid 表示向整个进程组发信号；进程组不存在时返回 ESRCH，忽略即可。
    unsafe {
        libc::kill(-(pid as libc::pid_t), signal);
    }
}

/// 终止子进程及其全部子进程：Unix 先 SIGTERM 进程组，宽限期后 SIGKILL；
/// Windows 用 `taskkill /T /F` 终止整棵进程树。
pub(super) async fn terminate_tree(child: &Arc<Mutex<Child>>, pid: Option<u32>) {
    #[cfg(unix)]
    {
        let Some(pid) = pid else {
            let _ = child.lock().await.kill().await;
            return;
        };
        signal_group(pid, libc::SIGTERM);
        let deadline = tokio::time::Instant::now() + TERMINATE_GRACE;
        while tokio::time::Instant::now() < deadline {
            if let Ok(mut guard) = child.try_lock() {
                if matches!(guard.try_wait(), Ok(Some(_))) {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        signal_group(pid, libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        if let Some(pid) = pid {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .output()
                .await;
        }
        let _ = child.lock().await.kill().await;
    }
}

fn spawn_output_reader<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    reader: Option<R>,
    stream: OutputStream,
    last_output_ms: Arc<AtomicU64>,
    on_line: Option<LineCallback>,
) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        let mut text = String::new();
        let Some(mut reader) = reader else {
            return text;
        };
        let mut buffer = [0u8; 4096];
        let mut pending: Vec<u8> = Vec::new();
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read_bytes) => {
                    last_output_ms.store(now_millis(), Ordering::Relaxed);
                    append_capped(&mut text, &buffer[..read_bytes]);
                    if let Some(callback) = &on_line {
                        pending.extend_from_slice(&buffer[..read_bytes]);
                        emit_lines(&mut pending, stream, callback);
                    }
                }
            }
        }
        if let Some(callback) = &on_line {
            if !pending.is_empty() {
                let line = String::from_utf8_lossy(&pending).trim_end().to_string();
                if !line.is_empty() {
                    callback(stream, line);
                }
            }
        }
        text
    })
}

/// 从缓冲中取出完整行回调；单行过长时强制按上限切开。
fn emit_lines(pending: &mut Vec<u8>, stream: OutputStream, callback: &LineCallback) {
    loop {
        let split_at = pending
            .iter()
            .position(|b| *b == b'\n')
            .map(|i| i + 1)
            .or_else(|| (pending.len() >= LINE_CAP_BYTES).then_some(LINE_CAP_BYTES));
        let Some(split_at) = split_at else {
            return;
        };
        let rest = pending.split_off(split_at);
        let line_bytes = std::mem::replace(pending, rest);
        let line = String::from_utf8_lossy(&line_bytes)
            .trim_end_matches(['\n', '\r'])
            .to_string();
        if !line.is_empty() {
            callback(stream, line);
        }
    }
}

fn append_capped(text: &mut String, bytes: &[u8]) {
    if text.len() >= OUTPUT_CAP_BYTES {
        return;
    }
    let available = OUTPUT_CAP_BYTES - text.len();
    let slice = &bytes[..available.min(bytes.len())];
    text.push_str(&String::from_utf8_lossy(slice));
    if text.len() >= OUTPUT_CAP_BYTES {
        text.push_str("\n...（输出已截断）");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn pid_alive(pid: i32) -> bool {
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// 取消必须终止整个进程树：父 shell 拉起的后台 sleep 也要被杀掉。
    #[tokio::test]
    async fn cancel_terminates_whole_process_tree() {
        let token = CancelToken::new();
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_cb = seen.clone();
        let on_line: LineCallback = Arc::new(move |_, line| seen_cb.lock().unwrap().push(line));
        let spec = RunSpec {
            program: PathBuf::from("sh"),
            args: vec!["-c".into(), "sleep 60 & echo $!; wait".into()],
            stdin_text: String::new(),
            cwd: None,
            env: Vec::new(),
            idle_timeout_seconds: 120,
        };
        let cancel = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel.cancel();
        });
        let output = run(spec, Some(on_line), Some(token)).await.expect("run");
        assert_eq!(output.reason, EndReason::Cancelled);
        let child_pid: i32 = seen.lock().unwrap()[0].trim().parse().expect("pid line");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!pid_alive(child_pid), "后台子进程应已被终止");
    }

    #[tokio::test]
    async fn missing_cwd_fails_before_spawn_with_absolute_path() {
        let spec = RunSpec {
            program: PathBuf::from("sh"),
            args: vec![],
            stdin_text: String::new(),
            cwd: Some(PathBuf::from("/definitely/not/exist")),
            env: Vec::new(),
            idle_timeout_seconds: 5,
        };
        let error = run(spec, None, None).await.unwrap_err();
        assert!(error.0.contains("/definitely/not/exist"));
    }
}
