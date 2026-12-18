mod action;
mod agent_provider;
mod api;
mod command;
mod config;
mod credentials;
mod db;
mod env_file;
mod git;
mod log_tail;
mod mcp;
mod pm2;
mod port_probe;
mod probe;
mod process;
mod realtime;
mod runner;
mod runs_event;
mod runtime;
mod server;
mod service;
mod session;
mod shell;
mod skills;
mod switch_user;
mod templates;
mod term_grid;
mod tools;
mod tunnel;

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use tower_http::trace::TraceLayer;

#[cfg(unix)]
use crate::server::{cluster, reuseport};

const GENERATE_AUTH_TOKEN: &str = "__AIONE_GENERATE_AUTH_TOKEN__";

#[derive(Debug, Parser)]
#[command(
    name = "aione-cli",
    version,
    about = "Local-first CLI/session manager service"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Start the local API and Web UI server.
    Serve {
        /// Host/IP address to bind.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// TCP port to bind.
        #[arg(short, long, default_value_t = 37891)]
        port: u16,
        /// Override the YAML command configuration path.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Override the SQLite database path.
        #[arg(long)]
        database: Option<PathBuf>,
        /// Enable authentication with this token. Can also be set with AIONE_AUTH_TOKEN.
        #[arg(
            long,
            env = "AIONE_AUTH_TOKEN",
            num_args = 0..=1,
            default_missing_value = GENERATE_AUTH_TOKEN
        )]
        auth_token: Option<String>,
        /// Override `server.workers` from the YAML config. When `None`, the
        /// config value (defaulting to 4) is used.
        #[arg(long)]
        workers: Option<u32>,
        /// aione-monihub workspace ID。传了这个参数后，本进程会在提供
        /// API/Web 服务的同时，额外跑一份 Runner 客户端（同进程内的后台
        /// 任务）连接 aione-monihub 并上报本机信息。
        #[arg(long)]
        runner_workspace_id: Option<String>,
        /// aione-monihub 服务端地址，例如 https://monihub.example.com。
        /// 必须与 `--runner-workspace-id` 一起传才会生效。
        #[arg(long)]
        runner_server_url: Option<String>,
        /// 一次性安装令牌。只有本机从未成功注册过时才需要；已注册过的机器
        /// 重连不需要传（忽略多余的 token）。
        #[arg(long)]
        runner_token: Option<String>,
        /// 强制使用本次传入的 `--runner-workspace-id`：本机已绑定到其他
        /// workspace 时，清除本地旧的 Runner 身份（machine_id / runner_id /
        /// runner_secret）并以新身份重新注册，而不是报错退出。已绑定到同一
        /// workspace 时无任何影响（身份保持不变）。旧 workspace 中对应的
        /// Runner 记录不会被删除，会变成离线。
        #[arg(long)]
        runner_force_rebind: bool,
    },
    /// Install and enable the local service for the current operating system.
    Install {
        /// Host/IP address to bind when the service starts.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// TCP port to bind when the service starts.
        #[arg(short, long, default_value_t = 37891)]
        port: u16,
        /// Override the YAML command configuration path.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Override the SQLite database path.
        #[arg(long)]
        database: Option<PathBuf>,
        /// Enable authentication with this token. Can also be set with AIONE_AUTH_TOKEN.
        #[arg(
            long,
            env = "AIONE_AUTH_TOKEN",
            num_args = 0..=1,
            default_missing_value = GENERATE_AUTH_TOKEN
        )]
        auth_token: Option<String>,
        /// aione-monihub workspace ID。传了这个参数后，安装出来的系统服务
        /// 在提供 API/Web 服务的同时，也会跑 Runner 客户端上报本机信息。
        #[arg(long)]
        runner_workspace_id: Option<String>,
        /// aione-monihub 服务端地址。必须与 `--runner-workspace-id` 一起传
        /// 才会生效。
        #[arg(long)]
        runner_server_url: Option<String>,
        /// 一次性安装令牌；全新机器首次安装 Runner 身份时必填。
        #[arg(long)]
        runner_token: Option<String>,
        /// Install完成后立即启动服务（等价于 install 之后再跑一次 start）。
        #[arg(long)]
        start: bool,
    },
    /// Uninstall the local service.
    Uninstall,
    /// Start the installed local service.
    Start,
    /// Stop the installed local service.
    Stop,
    /// Restart the installed local service.
    Restart,
    /// Show the installed local service status.
    Status,
    /// Manage the environment inherited by the local service.
    Env {
        #[command(subcommand)]
        command: EnvCommands,
    },
    /// Print resolved local paths used by the service.
    Paths,
    /// Runner 客户端：连接 aione-monihub 并上报本机信息。
    Runner {
        #[command(subcommand)]
        command: RunnerCommands,
    },
}

