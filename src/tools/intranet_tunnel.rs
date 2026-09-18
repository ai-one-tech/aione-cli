//! 「内网穿透」工具的手动隧道管理。
//!
//! 只管理 `source = 'manual'` 的 lt 子进程；action/pm2 来源的进程仍完全由
//! `crate::tunnel::PortManager` 持有，本模块对它们只转发调用到 `PortManager`
//! 的公开方法（见 `src/api.rs` 的 handler），不重复持有 `Child` 句柄。
//!
//! lt 拉起 / 读取 / 收尾逻辑与 `crate::tunnel` 共享（`build_lt_command` /
//! `spawn_lt_error_message` / `run_lt_reader`），避免两套隧道实现分叉。

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::{Mutex, Notify, RwLock};

use crate::config::AppConfig;
use crate::db::{Database, IntranetTunnelRecord, IntranetTunnelStatus, NewIntranetTunnel};

/// 一条手动隧道的运行态。不需要 `gen`（不同于 `PortManager::ActiveTunnel`）：
/// 同一 `binding_key` 同一时间只允许一个活跃任务，`start_manual` 在任务仍
/// 活跃时直接拒绝重复启动，不存在新旧任务并存的竞态。
struct ActiveManualTunnel {
    /// 对应 `intranet_tunnels` 历史行 id，收尾时按 id 更新（手动来源专用路径）。
    id: String,
    status: IntranetTunnelStatus,
    url: Option<String>,
    error: Option<String>,
    /// 通知读取任务停止并 kill lt 子进程。
    stop: Arc<Notify>,
}

#[derive(Clone)]
pub struct IntranetTunnelManager {
    config: Arc<RwLock<AppConfig>>,
    db: Database,
    active: Arc<Mutex<HashMap<String, ActiveManualTunnel>>>,
}

impl IntranetTunnelManager {
    pub fn new(config: Arc<RwLock<AppConfig>>, db: Database) -> Self {
        Self {
            config,
            db,
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// 新建/"启动"手动隧道，同步等待到终态（URL 或 error）再返回，沿用
    /// `PortManager::set_tunnel_wait` 的体验。`binding_key` 首次创建时由调用方
    /// 生成（`Uuid::new_v4()`），"启动"续绑定时复用同一个 key——续绑定在
    /// `open_intranet_tunnel_attempt` 里体现为同一 binding_key 的下一行历史。
    pub async fn start_manual(
        &self,
        binding_key: &str,
        provider: &str,
        name: &str,
        forward_host: &str,
        port: u16,
        subdomain: Option<&str>,
        auto_start: bool,
    ) -> anyhow::Result<IntranetTunnelRecord> {
        // 浅层 match：目前只有一个分支。等真正要接入第二种方式（如 ngrok）时，
        // 再把这里提炼成 trait 更稳妥——现在只有一个真实实现，抽象没有第二个
        // 用例验证是否合适，容易抽错。
        match provider {
            "localtunnel" => {}
            other => {
                anyhow::bail!("暂不支持该内网穿透方式：{other}（目前仅支持 localtunnel）")
            }
        }

        {
            let active = self.active.lock().await;
            if active.contains_key(binding_key) {
                anyhow::bail!("该内网穿透正在启动或运行中，无需重复启动");
            }
        }

        let lt_host = self.config.read().await.settings.lt_host.trim().to_string();

        let record = {
            let db = self.db.clone();
            let (bk, provider, nm, fh, sd, lh) = (
                binding_key.to_string(),
                provider.to_string(),
                name.to_string(),
                forward_host.to_string(),
                subdomain.map(|s| s.to_string()),
                if lt_host.is_empty() {
                    None
                } else {
                    Some(lt_host.clone())
                },
            );
            tokio::task::spawn_blocking(move || {
                db.open_intranet_tunnel_attempt(NewIntranetTunnel {
                    source: "manual",
                    provider: &provider,
                    target_kind: None,
                    target_id: None,
                    name: &nm,
                    forward_host: &fh,
                    port,
                    subdomain: sd.as_deref(),
                    lt_host: lh.as_deref(),
                    auto_start,
                    binding_key: &bk,
                })
            })
            .await??
        };
        let id = record.id.clone();

        let mut cmd = crate::tunnel::build_lt_command(port, Some(forward_host), subdomain, &lt_host);
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                let msg = crate::tunnel::spawn_lt_error_message(&err);
                let db = self.db.clone();
                let (i, m) = (id.clone(), msg.clone());
                let _ =
                    tokio::task::spawn_blocking(move || db.mark_intranet_tunnel_error(&i, &m))
                        .await;
                anyhow::bail!(msg);
            }
        };

        let stdout = child.stdout.take();
        let stop = Arc::new(Notify::new());
        {
            let mut active = self.active.lock().await;
            active.insert(
                binding_key.to_string(),
                ActiveManualTunnel {
                    id: id.clone(),
                    status: IntranetTunnelStatus::Starting,
                    url: None,
                    error: None,
                    stop: stop.clone(),
                },
            );
        }

        let me = self.clone();
        let bk = binding_key.to_string();
        tokio::spawn(async move {
            me.run_manual_tunnel(bk, child, stdout, stop).await;
        });

        self.wait_for_terminal(binding_key).await
    }

