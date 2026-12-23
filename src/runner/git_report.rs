//! 应用目录的 git 状态扫描与写操作（pull / push / commit）。
//!
//! 服务端通过 `GitWatchSet` 下发「应用 → 目录」清单；本模块只读本地状态做变化检测
//! （`collect_state(.., None)`，不联网），手动刷新时才 fetch。复用 `crate::git` 的自由函数，
//! 不使用 TermGrid 的 `GitRepoRegistry`。

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::protocol::{GitAppStatus, GitAuthor, GitDirtyFile, GitWatchItem};
use crate::git::{
    collect_state, pick_remote, resolve_repo_root, run_git, RepoState, FETCH_TIMEOUT, READ_TIMEOUT,
    WRITE_TIMEOUT,
};

/// 检查模式最多返回的未提交文件数。
const MAX_DIRTY_FILES: usize = 200;

/// 解析 `git status --porcelain -z` 输出：每项 `XY path`，重命名/复制后面多跟一个原路径（跳过）。
pub fn parse_porcelain_z(raw: &str) -> Vec<GitDirtyFile> {
    let mut out = Vec::new();
    let mut parts = raw.split('\0');
    while let Some(entry) = parts.next() {
        if entry.len() < 4 || entry.as_bytes().get(2) != Some(&b' ') {
            continue;
        }
        let status = &entry[..2];
        out.push(GitDirtyFile {
            status: status.to_string(),
            path: entry[3..].to_string(),
        });
        if status.contains('R') || status.contains('C') {
            parts.next();
        }
    }
    out
}

/// 本地状态扫描周期。
pub const GIT_SCAN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
/// 送给智能体的 diff 最大字符数。
const MAX_DIFF_CHARS: usize = 20_000;
const COMMIT_TYPES: [&str; 10] = [
    "feat", "fix", "refactor", "docs", "chore", "test", "style", "perf", "build", "ci",
];

#[derive(Default)]
struct Entry {
    dir: String,
    prev: RepoState,
    last_reported: Option<GitAppStatus>,
}

/// 每个应用保留上一次状态与上次上报值，用于「只上报变化」。
#[derive(Default)]
pub struct GitScanner {
    entries: HashMap<String, Entry>,
}

fn to_status(app_id: &str, dir: &str, st: &RepoState) -> GitAppStatus {
    if let Some(err) = &st.last_error {
        // fetch 失败时 last_error 非空，但状态仍可用：只有拿不到任何分支信息才算失败
        if st.branch.is_none() && !st.detached {
            return GitAppStatus {
                app_id: app_id.to_string(),
                ok: false,
                error: Some(format!("读取 git 状态失败：目录 {dir}：{err}")),
                ..Default::default()
            };
        }
    }
    // 仍能读到分支时状态可用，但 fetch 失败要带出原因，避免刷新被误认为成功
    let fetch_error = st
        .last_error
        .as_ref()
        .map(|err| format!("远端 fetch 失败（目录 {dir}）：{err}"));
    GitAppStatus {
        app_id: app_id.to_string(),
        ok: true,
        branch: st.branch.clone(),
        detached: st.detached,
        upstream: st.upstream.clone(),
        ahead: st.ahead,
        behind: st.behind,
        dirty_count: st.dirty_count,
        operation: st.operation.clone(),
        fetched_at: st.last_fetch_at.map(|t| t.to_rfc3339()),
        error: fetch_error,
        ..Default::default()
    }
}

fn failure(app_id: &str, message: String) -> GitAppStatus {
    GitAppStatus {
        app_id: app_id.to_string(),
        ok: false,
        error: Some(message),
        ..Default::default()
    }
}

async fn collect(
    app_id: &str,
    dir: &str,
    prev: &RepoState,
    fetch: Option<bool>,
) -> (GitAppStatus, RepoState) {
    let path = Path::new(dir);
    if !path.is_dir() {
        return (
            failure(app_id, format!("应用目录不存在或不是目录：{dir}")),
            prev.clone(),
        );
    }
    let Some(root) = resolve_repo_root(path).await else {
        return (
            failure(app_id, format!("应用目录不是 git 仓库：{dir}")),
            prev.clone(),
        );
    };
    let st = collect_state(&root, prev, fetch).await;
    (to_status(app_id, dir, &st), st)
}

