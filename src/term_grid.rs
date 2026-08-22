use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, RwLock};
use uuid::Uuid;

use crate::config::{ActionType, AppConfig, CommandDefinition, ParserDefinition, TermGridLink};

/// Snapshot/delta events emitted by `TermGridManager` on its broadcast bus.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TermGridEvent {
    /// Snapshot of the current action list for a given link.
    ActionsSnapshot {
        link_id: String,
        actions: Vec<CommandDefinition>,
    },
    /// A link was added (from a /api/term-grid/links POST).
    LinkAdded(TermGridLink),
    /// A link was removed (from a DELETE).
    LinkRemoved(String),
}

/// Holds the `AppConfig`'s `term_grid_links` slice and the broadcast bus that
/// downstream SSE handlers subscribe to. Phase 3a introduced the struct;
/// Phase 3b adds broadcast + a per-link file-poll fallback.
pub struct TermGridManager {
    config: Arc<RwLock<AppConfig>>,
    sender: broadcast::Sender<TermGridEvent>,
}

impl Clone for TermGridManager {
    fn clone(&self) -> Self {
        Self {
            config: Arc::clone(&self.config),
            sender: self.sender.clone(),
        }
    }
}

impl TermGridManager {
    #[allow(dead_code)] // Used by tests; production path is with_poll_interval.
    pub fn new(config: Arc<RwLock<AppConfig>>) -> Self {
        Self::with_poll_interval(config, 10, crate::api::diagnostics::Heartbeats::new())
    }

    /// Construct a `TermGridManager` and spawn its periodic per-link reconcile
    /// loop. `interval_secs` controls how often the manager re-reads each
    /// link's `.term-grid/*.tg` files to detect external edits. The
    /// `heartbeats` registry records one tick per poll cycle.
    pub fn with_poll_interval(
        config: Arc<RwLock<AppConfig>>,
        interval_secs: u64,
        heartbeats: Arc<crate::api::diagnostics::Heartbeats>,
    ) -> Self {
        let (sender, _) = broadcast::channel(1024);
        let manager = Self { config, sender };
        manager.spawn_reconcile(interval_secs.max(1), heartbeats);
        manager
    }

    /// Test-only constructor that does NOT spawn the reconcile loop.
    #[cfg(test)]
    pub fn without_reconcile(config: Arc<RwLock<AppConfig>>) -> Self {
        let (sender, _) = broadcast::channel(1024);
        Self { config, sender }
    }

    #[allow(dead_code)] // Wired into the SSE handler in this task (Phase 3b).
    pub fn subscribe(&self) -> broadcast::Receiver<TermGridEvent> {
        self.sender.subscribe()
    }

    /// Emit a `TermGridEvent` without blocking on Lagged/NoReceivers — per the
    /// three-defence principle, a `send` failure must NOT bubble up as a
    /// mutate error.
    fn broadcast(&self, event: TermGridEvent) {
        let _ = self.sender.send(event);
    }

    /// Compute the current `actions_for_links` snapshot. Used by the SSE
    /// handler to push the initial frame and by the reconcile loop to detect
    /// external edits.
    pub async fn snapshot_actions(&self) -> Vec<CommandDefinition> {
        let config = self.config.read().await;
        self.actions_for_links(&config.term_grid_links)
    }

    #[allow(dead_code)] // Reserved for future per-link granular queries.
    pub async fn snapshot_links_for_link(&self, link_id: &str) -> Option<Vec<CommandDefinition>> {
        let config = self.config.read().await;
        config
            .term_grid_links
            .iter()
            .find(|link| link.id == link_id)
            .and_then(|link| self.actions_for_link(link).ok())
    }

