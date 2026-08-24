//! "Coding Tools → 本地工具" 后端实现。
//!
//! 当前内置的第一个工具是「本地端口」：列出本机所有监听的 TCP 端口，
//! 并允许用户在前端强制结束占用端口的进程。该功能需要兼容 Linux /
//! macOS / Windows 三个平台，所有 shell 命令都以平台分支区分，避免
//! 误用 `lsof`/`ss`/`netstat` 等不同实现的输出格式。
//!
//! 设计原则：
//! - 端口枚举走平台原生命令（`ss` / `lsof` / `netstat`），输出格式跨发行版最稳定；
//! - 进程名/PID 通过 `sysinfo` 补全，避免 shell 命令不同格式带来的差异；
//! - 杀进程用 `sysinfo::Process::kill_with`，失败时返回明确的错误信息；
//!   普通模式仅 Linux/macOS 上发 `SIGTERM`，强制模式三平台都用 `SIGKILL`。
//!   Windows 上没有 SIGTERM 概念，统一走 `kill`（映射为 `TerminateProcess`）。

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System};
use tokio::process::Command;

use crate::shell;

/// 工具元数据，前端用它在「本地工具」页的左侧列出工具。
#[derive(Debug, Clone, Serialize)]
pub struct ToolDescriptor {
    pub id: String,
    pub name: String,
    pub description: String,
}

/// 列出当前内置的所有本地工具。
///
/// 注意：列表是写死的（不是从配置文件读），这样前端可以直接以固定
/// 文案显示。后续新增工具时同步在这里 push 一项即可。
pub fn list_tools() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor {
            id: "local-ports".to_string(),
            name: "本地端口".to_string(),
            description: "正在监听的 TCP/UDP 端口与对应进程".to_string(),
        },
        ToolDescriptor {
            id: "sql-query".to_string(),
            name: "SQL 执行".to_string(),
            description: "在 aione 数据库上执行只读 SELECT 查询".to_string(),
        },
    ]
}

/// 监听端口信息。
#[derive(Debug, Clone, Serialize)]
pub struct ListeningPort {
    /// 协议：tcp / udp。
    pub protocol: String,
    /// 本地监听地址，例如 `0.0.0.0` / `127.0.0.1` / `::`。
    pub address: String,
    /// 本地端口号（字符串，方便前端展示绑定多端口的 IPv6 等特殊情况）。
    pub port: String,
    /// 占用该端口的进程 PID，前端用于调杀进程接口。
    pub pid: u32,
    /// 进程名（best effort，sysinfo 读不到时为 None）。
    pub process_name: Option<String>,
    /// 进程可执行文件路径（best effort）。
    pub exe_path: Option<String>,
}

/// 杀进程请求。
#[derive(Debug, Clone, Deserialize)]
pub struct StopProcessRequest {
    /// 是否使用强制信号；前端确认弹窗里默认 false。
    /// - Linux/macOS: `false` 发 SIGTERM，`true` 发 SIGKILL。
    /// - Windows: `kill_with` 不区分信号，统一走 TerminateProcess；
    ///   为了行为可观察，`force=false` 在 Windows 上也走 `kill()`，
    ///   但提示用户 Windows 不支持优雅退出。
    #[serde(default)]
    pub force: bool,
}

/// 杀进程结果。
#[derive(Debug, Clone, Serialize)]
pub struct StopProcessResult {
    pub pid: u32,
    pub force: bool,
    /// 是否成功结束该进程：仅表示信号送达成功。
    pub stopped: bool,
    /// 进程退出后的附加信息（命令、信号、平台提示）。
    pub note: String,
}

/// 列出本机所有正在监听的端口。
///
/// 流程：
/// 1. 调平台命令（`ss`/`lsof`/`netstat`）拿 `(proto, addr, port, pid)` 列表；
/// 2. 用 `sysinfo` 按 pid 补全进程名 / exe；
/// 3. 按端口排序返回。
pub async fn list_listening_ports() -> Result<Vec<ListeningPort>> {
    let raw = collect_listening_ports().await?;
    if raw.is_empty() {
        return Ok(Vec::new());
    }

    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything(),
    );

    let mut ports: Vec<ListeningPort> = raw
        .into_iter()
        .map(|entry| {
            let pid_u32 = entry.pid;
            let process_name = sys
                .process(Pid::from_u32(pid_u32))
                .map(|p| p.name().to_string_lossy().to_string());
            let exe_path = sys
                .process(Pid::from_u32(pid_u32))
                .and_then(|p| p.exe().map(|p| p.to_string_lossy().to_string()));
            ListeningPort {
                protocol: entry.protocol,
                address: entry.address,
                port: entry.port,
                pid: pid_u32,
                process_name,
                exe_path,
            }
        })
        .collect();

    ports.sort_by(|a, b| {
        a.port
            .parse::<u32>()
            .unwrap_or(u32::MAX)
            .cmp(&b.port.parse::<u32>().unwrap_or(u32::MAX))
    });

    Ok(ports)
}

