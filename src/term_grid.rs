use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context};
use serde::Serialize;
use tokio::sync::{broadcast, Mutex, RwLock};
use uuid::Uuid;

use crate::config::{ActionType, AppConfig, CommandDefinition, ParserDefinition, TermGridLink};

mod edit;
mod error;
mod model;
mod store;
mod view;

pub use edit::{CellInput, CellPatch};
pub use error::TgError;
pub use view::GroupView;

use model::TermGridFile;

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
/// downstream SSE handlers subscribe to. Also owns every write to `.tg` files:
/// all writes are serialized through `write_lock` so two concurrent requests
/// can never interleave their read-modify-write cycles.
pub struct TermGridManager {
    config: Arc<RwLock<AppConfig>>,
    sender: broadcast::Sender<TermGridEvent>,
    write_lock: Arc<Mutex<()>>,
}

impl Clone for TermGridManager {
    fn clone(&self) -> Self {
        Self {
            config: Arc::clone(&self.config),
            sender: self.sender.clone(),
            write_lock: Arc::clone(&self.write_lock),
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
        let manager = Self {
            config,
            sender,
            write_lock: Arc::new(Mutex::new(())),
        };
        manager.spawn_reconcile(interval_secs.max(1), heartbeats);
        manager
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
        // The task cannot own `self` (the manager is shared), so it re-reads the
        // link list from the config on every tick and uses the stateless reader.
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(interval_secs));
            ticker.tick().await; // skip immediate fire
            loop {
                ticker.tick().await;
                let started = std::time::Instant::now();
                let links = config.read().await.term_grid_links.clone();
                for link in &links {
                    let actions = match read_actions(link) {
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

    pub fn new_link(&self, path: PathBuf) -> anyhow::Result<TermGridLink> {
        let path = normalize_project_path(path)?;
        ensure_project_dir(&path)?;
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

    /// Push a fresh action snapshot for `link` right after a successful write so
    /// open pages update immediately instead of waiting for the next poll.
    fn notify_link_changed(&self, link: &TermGridLink) {
        if let Ok(actions) = read_actions(link) {
            self.broadcast(TermGridEvent::ActionsSnapshot {
                link_id: link.id.clone(),
                actions,
            });
        }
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
        read_actions(link)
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

    // =========================================================================
    // 分组（.tg 文件）与 cell 的读写
    // =========================================================================

    /// 列出项目下全部分组，含只有空占位的分组；解析失败的文件带 `error` 出现在列表里。
    pub fn list_groups(&self, link: &TermGridLink) -> Result<Vec<GroupView>, TgError> {
        ensure_project_dir(&link.path)?;
        view::list_groups(link)
    }

    pub async fn create_group(
        &self,
        link: &TermGridLink,
        file: &str,
        name: Option<&str>,
    ) -> Result<GroupView, TgError> {
        let _guard = self.write_lock.lock().await;
        ensure_project_dir(&link.path)?;
        edit::validate_group_file_name(file)?;
        let path = store::new_group_path(&link.path, file)?;
        let model = edit::new_group_file(name.unwrap_or(file))?;
        store::write_file(&path, &model)?;
        self.notify_link_changed(link);
        Ok(view::group_view(link, file, &model))
    }

    pub async fn rename_group(
        &self,
        link: &TermGridLink,
        file: &str,
        name: &str,
    ) -> Result<GroupView, TgError> {
        self.mutate_group(link, file, |model| edit::rename_group(model, name))
            .await
    }

    pub async fn add_cell(
        &self,
        link: &TermGridLink,
        file: &str,
        input: CellInput,
    ) -> Result<GroupView, TgError> {
        self.mutate_group(link, file, |model| edit::add_cell(model, input).map(|_| ()))
            .await
    }

    pub async fn update_cell(
        &self,
        link: &TermGridLink,
        file: &str,
        cell_id: &str,
        patch: CellPatch,
    ) -> Result<GroupView, TgError> {
        self.mutate_group(link, file, |model| edit::update_cell(model, cell_id, patch))
            .await
    }

    pub async fn clear_cell(
        &self,
        link: &TermGridLink,
        file: &str,
        cell_id: &str,
    ) -> Result<GroupView, TgError> {
        self.mutate_group(link, file, |model| edit::clear_cell(model, cell_id))
            .await
    }

    /// 该分组文件当前产出的全部 action id，删除分组前用来停止运行中的实例。
    /// 文件已损坏（无法解析）时返回空列表——损坏的文件同样允许被删除。
    pub fn action_ids_for_group(
        &self,
        link: &TermGridLink,
        file: &str,
    ) -> Result<Vec<String>, TgError> {
        ensure_project_dir(&link.path)?;
        let path = store::find_group_path(&link.path, file)?;
        Ok(store::read_file(&path)
            .map(|model| {
                actions_from_file(link, file, model)
                    .into_iter()
                    .map(|action| action.id)
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn delete_group(&self, link: &TermGridLink, file: &str) -> Result<(), TgError> {
        let _guard = self.write_lock.lock().await;
        ensure_project_dir(&link.path)?;
        let path = store::find_group_path(&link.path, file)?;
        fs::remove_file(&path)
            .with_context(|| format!("removing term-grid config {}", path.display()))?;
        self.notify_link_changed(link);
        Ok(())
    }

    /// 读最新文件 → 套用单个编辑 → 原子写回；返回写回后的分组视图。
    async fn mutate_group<F>(
        &self,
        link: &TermGridLink,
        file: &str,
        apply: F,
    ) -> Result<GroupView, TgError>
    where
        F: FnOnce(&mut TermGridFile) -> Result<(), TgError>,
    {
        let _guard = self.write_lock.lock().await;
        ensure_project_dir(&link.path)?;
        let path = store::find_group_path(&link.path, file)?;
        let mut model = store::read_file(&path).map_err(|err| {
            TgError::conflict(format!(
                "group `{file}` cannot be edited until its file is fixed: {err:#}"
            ))
        })?;
        apply(&mut model)?;
        store::write_file(&path, &model)?;
        self.notify_link_changed(link);
        Ok(view::group_view(link, file, &model))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TermGridLinkSummary {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub action_count: usize,
}

/// 读出某个项目下全部 `.tg` 文件产出的 action。文件按文件名顺序；文件内按 cell 的
/// `order` 升序排列（同 order 保持文件里的声明顺序，稳定排序）；不要再按 group/name 重排。
fn read_actions(link: &TermGridLink) -> anyhow::Result<Vec<CommandDefinition>> {
    ensure_project_dir(&link.path)?;
    let mut actions = Vec::new();
    for tg_file in tg_files(&link.path)? {
        let file_stem = file_stem_of(&tg_file);
        let parsed = store::read_file(&tg_file)?;
        actions.extend(actions_from_file(link, &file_stem, parsed));
    }
    Ok(actions)
}

fn actions_from_file(
    link: &TermGridLink,
    file_stem: &str,
    parsed: TermGridFile,
) -> Vec<CommandDefinition> {
    let config_name = parsed.name.trim();
    let group = if config_name.is_empty() || config_name == file_stem {
        file_stem.to_string()
    } else {
        format!("{} / {}", file_stem, config_name)
    };
    let resolve = |path: &str| {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            path
        } else {
            link.path.join(path)
        }
    };

    let mut actions = Vec::new();
    let mut cells = parsed.cells;
    cells.sort_by_key(|cell| cell.order.unwrap_or(1));
    for cell in cells {
        let Some(command) = cell
            .command
            .as_ref()
            .and_then(model::CommandSpec::resolve_for_current_platform)
        else {
            continue;
        };
        if command.trim().is_empty() {
            continue;
        }
        let cwd = resolve_cell_cwd(&link.path, cell.cwd.as_deref().map(Path::new));
        let title = if cell.title.trim().is_empty() {
            cell.id.clone()
        } else {
            cell.title.trim().to_string()
        };
        actions.push(CommandDefinition {
            id: action_id(&link.id, file_stem, &cell.id),
            name: title,
            group: group.clone(),
            action_type: ActionType::Shell,
            description: format!("TermGrid {} / {}", link.name, file_stem),
            cwd: Some(cwd),
            env: cell.env.unwrap_or_default(),
            env_file: cell.env_file.as_deref().map(resolve),
            env_files: cell
                .env_files
                .unwrap_or_default()
                .iter()
                .map(|path| resolve(path))
                .collect(),
            command,
            params: BTreeMap::new(),
            parser: ParserDefinition::Raw,
            user_credential_id: None,
        });
    }
    actions
}

fn action_id(link_id: &str, file_stem: &str, cell_id: &str) -> String {
    format!(
        "term-grid:{}:{}:{}",
        link_id,
        sanitize_id(file_stem),
        sanitize_id(cell_id)
    )
}

fn normalize_project_path(path: PathBuf) -> anyhow::Result<PathBuf> {
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    Ok(path)
}

/// 关联的项目只要求路径是目录：`.term-grid/` 与 `.tg` 文件都可以暂时不存在，
/// 此时项目就是零个分组，第一次新建分组时才会创建目录。
fn ensure_project_dir(path: &Path) -> anyhow::Result<()> {
    if !path.is_dir() {
        return Err(anyhow!("project path is not a directory"));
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

fn file_stem_of(tg_file: &Path) -> String {
    tg_file
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("tg")
        .to_string()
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
