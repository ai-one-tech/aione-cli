use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};

use crate::templates;

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub config: PathBuf,
    pub database: PathBuf,
    /// Path to the credentials file (e.g. `<home>/credentials.json`).
    /// Holds OS-user credentials used to switch the active user when running
    /// an Action. Stored separately from `config.yaml` so the file can be
    /// locked down to mode 0600 without affecting the rest of the config.
    pub credentials: PathBuf,
}

impl Paths {
    pub fn resolve(config: Option<PathBuf>, database: Option<PathBuf>) -> anyhow::Result<Self> {
        let home = dirs::home_dir()
            .ok_or_else(|| anyhow!("cannot resolve home directory"))?
            .join(".aione-cli");
        Ok(Self {
            config: config.unwrap_or_else(|| home.join("config.yaml")),
            database: database.unwrap_or_else(|| home.join("aione.sqlite")),
            credentials: home.join("credentials.json"),
            home,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub settings: AppSettings,
    #[serde(default)]
    pub commands: Vec<CommandDefinition>,
    #[serde(default)]
    pub term_grid_links: Vec<TermGridLink>,
    /// Runner 客户端的持久身份。`None` 表示本机从未作为 Runner 安装过。
    /// 首次注册成功后由 `runner::identity` 写入；之后跨进程重启 / 跨版本
    /// 升级都复用同一个 `machine_id`，使服务端分配的 `runner_id` 保持不变。
    #[serde(default)]
    pub runner: Option<RunnerIdentity>,
}

/// Runner 客户端的本地身份记录，持久化在 `~/.aione-cli/config.yaml` 的
/// `runner` 字段下。`machine_id` 由首次启动时生成（UUID v4），此后绝不
/// 重新生成；`runner_id` / `runner_secret` 由服务端在 Register 成功后下发，
/// 写回本文件供后续重连复用（服务端按 `(workspace_id, machine_id)` upsert，
/// 不带 token 的重连只要签名校验通过即可拿回同一个 `runner_id`）。
///
/// `runner_secret` 以明文存在本地磁盘——写入时调用方必须将 `config.yaml`
/// 设为仅当前用户可读写（POSIX 0600 / Windows 等价 ACL），不得在任何日志
/// 中回显该字段。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerIdentity {
    pub machine_id: String,
    #[serde(default)]
    pub runner_id: Option<String>,
    #[serde(default)]
    pub runner_secret: Option<String>,
    pub workspace_id: String,
    pub server_url: String,
}

/// Multi-process worker configuration for the `serve` command.
///
/// `workers` controls how many OS-level worker processes the master forks
/// after binding to the listening port via `SO_REUSEPORT`. Each worker
/// independently runs the full axum startup path so they share no mutable
/// state. Defaults to 4 to replace ad-hoc external multi-instance launches
/// (PM2 / shell loops) that historically pinned RSS at ~48 GB.
/// `worker_stop_grace_secs` bounds the graceful shutdown window when the
/// master forwards SIGTERM to its workers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_workers")]
    pub workers: u32,
    #[serde(default = "default_worker_stop_grace_secs")]
    pub worker_stop_grace_secs: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            workers: default_workers(),
            worker_stop_grace_secs: default_worker_stop_grace_secs(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_terminal_log_lines")]
    pub terminal_log_lines: usize,
    /// Per-line byte cap. Any single log event whose `data` exceeds this is
    /// truncated before being stored or broadcast. Defends against pathological
    /// output (e.g. Protobuf `Debug` dumps) that would otherwise blow up the
    /// list endpoint payload.
    #[serde(default = "default_terminal_log_bytes_per_line")]
    pub terminal_log_bytes_per_line: usize,
    /// Total byte cap across all retained log events for a single run. Once
    /// exceeded, the oldest events are dropped first.
    #[serde(default = "default_terminal_log_bytes_per_run")]
    pub terminal_log_bytes_per_run: usize,
    /// Number of trailing log lines returned by `GET /api/action-runs` for each
    /// run. Set to 0 to omit `logs` entirely from list responses (clients can
    /// still fetch full logs via `GET /api/action-runs/:id`).
    #[serde(default = "default_terminal_log_list_lines")]
    pub terminal_log_list_lines: usize,
    #[serde(default = "default_probe_retention_days")]
    pub probe_retention_days: u32,
    /// Number of days to keep `runs` rows in SQLite before the periodic
    /// cleanup task prunes them. Lower bound 1. Defaults to 7. This only
    /// affects on-disk retention; in-memory action runs are still released as
    /// soon as the child process exits (see `action::finish_run`).
    #[serde(default = "default_runs_retention_days")]
    pub runs_retention_days: u32,
    /// Grace window in seconds for the startup orphan reconciler.
    ///
    /// After a hard service restart (panic/OOM/SIGKILL) any `runs` row left
    /// in `state='running'` belongs to a child process aione no longer
    /// controls. On startup the service marks such rows as `abandoned`
    /// (`see db::Database::reconcile_running_runs`).
    ///
    /// `runs_reconcile_grace_secs = 0` (the default) reclaims every leftover
    /// `running` row immediately. A small positive value (e.g. a few seconds)
    /// lets the reconciler skip rows that started inside the window, in case
    /// a sibling process managed to restart aione before the orphan sweep
    /// caught up. **Use 0 unless you have a specific reason otherwise** —
    /// keeping a `running` row for which aione has lost its handle only
    /// misleads the frontend UI.
    #[serde(default = "default_runs_reconcile_grace_secs")]
    pub runs_reconcile_grace_secs: u64,
    /// 跨重启存活：开启后 `action run` 启动的子进程用 `setsid()` /
    /// `DETACHED_PROCESS` 从 aione-cli 进程组剥离，stdout/stderr 写入
    /// `<data_dir>/runs/<run_id>.log`，重启后通过 `kill(pid, 0)` 探活
    /// 重新挂载。关闭时回到旧的"重启即 abandoned"语义。
    /// 默认 `true`，便于灰度回滚。
    #[serde(default = "default_runs_detached")]
    pub runs_detached: bool,
    /// How often the `Pm2Manager` reconcile task runs `pm2 jlist` to detect
    /// processes that were killed or restarted outside of aione-cli. Lower =
    /// faster detection, higher CPU. Default 30s.
    #[serde(default = "default_pm2_poll_interval_secs")]
    pub pm2_poll_interval_secs: u64,
    /// How often the `TermGridManager` reconcile task re-reads each link's
    /// `.term-grid/*.tg` files to detect external edits. Default 10s.
    #[serde(default = "default_term_grid_poll_interval_secs")]
    pub term_grid_poll_interval_secs: u64,
    /// Sampling interval for the diagnostics history ring buffer. Each
    /// sampler tick records RSS / CPU usage / active task count into the
    /// rolling buffer served by `GET /api/diagnostics/history`.
    #[serde(default = "default_sample_interval_secs")]
    pub sample_interval_secs: u64,
    /// Maximum number of historical samples retained in memory. Bounded to
    /// `[1, 10000]` by `load_config`; the sampler drops the oldest entry
    /// once the buffer is full.
    #[serde(default = "default_history_capacity")]
    pub history_capacity: usize,
    /// 服务启动后延时多久开始执行自启动任务（秒）。给 Web UI / SSE 一个
    /// 连接窗口，避免 CLI 刚起来就把一堆 action 一起跑掉。
    #[serde(default = "default_auto_start_delay_secs")]
    pub auto_start_delay_secs: u64,
    /// npm registry URL，agent_provider 模块按 spec 的 `latest_version_source =
    /// Npm(pkg)` 拉取最新版本时使用。默认公共 registry；企业内网可改为私有
    /// npm 镜像（无需尾斜杠）。不影响 install / upgrade 命令本身 —— 安装仍走
    /// `npm install -g` 默认行为；只影响版本探测的数据源。
    #[serde(default = "default_npm_registry_url")]
    pub npm_registry_url: String,
    /// 可选 GitHub Personal Access Token，用于 agent_provider 模块拉取
    /// hermes 等走 GitHub releases 的 agent 最新版本。带 token 可把匿名速率
    /// 限制从 60 req/h 提到 5000 req/h。生产环境建议配一个低权限 fine-grained
    /// PAT（只需 `public_repo` 读取权限），避免触发 GitHub 限流。
    #[serde(default)]
    pub github_token: Option<String>,
    /// localtunnel（`lt`）动态域名映射时传给 `--host` 的服务器地址，例如
    /// `http://lt.cloudfame.com`。留空 = 使用 localtunnel 默认公共服务器
    /// （loca.lt）。这就是"用自己的服务器 / lt 默认服务器"的切换开关。
    #[serde(default)]
    pub lt_host: String,
    /// lt 服务器的域名后缀，例如 `lt.cloudfame.com`。仅供前台在设置自定义
    /// 子域名时做实时预览（`<label>.<lt_domain_suffix>`）；不影响 `lt` 调用
    /// 本身（分配到的真实 URL 以 lt stdout 为准）。
    #[serde(default)]
    pub lt_domain_suffix: String,
    /// 端口探测循环的间隔（秒）。每轮对运行中的目标（action run / term-grid /
    /// pm2）用 `ss` 扫描其监听的 TCP 端口，并驱动动态域名隧道的起/停。默认 5。
    #[serde(default = "default_port_probe_interval_secs")]
    pub port_probe_interval_secs: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            terminal_log_lines: default_terminal_log_lines(),
            terminal_log_bytes_per_line: default_terminal_log_bytes_per_line(),
            terminal_log_bytes_per_run: default_terminal_log_bytes_per_run(),
            terminal_log_list_lines: default_terminal_log_list_lines(),
            probe_retention_days: default_probe_retention_days(),
            runs_retention_days: default_runs_retention_days(),
            runs_reconcile_grace_secs: default_runs_reconcile_grace_secs(),
            runs_detached: default_runs_detached(),
            pm2_poll_interval_secs: default_pm2_poll_interval_secs(),
            term_grid_poll_interval_secs: default_term_grid_poll_interval_secs(),
            sample_interval_secs: default_sample_interval_secs(),
            history_capacity: default_history_capacity(),
            auto_start_delay_secs: default_auto_start_delay_secs(),
            npm_registry_url: default_npm_registry_url(),
            github_token: None,
            lt_host: String::new(),
            lt_domain_suffix: String::new(),
            port_probe_interval_secs: default_port_probe_interval_secs(),
        }
    }
}