#[derive(Debug, Subcommand)]
enum RunnerCommands {
    /// 检测并安装 GitHub Releases 上的新版本（停服务→替换二进制→启动）。
    Upgrade {
        /// 可选 GitHub token，提高匿名速率限制。
        #[arg(long, env = "GITHUB_TOKEN")]
        github_token: Option<String>,
    },
    /// 供安装脚本调用的一机一 workspace 预检（design.md D2）：本地没有身份
    /// 记录或 workspace 一致 → 退出码 0；不一致 → 打印错误、退出码 1。
    /// 不发起任何网络请求、不下载、不写配置。
    Precheck {
        #[arg(long)]
        workspace_id: String,
        #[arg(long)]
        config: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum EnvCommands {
    /// Sync current PATH and PM2_HOME into the service environment file.
    Sync,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    // 仅 Windows 有意义：若当前进程是被 Windows Service Control Manager
    // 启动的，`try_dispatch_as_service` 会阻塞直到服务停止再返回
    // `Some(result)`；其它所有情况（包括全部非 Windows 平台）返回 `None`，
    // 原样落回下面的普通 CLI 流程。必须在创建 tokio runtime **之前**调用
    // ——`StartServiceCtrlDispatcherW` 需要在进程早期、未进入其它事件循环
    // 时从主线程发起。
    if let Some(result) = service::try_dispatch_as_service() {
        return result;
    }

    let cli = Cli::parse();
    run_command_blocking_with(cli)
}

/// 供 `service.rs` 的 Windows 服务回调复用：构建一个新的 tokio runtime，
/// 解析**当前进程**的真实命令行（SCM 启动时已经把安装时固定的参数拼进了
/// 进程的 `ImagePath`，等价于普通 CLI 调用，见 service.rs 顶部模块文档），
/// 然后跑一次完整的命令分发。
pub fn run_command_blocking() -> anyhow::Result<()> {
    run_command_blocking_with(Cli::parse())
}

fn run_command_blocking_with(cli: Cli) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new().context("building tokio runtime")?;
    runtime.block_on(run_command(cli))
}

async fn run_command(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Commands::Serve {
            host,
            port,
            config,
            database,
            auth_token,
            workers,
            runner_workspace_id,
            runner_server_url,
            runner_token,
            runner_force_rebind,
        } => {
            serve(
                host,
                port,
                config,
                database,
                auth_token,
                workers,
                runner_workspace_id,
                runner_server_url,
                runner_token,
                runner_force_rebind,
            )
            .await?;
        }
        Commands::Install {
            host,
            port,
            config,
            database,
            auth_token,
            runner_workspace_id,
            runner_server_url,
            runner_token,
            start,
        } => {
            let auth_token = resolve_auth_token(auth_token);
            if let Some(token) = &auth_token {
                println!("auth token: {token}");
                println!(
                    "web ui after service start: http://{host}:{port}/?token={}",
                    url_encode(token)
                );
                println!("api auth: Authorization: Bearer {token}");
            }
            if let Some(workspace_id) = &runner_workspace_id {
                runner::identity::precheck_workspace(
                    &config::Paths::resolve(config.clone(), None)?,
                    workspace_id,
                )?;
            }
            service::install(service::ServiceInstallOptions {
                command: service::ServiceCommand::Serve {
                    host,
                    port,
                    config,
                    database,
                    auth_token,
                    runner_workspace_id,
                    runner_server_url,
                    runner_token,
                },
            })?;
            if start {
                service::start()?;
            }
        }
        Commands::Uninstall => {
            service::uninstall()?;
        }
        Commands::Start => {
            service::start()?;
        }
        Commands::Stop => {
            service::stop()?;
        }
        Commands::Restart => {
            service::restart()?;
        }
        Commands::Status => {
            service::status()?;
        }
        Commands::Env { command } => match command {
            EnvCommands::Sync => {
                let env_path = service::sync_environment()?;
                println!("synced service environment {}", env_path.display());
            }
        },
        Commands::Paths => {
            let paths = config::Paths::resolve(None, None)?;
            println!("config: {}", paths.config.display());
            println!("database: {}", paths.database.display());
            println!("home: {}", paths.home.display());
            println!("service_env: {}", service::service_env_path()?.display());
        }
        Commands::Runner { command } => match command {
            RunnerCommands::Upgrade { github_token } => {
                runner::upgrade::run(github_token.as_deref()).await?;
            }
            RunnerCommands::Precheck {
                workspace_id,
                config,
            } => {
                let paths = config::Paths::resolve(config, None)?;
                runner::identity::precheck_workspace(&paths, &workspace_id)?;
                println!("ok");
            }
        },
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn serve(
    host: String,
    port: u16,
    config: Option<PathBuf>,
    database: Option<PathBuf>,
    auth_token: Option<String>,
    workers_override: Option<u32>,
    runner_workspace_id: Option<String>,
    runner_server_url: Option<String>,
    runner_token: Option<String>,
    runner_force_rebind: bool,
) -> anyhow::Result<()> {
    config::ensure_home_layout(config.as_deref()).context("initializing ~/.aione-cli")?;
    if let Some(env_path) = service::load_synced_environment()? {
        println!("loaded service environment {}", env_path.display());
    }
    let auth_token = resolve_auth_token(auth_token);
    let printed_auth_token = auth_token.clone();

    // ---- Multi-worker fork decision -------------------------------------
    //
    // Resolve `server.workers` from a cheap config read (no DB open, no
    // background tasks spawned) so the master can fork its workers *before*
    // paying for a full `AppState::new()`. The master itself never serves
    // HTTP requests and must not end up running its own copy of the
    // pm2/term-grid/probe/sampler background pollers — that used to happen
    // because `AppState::new()` ran unconditionally ahead of this decision.
    let is_child = std::env::var_os("AIONE_WORKER_CHILD").is_some();
    let (_, precheck_config) = config::load_config(config.clone())?;
    let (workers_source, workers_value) = match workers_override {
        Some(n) => ("--workers", n),
        None => ("config", precheck_config.server.workers),
    };
    println!(
        "aione-cli workers: {} (from {})",
        workers_value, workers_source
    );
    // Runner 客户端只在"master"里起一份：workers==1 时当前进程本身就是
    // master；workers>1 时 master 不走下面的 HTTP serving 代码（见下方
    // `run_master` 分支），但在那之前会先 spawn 这个后台任务。worker 子
    // 进程由 `run_master` 用固定参数拉起，那组参数里天然不带
    // `--runner-*`，所以子进程解析出来的这三个值必然是 `None`，不会重复
    // 起 Runner。
    if !is_child {
        if let (Some(workspace_id), Some(server_url)) =
            (runner_workspace_id.clone(), runner_server_url.clone())
        {
            let runner_paths = config::Paths::resolve(config.clone(), database.clone())?;
            let token = runner_token.clone();
            tokio::spawn(async move {
                if let Err(err) = runner::client::run(
                    runner_paths,
                    workspace_id,
                    server_url,
                    token,
                    runner_force_rebind,
                )
                .await
                {
                    tracing::error!(error = %err, "runner client exited with error");
                }
            });
        }
    }
    #[cfg(not(unix))]
    if workers_value > 1 && !is_child {
        eprintln!("aione-cli: multi-worker mode is not supported on this platform; running a single process");
    }
    #[cfg(unix)]
    if workers_value > 1 && !is_child {
        return run_master(
            host,
            port,
            config,
            database,
            auth_token,
            workers_value,
            precheck_config.server.worker_stop_grace_secs,
        )
        .await;
    }
    if is_child {
        eprintln!(
            "aione-cli worker child process started (pid {})",
            std::process::id()
        );
    }

    let state = api::AppState::new(config, database, auth_token).await?;
    if let Some(n) = workers_override {
        state.inner.config.write().await.server.workers = n;
    }
    // 启动 agent_provider 定时备份 + 清理 + 版本扫描
    {
        let db = state.inner.db.clone();
        // Seed the builtin agent registry on startup. Idempotent
        // (insert ... on conflict do update).
        if let Err(err) = crate::agent_provider::agents::sync_registry_to_db(&db) {
            tracing::warn!(error = %err, "failed to sync agent registry on startup");
        }
        // Task 1 fix: cleanup_old_backups is a free function in
        // `agent_provider::backups` (the `AgentProviderDb` trait was removed).
        crate::agent_provider::backups::cleanup_old_backups(&db).ok();
        crate::agent_provider::backups::spawn_scheduled_backup_loop(db.clone());
        // 每小时 + 启动首轮：扫描每个 builtin agent 的本地 + 远端版本，
        // 写回 ap_agents 的 5 个版本相关列（installed_version / latest_version /
        // latest_version_checked_at / latest_version_error / upgrade_available）。
        // 失败仅 warn 不阻断；单条 agent 失败由内部循环兜底，不影响其他三条。
        let registry_url = state
            .inner
            .config
            .read()
            .await
            .settings
            .npm_registry_url
            .clone();
        let github_token = state
            .inner
            .config
            .read()
            .await
            .settings
            .github_token
            .clone();
        crate::agent_provider::scheduler::spawn_agent_version_scan_loop(
            db,
            registry_url,
            github_token,
            state.inner.heartbeats.clone(),
        );
    }
    // Startup check: if the credentials file is present, the service MUST be
    // running as root. Spawning an Action child as a different uid is only
    // possible for a privileged parent. We deliberately panic (not warn)
    // here — silently downgrading to "no user switching" would leave an
    // Action's `user_credential_id` field ineffective, which is exactly
    // the kind of surprise operators should see immediately.
    enforce_credentials_root_requirement(&state);
    load_credentials_into_state(&state).await;
    // Startup orphan reconciler: a hard service restart (panic / OOM /
    // SIGKILL) can leave `runs` rows in `state='running'` because
    // `finish_run` never had a chance to record a terminal status. Mark
    // them `abandoned` here so the next `/api/action-runs` snapshot
    // surfaces a stable, non-`running` state to the frontend instead of
    // a "ghost" running badge.
    {
        let grace_secs = {
            state
                .inner
                .config
                .read()
                .await
                .settings
                .runs_reconcile_grace_secs
        };
        // 跨重启存活：先按 PID 探活 attach 仍然活着的 run；
        // 再用 grace 窗口兜底回收没有 PID 信息的旧记录。
        // `runs_detached = false` 时跳过 rehydrate，回到旧的
        // "全部 abandoned" 语义，便于回滚。
        let runs_detached = state.inner.config.read().await.settings.runs_detached;
        let rehydrate_result = if runs_detached {
            state.inner.action_runs.rehydrate().await
        } else {
            Ok((0, 0))
        };
        match rehydrate_result {
            Ok((reattached, abandoned)) => {
                tracing::info!(
                    reattached,
                    abandoned,
                    "rehydrated action runs after restart"
                );
            }
            Err(err) => {
                tracing::warn!(error = %err, "action run rehydrate failed");
            }
        }
        // `rehydrate()` already reconciles every `running` row (PID-alive
        // reattach + grace fallback for PID-less rows) when `runs_detached`
        // is on. Running the old time-only reconciler unconditionally right
        // after would re-sweep the rows `rehydrate()` just reattached as
        // alive and immediately flip them back to `abandoned`, since its
        // cutoff (`now - grace_secs`) matches any `started_at` in the past.
        // Only fall back to it when `rehydrate()` didn't run at all.
        if !runs_detached {
            match state.inner.db.reconcile_running_runs(grace_secs) {
                Ok(ids) if !ids.is_empty() => {
                    tracing::info!(
                        count = ids.len(),
                        grace_secs,
                        "reconciled orphan action runs to abandoned"
                    );
                }
                Ok(_) => {
                    tracing::debug!("startup orphan reconciler found no stale running rows");
                }
                Err(err) => {
                    tracing::warn!(error = %err, "startup orphan reconciler failed");
                }
            }
        }
    }
    // 内网穿透历史表的启动期 reconcile：把陈旧的 starting/running 行清成
    // stopped（重启后旧 lt 子进程必然已退出）。必须在下面的自启动钩子拉起
    // 新行之前执行，否则会有"reconcile 把刚拉起的新行也标成 stopped"的竞态。
    match state.inner.db.reconcile_stale_intranet_tunnels() {
        Ok(count) if count > 0 => {
            tracing::info!(count, "reconciled stale intranet tunnels to stopped");
        }
        Ok(_) => {
            tracing::debug!("startup intranet tunnel reconciler found no stale rows");
        }
        Err(err) => {
            tracing::warn!(error = %err, "startup intranet tunnel reconciler failed");
        }
    }
    let shutdown_state = state.clone();
    let cleanup_state = state.clone();

    // Auto-start hook: 延时执行所有开启自启动的 action / term_grid cell。
    // 延时可在 settings.auto_start_delay_secs 调整，给 Web UI / SSE 一个连接窗口。
    let auto_start_state = state.clone();
    tokio::spawn(async move {
        let (delay_secs, enabled_entries) = {
            let cfg = auto_start_state.inner.config.read().await;
            let delay = cfg.settings.auto_start_delay_secs;
            match auto_start_state.inner.db.list_auto_start_entries() {
                Ok(entries) => (
                    delay,
                    entries
                        .into_iter()
                        .filter(|e| e.enabled)
                        .collect::<Vec<_>>(),
                ),
                Err(err) => {
                    tracing::warn!(error = %err, "auto-start: list entries failed");
                    return;
                }
            }
        };
        if enabled_entries.is_empty() {
            tracing::debug!(delay_secs, "auto-start: no enabled entries, skipping");
            return;
        }
        tracing::info!(
            count = enabled_entries.len(),
            delay_secs,
            "auto-start: scheduled tasks, waiting before kick-off"
        );
        tokio::time::sleep(std::time::Duration::from_secs(delay_secs)).await;
        tracing::info!(
            count = enabled_entries.len(),
            "auto-start: delay elapsed, executing auto-start entries"
        );
        let mut handles = Vec::with_capacity(enabled_entries.len());
        for entry in enabled_entries {
            if auto_start_state
                .inner
                .action_runs
                .is_action_running(&entry.target_id)
                .await
            {
                tracing::debug!(
                    target_id = %entry.target_id,
                    "auto-start: target already running, skipping"
                );
                continue;
            }
            let (target_kind, target_id) = (entry.target_kind.clone(), entry.target_id.clone());
            let state = auto_start_state.clone();
            handles.push(tokio::spawn(async move {
                let cfg = state.inner.config.read().await;
                let cmd = match target_kind.as_str() {
                    "action" => cfg.commands.iter().find(|c| c.id == target_id).cloned(),
                    "term_grid" => state
                        .inner
                        .term_grid
                        .find_action(&cfg.term_grid_links, &target_id)
                        .ok()
                        .flatten(),
                    _ => None,
                };
                drop(cfg);
                let Some(cmd) = cmd else {
                    tracing::warn!(
                        target_kind = %target_kind,
                        target_id = %target_id,
                        "auto-start: target action not found, possibly deleted"
                    );
                    return false;
                };
                if let Err(err) = state
                    .inner
                    .action_runs
                    .run(cmd, crate::action::ActionRunRequest::default())
                    .await
                {
                    tracing::warn!(
                        target_id = %target_id,
                        error = %err,
                        "auto-start: failed to launch"
                    );
                    return false;
                }
                tracing::info!(
                    target_kind = %target_kind,
                    target_id = %target_id,
                    "auto-start: launched"
                );
                true
            }));
        }
        let total = handles.len();
        let results = futures_util::future::join_all(handles).await;
        let succeeded = results.iter().filter(|r| matches!(r, Ok(true))).count();
        tracing::info!(
            total,
            succeeded,
            failed = total - succeeded,
            "auto-start: finished executing auto-start entries"
        );
    });

    // Auto-start hook（内网穿透 · 手动隧道）：延时执行所有勾选了"自动启动"的
    // 手动隧道。复用同一个 auto_start_delay_secs，不新增独立配置项。独立
    // tokio::spawn 块（不复用上面 action 自启动的 block）：目标类型不同，
    // 混在一起会让函数更难读。
    let intranet_auto_start_state = state.clone();
    tokio::spawn(async move {
        let (delay_secs, entries) = {
            let cfg = intranet_auto_start_state.inner.config.read().await;
            let delay = cfg.settings.auto_start_delay_secs;
            match intranet_auto_start_state
                .inner
                .db
                .list_auto_start_intranet_tunnels()
            {
                Ok(entries) => (delay, entries),
                Err(err) => {
                    tracing::warn!(error = %err, "auto-start intranet tunnels: list entries failed");
                    return;
                }
            }
        };
        if entries.is_empty() {
            tracing::debug!(
                delay_secs,
                "auto-start intranet tunnels: no enabled entries, skipping"
            );
            return;
        }
        tracing::info!(
            count = entries.len(),
            delay_secs,
            "auto-start intranet tunnels: scheduled, waiting before kick-off"
        );
        tokio::time::sleep(std::time::Duration::from_secs(delay_secs)).await;
        tracing::info!(
            count = entries.len(),
            "auto-start intranet tunnels: delay elapsed, executing"
        );
        let mut handles = Vec::with_capacity(entries.len());
        for entry in entries {
            let state = intranet_auto_start_state.clone();
            handles.push(tokio::spawn(async move {
                // 复用同一个 binding_key：重启后的自启动是同一条配置的延续，
                // 按"新增一行历史"处理，与手动点"启动"走同一路径。
                let binding_key = entry.binding_key.clone();
                let result = state
                    .inner
                    .intranet_tunnels
                    .start_manual(
                        &binding_key,
                        &entry.provider,
                        &entry.name,
                        &entry.forward_host,
                        entry.port,
                        entry.subdomain.as_deref(),
                        entry.auto_start,
                    )
                    .await;
                match result {
                    Ok(_) => {
                        tracing::info!(binding_key = %binding_key, "auto-start intranet tunnel: launched");
                        true
                    }
                    Err(err) => {
                        tracing::warn!(
                            binding_key = %binding_key,
                            error = %err,
                            "auto-start intranet tunnel: failed to launch"
                        );
                        false
                    }
                }
            }));
        }
        let total = handles.len();
        let results = futures_util::future::join_all(handles).await;
        let succeeded = results.iter().filter(|r| matches!(r, Ok(true))).count();
        tracing::info!(
            total,
            succeeded,
            failed = total - succeeded,
            "auto-start intranet tunnels: finished executing"
        );
    });

    tokio::spawn(async move {
        loop {
            // Probe events are now pruned on their own 30s loop in
            // `ProbeEventManager::spawn_periodic_cleanup`. This loop only
            // sweeps the `runs` table and records the tick into heartbeats.
            let started = std::time::Instant::now();
            let runs_retention = {
                let cfg = cleanup_state.inner.config.read().await;
                cfg.settings.runs_retention_days
            };
            if let Err(err) = cleanup_state
                .inner
                .db
                .delete_runs_older_than(runs_retention)
            {
                tracing::warn!("runs cleanup failed: {err}");
                cleanup_state
                    .inner
                    .heartbeats
                    .record_error("cleanup", err.to_string());
            } else {
                tracing::debug!(
                    retention_days = runs_retention,
                    "runs retention sweep completed"
                );
            }
            cleanup_state
                .inner
                .heartbeats
                .record_tick("cleanup", started);
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });

    let app = api::router(state).layer(TraceLayer::new_for_http());
    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    // SO_REUSEPORT lets every worker bind the same address simultaneously;
    // the kernel load-balances new connections across them.
    #[cfg(not(unix))]
    let std_listener = std::net::TcpListener::bind(addr)?;
    #[cfg(unix)]
    let std_listener = match reuseport::build_reuseport_listener(addr) {
        Ok(l) => l,
        Err(err) if workers_value > 1 => {
            tracing::warn!(
                error = %err,
                "SO_REUSEPORT bind failed; first worker wins, others will hit EADDRINUSE"
            );
            std::net::TcpListener::bind(addr)?
        }
        Err(err) => return Err(err.into()),
    };
    let local_addr = std_listener.local_addr()?;
    println!("aione-cli listening on http://{local_addr}");
    if let Some(token) = printed_auth_token {
        println!("auth token: {token}");
        println!("web ui: http://{local_addr}/?token={}", url_encode(&token));
        println!("api auth: Authorization: Bearer {token}");
    }
    let listener = tokio::net::TcpListener::from_std(std_listener)?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown_state))
        .await?;
    Ok(())
}

/// Run the master process: fork N-1 worker subprocesses, supervise them,
/// restart on crash, and clean up on SIGTERM / SIGINT. The master itself
/// never serves HTTP requests.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
async fn run_master(
    host: String,
    port: u16,
    config: Option<PathBuf>,
    database: Option<PathBuf>,
    auth_token: Option<String>,
    worker_count: u32,
    grace_secs: u64,
) -> anyhow::Result<()> {
    use std::ffi::OsString;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let child_count = worker_count.saturating_sub(1);
    eprintln!(
        "aione-cli master (pid {}) spawning {} worker(s)",
        std::process::id(),
        child_count
    );

    let program = std::env::current_exe().context("resolving current_exe for fork")?;
    let mut args: Vec<OsString> = vec![OsString::from("serve")];
    args.push(OsString::from("--host"));
    args.push(OsString::from(&host));
    args.push(OsString::from("--port"));
    args.push(OsString::from(port.to_string()));
    if let Some(c) = &config {
        args.push(OsString::from("--config"));
        args.push(c.as_os_str().to_os_string());
    }
    if let Some(d) = &database {
        args.push(OsString::from("--database"));
        args.push(d.as_os_str().to_os_string());
    }
    if let Some(a) = &auth_token {
        args.push(OsString::from("--auth-token"));
        args.push(OsString::from(a));
    }
    args.push(OsString::from("--workers"));
    args.push(OsString::from("1"));

    // Tag every child so it can detect it was forked by the master and
    // skip the fork-decision branch in its own `serve()` invocation.
    let extra_env: Vec<(String, String)> =
        vec![("AIONE_WORKER_CHILD".to_string(), "1".to_string())];

    let mut handles = cluster::spawn_workers(child_count, &program, args.clone(), &extra_env)
        .context("spawning worker subprocesses")?;
    cluster::isolate_workers(&mut handles);

    let program_arc = Arc::new(program);
    let args_arc = Arc::new(args);
    let extra_env_arc = Arc::new(extra_env);
    let handles_arc = Arc::new(Mutex::new(handles));

    // Forward the master SIGINT/SIGTERM to workers as SIGTERM, in the
    // background so it does not block the supervise loop below.
    let initial_pids: Vec<u32> = handles_arc
        .lock()
        .unwrap()
        .iter()
        .map(|h| h.child.id())
        .collect();
    tokio::spawn(cluster::forward_signals_to_workers(initial_pids));

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("installing SIGTERM handler for master")?;
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .context("installing SIGINT handler for master")?;

    let mut shutdown_requested = false;
    while !shutdown_requested {
        tokio::select! {
            _ = sigterm.recv() => {
                eprintln!("master: received SIGTERM, shutting down");
                shutdown_requested = true;
            }
            _ = sigint.recv() => {
                eprintln!("master: received SIGINT, shutting down");
                shutdown_requested = true;
            }
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                let mut restart_pending: Vec<usize> = Vec::new();
                {
                    let mut handles = handles_arc.lock().unwrap();
                    for (idx, h) in handles.iter_mut().enumerate() {
                        match h.child.try_wait() {
                            Ok(Some(status)) => {
                                eprintln!(
                                    "master: worker #{} exited ({})",
                                    idx, status
                                );
                                if cluster::can_restart(h) {
                                    restart_pending.push(idx);
                                } else {
                                    eprintln!(
                                        "master: worker #{} restart limit reached, slot left empty",
                                        idx
                                    );
                                }
                            }
                            Ok(None) => continue,
                            Err(err) => {
                                eprintln!(
                                    "master: worker #{} try_wait error: {err}",
                                    idx
                                );
                            }
                        }
                    }
                }
                for idx in restart_pending {
                    let mut handles = handles_arc.lock().unwrap();
                    let h = &mut handles[idx];
                    cluster::record_restart(h);
                    let args_clone = (*args_arc).clone();
                    match cluster::replace_worker(
                        &program_arc,
                        args_clone,
                        extra_env_arc.as_slice(),
                    ) {
                        Ok(new_h) => {
                            let pid = new_h.child.id();
                            h.child = new_h.child;
                            h.started_at = new_h.started_at;
                            eprintln!(
                                "master: worker #{} restarted (pid {pid})",
                                idx
                            );
                        }
                        Err(err) => {
                            eprintln!(
                                "master: failed to restart worker #{}: {err}",
                                idx
                            );
                        }
                    }
                }
            }
        }
    }

