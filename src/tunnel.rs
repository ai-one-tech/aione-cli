// 动态域名子系统：把运行中目标（action run / pm2 进程）监听的端口，按用户在
// `port_tunnels` 表里的配置，通过 localtunnel（`lt`）映射成公网子域名。
//
// 组成：
// - 一个周期性探测循环（间隔取 settings.port_probe_interval_secs）：每轮收集
//   运行中目标及其 root pid，用 `port_probe::PortScan` 算出各目标监听的端口，
//   diff 后按 target 广播 `PortsEvent`；这就是"卡片启动后挂的钩子"——探测到端口
//   即查 `port_tunnels`，命中且 auto_start 的端口自动拉起 `lt`。
// - lt 子进程管理：`(target_kind, target_id, port)` 唯一。解析 lt stdout 的 URL
//   写回 DB + 广播。lt 子进程绑定 aione 生命周期（Linux 下 PR_SET_PDEATHSIG，
//   aione 退出即随之退出；正常关停走 shutdown()），重启后由探测循环自动重连。
//
// 仅全局 `lt`：spawn 失败（ENOENT）时把该端口标记为错误态回传前端提示安装，
// 不影响端口显示与其余功能。

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{broadcast, Mutex, Notify, RwLock};

use crate::action::{ActionRunManager, ActionRunStatus, LogInclusion};
use crate::config::AppConfig;
use crate::db::Database;
use crate::pm2::Pm2Manager;
use crate::port_probe::PortScan;

pub const TARGET_KIND_ACTION: &str = "action";
pub const TARGET_KIND_PM2: &str = "pm2";

/// 隧道运行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelStatus {
    /// lt 已 spawn，尚未解析到分配的 URL。
    Starting,
    /// 已拿到公网 URL，隧道可用。
    Active,
    /// lt 未安装 / spawn 失败等。
    Error,
    /// 未起隧道（仅有历史配置）。
    Stopped,
}

/// 单个端口在下发帧里的隧道信息。`None`（PortEntry.tunnel 为 None）表示该端口
/// 既无配置也无活跃隧道，前端只显示"分配域名"入口。
#[derive(Debug, Clone, Serialize)]
pub struct TunnelInfo {
    /// 是否已在 DB 里配置（enabled）。
    pub enabled: bool,
    /// 子域名标签；None = 随机分配。
    pub subdomain: Option<String>,
    /// 当前/上次分配到的公网 URL。
    pub url: Option<String>,
    pub status: TunnelStatus,
    /// 错误态下的说明（如"未安装 localtunnel"）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 是否随目标（action run / pm2 进程）重新出现而自动拉起隧道。
    pub auto_start: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortEntry {
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<TunnelInfo>,
}

/// 一个目标当前监听端口 + 隧道状态的快照帧，按 target 推送到 realtime `ports`。
#[derive(Debug, Clone, Serialize)]
pub struct PortsEvent {
    pub target_kind: String,
    pub target_id: String,
    pub ports: Vec<PortEntry>,
}

type TargetKey = (String, String);
type TunnelKey = (String, String, u16);

/// 一个活跃（或错误）的 lt 隧道运行态。
struct ActiveTunnel {
    /// 单调递增代号：同一 key 重启（改子域名）时区分新旧任务，防止旧任务退出
    /// 时误删新条目、或旧任务把 URL 写进新条目。
    gen: u64,
    status: TunnelStatus,
    subdomain: Option<String>,
    url: Option<String>,
    error: Option<String>,
    /// 通知读取任务停止并 kill lt 子进程。错误态条目用不到（无任务）。
    stop: Arc<Notify>,
}

#[derive(Clone)]
pub struct PortManager {
    config: Arc<RwLock<AppConfig>>,
    db: Database,
    action_runs: ActionRunManager,
    pm2: Pm2Manager,
    sender: broadcast::Sender<PortsEvent>,
    /// 每个目标当前监听的端口集合（升序）。探测循环维护，emit/snapshot 读取。
    ports_state: Arc<Mutex<HashMap<TargetKey, Vec<u16>>>>,
    /// 活跃/错误隧道表。
    active: Arc<Mutex<HashMap<TunnelKey, ActiveTunnel>>>,
    /// 分配 ActiveTunnel.gen 的全局计数器。
    next_gen: Arc<AtomicU64>,
}

impl PortManager {
    pub fn new(
        config: Arc<RwLock<AppConfig>>,
        db: Database,
        action_runs: ActionRunManager,
        pm2: Pm2Manager,
    ) -> Self {
        let (sender, _) = broadcast::channel(1024);
        Self {
            config,
            db,
            action_runs,
            pm2,
            sender,
            ports_state: Arc::new(Mutex::new(HashMap::new())),
            active: Arc::new(Mutex::new(HashMap::new())),
            next_gen: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PortsEvent> {
        self.sender.subscribe()
    }

    /// 启动周期性探测循环。`interval_secs` 来自 settings（下限 1s）。
    pub fn spawn_probe_loop(&self, interval_secs: u64) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut ticker =
                tokio::time::interval(std::time::Duration::from_secs(interval_secs.max(1)));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await; // 跳过立即触发
            loop {
                ticker.tick().await;
                me.probe_once().await;
            }
        });
    }

