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
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_action_type_with_legacy_commands() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        fs::write(
            &path,
            r#"commands:
  - id: sample
    name: Sample
    group: tools
    command: echo ok
"#,
        )
        .unwrap();

        let (_, mut config) = load_config(Some(path.clone())).unwrap();
        assert_eq!(config.commands[0].action_type, ActionType::Shell);
        config.commands[0].env.insert("A".into(), "B".into());
        config.commands[0].env_file = Some(PathBuf::from(".env"));
        config.commands[0].env_files = vec![PathBuf::from(".env.local")];
        save_config(&path, &config).unwrap();

        let (_, saved) = load_config(Some(path)).unwrap();
        assert_eq!(saved.commands[0].action_type, ActionType::Shell);
        assert_eq!(saved.commands[0].env["A"], "B");
        assert_eq!(saved.commands[0].env_file, Some(PathBuf::from(".env")));
        assert_eq!(
            saved.commands[0].env_files,
            vec![PathBuf::from(".env.local")]
        );
    }
}

pub fn default_runs_detached() -> bool {
    true
}