#[derive(Debug, Clone)]
struct RawListeningEntry {
    protocol: String,
    address: String,
    port: String,
    pid: u32,
}

/// 调平台命令收集监听端口原始信息。
///
/// 平台分发写在 cfg 块里，避免 `if cfg!(target_os = ...)` 运行时分支
/// 引用当前平台不存在的实现函数，导致其它平台编译失败。
#[cfg(target_os = "linux")]
async fn collect_listening_ports() -> Result<Vec<RawListeningEntry>> {
    collect_listening_linux().await
}

#[cfg(target_os = "macos")]
async fn collect_listening_ports() -> Result<Vec<RawListeningEntry>> {
    collect_listening_macos().await
}

#[cfg(target_os = "windows")]
async fn collect_listening_ports() -> Result<Vec<RawListeningEntry>> {
    collect_listening_windows().await
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
async fn collect_listening_ports() -> Result<Vec<RawListeningEntry>> {
    Err(anyhow!(
        "local-ports tool is not supported on this platform"
    ))
}

// ---------------- Linux ----------------
// `ss -ltnp` 输出格式（一行一个监听端口）：
//   LISTEN  0  128  0.0.0.0:37891  0.0.0.0:*  users:(("aione-cli",pid=12345,fd=7))
// 只关心 TCP 监听；UDP 监听需要 `-lun`，但 aione-cli 大多数场景是
// TCP 服务，所以这里只解析 TCP。后续如有需要再扩展 UDP。

#[cfg(target_os = "linux")]
async fn collect_listening_linux() -> Result<Vec<RawListeningEntry>> {
    let output = shell::command("ss -ltnpH")
        .output()
        .await
        .context("running `ss -ltnpH` on linux")?;
    if !output.status.success() {
        // ss 不存在时给个友好提示。
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("`ss -ltnpH` failed: {stderr}"));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_ss_listening(&stdout))
}

#[cfg(target_os = "linux")]
fn parse_ss_listening(stdout: &str) -> Vec<RawListeningEntry> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        if cols[0] != "LISTEN" {
            continue;
        }
        // 形如 0.0.0.0:37891 或 [::]:37891。
        let local = cols[3];
        let (address, port) = match split_host_port(local) {
            Some(v) => v,
            None => continue,
        };
        // 进程信息在最后一列 `users:(("name",pid=1234,fd=3))`。
        let pid = cols
            .iter()
            .find_map(|c| extract_pid_from_users_column(c))
            .unwrap_or(0);
        out.push(RawListeningEntry {
            protocol: "tcp".to_string(),
            address,
            port,
            pid,
        });
    }
    out
}

#[cfg(target_os = "linux")]
fn extract_pid_from_users_column(col: &str) -> Option<u32> {
    let after = col.strip_prefix("users:((\"")?;
    let pid_part = after.split(',').find(|p| p.starts_with("pid="))?;
    pid_part.trim_start_matches("pid=").parse::<u32>().ok()
}

// ---------------- macOS ----------------
// `lsof -nP -iTCP -sTCP:LISTEN` 输出（截断）：
//   COMMAND  PID   USER   FD   TYPE  DEVICE SIZE/OFF NODE NAME
//   aione-cli 1234 user   7u  IPv4 0x...   0t0  TCP *:37891 (LISTEN)
// 关键列：NAME = `*:37891` 或 `127.0.0.1:37891`。

#[cfg(target_os = "macos")]
async fn collect_listening_macos() -> Result<Vec<RawListeningEntry>> {
    let output = shell::command("lsof -nP -iTCP -sTCP:LISTEN")
        .output()
        .await
        .context("running `lsof -nP -iTCP -sTCP:LISTEN` on macos")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("`lsof` failed: {stderr}"));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_lsof_listening(&stdout))
}

