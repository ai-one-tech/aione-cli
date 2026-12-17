//! agent_provider 后台定时任务。
//!
//! 当前只有一个 loop —— [`spawn_agent_version_scan_loop`] —— 每小时扫一次
//! 每个 builtin agent 的本地+远端版本，写回 `ap_agents` 表的 5 个版本相关列。
//!
//! 设计参照 `spawn_scheduled_backup_loop`（`agent_provider::backups`），但有两点
//! 不同：
//! - 启动期立刻跑一次首轮（Q21），让前端首次刷新就能看到 `latest_version`，
//!   不必等 1 小时（不像 backup loop 那样 `interval.tick().await` 跳过首次）。
//! - 每个 tick 同时调用 `scan_and_persist_agent_versions` 与 record_tick，
//!   让 `/api/diagnostics/background` 看到这个任务的实际耗时与失败。

use crate::agent_provider::agents::scan_and_persist_agent_versions;
use crate::api::diagnostics::Heartbeats;
use crate::db::Database;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::MissedTickBehavior;

/// 每小时一次（Q3 锁定）。
pub const SCAN_INTERVAL: Duration = Duration::from_secs(3600);
/// 单条远端拉取超时（Q15 锁定）。4 个 agent 并发各 8s，启动期最坏 8s
///（含本地 probe 几乎瞬时）。
pub const PER_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
/// 远端拉取用的 reqwest::Client 创建超时。reqwest::Client::builder() 没有
/// 单独的 timeout 配置项；复用 PER_REQUEST_TIMEOUT 作为 Client 整体默认。
pub const HTTP_CLIENT_TIMEOUT: Duration = PER_REQUEST_TIMEOUT;

/// 后台版本扫描 loop。返回 `JoinHandle<()>` 让 `main.rs` 选择是否要
/// `await` 它（一般 fire-and-forget）。
///
/// `heartbeats` 收到每个 tick 的 `record_tick("agent_versions_scan", ...)`，
/// 由于 `Heartbeats::new()` 的 pre-register 列表目前不含这个 name，第一次
/// `record_tick` 会静默 no-op；待后续把名字加进 pre-register，stats 会自动
/// 出现。这是 observability 损失，不是功能 bug。
pub fn spawn_agent_version_scan_loop(
    db: Database,
    registry_url: String,
    github_token: Option<String>,
    heartbeats: Arc<Heartbeats>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // reqwest::Client 创建一次复用（连接池共享）。
        // 注意: `timeout` 是 client-level default timeout，单个请求可以覆盖。
        let http_client = match reqwest::Client::builder()
            .timeout(HTTP_CLIENT_TIMEOUT)
            .build()
        {
            Ok(c) => c,
            Err(err) => {
                tracing::error!(
                    error = %err,
                    "failed to build reqwest client for agent version scan loop; \
                     loop will exit"
                );
                return;
            }
        };

        // 启动期首轮（Q21）：不等 1h。
        let started = std::time::Instant::now();
        if let Err(err) = scan_and_persist_agent_versions(
            &db,
            &http_client,
            &registry_url,
            github_token.as_deref(),
            PER_REQUEST_TIMEOUT,
        )
        .await
        {
            tracing::warn!(
                error = %err,
                "agent version scan: initial run failed; will retry on schedule"
            );
            heartbeats.record_error("agent_versions_scan", err.to_string());
        }
        heartbeats.record_tick("agent_versions_scan", started);

        // 之后每 SCAN_INTERVAL 一轮。MissedTickBehavior::Delay 让 loop 错过
        // tick 时不"补跑" —— 启动期错过首轮后我们手动跑了，所以这里选 Delay
        // 是合适的。
        let mut ticker = tokio::time::interval(SCAN_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let started = std::time::Instant::now();
            if let Err(err) = scan_and_persist_agent_versions(
                &db,
                &http_client,
                &registry_url,
                github_token.as_deref(),
                PER_REQUEST_TIMEOUT,
            )
            .await
            {
                tracing::warn!(
                    error = %err,
                    "agent version scan: tick failed; continuing"
                );
                heartbeats.record_error("agent_versions_scan", err.to_string());
            }
            heartbeats.record_tick("agent_versions_scan", started);
        }
    })
}