    /// realtime 初始快照：所有已知目标的端口帧。
    pub async fn snapshot(&self) -> Vec<PortsEvent> {
        let keys: Vec<TargetKey> = {
            let state = self.ports_state.lock().await;
            state.keys().cloned().collect()
        };
        let mut out = Vec::with_capacity(keys.len());
        for (kind, id) in keys {
            out.push(self.build_event(&kind, &id).await);
        }
        out
    }

    // ------------------------------------------------------------------
    // REST 入口
    // ------------------------------------------------------------------

    /// 存库 + 立即（重新）拉起 lt。`subdomain` 为空 = 随机。`auto_start` 是用户
    /// 在编辑弹窗里勾选的"随目标启动自动拉起"开关，随配置一起落库，但**不影响
    /// 本次的立即起隧道**——点保存永远马上起一次，方便预览分配到的域名。
    /// 返回 lt **立即** spawn 失败时的错误说明（如未安装 lt）；spawn 成功（URL
    /// 稍后异步解析）时返回 None。
    async fn apply_tunnel(
        &self,
        target_kind: &str,
        target_id: &str,
        port: u16,
        subdomain: Option<String>,
        auto_start: bool,
    ) -> anyhow::Result<Option<String>> {
        let sub = subdomain
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let db = self.db.clone();
        let (k, i, s) = (
            target_kind.to_string(),
            target_id.to_string(),
            sub.clone(),
        );
        tokio::task::spawn_blocking(move || {
            db.upsert_port_tunnel(&k, &i, port, s.as_deref(), auto_start)
        })
        .await??;
        // 立即（重新）拉起隧道以应用新子域名：先停旧的，再按新配置起。
        self.stop_tunnel_process(target_kind, target_id, port).await;
        let spawn_err = self
            .ensure_tunnel(target_kind, target_id, port, sub, auto_start)
            .await;
        self.emit_target(target_kind, target_id).await;
        Ok(spawn_err)
    }

