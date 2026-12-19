//! TermGrid 的 Git 仓库池。
//!
//! 以 repo root 绝对路径为 key，把多个 cell 的工作目录去重归并到同一个
//! 仓库对象上；读路径（状态刷新）按仓库去重、异步、带节流与失败降级；写路径
//! （commit / push / pull / fetch / checkout）按仓库串行，并作为一次 action run
//! 接入既有的 `action_runs` 日志流。
//!
//! 认证零管理：所有 git 调用强制非交互（`GIT_TERMINAL_PROMPT=0`、ssh
//! `BatchMode=yes`），缺凭据时直接失败而不是挂起。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::sync::{broadcast, Mutex, RwLock, Semaphore};

use crate::action::{ActionRunManager, ActionRunRequest, LogInclusion};
use crate::config::{ActionType, CommandDefinition, ParserDefinition};

/// 自动 fetch 的节流窗口：窗口内的重复刷新复用已有结果，不再 fetch。
const FETCH_THROTTLE: Duration = Duration::from_secs(60);
pub(crate) const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// 写操作整体上限，超时后停止对应 run 并报错。
pub(crate) const WRITE_TIMEOUT: Duration = Duration::from_secs(600);
const SSH_CONNECT_TIMEOUT_SECS: u32 = 10;
/// 同时进行的仓库状态刷新数上限。
const MAX_CONCURRENT_REFRESH: usize = 4;
/// 详情面板每一组（未拉取 / 未推送 / 已同步）最多返回的提交数。
const LOG_LIMIT: &str = "10";

/// 仓库关联者（目前只有 TermGrid cell）。`kind` 为未来的仓库管理页预留。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Associator {
    pub id: String,
    pub name: String,
    pub kind: String,
}