    fn spawn_reconcile(
        &self,
        interval_secs: u64,
        heartbeats: Arc<crate::api::diagnostics::Heartbeats>,
    ) {
        let sender = self.sender.clone();
        let config = Arc::clone(&self.config);
        // We move the file-reading loop into a tokio task. The task consults
        // `self.config` for the current link list on each tick.
        // NOTE: we cannot move `self` (the manager) into the task because the
        // manager is shared via Arc — instead we re-implement the reconcile by
        // reading the config and computing per-link actions directly.
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(interval_secs));
            ticker.tick().await; // skip immediate fire
            loop {
                let started = std::time::Instant::now();
                ticker.tick().await;
                let links = config.read().await.term_grid_links.clone();
                for link in &links {
                    let actions = match Self::read_actions_static(link) {
                        Ok(actions) => actions,
                        Err(err) => {
                            tracing::warn!(error = %err, link = %link.id, "term-grid reconcile failed");
                            heartbeats.record_error("term_grid", err.to_string());
                            continue;
                        }
                    };
                    let _ = sender.send(TermGridEvent::ActionsSnapshot {
                        link_id: link.id.clone(),
                        actions,
                    });
                }
                heartbeats.record_tick("term_grid", started);
            }
        });
    }

    fn read_actions_static(link: &TermGridLink) -> anyhow::Result<Vec<CommandDefinition>> {
        // Static helper that mirrors the (state-less) actions_for_link logic
        // but doesn't require a `&self` reference. Used by the reconcile task.
        Self::actions_for_link_helper(link)
    }

    fn actions_for_link_helper(link: &TermGridLink) -> anyhow::Result<Vec<CommandDefinition>> {
        ensure_term_grid_project(&link.path)?;
        let mut actions = Vec::new();
        for tg_file in tg_files(&link.path)? {
            let file_stem = tg_file
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("tg")
                .to_string();
            let content = fs::read_to_string(&tg_file)
                .with_context(|| format!("reading term-grid config {}", tg_file.display()))?;
            let parsed: TermGridConfig = serde_yaml::from_str(&content)
                .with_context(|| format!("parsing term-grid config {}", tg_file.display()))?;
            let config_name = parsed.name.trim();
            let group = if config_name.is_empty() || config_name == file_stem {
                file_stem.clone()
            } else {
                format!("{} / {}", file_stem, config_name)
            };
            for cell in parsed.cells {
                let Some(cell_command) = &cell.command else {
                    continue;
                };
                let Some(command) = command_for_current_platform(cell_command) else {
                    continue;
                };
                if command.trim().is_empty() {
                    continue;
                }
                let cwd = resolve_cell_cwd(&link.path, cell.cwd.as_deref());
                let env_file = cell.env_file.map(|path| {
                    if path.is_absolute() {
                        path
                    } else {
                        link.path.join(path)
                    }
                });
                let env_files = cell
                    .env_files
                    .into_iter()
                    .map(|path| {
                        if path.is_absolute() {
                            path
                        } else {
                            link.path.join(path)
                        }
                    })
                    .collect();
                let title = if cell.title.trim().is_empty() {
                    cell.id.clone()
                } else {
                    cell.title.trim().to_string()
                };
                actions.push(CommandDefinition {
                    id: format!(
                        "term-grid:{}:{}:{}",
                        link.id,
                        sanitize_id(&file_stem),
                        sanitize_id(&cell.id)
                    ),
                    name: title,
                    group: group.clone(),
                    action_type: ActionType::Shell,
                    description: format!("TermGrid {} / {}", link.name, file_stem),
                    cwd: Some(cwd),
                    env: cell.env,
                    env_file,
                    env_files,
                    command,
                    params: BTreeMap::new(),
                    parser: ParserDefinition::Raw,
                    user_credential_id: None,
                });
            }
        }
        Ok(actions)
    }

    pub fn new_link(&self, path: PathBuf) -> anyhow::Result<TermGridLink> {
        let path = normalize_project_path(path)?;
        ensure_term_grid_project(&path)?;
        Ok(TermGridLink {
            id: Uuid::new_v4().simple().to_string()[..8].to_string(),
            name: project_name(&path),
            path,
        })
    }

    /// Emit a `LinkAdded` event. Called by the api handler after a successful
    /// insert into `AppConfig`.
    #[allow(dead_code)] // Wired into api handler in this task (Phase 3b).
    pub fn notify_link_added(&self, link: TermGridLink) {
        self.broadcast(TermGridEvent::LinkAdded(link));
    }

    /// Emit a `LinkRemoved` event. Called by the api handler after a successful
    /// removal from `AppConfig`.
    #[allow(dead_code)] // Wired into api handler in this task (Phase 3b).
    pub fn notify_link_removed(&self, link_id: &str) {
        self.broadcast(TermGridEvent::LinkRemoved(link_id.to_string()));
    }

    pub fn summarize_link(&self, link: &TermGridLink) -> TermGridLinkSummary {
        TermGridLinkSummary {
            id: link.id.clone(),
            name: link.name.clone(),
            path: link.path.clone(),
            action_count: self
                .actions_for_link(link)
                .map(|actions| actions.len())
                .unwrap_or(0),
        }
    }

    pub fn actions_for_links(&self, links: &[TermGridLink]) -> Vec<CommandDefinition> {
        links
            .iter()
            .flat_map(|link| self.actions_for_link(link).unwrap_or_default())
            .collect()
    }

    pub fn actions_for_link(&self, link: &TermGridLink) -> anyhow::Result<Vec<CommandDefinition>> {
        ensure_term_grid_project(&link.path)?;
        let mut actions = Vec::new();
        for tg_file in tg_files(&link.path)? {
            let file_stem = tg_file
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("tg")
                .to_string();
            let content = fs::read_to_string(&tg_file)
                .with_context(|| format!("reading term-grid config {}", tg_file.display()))?;
            let parsed: TermGridConfig = serde_yaml::from_str(&content)
                .with_context(|| format!("parsing term-grid config {}", tg_file.display()))?;
            let config_name = parsed.name.trim();
            let group = if config_name.is_empty() || config_name == file_stem {
                file_stem.clone()
            } else {
                format!("{} / {}", file_stem, config_name)
            };
            for cell in parsed.cells {
                let Some(cell_command) = &cell.command else {
                    continue;
                };
                let Some(command) = command_for_current_platform(cell_command) else {
                    continue;
                };
                if command.trim().is_empty() {
                    continue;
                }
                let cwd = resolve_cell_cwd(&link.path, cell.cwd.as_deref());
                let env_file = cell.env_file.map(|path| {
                    if path.is_absolute() {
                        path
                    } else {
                        link.path.join(path)
                    }
                });
                let env_files = cell
                    .env_files
                    .into_iter()
                    .map(|path| {
                        if path.is_absolute() {
                            path
                        } else {
                            link.path.join(path)
                        }
                    })
                    .collect();
                let title = if cell.title.trim().is_empty() {
                    cell.id.clone()
                } else {
                    cell.title.trim().to_string()
                };
                actions.push(CommandDefinition {
                    id: format!(
                        "term-grid:{}:{}:{}",
                        link.id,
                        sanitize_id(&file_stem),
                        sanitize_id(&cell.id)
                    ),
                    name: title,
                    group: group.clone(),
                    action_type: ActionType::Shell,
                    description: format!("TermGrid {} / {}", link.name, file_stem),
                    cwd: Some(cwd),
                    env: cell.env,
                    env_file,
                    env_files,
                    command,
                    params: BTreeMap::new(),
                    parser: ParserDefinition::Raw,
                    user_credential_id: None,
                });
            }
        }
        // Preserve the order cells are declared in the .tg file (grid position order),
        // matching how the TermGrid plugin renders cells by array index. Do not
        // re-sort by group/name — that diverges from the plugin's grid layout order.
        Ok(actions)
    }

    pub fn find_action(
        &self,
        links: &[TermGridLink],
        id: &str,
    ) -> anyhow::Result<Option<CommandDefinition>> {
        if !id.starts_with("term-grid:") {
            return Ok(None);
        }
        for link in links {
            if let Some(action) = self
                .actions_for_link(link)?
                .into_iter()
                .find(|action| action.id == id)
            {
                return Ok(Some(action));
            }
        }
        Ok(None)
    }

    /// Read the current links from `self.config`. Convenience for handlers that
    /// already hold the manager but not a read guard.
    #[allow(dead_code)] // Wired into the SSE handler in Phase 3b.
    pub async fn snapshot_links(&self) -> Vec<TermGridLink> {
        self.config.read().await.term_grid_links.clone()
    }

    // Phase 5 will read `interval_secs` from settings. Exposing config today
    // lets us avoid another churn when wiring up the poll loop in 3b.
    #[allow(dead_code)]
    pub fn config(&self) -> Arc<RwLock<AppConfig>> {
        Arc::clone(&self.config)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TermGridLinkSummary {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub action_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
struct TermGridConfig {
    #[serde(default)]
    name: String,
    #[serde(default)]
    cells: Vec<TermGridCell>,
}

#[derive(Debug, Clone, Deserialize)]
struct TermGridCell {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    command: Option<TermGridCommand>,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default, alias = "envFile")]
    env_file: Option<PathBuf>,
    #[serde(default, alias = "envFiles")]
    env_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum TermGridCommand {
    Simple(String),
    Platform(BTreeMap<String, String>),
}

fn command_for_current_platform(command: &TermGridCommand) -> Option<String> {
    match command {
        TermGridCommand::Simple(command) => Some(command.clone()),
        TermGridCommand::Platform(commands) => commands
            .get(platform_key())
            .or_else(|| commands.get("default"))
            .cloned(),
    }
}

fn platform_key() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "win32"
    }
    #[cfg(target_os = "macos")]
    {
        "darwin"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        "linux"
    }
}