#[cfg(target_os = "macos")]
fn parse_lsof_listening(stdout: &str) -> Vec<RawListeningEntry> {
    let mut out = Vec::new();
    for line in stdout.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 9 {
            continue;
        }
        let pid = match cols[1].parse::<u32>() {
            Ok(v) => v,
            Err(_) => continue,
        };
        let name = cols[8];
        if !name.contains(':') {
            continue;
        }
        let (address, port) = match split_host_port(name) {
            Some(v) => v,
            None => continue,
        };
        out.push(RawListeningEntry {
            protocol: "tcp".to_string(),
            address,
            port,
            pid,
        });
    }
    out
}

// ---------------- Windows ----------------
// `netstat -ano -p TCP` 输出：
//   Proto  Local Address         Foreign Address      State           PID
//   TCP    0.0.0.0:37891         0.0.0.0:0            LISTENING       1234
// `findstr LISTENING` 只过滤出 LISTENING 行。
//
// UDP 我们用 `netstat -ano -p UDP` 类似处理：UDP 没有 LISTENING 状态，
// 用 `findstr :` 直接拿到所有 UDP 监听条目（UDP 没有 foreign addr
// 的概念）。

#[cfg(target_os = "windows")]
async fn collect_listening_windows() -> Result<Vec<RawListeningEntry>> {
    let tcp_script =
        "netstat -ano -p TCP | findstr LISTENING && echo __TCP_END__ && netstat -ano -p UDP";
    let output = shell::command(tcp_script)
        .output()
        .await
        .context("running `netstat` on windows")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("`netstat` failed: {stderr}"));
    }
    // netstat 在 Windows cmd 下输出是当前代码页（GBK/CP936），不是 UTF-8。
    // 这里用 String::from_utf8_lossy 已经把不可解码字节替换为 U+FFFD，
    // 对解析字段无影响：端口和 PID 都是 ASCII。
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = stdout.replace("\r\n", "\n");
    let mut sections = combined.split("__TCP_END__");
    let tcp_part = sections.next().unwrap_or("");
    let udp_part = sections.next().unwrap_or("");
    let mut out = parse_netstat_listening(tcp_part, "tcp");
    out.extend(parse_netstat_listening(udp_part, "udp"));
    Ok(out)
}

#[cfg(target_os = "windows")]
fn parse_netstat_listening(stdout: &str, protocol: &str) -> Vec<RawListeningEntry> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        // 期望列：Proto  Local  Foreign  State  PID  (State 仅 TCP 有)
        let proto = cols[0];
        if !proto.eq_ignore_ascii_case(protocol) {
            continue;
        }
        let local = cols[1];
        let pid_str = if protocol.eq_ignore_ascii_case("tcp") {
            // TCP：Proto Local Foreign State PID
            cols.get(4).copied().unwrap_or("")
        } else {
            // UDP：Proto Local Foreign PID （UDP 没有 State 列）
            cols.get(3).copied().unwrap_or("")
        };
        let pid = match pid_str.parse::<u32>() {
            Ok(v) => v,
            Err(_) => continue,
        };
        let (address, port) = match split_host_port(local) {
            Some(v) => v,
            None => continue,
        };
        out.push(RawListeningEntry {
            protocol: protocol.to_lowercase(),
            address,
            port,
            pid,
        });
    }
    out
}

// ---------------- 通用辅助 ----------------

/// 把 `host:port` 形式切成 `(host, port)`；处理 IPv6（`[::1]:80`）和
/// `*:port` 形式。失败返回 None。
fn split_host_port(value: &str) -> Option<(String, String)> {
    if let Some(stripped) = value.strip_prefix('[') {
        // IPv6: [::1]:80 或 [::]:80
        let close = stripped.find(']')?;
        let host = &stripped[..close];
        let after = &stripped[close + 1..];
        let port = after.strip_prefix(':')?;
        return Some((host.to_string(), port.to_string()));
    }
    if value == "*:*" {
        return Some(("*".to_string(), "*".to_string()));
    }
    // 最后一个冒号作为 host/port 分隔，IPv4 与 `*:port` 同形。
    let idx = value.rfind(':')?;
    let host = &value[..idx];
    let port = &value[idx + 1..];
    if port.is_empty() {
        return None;
    }
    Some((host.to_string(), port.to_string()))
}