    let mut handles = handles_arc.lock().unwrap();
    cluster::wait_with_termination(&mut handles, grace_secs)?;
    Ok(())
}

async fn shutdown_signal(state: api::AppState) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            let _ = signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }

    state.shutdown().await;
}

fn resolve_auth_token(auth_token: Option<String>) -> Option<String> {
    auth_token.map(|token| {
        if token == GENERATE_AUTH_TOKEN {
            uuid::Uuid::new_v4().simple().to_string()
        } else {
            token
        }
    })
}

fn url_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// Verify that the credentials feature has a sensible runtime context.
///
/// Rules (POSIX only):
///   * credentials.json contains entries AND service is not uid 0 -> panic.
///   * credentials.json is absent or empty                -> warn and continue
///     (the feature is simply not enabled).
///   * Windows                                          -> no-op; the
///     credentials module is a stub on that platform.
#[cfg(unix)]
fn enforce_credentials_root_requirement(state: &api::AppState) {
    let path = &state.inner.paths.credentials;
    if !path.exists() {
        tracing::warn!(
            path = %path.display(),
            "user credential feature disabled (no credentials file)"
        );
        return;
    }
    let euid = unsafe { libc::geteuid() };
    if euid != 0 {
        if matches!(
            crate::credentials::CredentialsFile::load(path),
            Ok(Some(file)) if file.credentials.is_empty()
        ) {
            tracing::warn!(
                path = %path.display(),
                "user credential feature disabled (credentials file is empty)"
            );
            return;
        }
        panic!(
            "aione serve must run as root when credentials are configured in {}; remove the credentials or run as root (current euid = {euid})",
            path.display()
        );
    }
}