impl GitScanner {
    pub fn new() -> Self {
        Self::default()
    }

    /// 全量替换监控清单：已存在且目录未变的应用保留状态，其余丢弃。
    pub fn set_watch(&mut self, items: Vec<GitWatchItem>) {
        let mut next = HashMap::new();
        for item in items {
            let entry = match self.entries.remove(&item.app_id) {
                Some(e) if e.dir == item.dir => e,
                _ => Entry {
                    dir: item.dir.clone(),
                    ..Default::default()
                },
            };
            next.insert(item.app_id, entry);
        }
        self.entries = next;
    }

    /// 本地扫描（不联网），只返回相对上次上报有变化的项。
    pub async fn scan_changed(&mut self) -> Vec<GitAppStatus> {
        let mut ids: Vec<String> = self.entries.keys().cloned().collect();
        ids.sort();
        let mut changed = Vec::new();
        for id in ids {
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            let (status, st) = collect(&id, &entry.dir, &entry.prev, None).await;
            entry.prev = st;
            if entry.last_reported.as_ref() != Some(&status) {
                entry.last_reported = Some(status.clone());
                changed.push(status);
            }
        }
        changed
    }

    /// 手动刷新：先 fetch 再重算，总是返回结果，并更新上次上报值。
    pub async fn refresh(&mut self, items: &[GitWatchItem]) -> Vec<GitAppStatus> {
        let mut out = Vec::new();
        for item in items {
            let entry = self
                .entries
                .entry(item.app_id.clone())
                .or_insert_with(|| Entry {
                    dir: item.dir.clone(),
                    ..Default::default()
                });
            entry.dir = item.dir.clone();
            let (status, st) = collect(&item.app_id, &item.dir, &entry.prev, Some(true)).await;
            entry.prev = st;
            entry.last_reported = Some(status.clone());
            out.push(status);
        }
        out
    }

    /// 检查模式：只读本地状态并带回未提交文件，不 fetch、不记入监控清单。
    /// 目录不存在视为「没有未提交内容」（`ok=true`、`dirty_count=0`）。
    pub async fn inspect(&self, items: &[GitWatchItem]) -> Vec<GitAppStatus> {
        let mut out = Vec::new();
        for item in items {
            if !Path::new(&item.dir).is_dir() {
                out.push(GitAppStatus {
                    app_id: item.app_id.clone(),
                    ok: true,
                    ..Default::default()
                });
                continue;
            }
            let (mut status, _) =
                collect(&item.app_id, &item.dir, &RepoState::default(), None).await;
            if status.ok {
                match run_git(
                    Path::new(&item.dir),
                    &["status", "--porcelain", "-z"],
                    READ_TIMEOUT,
                )
                .await
                {
                    Ok(raw) => {
                        let mut files = parse_porcelain_z(&raw);
                        status.dirty_count = files.len() as u32;
                        files.truncate(MAX_DIRTY_FILES);
                        status.dirty_files = files;
                    }
                    Err(e) => {
                        status.ok = false;
                        status.error = Some(format!("读取未提交文件失败：目录 {}：{e}", item.dir));
                    }
                }
            }
            out.push(status);
        }
        out
    }

    /// 写操作后重新读取本地状态并记为已上报，返回最新状态。
    pub async fn status_after_op(&mut self, app_id: &str, dir: &str) -> GitAppStatus {
        let entry = self
            .entries
            .entry(app_id.to_string())
            .or_insert_with(|| Entry {
                dir: dir.to_string(),
                ..Default::default()
            });
        let (status, st) = collect(app_id, dir, &entry.prev, None).await;
        entry.prev = st;
        entry.last_reported = Some(status.clone());
        status
    }
}