    /// 设置端口的动态域名并**同步等待** lt 分配结果，用于 REST 让前端立刻拿到域名。
    ///
    /// 起隧道后不立即返回，而是轮询该端口隧道状态直到出终态：
    /// - `Active`（拿到公网 URL）→ 返回带 `url` 的 `TunnelInfo`；
    /// - `Error`（未安装 lt、spawn 失败）→ 返回带 `error` 的 `TunnelInfo`；
    /// - 隧道进程异常退出 / 超时 → 返回 `Error` 态并附说明。
    ///
    /// 上层（api）据 `status == Error` 决定回 4xx 让前端 toast 提示。
    pub async fn set_tunnel_wait(
        &self,
        target_kind: &str,
        target_id: &str,
        port: u16,
        subdomain: Option<String>,
        auto_start: bool,
    ) -> anyhow::Result<TunnelInfo> {
        let sub = subdomain
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        // 立即 spawn 失败（如未安装 lt）：直接把错误带回，不进等待循环。
        if let Some(err) = self
            .apply_tunnel(target_kind, target_id, port, subdomain, auto_start)
            .await?
        {
            return Ok(TunnelInfo {
                enabled: true,
                subdomain: sub,
                url: None,
                status: TunnelStatus::Error,
                error: Some(err),
                auto_start,
            });
        }

        let key: TunnelKey = (target_kind.to_string(), target_id.to_string(), port);
        // lt 分配子域名通常几秒内完成；给足 30s 上限，超时按失败处理。
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            {
                let active = self.active.lock().await;
                match active.get(&key) {
                    Some(t) => match t.status {
                        TunnelStatus::Active => {
                            return Ok(TunnelInfo {
                                enabled: true,
                                subdomain: t.subdomain.clone().or_else(|| sub.clone()),
                                url: t.url.clone(),
                                status: TunnelStatus::Active,
                                error: None,
                                auto_start,
                            });
                        }
                        TunnelStatus::Error => {
                            return Ok(TunnelInfo {
                                enabled: true,
                                subdomain: t.subdomain.clone().or_else(|| sub.clone()),
                                url: None,
                                status: TunnelStatus::Error,
                                error: t.error.clone(),
                                auto_start,
                            });
                        }
                        // Starting / Stopped：URL 尚未解析出来，继续等。
                        _ => {}
                    },
                    // 条目已从 active 摘除：隧道进程已退出且未拿到 URL —— 视为失败。
                    None => {
                        return Ok(TunnelInfo {
                            enabled: true,
                            subdomain: sub,
                            url: None,
                            status: TunnelStatus::Error,
                            error: Some(
                                "localtunnel 隧道进程已退出，未能分配域名，请重试".to_string(),
                            ),
                            auto_start,
                        });
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(TunnelInfo {
                    enabled: true,
                    subdomain: sub,
                    url: None,
                    status: TunnelStatus::Error,
                    error: Some(
                        "等待分配动态域名超时，请稍后在端口列表查看隧道状态".to_string(),
                    ),
                    auto_start,
                });
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }

    /// 取消某端口的动态域名（关 lt + 删库）。
    pub async fn remove_tunnel(
        &self,
        target_kind: &str,
        target_id: &str,
        port: u16,
    ) -> anyhow::Result<()> {
        self.stop_tunnel_process(target_kind, target_id, port).await;
        let db = self.db.clone();
        let (k, i) = (target_kind.to_string(), target_id.to_string());
        tokio::task::spawn_blocking(move || db.delete_port_tunnel(&k, &i, port)).await??;
        self.emit_target(target_kind, target_id).await;
        Ok(())
    }

    /// aione 关停时关掉所有 lt 子进程，避免遗留孤儿进程占用子域名。
    pub async fn shutdown(&self) {
        let keys: Vec<TunnelKey> = {
            let active = self.active.lock().await;
            active.keys().cloned().collect()
        };
        for (kind, id, port) in keys {
            self.stop_tunnel_process(&kind, &id, port).await;
        }
    }

    // ------------------------------------------------------------------
    // 探测循环
    // ------------------------------------------------------------------

    async fn probe_once(&self) {
        // 1) 收集运行中目标及其 root pid。
        let targets = self.gather_targets().await;

        // 2) 一次系统扫描（阻塞，放 blocking 池）。
        let scan = match tokio::task::spawn_blocking(PortScan::collect).await {
            Ok(scan) => scan,
            Err(err) => {
                tracing::warn!(error = %err, "port scan task panicked");
                return;
            }
        };

        // 3) 先清掉错误态条目，让本轮重新尝试（自愈：用户装好 lt 后能自动恢复）。
        {
            let mut active = self.active.lock().await;
            active.retain(|_, t| t.status != TunnelStatus::Error);
        }

        let mut live_targets: HashMap<TargetKey, Vec<u16>> = HashMap::new();
        for target in &targets {
            let ports = scan.ports_for_roots(&target.roots);
            live_targets.insert((target.kind.clone(), target.id.clone()), ports);
        }

        // 4) 找出上一轮有、这一轮消失的目标 —— 关掉它们的隧道并清空端口。
        let prev_keys: Vec<TargetKey> = {
            let state = self.ports_state.lock().await;
            state.keys().cloned().collect()
        };
        for key in &prev_keys {
            if !live_targets.contains_key(key) {
                self.stop_target_tunnels(&key.0, &key.1).await;
            }
        }

        // 5) 更新 ports_state，驱动隧道，按需广播。
        let mut changed: Vec<TargetKey> = Vec::new();
        {
            let mut state = self.ports_state.lock().await;
            // 消失目标：置空并标记变化（若之前非空）。
            for key in &prev_keys {
                if !live_targets.contains_key(key) {
                    if state.get(key).map(|p| !p.is_empty()).unwrap_or(false) {
                        changed.push(key.clone());
                    }
                    state.remove(key);
                }
            }
            for (key, ports) in &live_targets {
                let prev = state.get(key);
                if prev.map(|p| p != ports).unwrap_or(true) {
                    changed.push(key.clone());
                }
                state.insert(key.clone(), ports.clone());
            }
        }

        // 6) 对每个目标的端口：命中 enabled 配置的自动起隧道；消失端口停隧道。
        for target in &targets {
            let ports = live_targets
                .get(&(target.kind.clone(), target.id.clone()))
                .cloned()
                .unwrap_or_default();
            self.reconcile_target_tunnels(&target.kind, &target.id, &ports)
                .await;
        }

        // 7) 广播变化目标（去重）。
        changed.sort();
        changed.dedup();
        for (kind, id) in changed {
            self.emit_target(&kind, &id).await;
        }
    }

    /// 对齐某目标的隧道：为开启了自动启动的端口拉起 lt，为已消失端口停 lt。
    async fn reconcile_target_tunnels(&self, kind: &str, id: &str, ports: &[u16]) {
        // 起：命中 auto_start 配置且端口在监听。仅"已配置域名"（`enabled`）
        // 不再足以触发自动拉起——那是移除掉的旧隐式行为，现在必须显式勾选
        // `auto_start` 才会随目标重新出现而自动起隧道。
        for &port in ports {
            let db = self.db.clone();
            let (k, i) = (kind.to_string(), id.to_string());
            let cfg = tokio::task::spawn_blocking(move || db.get_port_tunnel(&k, &i, port))
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
            if let Some(cfg) = cfg {
                if cfg.auto_start {
                    let already = {
                        let active = self.active.lock().await;
                        active.contains_key(&(kind.to_string(), id.to_string(), port))
                    };
                    if !already {
                        self.ensure_tunnel(kind, id, port, cfg.subdomain, true).await;
                    }
                }
            }
        }
        // 停：active 里属于该目标但端口已不在监听列表的隧道。
        let stale: Vec<u16> = {
            let active = self.active.lock().await;
            active
                .keys()
                .filter(|(k, i, p)| k == kind && i == id && !ports.contains(p))
                .map(|(_, _, p)| *p)
                .collect()
        };
        for port in stale {
            self.stop_tunnel_process(kind, id, port).await;
        }
    }

    async fn stop_target_tunnels(&self, kind: &str, id: &str) {
        let ports: Vec<u16> = {
            let active = self.active.lock().await;
            active
                .keys()
                .filter(|(k, i, _)| k == kind && i == id)
                .map(|(_, _, p)| *p)
                .collect()
        };
        for port in ports {
            self.stop_tunnel_process(kind, id, port).await;
        }
    }

    // ------------------------------------------------------------------
    // lt 子进程管理
    // ------------------------------------------------------------------

    /// 若该端口尚无活跃隧道则起一个 lt。已存在（Starting/Active）则跳过。
    /// 返回 lt **立即** spawn 失败时的错误说明（如未安装 lt）；spawn 成功或跳过时
    /// 返回 None（URL 由 `run_tunnel_task` 稍后异步解析）。
    async fn ensure_tunnel(
        &self,
        kind: &str,
        id: &str,
        port: u16,
        subdomain: Option<String>,
        auto_start: bool,
    ) -> Option<String> {
        let key: TunnelKey = (kind.to_string(), id.to_string(), port);
        {
            let active = self.active.lock().await;
            if active.contains_key(&key) {
                return None;
            }
        }
        let lt_host = self.config.read().await.settings.lt_host.trim().to_string();

        // 历史表记一次绑定尝试：binding_key 与 (kind, id, port) 主键同构，
        // 与 port_tunnels 弱关联（无外键）；source 直接复用 kind（"action" | "pm2"）。
        let binding_key = format!("{kind}:{id}:{port}");
        self.record_intranet_tunnel_attempt(
            kind,
            id,
            port,
            subdomain.as_deref(),
            &lt_host,
            &binding_key,
            auto_start,
        )
        .await;

        // action/pm2 路径始终转发到隐式 127.0.0.1（local_host = None），现状不变；
        // "转发 IP" 是手动隧道（`tools::intranet_tunnel`）才有的需求。
        let mut cmd = build_lt_command(port, None, subdomain.as_deref(), &lt_host);

        let gen = self.next_gen.fetch_add(1, Ordering::Relaxed);
        match cmd.spawn() {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                let stop = Arc::new(Notify::new());
                {
                    let mut active = self.active.lock().await;
                    active.insert(
                        key.clone(),
                        ActiveTunnel {
                            gen,
                            status: TunnelStatus::Starting,
                            subdomain: subdomain.clone(),
                            url: None,
                            error: None,
                            stop: stop.clone(),
                        },
                    );
                }
                let me = self.clone();
                tokio::spawn(async move {
                    me.run_tunnel_task(key, gen, child, stdout, stop).await;
                });
                None
            }
            Err(err) => {
                let msg = spawn_lt_error_message(&err);
                tracing::warn!(kind, id, port, error = %err, "spawn lt failed");
                {
                    let mut active = self.active.lock().await;
                    active.insert(
                        key,
                        ActiveTunnel {
                            gen,
                            status: TunnelStatus::Error,
                            subdomain,
                            url: None,
                            error: Some(msg.clone()),
                            stop: Arc::new(Notify::new()),
                        },
                    );
                }
                let db = self.db.clone();
                let (bk, m) = (binding_key.clone(), msg.clone());
                let _ = tokio::task::spawn_blocking(move || {
                    db.mark_intranet_tunnel_error_by_key(&bk, &m)
                })
                .await;
                Some(msg)
            }
        }
    }

    /// 写 `intranet_tunnels` 历史表一次绑定尝试（action/pm2 来源）。失败只记
    /// 警告日志，不影响隧道本身的 spawn 流程——历史表是审计态，不是隧道能否
    /// 工作的前提。见 `db::Database::open_intranet_tunnel_attempt`。
    async fn record_intranet_tunnel_attempt(
        &self,
        kind: &str,
        id: &str,
        port: u16,
        subdomain: Option<&str>,
        lt_host: &str,
        binding_key: &str,
        auto_start: bool,
    ) {
        let db = self.db.clone();
        let source = kind.to_string();
        let target_kind = kind.to_string();
        let target_id = id.to_string();
        let subdomain = subdomain.map(|s| s.to_string());
        let lt_host = if lt_host.is_empty() {
            None
        } else {
            Some(lt_host.to_string())
        };
        let bk = binding_key.to_string();
        let result = tokio::task::spawn_blocking(move || {
            db.open_intranet_tunnel_attempt(crate::db::NewIntranetTunnel {
                source: &source,
                provider: "localtunnel",
                target_kind: Some(&target_kind),
                target_id: Some(&target_id),
                name: "",
                forward_host: "127.0.0.1",
                port,
                subdomain: subdomain.as_deref(),
                lt_host: lt_host.as_deref(),
                auto_start,
                binding_key: &bk,
            })
        })
        .await;
        match result {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => {
                tracing::warn!(kind, id, port, error = %err, "record intranet tunnel attempt failed")
            }
            Err(err) => {
                tracing::warn!(kind, id, port, error = %err, "record intranet tunnel attempt task join failed")
            }
        }
    }

    /// 读取 lt stdout 解析 URL（委托给共享的 `run_lt_reader`）；函数返回即代表
    /// 该 lt 子进程生命周期结束（正常退出 / 异常退出 / 收到 stop 通知）。
    /// 退出时只移除仍属于本任务（gen 匹配）的条目，避免误删同 key 的新隧道；
    /// 历史表落 `stopped` 同理只在"未被更新的 gen 取代"时写，否则会把新一次
    /// 绑定尝试的历史行错误地标记成已停止。
    async fn run_tunnel_task(
        &self,
        key: TunnelKey,
        gen: u64,
        child: tokio::process::Child,
        stdout: Option<tokio::process::ChildStdout>,
        stop: Arc<Notify>,
    ) {
        let (kind, id, port) = key.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reader = tokio::spawn(run_lt_reader(child, stdout, stop, tx));
        while let Some(LtEvent::Url(url)) = rx.recv().await {
            self.mark_tunnel_url(&key, gen, url).await;
        }
        // `rx` 只在 `run_lt_reader` 退出（丢弃 `events` sender）时收到 None，
        // 即该 lt 子进程的生命周期已结束；等它彻底 join 完避免遗留任务。
        let _ = reader.await;

        let should_mark_stopped = {
            let mut active = self.active.lock().await;
            match active.get(&key) {
                Some(t) if t.gen == gen => {
                    active.remove(&key);
                    true
                }
                // 已被 stop_tunnel_process 提前摘除（用户主动停止 / 目标消失）：
                // 仍应写 stopped。
                None => true,
                // 已被更新的 gen 取代（如改子域名重启）：这次退出属于旧任务，
                // 不动 active，也不要用 binding_key 误写覆盖新任务的历史行。
                Some(_) => false,
            }
        };
        if should_mark_stopped {
            let db = self.db.clone();
            let binding_key = format!("{kind}:{id}:{port}");
            let _ = tokio::task::spawn_blocking(move || {
                db.mark_intranet_tunnel_stopped_by_key(&binding_key)
            })
            .await;
        }
        self.emit_target(&kind, &id).await;
    }

    /// 隧道读到 URL：更新 active（仅当 gen 仍匹配）+ 持久化 last_url + 广播。
    async fn mark_tunnel_url(&self, key: &TunnelKey, gen: u64, url: String) {
        let (kind, id, port) = key.clone();
        {
            let mut active = self.active.lock().await;
            match active.get_mut(key) {
                Some(t) if t.gen == gen => {
                    if t.url.as_deref() == Some(url.as_str()) {
                        return; // 无变化
                    }
                    t.url = Some(url.clone());
                    t.status = TunnelStatus::Active;
                    t.error = None;
                }
                // key 已被替换（新 gen）或已移除：本任务的 URL 作废。
                _ => return,
            }
        }
        let db = self.db.clone();
        let (k, i, u) = (kind.clone(), id.clone(), url.clone());
        let _ = tokio::task::spawn_blocking(move || db.update_port_tunnel_url(&k, &i, port, &u))
            .await;
        let db2 = self.db.clone();
        let (binding_key, u2) = (format!("{kind}:{id}:{port}"), url.clone());
        let _ = tokio::task::spawn_blocking(move || {
            db2.mark_intranet_tunnel_active_by_key(&binding_key, &u2)
        })
        .await;
        self.emit_target(&kind, &id).await;
    }

    /// 停某端口的 lt：同步从 active 摘除该条目（释放 key，便于随后按新配置重启），
    /// 并通知其读取任务 kill 子进程。任务退出时 gen 不再匹配，不会重复删/误删。
    async fn stop_tunnel_process(&self, kind: &str, id: &str, port: u16) {
        let key: TunnelKey = (kind.to_string(), id.to_string(), port);
        let removed = {
            let mut active = self.active.lock().await;
            active.remove(&key)
        };
        if let Some(t) = removed {
            // 错误态条目的 stop 是无人 await 的占位 Notify，notify_one 空转，无害。
            t.stop.notify_one();
        }
    }

    // ------------------------------------------------------------------
    // 目标收集 + 事件构造
    // ------------------------------------------------------------------

    async fn gather_targets(&self) -> Vec<Target> {
        let mut targets: Vec<Target> = Vec::new();

        // action runs（含 term-grid 单元格）：running 且有 pid。
        let runs = self.action_runs.list(LogInclusion::None, None).await;
        for run in runs {
            if run.meta.status == ActionRunStatus::Running {
                if let Some(pid) = run.meta.pid {
                    targets.push(Target {
                        kind: TARGET_KIND_ACTION.to_string(),
                        id: run.meta.action_id.clone(),
                        roots: vec![pid],
                    });
                }
            }
        }

        // pm2：online 且有 pid。
        match self.pm2.list_processes().await {
            Ok(procs) => {
                for proc in procs {
                    if proc.status == "online" {
                        if let Some(pid) = proc.pid {
                            targets.push(Target {
                                kind: TARGET_KIND_PM2.to_string(),
                                id: proc.name.clone(),
                                roots: vec![pid],
                            });
                        }
                    }
                }
            }
            Err(err) => {
                tracing::debug!(error = %err, "pm2 list for port probe failed");
            }
        }

        targets
    }

    async fn build_event(&self, kind: &str, id: &str) -> PortsEvent {
        let ports = {
            let state = self.ports_state.lock().await;
            state
                .get(&(kind.to_string(), id.to_string()))
                .cloned()
                .unwrap_or_default()
        };
        // 一次性取该目标的全部 DB 配置。
        let db = self.db.clone();
        let (k, i) = (kind.to_string(), id.to_string());
        let cfgs = tokio::task::spawn_blocking(move || db.list_port_tunnels_for_target(&k, &i))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();

        let active = self.active.lock().await;
        let entries = ports
            .into_iter()
            .map(|port| {
                let cfg = cfgs.iter().find(|c| c.port == port);
                let act = active.get(&(kind.to_string(), id.to_string(), port));
                let tunnel = if cfg.is_some() || act.is_some() {
                    Some(TunnelInfo {
                        enabled: cfg.map(|c| c.enabled).unwrap_or(false),
                        subdomain: act
                            .and_then(|a| a.subdomain.clone())
                            .or_else(|| cfg.and_then(|c| c.subdomain.clone())),
                        url: act
                            .and_then(|a| a.url.clone())
                            .or_else(|| cfg.and_then(|c| c.last_url.clone())),
                        status: act.map(|a| a.status).unwrap_or(TunnelStatus::Stopped),
                        error: act.and_then(|a| a.error.clone()),
                        auto_start: cfg.map(|c| c.auto_start).unwrap_or(false),
                    })
                } else {
                    None
                };
                PortEntry { port, tunnel }
            })
            .collect();

        PortsEvent {
            target_kind: kind.to_string(),
            target_id: id.to_string(),
            ports: entries,
        }
    }

    async fn emit_target(&self, kind: &str, id: &str) {
        let event = self.build_event(kind, id).await;
        let _ = self.sender.send(event);
    }
}

/// 构建拉起 `lt` 的命令。`local_host` 是"转发 IP"需求的落地点（`lt --local-host`，
/// 依据 localtunnel 官方 README 的参数命名；未验证过本机是否装有支持该参数的
/// 版本，若实测参数名不对需要回来改这一处）：`PortManager::ensure_tunnel`
/// （action/pm2 路径）恒传 `None`，隐式转发到 127.0.0.1，行为与现状完全一致；
/// `tools::intranet_tunnel`（手动路径）总是传 `Some(forward_host)`。
pub(crate) fn build_lt_command(
    port: u16,
    local_host: Option<&str>,
    subdomain: Option<&str>,
    lt_host: &str,
) -> Command {
    let mut cmd = Command::new("lt");
    cmd.arg("--port").arg(port.to_string());
    if !lt_host.is_empty() {
        cmd.arg("--host").arg(lt_host);
    }
    if let Some(host) = local_host {
        if !host.is_empty() {
            cmd.arg("--local-host").arg(host);
        }
    }
    if let Some(sub) = subdomain {
        if !sub.is_empty() {
            cmd.arg("--subdomain").arg(sub);
        }
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Linux：让 lt 随 aione 一起退出，避免硬崩溃后遗留孤儿隧道进程。
    #[cfg(target_os = "linux")]
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}

/// `Command::spawn()` 失败时的用户可读说明；未安装 lt（ENOENT）给出安装指引，
/// 其余错误原样带出。action/pm2 与手动路径共用同一份文案。
pub(crate) fn spawn_lt_error_message(err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        "不存在 localtunnel，请安装后再试，执行 `npm install -g localtunnel` 进行安装".to_string()
    } else {
        format!("启动 lt 失败: {err}")
    }
}

/// `run_lt_reader` 向调用方转发的事件。目前只有拿到公网 URL 这一种；子进程
/// 退出本身不通过事件表达——调用方通过 `run_lt_reader` 这个 future 的完成
/// （即 `events` sender 被丢弃、接收端 `recv()` 拿到 `None`）来感知生命周期结束。
pub(crate) enum LtEvent {
    Url(String),
}

/// 读取 lt stdout 解析 URL 并通过 `events` 转发；`select!` 同时监听 child 退出
/// 与 `stop` 通知。函数返回即代表该 lt 子进程的生命周期已结束（正常/异常退出，
/// 或收到 stop 通知后被杀）。`ensure_tunnel`（action/pm2）与 `IntranetTunnelManager`
/// （手动）共用这一份读取/收尾逻辑。
pub(crate) async fn run_lt_reader(
    mut child: tokio::process::Child,
    stdout: Option<tokio::process::ChildStdout>,
    stop: Arc<Notify>,
    events: UnboundedSender<LtEvent>,
) {
    let mut lines = stdout.map(|out| BufReader::new(out).lines());

    loop {
        tokio::select! {
            maybe_line = async {
                match lines.as_mut() {
                    Some(l) => l.next_line().await,
                    None => Ok(None),
                }
            } => {
                match maybe_line {
                    Ok(Some(line)) => {
                        if let Some(url) = extract_url(&line) {
                            let _ = events.send(LtEvent::Url(url));
                        }
                    }
                    // stdout EOF 或读错误：不立即退出，等 child.wait 收尾。
                    Ok(None) | Err(_) => {
                        lines = None;
                    }
                }
            }
            status = child.wait() => {
                tracing::debug!(?status, "lt process exited");
                break;
            }
            _ = stop.notified() => {
                let _ = child.kill().await;
                break;
            }
        }
    }
}

struct Target {
    kind: String,
    id: String,
    roots: Vec<i32>,
}

/// 从 lt 的输出行里抽出公网 URL。lt 打印形如 `your url is: https://xxx.loca.lt`。
fn extract_url(line: &str) -> Option<String> {
    let idx = line
        .find("https://")
        .or_else(|| line.find("http://"))?;
    let rest = &line[idx..];
    let end = rest
        .find(|c: char| c.is_whitespace())
        .unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches(|c| matches!(c, '.' | ',' | ')' | '"'));
    if url.len() > "https://".len() {
        Some(url.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_lt_url() {
        assert_eq!(
            extract_url("your url is: https://tame-cat-42.loca.lt").as_deref(),
            Some("https://tame-cat-42.loca.lt")
        );
    }

    #[test]
    fn extracts_custom_host_url() {
        assert_eq!(
            extract_url("your url is: https://myapp.lt.cloudfame.com ").as_deref(),
            Some("https://myapp.lt.cloudfame.com")
        );
    }

    #[test]
    fn no_url_returns_none() {
        assert!(extract_url("starting tunnel...").is_none());
    }
}