#[cfg(not(unix))]
fn enforce_credentials_root_requirement(_state: &api::AppState) {}
/// Populate `AppStateInner.credentials` from disk. On any parse error we
/// log a warning and leave the slot at `None` rather than aborting startup
/// — the credentials feature effectively becomes disabled but the rest of
/// the service keeps running.
async fn load_credentials_into_state(state: &api::AppState) {
    let path = state.inner.credentials_path.clone();
    let loaded = match crate::credentials::CredentialsFile::load(&path) {
        Ok(Some(file)) => {
            tracing::info!(
                count = file.credentials.len(),
                path = %path.display(),
                "loaded credentials file"
            );
            Some(file)
        }
        Ok(None) => {
            // First run (or feature never enabled): proactively seed an
            // empty credentials file so downstream handlers see a
            // well-formed `Some(default)` slot instead of `None`. This
            // lets verify requests return a precise "credential not
            // found" instead of the misleading "credentials file not
            // loaded" we would surface otherwise.
            let default_file = crate::credentials::CredentialsFile::default();
            if let Err(err) = default_file.save(&path) {
                tracing::warn!(
                    error = %err,
                    path = %path.display(),
                    "failed to seed empty credentials file; in-memory slot stays None"
                );
                None
            } else {
                tracing::info!(
                    path = %path.display(),
                    "seeded empty credentials file"
                );
                Some(default_file)
            }
        }
        Err(err) => {
            tracing::warn!(
                error = %err,
                path = %path.display(),
                "failed to load credentials file; feature disabled"
            );
            None
        }
    };
    let value = loaded;
    let mut guard = state.inner.credentials.write().await;
    *guard = value;
}
