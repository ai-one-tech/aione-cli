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
}

impl Paths {
    pub fn resolve(config: Option<PathBuf>, database: Option<PathBuf>) -> anyhow::Result<Self> {
        let home = dirs::home_dir()
            .ok_or_else(|| anyhow!("cannot resolve home directory"))?
            .join(".aione-cli");
        Ok(Self {
            config: config.unwrap_or_else(|| home.join("config.yaml")),
            database: database.unwrap_or_else(|| home.join("aione.sqlite")),
            home,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub settings: AppSettings,
    #[serde(default)]
    pub commands: Vec<CommandDefinition>,
    #[serde(default)]
    pub term_grid_links: Vec<TermGridLink>,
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
    /// How often the `Pm2Manager` reconcile task runs `pm2 jlist` to detect
    /// processes that were killed or restarted outside of aione-cli. Lower =
    /// faster detection, higher CPU. Default 30s.
    #[serde(default = "default_pm2_poll_interval_secs")]
    pub pm2_poll_interval_secs: u64,
    /// How often the `TermGridManager` reconcile task re-reads each link's
    /// `.term-grid/*.tg` files to detect external edits. Default 10s.
    #[serde(default = "default_term_grid_poll_interval_secs")]
    pub term_grid_poll_interval_secs: u64,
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
            pm2_poll_interval_secs: default_pm2_poll_interval_secs(),
            term_grid_poll_interval_secs: default_term_grid_poll_interval_secs(),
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
    Ok((paths, parsed))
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
