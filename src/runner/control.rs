//! Runner 控制面：状态快照、运行事件、控制命令（restart / pause / resume）。
//!
//! Runner 客户端只在 master 进程里运行，而 HTTP 接口可能由多个 worker 子进程
//! 提供，内存状态无法共享。因此：
//! - master 侧的 [`RunnerControl`] 把状态快照与事件写入 sqlite；
//! - HTTP 侧（[`super::api`]）读 sqlite 展示，并把控制命令写进 `runner_commands`；
//! - master 侧每秒轮询一次命令表并执行。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::db::Database;

/// 事件日志保留条数。
const MAX_EVENTS: i64 = 500;
/// 命令轮询间隔；同时也是状态快照的最小刷新间隔。
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// 快照 `updated_at` 超过该时长未刷新，HTTP 侧认为 Runner 进程已不存活。
pub const SNAPSHOT_STALE_SECS: i64 = 30;

pub const STATE_CONNECTING: &str = "connecting";
pub const STATE_ONLINE: &str = "online";
pub const STATE_OFFLINE: &str = "offline";
pub const STATE_PAUSED: &str = "paused";

pub const CMD_RESTART: &str = "restart";
pub const CMD_PAUSE: &str = "pause";
pub const CMD_RESUME: &str = "resume";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunnerSnapshot {
    /// connecting | online | offline | paused
    pub state: String,
    pub pid: u32,
    pub started_at: String,
    pub server_url: String,
    pub ws_endpoint: String,
    pub last_error: Option<String>,
    pub connected_at: Option<String>,
    pub last_heartbeat_at: Option<String>,
    pub heartbeat_count: u64,
    pub last_scan_at: Option<String>,
    pub reconnect_count: u64,
}

pub struct RunnerControl {
    db: Database,
    paused: AtomicBool,
    /// 每次 restart / pause / resume 自增；连接循环订阅它以打断当前连接。
    interrupt_tx: watch::Sender<u64>,
    snapshot: Mutex<RunnerSnapshot>,
}

impl RunnerControl {
    pub fn new(db: Database) -> Arc<Self> {
        let (interrupt_tx, _) = watch::channel(0);
        let snapshot = RunnerSnapshot {
            state: STATE_CONNECTING.to_string(),
            pid: std::process::id(),
            started_at: Utc::now().to_rfc3339(),
            ..Default::default()
        };
        let control = Arc::new(Self {
            db,
            paused: AtomicBool::new(false),
            interrupt_tx,
            snapshot: Mutex::new(snapshot),
        });
        // 丢弃上次进程遗留的未处理命令，避免启动即被陈旧命令打断。
        if let Ok(conn) = control.db.conn() {
            let _ = conn.execute(
                "update runner_commands set handled_at = ?1 where handled_at is null",
                rusqlite::params![Utc::now().to_rfc3339()],
            );
        }
        control.persist();
        control
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// 订阅打断信号：只会收到订阅之后发生的 restart / pause / resume。
    pub fn subscribe_interrupt(&self) -> watch::Receiver<u64> {
        self.interrupt_tx.subscribe()
    }

    /// 暂停期间阻塞，直到被恢复。
    pub async fn wait_resumed(&self) {
        while self.is_paused() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// 修改快照并立即落库。
    pub fn update(&self, f: impl FnOnce(&mut RunnerSnapshot)) {
        if let Ok(mut snapshot) = self.snapshot.lock() {
            f(&mut snapshot);
        }
        self.persist();
    }

    /// 记录一条运行事件（同时写 tracing 之外的可视化日志）。
    pub fn event(&self, level: &str, message: impl Into<String>) {
        let message = message.into();
        let Ok(conn) = self.db.conn() else { return };
        let _ = conn.execute(
            "insert into runner_events (ts, level, message) values (?1, ?2, ?3)",
            rusqlite::params![Utc::now().to_rfc3339(), level, message],
        );
        let _ = conn.execute(
            "delete from runner_events where id <= (select max(id) from runner_events) - ?1",
            rusqlite::params![MAX_EVENTS],
        );
    }

    fn persist(&self) {
        let Ok(snapshot) = self.snapshot.lock().map(|s| s.clone()) else {
            return;
        };
        let Ok(data) = serde_json::to_string(&snapshot) else {
            return;
        };
        let Ok(conn) = self.db.conn() else { return };
        let _ = conn.execute(
            "insert into runner_state (id, data, updated_at) values (1, ?1, ?2)
             on conflict(id) do update set data = excluded.data, updated_at = excluded.updated_at",
            rusqlite::params![data, Utc::now().to_rfc3339()],
        );
    }

    fn bump_interrupt(&self) {
        self.interrupt_tx.send_modify(|v| *v += 1);
    }

    /// 启动后台轮询任务：消费控制命令，并周期性刷新快照存活时间。
    pub fn spawn_command_poller(self: &Arc<Self>) {
        let control = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticks: u64 = 0;
            loop {
                tokio::time::sleep(POLL_INTERVAL).await;
                ticks += 1;
                control.process_commands();
                if ticks % 10 == 0 {
                    control.persist();
                }
            }
        });
    }

    fn process_commands(&self) {
        let Ok(conn) = self.db.conn() else { return };
        let pending: Vec<(i64, String)> = {
            let Ok(mut stmt) = conn.prepare(
                "select id, command from runner_commands where handled_at is null order by id",
            ) else {
                return;
            };
            let Ok(rows) = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))) else {
                return;
            };
            rows.filter_map(Result::ok).collect()
        };
        for (id, command) in pending {
            let _ = conn.execute(
                "update runner_commands set handled_at = ?1 where id = ?2",
                rusqlite::params![Utc::now().to_rfc3339(), id],
            );
            match command.as_str() {
                CMD_RESTART => {
                    self.event("info", "收到重新上报命令：断开当前连接，重新加载身份并重连");
                    self.paused.store(false, Ordering::SeqCst);
                    self.bump_interrupt();
                }
                CMD_PAUSE => {
                    self.event("warn", "收到停止上报命令：断开连接并暂停重连");
                    self.paused.store(true, Ordering::SeqCst);
                    self.update(|s| s.state = STATE_PAUSED.to_string());
                    self.bump_interrupt();
                }
                CMD_RESUME => {
                    self.event("info", "收到恢复上报命令：重新连接");
                    self.paused.store(false, Ordering::SeqCst);
                    self.update(|s| s.state = STATE_CONNECTING.to_string());
                    self.bump_interrupt();
                }
                other => tracing::warn!(command = other, "unknown runner command"),
            }
        }
    }
}