/// 写操作前置校验：是 git 仓库、非 detached、没有进行中的 merge/rebase。
async fn writable_root(dir: &Path, what: &str) -> Result<(std::path::PathBuf, RepoState), String> {
    if !dir.is_dir() {
        return Err(format!(
            "{what}失败：应用目录不存在或不是目录：{}",
            dir.display()
        ));
    }
    let root = resolve_repo_root(dir)
        .await
        .ok_or_else(|| format!("{what}失败：应用目录不是 git 仓库：{}", dir.display()))?;
    let st = collect_state(&root, &RepoState::default(), None).await;
    if st.detached {
        return Err(format!(
            "{what}失败：仓库处于 detached HEAD 状态（只读）：{}",
            root.display()
        ));
    }
    if let Some(op) = &st.operation {
        return Err(format!(
            "{what}失败：仓库有进行中的 {op}（只读）：{}",
            root.display()
        ));
    }
    Ok((root, st))
}

pub async fn run_pull(dir: &Path) -> Result<String, String> {
    let (root, _) = writable_root(dir, "更新").await?;
    run_git(&root, &["pull"], WRITE_TIMEOUT)
        .await
        .map_err(|e| format!("更新失败（git pull，目录 {}）：{e}", root.display()))
}

pub async fn run_push(dir: &Path) -> Result<String, String> {
    let (root, st) = writable_root(dir, "推送").await?;
    let args: Vec<String> = if st.upstream.is_some() {
        vec!["push".into()]
    } else {
        let branch = st
            .branch
            .clone()
            .ok_or_else(|| format!("推送失败：没有当前分支：{}", root.display()))?;
        let remotes = run_git(&root, &["remote"], READ_TIMEOUT)
            .await
            .map_err(|e| format!("推送失败：读取远端失败（目录 {}）：{e}", root.display()))?;
        let remote = pick_remote(&remotes)
            .ok_or_else(|| format!("推送失败：仓库没有配置远端：{}", root.display()))?;
        vec!["push".into(), "--set-upstream".into(), remote, branch]
    };
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(&root, &refs, WRITE_TIMEOUT)
        .await
        .map_err(|e| format!("推送失败（git push，目录 {}）：{e}", root.display()))
}

/// 工作区是否有任何改动（含未跟踪）。
pub async fn has_changes(dir: &Path) -> Result<bool, String> {
    let out = run_git(dir, &["status", "--porcelain"], READ_TIMEOUT)
        .await
        .map_err(|e| format!("读取改动失败（目录 {}）：{e}", dir.display()))?;
    Ok(!out.trim().is_empty())
}