pub fn default_port_probe_interval_secs() -> u64 {
    5
}

pub fn default_terminal_log_lines() -> usize {
    100
}

pub fn default_terminal_log_bytes_per_line() -> usize {
    64 * 1024 // 64 KiB per single log event
}

pub fn default_terminal_log_bytes_per_run() -> usize {
    1024 * 1024 // 1 MiB total per run
}

pub fn default_terminal_log_list_lines() -> usize {
    100
}

pub fn default_probe_retention_days() -> u32 {
    14
}

pub fn default_runs_retention_days() -> u32 {
    7
}

pub fn default_pm2_poll_interval_secs() -> u64 {
    30
}

pub fn default_term_grid_poll_interval_secs() -> u64 {
    10
}

pub fn default_runs_reconcile_grace_secs() -> u64 {
    0
}

pub fn default_auto_start_delay_secs() -> u64 {
    3
}

pub fn default_npm_registry_url() -> String {
    // 不带尾斜杠；调用方（fetch_npm_latest）内部会 trim 一次。
    "https://registry.npmjs.org".to_string()
}

/// Default worker count for the multi-process server. Single-process by
/// default — each additional worker is a full copy of the app (own tokio
/// runtime + its own pm2/term-grid/probe/sampler polling loops), so bump
/// this only when you actually need multi-process HTTP fan-out.
pub fn default_workers() -> u32 {
    1
}