/// 注册表同步所需的最小 cell 描述。
#[derive(Debug, Clone)]
pub struct CellRef {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub cwd: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RepoState {
    /// 首次刷新完成前为 false，前端据此显示 loading。
    pub loaded: bool,
    pub branch: Option<String>,
    pub detached: bool,
    pub upstream: Option<String>,
    /// 相对本地已知上游的未推送数；无 upstream 时为 None。
    pub ahead: Option<u32>,
    /// 远程未拉取数；无 upstream 或 fetch 失败时为 None（「不可用」，而非 0）。
    pub behind: Option<u32>,
    pub dirty_count: u32,
    /// merge / rebase / cherry-pick / revert 进行中。
    pub operation: Option<String>,
    /// detached HEAD 或有进行中的操作时只读：禁用 commit/push/pull/checkout。
    pub read_only: bool,
    /// 最近一次自动 fetch 的尝试时间（成功或失败都计入节流）。
    pub last_fetch_at: Option<DateTime<Utc>>,
    pub refreshing: bool,
    /// 正在执行的写操作名，None 表示空闲。
    pub writing: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoSnapshot {
    pub id: String,
    pub root: PathBuf,
    pub name: String,
    #[serde(flatten)]
    pub state: RepoState,
    pub associators: Vec<Associator>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GitEvent {
    Upsert(RepoSnapshot),
    Removed { id: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct BranchInfo {
    pub name: String,
    /// `local` | `remote`
    pub kind: String,
    pub current: bool,
    /// 传给 `git switch` 的名字（远程分支去掉 remote 前缀）。
    pub checkout_target: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommitInfo {
    pub hash: String,
    pub short: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileChange {
    pub path: String,
    /// porcelain v1 的 X（暂存区）列，空格表示无改动。
    pub index: String,
    /// porcelain v1 的 Y（工作区）列。
    pub worktree: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteInfo {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoDetail {
    pub snapshot: RepoSnapshot,
    pub remotes: Vec<RemoteInfo>,
    pub branches: Vec<BranchInfo>,
    /// 远程未拉取（`HEAD..@{u}`）。
    pub behind_commits: Vec<CommitInfo>,
    /// 本地未推送（`@{u}..HEAD`）。
    pub ahead_commits: Vec<CommitInfo>,
    /// 已同步（分叉点及之前；无 upstream 时为 HEAD 历史）。
    pub synced_commits: Vec<CommitInfo>,
    pub files: Vec<FileChange>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunningCells {
    pub count: usize,
    pub cells: Vec<Associator>,
}

#[derive(Debug, Clone)]
pub enum WriteOp {
    Commit { message: String, files: Vec<String> },
    Push,
    Pull,
    Fetch,
    Checkout { branch: String },
}

impl WriteOp {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Commit { .. } => "commit",
            Self::Push => "push",
            Self::Pull => "pull",
            Self::Fetch => "fetch",
            Self::Checkout { .. } => "checkout",
        }
    }

    /// 会改动工作区 / 本地提交，只读仓库上需禁用。
    fn blocked_when_read_only(&self) -> bool {
        !matches!(self, Self::Fetch)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WriteOutcome {
    pub run_id: String,
    pub output: String,
}

struct RepoEntry {
    root: PathBuf,
    state: RepoState,
    associators: Vec<Associator>,
    write_lock: Arc<Mutex<()>>,
}

struct Inner {
    repos: RwLock<HashMap<String, RepoEntry>>,
    sender: broadcast::Sender<GitEvent>,
    refresh_slots: Semaphore,
    action_runs: ActionRunManager,
}

#[derive(Clone)]
pub struct GitRepoRegistry {
    inner: Arc<Inner>,
}

impl GitRepoRegistry {
    pub fn new(action_runs: ActionRunManager) -> Self {
        let (sender, _) = broadcast::channel(1024);
        Self {
            inner: Arc::new(Inner {
                repos: RwLock::new(HashMap::new()),
                sender,
                refresh_slots: Semaphore::new(MAX_CONCURRENT_REFRESH),
                action_runs,
            }),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<GitEvent> {
        self.inner.sender.subscribe()
    }

    fn broadcast(&self, event: GitEvent) {
        let _ = self.inner.sender.send(event);
    }

    pub async fn snapshots(&self) -> Vec<RepoSnapshot> {
        let repos = self.inner.repos.read().await;
        let mut list: Vec<_> = repos.iter().map(|(id, e)| snapshot_of(id, e)).collect();
        list.sort_by(|a, b| a.root.cmp(&b.root));
        list
    }

    pub async fn snapshot(&self, id: &str) -> Option<RepoSnapshot> {
        let repos = self.inner.repos.read().await;
        repos.get(id).map(|e| snapshot_of(id, e))
    }

    /// 按当前 cell 列表重算关联者并按 repo root 去重归并；不再被任何 cell
    /// 关联的仓库从池中移除。相同 cwd 只解析一次。
    pub async fn sync(&self, cells: &[CellRef]) {
        let mut root_by_cwd: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        for cell in cells {
            if !root_by_cwd.contains_key(&cell.cwd) {
                let root = resolve_repo_root(&cell.cwd).await;
                root_by_cwd.insert(cell.cwd.clone(), root);
            }
        }

        let mut grouped: HashMap<String, (PathBuf, Vec<Associator>)> = HashMap::new();
        for cell in cells {
            let Some(Some(root)) = root_by_cwd.get(&cell.cwd) else {
                continue;
            };
            let (_, associators) = grouped
                .entry(repo_id(root))
                .or_insert_with(|| (root.clone(), Vec::new()));
            associators.push(Associator {
                id: cell.id.clone(),
                name: cell.name.clone(),
                kind: cell.kind.clone(),
            });
        }

        let mut events = Vec::new();
        {
            let mut repos = self.inner.repos.write().await;
            let stale: Vec<String> = repos
                .keys()
                .filter(|id| !grouped.contains_key(*id))
                .cloned()
                .collect();
            for id in stale {
                repos.remove(&id);
                events.push(GitEvent::Removed { id });
            }
            for (id, (root, associators)) in grouped {
                match repos.get_mut(&id) {
                    Some(entry) => {
                        if entry.associators != associators {
                            entry.associators = associators;
                            events.push(GitEvent::Upsert(snapshot_of(&id, entry)));
                        }
                    }
                    None => {
                        let entry = RepoEntry {
                            root,
                            state: RepoState::default(),
                            associators,
                            write_lock: Arc::new(Mutex::new(())),
                        };
                        events.push(GitEvent::Upsert(snapshot_of(&id, &entry)));
                        repos.insert(id, entry);
                    }
                }
            }
        }
        for event in events {
            self.broadcast(event);
        }
    }

    /// 异步刷新：每个唯一仓库只排一个任务，立即返回。`ids` 为空表示全部。
    pub async fn refresh(&self, ids: Option<Vec<String>>, force: bool) {
        let targets: Vec<String> = {
            let repos = self.inner.repos.read().await;
            match ids {
                Some(ids) => ids
                    .into_iter()
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .filter(|id| repos.contains_key(id))
                    .collect(),
                None => repos.keys().cloned().collect(),
            }
        };
        for id in targets {
            let registry = self.clone();
            tokio::spawn(async move {
                registry.refresh_one(&id, force, true).await;
            });
        }
    }

    async fn refresh_one(&self, id: &str, force: bool, respect_busy: bool) {
        let (root, prev) = {
            let mut repos = self.inner.repos.write().await;
            let Some(entry) = repos.get_mut(id) else {
                return;
            };
            if respect_busy && entry.state.refreshing {
                return;
            }
            entry.state.refreshing = true;
            self.broadcast(GitEvent::Upsert(snapshot_of(id, entry)));
            (entry.root.clone(), entry.state.clone())
        };

        let next = {
            let _slot = self.inner.refresh_slots.acquire().await;
            collect_state(&root, &prev, Some(force)).await
        };

        let mut repos = self.inner.repos.write().await;
        if let Some(entry) = repos.get_mut(id) {
            // 刷新期间 writing 可能已变化，保留最新值。
            let writing = entry.state.writing.clone();
            entry.state = next;
            entry.state.writing = writing;
            entry.state.refreshing = false;
            self.broadcast(GitEvent::Upsert(snapshot_of(id, entry)));
        }
    }

    pub async fn running_cells(&self, id: &str) -> anyhow::Result<RunningCells> {
        let associators = {
            let repos = self.inner.repos.read().await;
            repos
                .get(id)
                .ok_or_else(|| anyhow!("git repo not found"))?
                .associators
                .clone()
        };
        let mut cells = Vec::new();
        for associator in associators {
            if self
                .inner
                .action_runs
                .is_action_running(&associator.id)
                .await
            {
                cells.push(associator);
            }
        }
        Ok(RunningCells {
            count: cells.len(),
            cells,
        })
    }

    pub async fn detail(&self, id: &str) -> anyhow::Result<RepoDetail> {
        let (root, snapshot) = {
            let repos = self.inner.repos.read().await;
            let entry = repos.get(id).ok_or_else(|| anyhow!("git repo not found"))?;
            (entry.root.clone(), snapshot_of(id, entry))
        };

        let branches = list_branches(&root).await;
        let remotes = list_remotes(&root).await;
        let files = list_changes(&root).await;
        let (behind_commits, ahead_commits, synced_commits) = match &snapshot.state.upstream {
            Some(upstream) => {
                let behind = list_commits(&root, &format!("HEAD..{upstream}"), LOG_LIMIT).await;
                let ahead = list_commits(&root, &format!("{upstream}..HEAD"), LOG_LIMIT).await;
                let synced =
                    match run_git(&root, &["merge-base", "HEAD", upstream], READ_TIMEOUT).await {
                        Ok(base) => list_commits(&root, base.trim(), LOG_LIMIT).await,
                        Err(_) => Vec::new(),
                    };
                (behind, ahead, synced)
            }
            None => (
                Vec::new(),
                Vec::new(),
                list_commits(&root, "HEAD", LOG_LIMIT).await,
            ),
        };

        Ok(RepoDetail {
            snapshot,
            remotes,
            branches,
            behind_commits,
            ahead_commits,
            synced_commits,
            files,
        })
    }

    /// 执行一次写操作：同仓库串行；作为 action run 接入既有日志流；失败时
    /// 原样返回 git 的 stderr；完成后对该仓库刷新一次并广播。
    pub async fn write(&self, id: &str, op: WriteOp) -> anyhow::Result<WriteOutcome> {
        let (root, write_lock) = {
            let repos = self.inner.repos.read().await;
            let entry = repos.get(id).ok_or_else(|| anyhow!("git repo not found"))?;
            (entry.root.clone(), Arc::clone(&entry.write_lock))
        };

        // 同仓库的第二个写操作在这里排队等待，而不是并发执行。
        let _guard = write_lock.lock().await;
        self.set_writing(id, Some(op.name().to_string())).await;
        let result = self.run_write_locked(id, &root, &op).await;
        self.set_writing(id, None).await;

        if result.is_ok() && matches!(op, WriteOp::Fetch) {
            let mut repos = self.inner.repos.write().await;
            if let Some(entry) = repos.get_mut(id) {
                entry.state.last_fetch_at = Some(Utc::now());
                entry.state.last_error = None;
            }
        }
        self.refresh_one(id, false, false).await;
        result
    }

    async fn set_writing(&self, id: &str, writing: Option<String>) {
        let mut repos = self.inner.repos.write().await;
        if let Some(entry) = repos.get_mut(id) {
            entry.state.writing = writing;
            self.broadcast(GitEvent::Upsert(snapshot_of(id, entry)));
        }
    }

    async fn run_write_locked(
        &self,
        id: &str,
        root: &Path,
        op: &WriteOp,
    ) -> anyhow::Result<WriteOutcome> {
        // 以最新的本地状态做只读校验（排队期间状态可能已变化）。
        let state = collect_state(root, &RepoState::default(), None).await;
        if op.blocked_when_read_only() && state.read_only {
            bail!(if state.detached {
                "repository is in detached HEAD state (read-only)"
            } else {
                "repository has a merge/rebase in progress (read-only)"
            });
        }

        let (command, params) = build_command(root, op, &state).await?;
        let name = op.name();
        let action = CommandDefinition {
            id: format!("git:{id}:{name}"),
            name: format!("git {name}"),
            group: "git".to_string(),
            action_type: ActionType::Shell,
            description: format!("git {name} {}", root.display()),
            cwd: Some(root.to_path_buf()),
            env: noninteractive_env(),
            env_file: None,
            env_files: Vec::new(),
            command,
            params: BTreeMap::new(),
            parser: ParserDefinition::Raw,
            user_credential_id: None,
        };

        let runs = &self.inner.action_runs;
        let snapshot = runs
            .run(
                action,
                ActionRunRequest {
                    params,
                    ..Default::default()
                },
            )
            .await?;
        let run_id = snapshot.meta.id.clone();

        let deadline = tokio::time::Instant::now() + WRITE_TIMEOUT;
        loop {
            let current = runs.get(&run_id, LogInclusion::None).await?;
            if current.meta.status.is_terminal() {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = runs.stop(&run_id).await;
                bail!("git {name} timed out after {}s", WRITE_TIMEOUT.as_secs());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        let finished = runs.get(&run_id, LogInclusion::Full).await?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut combined = Vec::new();
        for event in finished.logs.unwrap_or_default() {
            if event.kind != "log" {
                continue;
            }
            let line = event.data.trim_end().to_string();
            match event.stream.as_str() {
                "stderr" => stderr.push(line.clone()),
                _ => stdout.push(line.clone()),
            }
            combined.push(line);
        }

        let success = finished.meta.exit_code == Some(0);
        if success {
            return Ok(WriteOutcome {
                run_id,
                output: combined.join("\n"),
            });
        }
        // 原样透传 git 的原始输出，不改写。
        let raw = if !stderr.is_empty() {
            stderr.join("\n")
        } else if !stdout.is_empty() {
            stdout.join("\n")
        } else {
            format!(
                "git {name} failed (exit code {:?})",
                finished.meta.exit_code
            )
        };
        Err(anyhow!(raw))
    }
}

fn snapshot_of(id: &str, entry: &RepoEntry) -> RepoSnapshot {
    RepoSnapshot {
        id: id.to_string(),
        root: entry.root.clone(),
        name: entry
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("repo")
            .to_string(),
        state: entry.state.clone(),
        associators: entry.associators.clone(),
    }
}

fn repo_id(root: &Path) -> String {
    let digest = Sha256::digest(root.to_string_lossy().as_bytes());
    digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

fn noninteractive_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert("GIT_TERMINAL_PROMPT".to_string(), "0".to_string());
    // 尊重用户已有的 GIT_SSH_COMMAND，仅在未设置时注入 BatchMode。
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        env.insert(
            "GIT_SSH_COMMAND".to_string(),
            format!("ssh -o BatchMode=yes -o ConnectTimeout={SSH_CONNECT_TIMEOUT_SECS}"),
        );
    }
    // 无 tty：任何需要编辑器的场景（如 pull 产生 merge commit）直接采用默认消息。
    env.insert("GIT_EDITOR".to_string(), "true".to_string());
    env
}

/// 执行只读 git 命令。成功返回 stdout；失败返回 stderr（trim 后）。
pub(crate) async fn run_git(
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .envs(noninteractive_env());
    let output = match tokio::time::timeout(timeout, cmd.output()).await {
        Err(_) => return Err(format!("git {} timed out", args.first().unwrap_or(&""))),
        Ok(Err(err)) => return Err(err.to_string()),
        Ok(Ok(output)) => output,
    };
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git {} failed", args.first().unwrap_or(&""))
        } else {
            stderr
        })
    }
}

/// `git rev-parse --show-toplevel`：由 git 自己判定仓库边界。非 git 目录返回 None。
pub(crate) async fn resolve_repo_root(cwd: &Path) -> Option<PathBuf> {
    if !cwd.is_dir() {
        return None;
    }
    let out = run_git(cwd, &["rev-parse", "--show-toplevel"], READ_TIMEOUT)
        .await
        .ok()?;
    let root = out.trim();
    (!root.is_empty()).then(|| PathBuf::from(root))
}

/// `fetch`: `None` 表示完全不 fetch（仅取本地状态）；`Some(force)` 表示自动
/// fetch，`force=false` 时受节流窗口约束。
pub(crate) async fn collect_state(root: &Path, prev: &RepoState, fetch: Option<bool>) -> RepoState {
    let mut st = prev.clone();
    st.loaded = true;

    let has_remote = run_git(root, &["remote"], READ_TIMEOUT)
        .await
        .map(|out| !out.trim().is_empty())
        .unwrap_or(false);
    let throttled = prev
        .last_fetch_at
        .is_some_and(|at| (Utc::now() - at).to_std().unwrap_or_default() < FETCH_THROTTLE);
    if fetch.is_none() {
        // 只读本地：沿用上一次的 fetch 结果。
    } else if has_remote && (fetch == Some(true) || !throttled) {
        match run_git(root, &["fetch", "--quiet"], FETCH_TIMEOUT).await {
            Ok(_) => st.last_error = None,
            Err(err) => st.last_error = Some(err),
        }
        st.last_fetch_at = Some(Utc::now());
    } else if !has_remote {
        st.last_error = None;
    }
    let fetch_ok = st.last_error.is_none();

    let status = match run_git(
        root,
        &[
            "-c",
            "core.quotepath=off",
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=all",
        ],
        READ_TIMEOUT,
    )
    .await
    {
        Ok(out) => out,
        Err(err) => {
            st.last_error = Some(err);
            return st;
        }
    };

    st.branch = None;
    st.detached = false;
    st.upstream = None;
    st.ahead = None;
    st.behind = None;
    st.dirty_count = 0;
    let mut ab: Option<(u32, u32)> = None;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            if rest == "(detached)" {
                st.detached = true;
            } else {
                st.branch = Some(rest.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            st.upstream = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            let mut parts = rest.split_whitespace();
            let ahead = parts
                .next()
                .and_then(|p| p.trim_start_matches('+').parse().ok());
            let behind = parts
                .next()
                .and_then(|p| p.trim_start_matches('-').parse().ok());
            if let (Some(a), Some(b)) = (ahead, behind) {
                ab = Some((a, b));
            }
        } else if !line.starts_with('#') && !line.is_empty() {
            st.dirty_count += 1;
        }
    }
    if let Some((ahead, behind)) = ab {
        st.ahead = Some(ahead);
        // fetch 失败时 behind 不可信，标为不可用而不是显示 0。
        st.behind = fetch_ok.then_some(behind);
    }

    st.operation = detect_operation(root).await;
    st.read_only = st.detached || st.operation.is_some();
    st
}

async fn detect_operation(root: &Path) -> Option<String> {
    let git_dir = run_git(root, &["rev-parse", "--absolute-git-dir"], READ_TIMEOUT)
        .await
        .ok()?;
    let git_dir = PathBuf::from(git_dir.trim());
    [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ]
    .into_iter()
    .find(|(marker, _)| git_dir.join(marker).exists())
    .map(|(_, name)| name.to_string())
}

/// 生成写操作的 shell 命令；所有用户输入都走 `{{param}}` 占位（由
/// `render_command` 负责 shell 转义），避免注入。
async fn build_command(
    root: &Path,
    op: &WriteOp,
    state: &RepoState,
) -> anyhow::Result<(String, BTreeMap<String, String>)> {
    let mut params = BTreeMap::new();
    let command = match op {
        WriteOp::Commit { message, files } => {
            if message.trim().is_empty() {
                bail!("commit message is required");
            }
            if files.is_empty() {
                bail!("select at least one file to commit");
            }
            params.insert("message".to_string(), message.clone());
            let placeholders: Vec<String> = files
                .iter()
                .enumerate()
                .map(|(i, file)| {
                    params.insert(format!("f{i}"), file.clone());
                    format!("{{{{f{i}}}}}")
                })
                .collect();
            let files = placeholders.join(" ");
            format!("git add -- {files} && git commit -m {{{{message}}}} -- {files}")
        }
        WriteOp::Push => {
            if state.upstream.is_some() {
                "git push".to_string()
            } else {
                // 无 upstream：推送并建立跟踪。
                let branch = state
                    .branch
                    .clone()
                    .ok_or_else(|| anyhow!("no current branch to push"))?;
                let remotes = run_git(root, &["remote"], READ_TIMEOUT)
                    .await
                    .map_err(|e| anyhow!(e))?;
                let remote =
                    pick_remote(&remotes).ok_or_else(|| anyhow!("no remote configured"))?;
                params.insert("remote".to_string(), remote);
                params.insert("branch".to_string(), branch);
                "git push --set-upstream {{remote}} {{branch}}".to_string()
            }
        }
        WriteOp::Pull => "git pull".to_string(),
        WriteOp::Fetch => "git fetch".to_string(),
        WriteOp::Checkout { branch } => {
            if branch.trim().is_empty() || branch.starts_with('-') {
                bail!("invalid branch name");
            }
            params.insert("branch".to_string(), branch.clone());
            "git switch {{branch}}".to_string()
        }
    };
    Ok((command, params))
}

pub(crate) fn pick_remote(remotes: &str) -> Option<String> {
    let names: Vec<&str> = remotes
        .lines()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    names
        .iter()
        .find(|n| **n == "origin")
        .or_else(|| names.first())
        .map(|n| n.to_string())
}

async fn list_branches(root: &Path) -> Vec<BranchInfo> {
    let out = run_git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(refname:short)%09%(HEAD)",
            "refs/heads",
            "refs/remotes",
        ],
        READ_TIMEOUT,
    )
    .await
    .unwrap_or_default();
    out.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let full = parts.next()?;
            let short = parts.next()?.to_string();
            let current = parts.next() == Some("*");
            if full.starts_with("refs/remotes/") {
                if short.ends_with("/HEAD") || !short.contains('/') {
                    return None;
                }
                let checkout_target = short.split_once('/')?.1.to_string();
                Some(BranchInfo {
                    name: short,
                    kind: "remote".to_string(),
                    current: false,
                    checkout_target,
                })
            } else {
                Some(BranchInfo {
                    checkout_target: short.clone(),
                    name: short,
                    kind: "local".to_string(),
                    current,
                })
            }
        })
        .collect()
}

/// `git remote -v`：每个 remote 取其 fetch 地址，一个 remote 一条。
async fn list_remotes(root: &Path) -> Vec<RemoteInfo> {
    let out = run_git(root, &["remote", "-v"], READ_TIMEOUT)
        .await
        .unwrap_or_default();
    let mut remotes: Vec<RemoteInfo> = Vec::new();
    for line in out.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(url), Some(kind)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if kind == "(fetch)" && !remotes.iter().any(|r| r.name == name) {
            remotes.push(RemoteInfo {
                name: name.to_string(),
                url: url.to_string(),
            });
        }
    }
    remotes
}

async fn list_commits(root: &Path, range: &str, limit: &str) -> Vec<CommitInfo> {
    let out = run_git(
        root,
        &[
            "log",
            "-n",
            limit,
            "--format=%H%x1f%h%x1f%an%x1f%aI%x1f%s",
            range,
            "--",
        ],
        READ_TIMEOUT,
    )
    .await
    .unwrap_or_default();
    out.lines()
        .filter_map(|line| {
            let mut parts = line.split('\u{1f}');
            Some(CommitInfo {
                hash: parts.next()?.to_string(),
                short: parts.next()?.to_string(),
                author: parts.next()?.to_string(),
                date: parts.next()?.to_string(),
                subject: parts.next().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

async fn list_changes(root: &Path) -> Vec<FileChange> {
    let out = run_git(
        root,
        &[
            "-c",
            "core.quotepath=off",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
        READ_TIMEOUT,
    )
    .await
    .unwrap_or_default();
    let mut files = Vec::new();
    let mut entries = out.split('\0');
    while let Some(entry) = entries.next() {
        if entry.len() < 4 {
            continue;
        }
        let (xy, path) = entry.split_at(3);
        let index = &xy[0..1];
        // 重命名 / 复制会多带一个原路径条目，跳过。
        if index == "R" || index == "C" {
            entries.next();
        }
        files.push(FileChange {
            path: path.to_string(),
            index: index.to_string(),
            worktree: xy[1..2].to_string(),
        });
    }
    files
}