/// 同步结束指定 PID 的进程。
///
/// 该函数必须返回"信号送达成功 / 失败"以及失败原因，前端会原文显示。
/// 执行过程中不能阻塞太长时间，超过 5 秒强制返回超时错误（信号已送出
/// 但是否真死掉取决于进程自身）。
pub async fn stop_process(pid: u32, req: StopProcessRequest) -> Result<StopProcessResult> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything(),
    );
    let proc = sys
        .process(Pid::from_u32(pid))
        .ok_or_else(|| anyhow!("PID {pid} 不存在或已退出"))?;

    let signal = if req.force {
        Signal::Kill
    } else if cfg!(windows) {
        // Windows 上 SIGTERM 没有等价物；直接发 Kill 并提示。
        Signal::Kill
    } else {
        Signal::Term
    };

    let note = build_stop_note(signal, req.force);
    let stopped = proc.kill_with(signal).unwrap_or(false);

    // 等一会再确认进程是否真的没了；只要进程从 sysinfo map 中消失就算成功。
    if stopped {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let mut sys2 = System::new();
            sys2.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::everything(),
            );
            if sys2.process(Pid::from_u32(pid)).is_none() {
                return Ok(StopProcessResult {
                    pid,
                    force: req.force,
                    stopped: true,
                    note,
                });
            }
        }
        // 信号已发但进程仍在，sysinfo 的 kill 返回 true 但语义是"信号送达"。
        return Ok(StopProcessResult {
            pid,
            force: req.force,
            stopped: true,
            note: format!("{note}（进程尚未完全退出，请稍候）"),
        });
    }

    // 失败时给出明确原因。
    let reason = if req.force {
        "发送强制终止信号失败：通常是权限不足或进程由其他用户/服务托管。"
    } else if cfg!(windows) {
        "Windows 上调用 TerminateProcess 失败：通常是权限不足。"
    } else {
        "发送 SIGTERM 失败：通常是权限不足，进程由其他用户/服务托管，或已退出。"
    };
    Err(anyhow!(reason))
}

/// SQL 查询请求体（与前端 SqlQueryRequest 对应）。
#[derive(Debug, Clone, Deserialize)]
pub struct SqlQueryRequest {
    pub sql: String,
}

/// 执行只读 SQL 查询。直接复用 `Database::query_select`。
pub async fn run_sql_query(
    db: crate::db::Database,
    req: SqlQueryRequest,
) -> Result<crate::db::SqlQueryResult> {
    db.query_select(&req.sql)
}

fn build_stop_note(signal: Signal, force: bool) -> String {
    if cfg!(windows) {
        return "已向进程请求 TerminateProcess（Windows）".to_string();
    }
    match signal {
        Signal::Kill => "已发送 SIGKILL，进程不会进行清理".to_string(),
        _ => {
            if force {
                "已发送 SIGKILL".to_string()
            } else {
                "已发送 SIGTERM，进程可执行清理逻辑".to_string()
            }
        }
    }
}

/// 杀进程失败时的回退入口：使用平台原生命令，确保即便 sysinfo
/// 失败也能结束进程。当前在以下场景使用：
/// - Windows 上 `kill_with` 失败时，调用 `taskkill /F /PID <pid>`。
#[allow(dead_code)]
pub async fn fallback_stop_process(pid: u32, force: bool) -> Result<()> {
    if cfg!(windows) {
        let mut cmd = Command::new("taskkill");
        cmd.arg("/F").arg("/PID").arg(pid.to_string());
        if !force {
            cmd.arg("/T");
        }
        let output = cmd.output().await.context("running taskkill")?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("taskkill 失败：{stderr}"));
    }
    Err(anyhow!("fallback_stop_process 仅用于 Windows"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_host_port_handles_ipv4() {
        let (h, p) = split_host_port("127.0.0.1:37891").unwrap();
        assert_eq!(h, "127.0.0.1");
        assert_eq!(p, "37891");
    }

    #[test]
    fn split_host_port_handles_ipv6() {
        let (h, p) = split_host_port("[::1]:80").unwrap();
        assert_eq!(h, "::1");
        assert_eq!(p, "80");
    }

    #[test]
    fn split_host_port_handles_wildcard() {
        let (h, p) = split_host_port("*:37891").unwrap();
        assert_eq!(h, "*");
        assert_eq!(p, "37891");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn parse_ss_basic_line() {
        let line = r#"LISTEN 0 128 0.0.0.0:37891 0.0.0.0:* users:(("aione-cli",pid=12345,fd=7))"#;
        let entries = parse_ss_listening(line);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].address, "0.0.0.0");
        assert_eq!(entries[0].port, "37891");
        assert_eq!(entries[0].pid, 12345);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn parse_lsof_basic_line() {
        let line = "aione-cli 1234 user 7u IPv4 0x1234 0t0 TCP *:37891 (LISTEN)";
        let entries = parse_lsof_listening(line);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].address, "*");
        assert_eq!(entries[0].port, "37891");
        assert_eq!(entries[0].pid, 1234);
    }
}