/// Default graceful-shutdown grace window for worker processes.
pub fn default_worker_stop_grace_secs() -> u64 {
    10
}

/// Default sampling interval (seconds) for the diagnostics history ring
/// buffer.
pub fn default_sample_interval_secs() -> u64 {
    5
}

/// Default capacity of the diagnostics history ring buffer. At 5 s per
/// sample this covers ~1 hour of history.
pub fn default_history_capacity() -> usize {
    720
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuthConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandDefinition {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default, rename = "type")]
    pub action_type: ActionType,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub env_file: Option<PathBuf>,
    #[serde(default)]
    pub env_files: Vec<PathBuf>,
    pub command: String,
    #[serde(default)]
    pub params: BTreeMap<String, ParamDefinition>,
    #[serde(default)]
    pub parser: ParserDefinition,
    /// Optional UUID v4 referencing an entry in the credentials file.
    /// When set, the spawned Action shell child is switched to that OS user
    /// identity before exec (POSIX only; ignored on Windows). The
    /// credential lookup happens at spawn time — see `action::run` and
    /// `credentials::CredentialsFile`.
    #[serde(default)]
    pub user_credential_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TermGridLink {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActionType {
    Shell,
}

impl Default for ActionType {
    fn default() -> Self {
        Self::Shell
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamDefinition {
    #[serde(default = "default_param_type")]
    pub r#type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub description: String,
}

fn default_param_type() -> String {
    "string".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ParserDefinition {
    Raw,
    Json,
    Lines,
    Regex { pattern: String },
    Table,
}

impl Default for ParserDefinition {
    fn default() -> Self {
        Self::Raw
    }
}

pub fn ensure_home_layout(config_override: Option<&Path>) -> anyhow::Result<()> {
    let paths = Paths::resolve(config_override.map(Path::to_path_buf), None)?;
    let config_dir = paths
        .config
        .parent()
        .unwrap_or_else(|| paths.home.as_path());
    fs::create_dir_all(config_dir).context("creating aione config directory")?;
    if !paths.config.exists() {
        fs::write(&paths.config, templates::default_config_yaml())
            .with_context(|| format!("writing default config to {}", paths.config.display()))?;
    }
    Ok(())
}

pub fn load_config(config: Option<PathBuf>) -> anyhow::Result<(Paths, AppConfig)> {
    let paths = Paths::resolve(config, None)?;
    ensure_home_layout(Some(&paths.config))?;
    let content = fs::read_to_string(&paths.config)
        .with_context(|| format!("reading config {}", paths.config.display()))?;
    let parsed: AppConfig = serde_yaml::from_str(&content)
        .with_context(|| format!("parsing config {}", paths.config.display()))?;
    validate_config(&parsed)?;
    Ok((paths, parsed))
}

fn validate_config(config: &AppConfig) -> anyhow::Result<()> {
    let workers = config.server.workers;
    if workers < 1 || workers > 64 {
        anyhow::bail!("server.workers must be in [1, 64], got {workers}");
    }
    let capacity = config.settings.history_capacity;
    if capacity < 1 || capacity > 10000 {
        anyhow::bail!("settings.history_capacity must be in [1, 10000], got {capacity}");
    }
    Ok(())
}

pub fn save_config(path: &Path, config: &AppConfig) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).context("creating config directory")?;
    }
    let content = serde_yaml::to_string(config).context("serializing config")?;
    fs::write(path, content).with_context(|| format!("writing config {}", path.display()))?;
    Ok(())
}

pub fn default_runs_detached() -> bool {
    true
}

/// 将 `config.yaml` 锁定为仅当前用户可读写。`config.yaml` 一旦写入
/// `runner.runner_secret`（明文）就不应再对其他系统用户可读，与
/// `credentials.rs` 对 `credentials.json` 的 0600 处理同一思路。
///
/// POSIX：直接 `chmod 0600`。Windows：没有等价的单一 mode 位，这里调用
/// `icacls` 把 ACL 收紧为仅当前用户完全控制 + 移除继承的更宽权限；
/// `icacls` 失败时只记录警告，不阻塞调用方（配置本身已经写成功）。
pub fn secure_config_file_permissions(path: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .with_context(|| format!("reading metadata for {}", path.display()))?
            .permissions();
        perms.set_mode(0o600);
        fs::set_permissions(path, perms)
            .with_context(|| format!("setting 0600 permissions on {}", path.display()))?;
    }
    #[cfg(windows)]
    {
        let username = std::env::var("USERNAME").unwrap_or_default();
        if username.is_empty() {
            return Ok(());
        }
        let path_str = path.to_string_lossy().to_string();
        let status = std::process::Command::new("icacls")
            .arg(&path_str)
            .arg("/inheritance:r")
            .arg("/grant:r")
            .arg(format!("{username}:F"))
            .status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => {
                tracing::warn!(status = %s, path = %path_str, "icacls failed to restrict config.yaml ACL");
            }
            Err(error) => {
                tracing::warn!(%error, path = %path_str, "failed to invoke icacls on config.yaml");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_identity_round_trips_through_yaml() {
        let mut config = AppConfig {
            auth: AuthConfig::default(),
            server: ServerConfig::default(),
            settings: AppSettings::default(),
            commands: Vec::new(),
            term_grid_links: Vec::new(),
            runner: None,
        };
        assert!(config.runner.is_none());

        config.runner = Some(RunnerIdentity {
            machine_id: "machine-1".to_string(),
            runner_id: Some("runner-1".to_string()),
            runner_secret: Some("secret-value".to_string()),
            workspace_id: "ws-1".to_string(),
            server_url: "https://monihub.example.com".to_string(),
        });

        let yaml = serde_yaml::to_string(&config).expect("serialize");
        let parsed: AppConfig = serde_yaml::from_str(&yaml).expect("deserialize");
        let runner = parsed.runner.expect("runner identity present");
        assert_eq!(runner.machine_id, "machine-1");
        assert_eq!(runner.runner_id.as_deref(), Some("runner-1"));
        assert_eq!(runner.workspace_id, "ws-1");
    }

    #[test]
    fn legacy_config_without_runner_field_loads_as_none() {
        let yaml = "auth: {}\nserver: {}\nsettings: {}\ncommands: []\nterm_grid_links: []\n";
        let parsed: AppConfig = serde_yaml::from_str(yaml).expect("deserialize legacy config");
        assert!(parsed.runner.is_none());
    }
}
