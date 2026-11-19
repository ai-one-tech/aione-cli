// 端口探测：把"某个运行中目标（action run / pm2 进程）监听了哪些 TCP 端口"
// 解析出来，供动态域名子系统展示与驱动 localtunnel。
//
// 设计要点：
// - action run 的 root pid 是进程组 leader（`process::make_detached` 里
//   `setsid()` 让 run 的 pid 成为新会话/进程组 leader）。真正 listen 的往往是
//   它的子进程（node / vite / …），所以端口归属判定不能只看 pid 相等，还要看
//   "拥有该端口的 pid 的进程组 (pgrp) 是否等于某个 root pid"。
// - air / nodemon 等热重载工具会让被监控服务自立进程组（Setpgid），pgrp 规则
//   命中不了，因此再加一条"祖先链（ppid）上有 root pid"的后代判定。
// - pm2 的 root pid 是 node 进程自身的 pid，通常它自己就是 listener；用同样的
//   "pid 相等 or pgrp 相等"判定同样成立。
// - 仅 Linux 走 `ss` 真实探测；其它平台返回空 map（不报错），上层据此只是不显示
//   端口，不影响其余功能。

use std::collections::{BTreeSet, HashMap};

/// 全局快照：一次系统扫描得到的所有 LISTEN 态 TCP 端口及其归属信息。
/// 复用同一份快照给本轮所有目标做归属计算，避免每个目标各扫一次 `ss`。
#[derive(Debug, Default, Clone)]
pub struct PortScan {
    /// pid -> 该 pid 直接持有的 LISTEN 端口集合。
    ports_by_pid: HashMap<i32, BTreeSet<u16>>,
    /// pid -> 进程组 id（pgrp）。用于把子进程的端口归并到 root（进程组 leader）。
    pgrp_by_pid: HashMap<i32, i32>,
    /// pid -> 父进程 pid。覆盖监听 pid 及其整条祖先链，用于识别 air / nodemon
    /// 这类自己新建进程组（Setpgid）启动服务、pgrp 规则命中不了的场景。
    ppid_by_pid: HashMap<i32, i32>,
}

/// 沿 ppid 链向上追溯的最大层数，防止异常环或超深进程树。
const MAX_ANCESTOR_DEPTH: usize = 64;

impl PortScan {
    /// 采集当前系统的一份端口快照。Linux 走 `ss -ltnpH`；其它平台返回空快照。
    pub fn collect() -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::collect_linux()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self::default()
        }
    }

    /// 计算归属于给定 root pids 的全部 LISTEN 端口（升序去重）。
    /// 归属规则：某端口的持有 pid ∈ roots，或该 pid 的 pgrp ∈ roots，
    /// 或该 pid 的祖先链（ppid）上存在 roots 中的 pid。
    pub fn ports_for_roots(&self, roots: &[i32]) -> Vec<u16> {
        if roots.is_empty() {
            return Vec::new();
        }
        let root_set: BTreeSet<i32> = roots.iter().copied().collect();
        let mut out: BTreeSet<u16> = BTreeSet::new();
        for (pid, ports) in &self.ports_by_pid {
            let owned = root_set.contains(pid)
                || self
                    .pgrp_by_pid
                    .get(pid)
                    .map(|pgrp| root_set.contains(pgrp))
                    .unwrap_or(false)
                || self.has_ancestor_in(*pid, &root_set);
            if owned {
                out.extend(ports.iter().copied());
            }
        }
        out.into_iter().collect()
    }

    fn has_ancestor_in(&self, pid: i32, roots: &BTreeSet<i32>) -> bool {
        let mut cur = pid;
        for _ in 0..MAX_ANCESTOR_DEPTH {
            match self.ppid_by_pid.get(&cur) {
                Some(&ppid) if ppid > 1 => {
                    if roots.contains(&ppid) {
                        return true;
                    }
                    cur = ppid;
                }
                _ => return false,
            }
        }
        false
    }

    #[cfg(target_os = "linux")]
    fn collect_linux() -> Self {
        let output = std::process::Command::new("ss").args(["-ltnpH"]).output();
        let stdout = match output {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
            Ok(out) => {
                tracing::debug!(
                    stderr = %String::from_utf8_lossy(&out.stderr),
                    "ss exited non-zero; skipping port scan this tick"
                );
                return Self::default();
            }
            Err(err) => {
                tracing::debug!(error = %err, "failed to run ss; skipping port scan");
                return Self::default();
            }
        };

        let mut ports_by_pid: HashMap<i32, BTreeSet<u16>> = HashMap::new();
        for line in stdout.lines() {
            let Some((port, pids)) = parse_ss_line(line) else {
                continue;
            };
            for pid in pids {
                ports_by_pid.entry(pid).or_default().insert(port);
            }
        }

        // 只为出现过的 pid 读 /proc/<pid>/stat 拿 pgrp，避免全局扫 /proc。
        let mut pgrp_by_pid: HashMap<i32, i32> = HashMap::new();
        for pid in ports_by_pid.keys().copied().collect::<Vec<_>>() {
            if let Some(pgrp) = pgrp_of(pid) {
                pgrp_by_pid.insert(pid, pgrp);
            }
        }

        // 沿 ppid 向上追溯每个监听 pid 的祖先链（只读链上的 pid，不全局扫 /proc）。
        let mut ppid_by_pid: HashMap<i32, i32> = HashMap::new();
        for pid in ports_by_pid.keys().copied().collect::<Vec<_>>() {
            let mut cur = pid;
            for _ in 0..MAX_ANCESTOR_DEPTH {
                if ppid_by_pid.contains_key(&cur) {
                    break;
                }
                let Some((ppid, _)) = stat_ppid_pgrp(cur) else {
                    break;
                };
                ppid_by_pid.insert(cur, ppid);
                if ppid <= 1 {
                    break;
                }
                cur = ppid;
            }
        }

        Self {
            ports_by_pid,
            pgrp_by_pid,
            ppid_by_pid,
        }
    }
}