fn normalize_project_path(path: PathBuf) -> anyhow::Result<PathBuf> {
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    Ok(path)
}

fn ensure_term_grid_project(path: &Path) -> anyhow::Result<()> {
    if !path.is_dir() {
        return Err(anyhow!("project path is not a directory"));
    }
    let config_dir = path.join(".term-grid");
    if !config_dir.is_dir() {
        return Err(anyhow!("project does not contain .term-grid directory"));
    }
    if tg_files(path)?.is_empty() {
        return Err(anyhow!(
            "project .term-grid directory does not contain .tg files"
        ));
    }
    Ok(())
}

fn tg_files(project_path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let config_dir = project_path.join(".term-grid");
    let mut files = Vec::new();
    if !config_dir.is_dir() {
        return Ok(files);
    }
    for entry in fs::read_dir(&config_dir)
        .with_context(|| format!("reading term-grid directory {}", config_dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("tg") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn resolve_cell_cwd(project_path: &Path, cwd: Option<&Path>) -> PathBuf {
    match cwd {
        Some(cwd) if cwd.is_absolute() => cwd.to_path_buf(),
        Some(cwd) => project_path.join(cwd),
        None => project_path.to_path_buf(),
    }
}

fn project_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("TermGrid")
        .to_string()
}

fn sanitize_id(value: &str) -> String {
    let mut out = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager_with_links(links: Vec<TermGridLink>) -> TermGridManager {
        let config = AppConfig {
            auth: Default::default(),
            settings: Default::default(),
            commands: Vec::new(),
            term_grid_links: links,
        };
        TermGridManager::new(Arc::new(RwLock::new(config, crate::api::diagnostics::Heartbeats::new())))
    }

    #[tokio::test]
    async fn reads_term_grid_actions() {
        let dir = tempfile::tempdir().unwrap();
        let tg_dir = dir.path().join(".term-grid");
        fs::create_dir_all(&tg_dir).unwrap();
        fs::write(
            tg_dir.join("dev.tg"),
            r#"
name: Dev
cells:
  - id: server
    title: Server
    command:
      default: npm run dev
      linux: npm run dev:linux
    cwd: .
    env:
      NODE_ENV: development
    envFiles:
      - .env.local
  - id: empty
    title: Empty
"#,
        )
        .unwrap();

        let link = TermGridLink {
            id: "abc".into(),
            name: "demo".into(),
            path: dir.path().to_path_buf(),
        };
        let manager = manager_with_links(vec![link.clone()]);
        let actions = manager.actions_for_link(&link).unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].group, "dev / Dev");
        assert_eq!(actions[0].cwd, Some(dir.path().join(".")));
        assert_eq!(actions[0].env["NODE_ENV"], "development");
        assert_eq!(actions[0].env_files, vec![dir.path().join(".env.local")]);
    }

    #[tokio::test]
    async fn term_grid_manager_is_constructible() {
        let manager = manager_with_links(vec![]);
        assert!(manager.snapshot_links().await.is_empty());
    }

    #[tokio::test]
    async fn subscribe_emits_link_added_and_removed() {
        let manager = manager_with_links(vec![]);
        let mut rx = manager.subscribe();

        manager.notify_link_added(TermGridLink {
            id: "abc".into(),
            name: "demo".into(),
            path: PathBuf::from("/tmp/nonexistent-for-test"),
        });
        manager.notify_link_removed("abc");

        let first = tokio::time::timeout(Duration::from_millis(500), rx.recv())
            .await
            .expect("no event")
            .expect("recv error");
        match first {
            TermGridEvent::LinkAdded(link) => assert_eq!(link.id, "abc"),
            other => panic!("expected LinkAdded, got {other:?}"),
        }
        let second = tokio::time::timeout(Duration::from_millis(500), rx.recv())
            .await
            .expect("no event")
            .expect("recv error");
        match second {
            TermGridEvent::LinkRemoved(id) => assert_eq!(id, "abc"),
            other => panic!("expected LinkRemoved, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn broadcast_lagged_does_not_panic() {
        let manager = manager_with_links(vec![]);
        manager.notify_link_removed("ghost");
        // No assertion needed — test passes if no panic / hang.
    }
}