    /// 读取 lt stdout（委托给共享的 `run_lt_reader`），拿到 URL 时更新 active +
    /// 落库；函数返回即代表该 lt 子进程生命周期结束，做收尾（从 active 摘除 +
    /// 落库 stopped）。
    async fn run_manual_tunnel(
        &self,
        binding_key: String,
        child: tokio::process::Child,
        stdout: Option<tokio::process::ChildStdout>,
        stop: Arc<Notify>,
    ) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reader = tokio::spawn(crate::tunnel::run_lt_reader(child, stdout, stop, tx));
        while let Some(crate::tunnel::LtEvent::Url(url)) = rx.recv().await {
            self.mark_manual_url(&binding_key, url).await;
        }
        let _ = reader.await;

        let id = {
            let mut active = self.active.lock().await;
            active.remove(&binding_key).map(|t| t.id)
        };
        if let Some(id) = id {
            let db = self.db.clone();
            let i = id.clone();
            let _ =
                tokio::task::spawn_blocking(move || db.mark_intranet_tunnel_stopped(&i)).await;
        }
    }

    async fn mark_manual_url(&self, binding_key: &str, url: String) {
        let id = {
            let mut active = self.active.lock().await;
            match active.get_mut(binding_key) {
                Some(t) => {
                    if t.url.as_deref() == Some(url.as_str()) {
                        return; // 无变化
                    }
                    t.url = Some(url.clone());
                    t.status = IntranetTunnelStatus::Running;
                    t.error = None;
                    t.id.clone()
                }
                // 条目已被摘除（已停止）：本次 URL 作废。
                None => return,
            }
        };
        let db = self.db.clone();
        let (i, u) = (id, url);
        let _ = tokio::task::spawn_blocking(move || db.mark_intranet_tunnel_active(&i, &u)).await;
    }

    /// 轮询直到终态（`Running` 拿到 URL / `Error` 失败）或条目从 active 消失
    /// （进程自己退出，未拿到 URL）；30s 上限，超时按失败处理。终态后重新读一遍
    /// DB，保证返回值与落库状态一致。
    async fn wait_for_terminal(&self, binding_key: &str) -> anyhow::Result<IntranetTunnelRecord> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        let id = loop {
            {
                let active = self.active.lock().await;
                match active.get(binding_key) {
                    Some(t) => match t.status {
                        IntranetTunnelStatus::Running | IntranetTunnelStatus::Error => {
                            break t.id.clone();
                        }
                        _ => {}
                    },
                    None => {
                        anyhow::bail!("localtunnel 隧道进程已退出，未能分配域名，请重试");
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                anyhow::bail!("等待分配动态域名超时，请稍后在列表查看隧道状态");
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        };

        let db = self.db.clone();
        let i = id.clone();
        let record = tokio::task::spawn_blocking(move || db.get_intranet_tunnel(&i))
            .await??
            .ok_or_else(|| anyhow::anyhow!("intranet tunnel record missing"))?;
        if record.status == IntranetTunnelStatus::Error {
            anyhow::bail!(record
                .error
                .clone()
                .unwrap_or_else(|| "分配动态域名失败".to_string()));
        }
        Ok(record)
    }

    /// 停止手动隧道。有活跃任务时通知其收尾（落库 stopped 由收尾任务完成，
    /// 与 `PortManager::stop_tunnel_process` 同一节奏）；没有活跃任务（例如
    /// 服务重启后前端仍持有一条旧记录、或重复点击"停止"）按幂等处理，直接
    /// 把该 binding_key 最新一行标记为 stopped。
    pub async fn stop_manual(&self, binding_key: &str) -> anyhow::Result<()> {
        let removed = {
            let mut active = self.active.lock().await;
            active.remove(binding_key)
        };
        match removed {
            Some(t) => {
                t.stop.notify_one();
                Ok(())
            }
            None => {
                let db = self.db.clone();
                let bk = binding_key.to_string();
                tokio::task::spawn_blocking(move || db.mark_intranet_tunnel_stopped_by_key(&bk))
                    .await??;
                Ok(())
            }
        }
    }

    /// aione 关停时调用，杀掉所有手动 lt 子进程，避免遗留孤儿进程占用子域名。
    pub async fn shutdown(&self) {
        let stops: Vec<Arc<Notify>> = {
            let active = self.active.lock().await;
            active.values().map(|t| t.stop.clone()).collect()
        };
        for stop in stops {
            stop.notify_one();
        }
    }
}