/// 读 `/proc/<pid>/stat` 的 (ppid, pgrp)。stat 第 2 字段 comm 被括号包裹
/// 且可能含空格，故从最后一个 `)` 之后再按空格切分，避免 comm 内空格干扰。
#[cfg(target_os = "linux")]
fn stat_ppid_pgrp(pid: i32) -> Option<(i32, i32)> {
    let content = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &content[content.rfind(')')? + 1..];
    // rest 形如 " S 1234 5678 ..."：field3=state, field4=ppid, field5=pgrp。
    let mut it = rest.split_whitespace();
    let _state = it.next()?;
    let ppid = it.next()?.parse::<i32>().ok()?;
    let pgrp = it.next()?.parse::<i32>().ok()?;
    Some((ppid, pgrp))
}

#[cfg(target_os = "linux")]
pub fn pgrp_of(pid: i32) -> Option<i32> {
    stat_ppid_pgrp(pid).map(|(_, pgrp)| pgrp)
}

/// 解析一行 `ss -ltnpH` 输出，返回 (本地端口, [持有该 socket 的 pid])。
///
/// 典型形状（字段以空白分隔）：
/// `LISTEN 0 511 0.0.0.0:3111 0.0.0.0:* users:(("node",pid=12345,fd=20))`
/// `LISTEN 0 128 [::1]:3112   [::]:*   users:(("node",pid=12345,fd=21),("node",pid=12346,fd=22))`
/// 无 `users:(...)` 段（无权限看到进程）时返回 pid 列表为空 → 该行忽略。
#[cfg(any(target_os = "linux", test))]
fn parse_ss_line(line: &str) -> Option<(u16, Vec<i32>)> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let mut fields = line.split_whitespace();
    // 字段: State Recv-Q Send-Q Local Peer [Process]
    let _state = fields.next()?;
    let _recvq = fields.next()?;
    let _sendq = fields.next()?;
    let local = fields.next()?;
    let port = port_from_local_addr(local)?;

    let pids = extract_pids(line);
    if pids.is_empty() {
        return None;
    }
    Some((port, pids))
}

/// 从 `ss` 的本地地址字段里取端口：端口是最后一个 `:` 之后的部分，兼容
/// `0.0.0.0:3111` / `*:3111` / `[::1]:3112` / `[::]:3111`。
#[cfg(any(target_os = "linux", test))]
fn port_from_local_addr(addr: &str) -> Option<u16> {
    let idx = addr.rfind(':')?;
    addr[idx + 1..].parse::<u16>().ok()
}

/// 从整行里抽出所有 `pid=<n>` 的数字。
#[cfg(any(target_os = "linux", test))]
fn extract_pids(line: &str) -> Vec<i32> {
    let mut pids = Vec::new();
    let mut rest = line;
    while let Some(pos) = rest.find("pid=") {
        rest = &rest[pos + 4..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if end > 0 {
            if let Ok(pid) = rest[..end].parse::<i32>() {
                pids.push(pid);
            }
        }
        rest = &rest[end..];
    }
    pids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipv4_line() {
        let line = r#"LISTEN 0 511 0.0.0.0:3111 0.0.0.0:* users:(("node",pid=12345,fd=20))"#;
        let (port, pids) = parse_ss_line(line).unwrap();
        assert_eq!(port, 3111);
        assert_eq!(pids, vec![12345]);
    }

    #[test]
    fn parses_ipv6_and_multiple_pids() {
        let line = r#"LISTEN 0 128 [::1]:3112 [::]:* users:(("node",pid=12345,fd=21),("node",pid=12346,fd=22))"#;
        let (port, pids) = parse_ss_line(line).unwrap();
        assert_eq!(port, 3112);
        assert_eq!(pids, vec![12345, 12346]);
    }

    #[test]
    fn parses_wildcard_addr() {
        let line = r#"LISTEN 0 511 *:8080 *:* users:(("proc",pid=7,fd=3))"#;
        assert_eq!(parse_ss_line(line).unwrap().0, 8080);
    }

    #[test]
    fn ignores_line_without_process() {
        let line = r#"LISTEN 0 511 0.0.0.0:3111 0.0.0.0:*"#;
        assert!(parse_ss_line(line).is_none());
    }

    #[test]
    fn ports_for_roots_matches_pid_and_pgrp() {
        let mut ports_by_pid: HashMap<i32, BTreeSet<u16>> = HashMap::new();
        ports_by_pid.insert(200, [5173u16].into_iter().collect());
        ports_by_pid.insert(300, [4000u16].into_iter().collect());
        let mut pgrp_by_pid: HashMap<i32, i32> = HashMap::new();
        pgrp_by_pid.insert(200, 100); // child of leader 100
        pgrp_by_pid.insert(300, 300); // its own group
        let scan = PortScan {
            ports_by_pid,
            pgrp_by_pid,
            ppid_by_pid: HashMap::new(),
        };
        // root 100 应通过 pgrp 命中 pid 200 的 5173
        assert_eq!(scan.ports_for_roots(&[100]), vec![5173]);
        // root 300 直接 pid 命中
        assert_eq!(scan.ports_for_roots(&[300]), vec![4000]);
        // 两者
        assert_eq!(scan.ports_for_roots(&[100, 300]), vec![4000, 5173]);
    }
}
