// 跨重启存活相关的进程操作：
//
// - `spawn_detached`（实际是 `make_detached`）：配置子进程脱离 aione-cli
//   的进程组。Unix 上用 `setsid()` 建新会话；Windows 上用
//   `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` 切断父子句柄。
//   同时移除 `PR_SET_PDEATHSIG`，否则 aione 重启会带走子进程。
// - `is_alive` 用 `kill(pid, 0)` / Windows `OpenProcess` 做"仅探测"，
//   用于 `rehydrate` 时区分"进程还在"与"进程已死"两种情况。
// - `stop_process_group` 按 PID 给整个进程组发信号：先 SIGTERM，
//   `grace` 时间内未退出再 SIGKILL。

use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::process::Command;

pub const DEFAULT_STOP_GRACE: Duration = Duration::from_secs(2);

/// 把子进程从 aione-cli 的进程组里剥离，使其在 aione 重启后仍可继续
/// 执行。返回子进程的 PID（由调用方读取 `child.id()`）。
///
/// 调用方应保证子进程已经 `Command::spawn()` 成功后再读取 `child.id()`。
/// 这里不直接做 spawn，是为了保留调用方对 stdin/stdout/stderr 的控制
/// （`action::run` 需要把它们 pipe 给 log_writer）。
pub fn make_detached(cmd: &mut Command) {
    #[cfg(unix)]
    {
        // 创建新会话，让子进程成为新进程组的 leader。
        // 注意：这里只走 `setsid()`，不调 tokio 的 `process_group(0)`。
        // tokio/std 的 `process_group(0)` 在 fork 后会先调 `setpgid(0,0)`，
        // 把子进程变成进程组 leader；之后再调 `setsid()` 就会 EPERM
        // （POSIX 要求 setsid 调用者不是进程组 leader）。
        // `setsid()` 同时设置新会话和新进程组，等价覆盖了 process_group(0)
        // 的语义，且对 ctrl-c 隔离更彻底（前台 PTY 不会向新会话发信号）。
        //
        // 同时不再注册 `PR_SET_PDEATHSIG`：aione-cli 重启时，
        // 旧的 aione 进程会死，但我们不希望子进程跟着死。
        unsafe {
            cmd.pre_exec(|| {
                // SAFETY: pre_exec 在子进程 fork 之后、exec 之前执行，
                // 此时只有单线程，调 `setsid()` 不会竞争。
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        // 切断与父进程的控制台/句柄关联；放在新进程组里便于后面
        // 用 taskkill /T 一次性杀掉整棵子树。
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x00000008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
}

/// 探测给定 PID 是否仍是活动进程。仅做"是否存活"的判定，不会真正
/// 发送信号。
pub fn is_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(unix)]
    {
        // SAFETY: `kill(pid, 0)` 不发信号，仅用于错误码判定。
        // 返回 0 表示进程存在且当前用户有权限发信号，
        // ESRCH 表示没有这个 PID，EPERM 表示存在但无权限（仍算存活）。
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if result == 0 {
            return true;
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::ESRCH) => false,
            Some(libc::EPERM) => true,
            _ => false,
        }
    }
    #[cfg(windows)]
    {
        // PROCESS_QUERY_LIMITED_INFORMATION 是查 PID 最小的权限位。
        // 这里走 std::process::Command + `tasklist` 避免拉 windows-sys crate，
        // 因为 aione-cli 主体不直接依赖它。
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output();
        match output {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                // tasklist 在未命中时输出 "INFO: No tasks ..."，否则包含 PID。
                stdout.contains(&pid.to_string())
            }
            Err(_) => false,
        }
    }
}

/// 向 PID 所属的整个进程组发终止信号：先 `SIGTERM`，等待 `grace`
/// 时间未退出再 `SIGKILL`（Unix）；Windows 用 `taskkill /T /F`。
pub async fn stop_process_group(pid: i32, grace: Duration) -> io::Result<()> {
    if pid <= 0 {
        return Ok(());
    }
    if !is_alive(pid) {
        return Ok(());
    }
    #[cfg(unix)]
    {
        // 进程组 ID 与 leader PID 相同（因为我们 `setsid()` 建了新会话）。
        let pgid = pid as libc::pid_t;
        signal_process_group(pgid, libc::SIGTERM);
        let deadline = tokio::time::Instant::now() + grace;
        while tokio::time::Instant::now() < deadline {
            if !is_alive(pid) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        signal_process_group(pgid, libc::SIGKILL);
        // 给 KILL 一点时间落地，但不再无限等待。
        tokio::time::sleep(Duration::from_millis(100)).await;
        Ok(())
    }
    #[cfg(windows)]
    {
        let status = tokio::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .status()
            .await?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Other,
                format!("taskkill exited with status {status}"),
            ))
        }
    }
}

#[cfg(unix)]
fn signal_process_group(pgid: libc::pid_t, signal: libc::c_int) {
    // SAFETY: `killpg` 等价于 `kill(-pgid, sig)`，这里用 `kill` 直接传
    // 负值 PGID，避免引入额外符号。
    unsafe {
        libc::kill(-pgid, signal);
    }
}

/// 在日志文件写入失败（磁盘满、权限丢失）时保留旧的错误状态供上层
/// 决策。
#[derive(Debug)]
pub struct LogFileError(pub String);

impl std::fmt::Display for LogFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LogFileError {}

/// 把字符串安全地写到磁盘，必要时创建父目录。所有 IO 错误都映射成
/// `LogFileError`，调用方可以忽略并继续运行（log file 是 best-effort）。
pub async fn ensure_parent_dir(path: &Path) -> Result<(), LogFileError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| LogFileError(format!("create_dir_all({}): {e}", parent.display())))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_alive_rejects_zero_and_negative() {
        assert!(!is_alive(0));
        assert!(!is_alive(-1));
    }

    #[cfg(unix)]
    #[test]
    fn is_alive_detects_self() {
        // aione-cli 进程自身的 PID 一定是活的。
        assert!(is_alive(std::process::id() as i32));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_process_group_is_idempotent() {
        // 对已经退出的 PID 调一次，应当直接成功、不抛错。
        stop_process_group(i32::MAX, Duration::from_millis(100))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn ensure_parent_dir_creates_missing_parents() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b").join("c.log");
        ensure_parent_dir(&nested).await.unwrap();
        assert!(nested.parent().unwrap().is_dir());
    }
}