/// 提交全部变更：作者通过 `-c` 传入，信息走 stdin，不经 shell。
pub async fn run_commit(dir: &Path, message: &str, author: &GitAuthor) -> Result<String, String> {
    let (root, _) = writable_root(dir, "提交").await?;
    if !has_changes(&root).await? {
        return Err(format!("没有可提交的改动：{}", root.display()));
    }
    run_git(&root, &["add", "-A"], READ_TIMEOUT)
        .await
        .map_err(|e| format!("提交失败（git add，目录 {}）：{e}", root.display()))?;
    let name = format!("user.name={}", author.name);
    let email = format!("user.email={}", author.email);
    let mut cmd = Command::new("git");
    cmd.args(["-c", &name, "-c", &email, "commit", "-F", "-"])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", &author.name)
        .env("GIT_AUTHOR_EMAIL", &author.email)
        .env("GIT_COMMITTER_NAME", &author.name)
        .env("GIT_COMMITTER_EMAIL", &author.email);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("提交失败：无法执行 git（目录 {}）：{e}", root.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(message.as_bytes())
            .await
            .map_err(|e| format!("提交失败：写入提交信息失败（目录 {}）：{e}", root.display()))?;
    }
    let output = tokio::time::timeout(FETCH_TIMEOUT * 4, child.wait_with_output())
        .await
        .map_err(|_| format!("提交失败：git commit 超时（目录 {}）", root.display()))?
        .map_err(|e| format!("提交失败（目录 {}）：{e}", root.display()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(format!(
            "提交失败（git commit，目录 {}）：{}",
            root.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// 供智能体生成提交信息的变更摘要：状态 + diffstat + 截断的 diff。
pub async fn collect_diff_for_message(dir: &Path) -> Result<String, String> {
    let status = run_git(dir, &["status", "--short"], READ_TIMEOUT)
        .await
        .map_err(|e| format!("读取改动失败（目录 {}）：{e}", dir.display()))?;
    let stat = run_git(dir, &["diff", "HEAD", "--stat"], READ_TIMEOUT)
        .await
        .unwrap_or_default();
    let diff = run_git(dir, &["diff", "HEAD"], READ_TIMEOUT)
        .await
        .unwrap_or_default();
    let diff: String = diff.chars().take(MAX_DIFF_CHARS).collect();
    Ok(format!(
        "## 变更文件\n{status}\n\n## 统计\n{stat}\n\n## Diff（可能已截断）\n{diff}"
    ))
}

/// 校验并整理智能体输出：去代码围栏，首行必须是 `type(scope)?: 描述`，追加溯源 trailer。
pub fn build_commit_message(raw: &str, author: &GitAuthor) -> Result<String, String> {
    let mut lines: Vec<&str> = raw.trim().lines().collect();
    if lines
        .first()
        .is_some_and(|l| l.trim_start().starts_with("```"))
    {
        lines.remove(0);
    }
    if lines.last().is_some_and(|l| l.trim() == "```") {
        lines.pop();
    }
    let body = lines.join("\n");
    let body = body.trim();
    let first = body.lines().next().unwrap_or("").trim();
    let valid = first.split_once(':').is_some_and(|(head, desc)| {
        let ty = head.split('(').next().unwrap_or("");
        let scope_ok = !head.contains('(') || head.ends_with(')');
        COMMIT_TYPES.contains(&ty) && scope_ok && !desc.trim().is_empty()
    });
    if !valid {
        return Err(format!(
            "智能体生成的提交信息不符合 Conventional Commits 格式（首行应为 type(scope): 描述）：{first}"
        ));
    }
    Ok(format!(
        "{body}\n\nCommitted-via: AiOne MoniHub\nCommitted-by: {} <{}>\n",
        author.name, author.email
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command as StdCommand;

    fn sh(dir: &Path, args: &[&str]) {
        let out = StdCommand::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("aione-git-report-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn repo() -> PathBuf {
        let d = tmp();
        sh(&d, &["init", "-b", "main"]);
        std::fs::write(d.join("a.txt"), "v1").unwrap();
        sh(&d, &["add", "."]);
        sh(&d, &["commit", "-m", "init"]);
        d
    }

    fn item(id: &str, dir: &Path) -> GitWatchItem {
        GitWatchItem {
            app_id: id.into(),
            dir: dir.display().to_string(),
        }
    }

    fn author() -> GitAuthor {
        GitAuthor {
            name: "张三 via AiOne MoniHub".into(),
            email: "zs@x.cn".into(),
        }
    }

    #[tokio::test]
    async fn scan_reports_dirty_count_and_branch_then_only_changes() {
        let d = repo();
        std::fs::write(d.join("b.txt"), "x").unwrap();
        let mut s = GitScanner::new();
        s.set_watch(vec![item("a1", &d)]);
        let first = s.scan_changed().await;
        assert_eq!(first.len(), 1);
        assert!(first[0].ok);
        assert_eq!(first[0].dirty_count, 1);
        assert_eq!(first[0].branch.as_deref(), Some("main"));
        assert!(s.scan_changed().await.is_empty(), "无变化不应再上报");
        std::fs::write(d.join("c.txt"), "y").unwrap();
        assert_eq!(s.scan_changed().await[0].dirty_count, 2);
    }

    #[test]
    fn porcelain_z_parses_status_paths_and_skips_rename_source() {
        let raw = " M a.txt\0?? dir/b.txt\0R  new name.txt\0old.txt\0A  c.txt\0";
        let files = parse_porcelain_z(raw);
        let got: Vec<(&str, &str)> = files
            .iter()
            .map(|f| (f.status.as_str(), f.path.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (" M", "a.txt"),
                ("??", "dir/b.txt"),
                ("R ", "new name.txt"),
                ("A ", "c.txt"),
            ]
        );
        assert!(parse_porcelain_z("").is_empty());
    }

    #[tokio::test]
    async fn inspect_lists_dirty_files_without_touching_watch_set() {
        let d = repo();
        std::fs::write(d.join("b.txt"), "x").unwrap();
        let missing = d.join("nope");
        let s = GitScanner::new();
        let out = s.inspect(&[item("w1", &d), item("w2", &missing)]).await;
        assert!(out[0].ok);
        assert_eq!(out[0].dirty_count, 1);
        assert_eq!(out[0].dirty_files[0].path, "b.txt");
        assert_eq!(out[0].dirty_files[0].status, "??");
        // 目录不存在 = 没有未提交内容
        assert!(out[1].ok && out[1].dirty_count == 0 && out[1].dirty_files.is_empty());
        assert!(s.entries.is_empty(), "检查不应写入监控清单");
    }

    #[tokio::test]
    async fn non_git_and_missing_dir_report_error_with_path() {
        let plain = tmp();
        let missing = plain.join("nope");
        let mut s = GitScanner::new();
        s.set_watch(vec![item("p", &plain), item("m", &missing)]);
        let out = s.scan_changed().await;
        assert_eq!(out.len(), 2);
        for st in out {
            assert!(!st.ok);
            let dir = if st.app_id == "p" { &plain } else { &missing };
            assert!(st.error.unwrap().contains(&dir.display().to_string()));
        }
    }

    #[tokio::test]
    async fn refresh_reports_fetch_failure_instead_of_silent_ok() {
        let d = repo();
        let bad = d.join("no-such-remote.git");
        sh(&d, &["remote", "add", "origin", bad.to_str().unwrap()]);
        let mut s = GitScanner::new();
        let out = s.refresh(&[item("a1", &d)]).await;
        assert_eq!(out.len(), 1);
        let err = out[0].error.clone().expect("fetch 失败应带出原因");
        assert!(err.contains("fetch"), "{err}");
        assert!(err.contains(&d.display().to_string()), "{err}");
    }

    #[tokio::test]
    async fn pull_and_push_refused_when_detached() {
        let d = repo();
        sh(&d, &["checkout", "--detach"]);
        assert!(run_pull(&d).await.unwrap_err().contains("detached"));
        assert!(run_push(&d).await.unwrap_err().contains("detached"));
    }

    #[tokio::test]
    async fn commit_uses_author_trailers_and_keeps_special_chars() {
        let d = repo();
        std::fs::write(d.join("a.txt"), "v2").unwrap();
        let msg = build_commit_message(
            "feat(app): 支持 \"引号\" 与 $HOME\n\n- 第一条\n- 第二条",
            &author(),
        )
        .unwrap();
        run_commit(&d, &msg, &author()).await.unwrap();
        let out = StdCommand::new("git")
            .args(["log", "-1", "--format=%an|%ae|%B"])
            .current_dir(&d)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(log.contains("张三 via AiOne MoniHub|zs@x.cn|"), "{log}");
        assert!(log.contains("\"引号\" 与 $HOME"), "{log}");
        assert!(log.contains("Committed-via: AiOne MoniHub"), "{log}");
        assert!(
            log.contains("Committed-by: 张三 via AiOne MoniHub <zs@x.cn>"),
            "{log}"
        );
        assert!(!has_changes(&d).await.unwrap());
    }

    #[tokio::test]
    async fn commit_with_no_changes_errors() {
        let d = repo();
        let err = run_commit(&d, "feat: x", &author()).await.unwrap_err();
        assert!(err.contains("没有可提交的改动"), "{err}");
    }

    #[test]
    fn build_commit_message_validates_and_strips_fence() {
        let a = author();
        assert!(build_commit_message("随便写点什么", &a).is_err());
        assert!(build_commit_message("feat:", &a).is_err());
        let ok = build_commit_message("```\nfix(core): 修复崩溃\n```", &a).unwrap();
        assert!(ok.starts_with("fix(core): 修复崩溃\n"));
        assert!(!ok.contains("```"));
        assert!(ok.contains("Committed-by:"));
    }
}
