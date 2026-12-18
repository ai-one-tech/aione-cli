//! 流水线代码目录准备（`PrepareCodeRequest` → `PrepareCodeResponse`）。
//!
//! - `prepare`：在应用基础目录里克隆（不存在时）、`fetch`、切到开发分支并快进；
//!   工作区有未提交改动时不拉取、不重置，只给出提示；`worktree` 模式再为节点建独立 worktree，
//!   开发分支已被占用时用以节点 id 命名的临时分支。
//! - `cleanup`：节点成功结束后移除 worktree。
//! - 凭证不由服务端下发，沿用本机已有的 git 访问方式（ssh 密钥、credential helper）。
//! - 所有错误信息都带仓库地址、分支、绝对目录与失败环节。

use std::path::{Path, PathBuf};
use std::process::Command;

use super::protocol::{
    PrepareCodeApp, PrepareCodeAppResult, PrepareCodeRequestPayload, PrepareCodeResponsePayload,
};

pub fn handle_request(request: &PrepareCodeRequestPayload) -> PrepareCodeResponsePayload {
    let apps = request
        .apps
        .iter()
        .map(|app| match request.action.as_str() {
            "prepare" => prepare_app(app, &request.mode, &request.node_id),
            "cleanup" => cleanup_app(app),
            other => PrepareCodeAppResult {
                app_id: app.app_id.clone(),
                error: Some(format!("不支持的动作：{other}")),
                ..Default::default()
            },
        })
        .collect();
    PrepareCodeResponsePayload {
        request_id: request.request_id.clone(),
        apps,
        error: None,
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("无法执行 git：{e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(1500)
            .collect())
    }
}

/// `git worktree list --porcelain` 输出中，`branch` 是否已被某个工作树检出。
pub fn branch_occupied(porcelain: &str, branch: &str) -> bool {
    let wanted = format!("branch refs/heads/{branch}");
    porcelain.lines().any(|l| l.trim() == wanted)
}

/// worktree 目录：`<基础目录的上级>/.aione-worktrees/<基础目录名>/<node_id>`。
pub fn worktree_dir(base: &Path, node_id: &str) -> Option<PathBuf> {
    Some(
        base.parent()?
            .join(".aione-worktrees")
            .join(base.file_name()?)
            .join(node_id),
    )
}

fn prepare_app(app: &PrepareCodeApp, mode: &str, node_id: &str) -> PrepareCodeAppResult {
    let mut result = PrepareCodeAppResult {
        app_id: app.app_id.clone(),
        ..Default::default()
    };
    let base = Path::new(&app.base_dir);
    let ctx = |stage: &str, detail: String| {
        format!(
            "{stage}失败（仓库 {}，分支 {}，目录 {}）：{detail}",
            app.repository_url, app.branch, app.base_dir
        )
    };
    if !base.is_absolute() {
        result.error = Some(ctx("校验应用基础目录", "必须是绝对路径".into()));
        return result;
    }
    if node_id.is_empty() || node_id.contains('/') || node_id.contains("..") {
        result.error = Some(ctx("校验节点标识", format!("节点标识不合法：{node_id}")));
        return result;
    }
    if !base.join(".git").exists() {
        if let Some(parent) = base.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                result.error = Some(ctx("创建上级目录", e.to_string()));
                return result;
            }
        }
        let parent = base.parent().unwrap_or(Path::new("/"));
        let name = base
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Err(e) = git(
            parent,
            &["clone", "--origin", "origin", &app.repository_url, &name],
        ) {
            result.error = Some(ctx("克隆仓库", e));
            return result;
        }
    }
    match git(base, &["status", "--porcelain"]) {
        Err(e) => {
            result.error = Some(ctx("检查工作区状态", e));
            return result;
        }
        Ok(status) if !status.is_empty() => {
            result.sync = Some("skipped_dirty".into());
            result.notice = Some(format!(
                "工作区有未提交改动，已跳过拉取，代码可能不是最新（目录 {}）",
                app.base_dir
            ));
        }
        Ok(_) => {
            if let Err(e) = sync_branch(base, &app.branch) {
                result.error = Some(ctx(&e.0, e.1));
                return result;
            }
            result.sync = Some("synced".into());
        }
    }
    if mode == "worktree" {
        match create_worktree(base, &app.branch, node_id) {
            Ok((dir, temp)) => {
                result.dir = Some(dir.display().to_string());
                result.temp_branch = temp;
            }
            Err(e) => result.error = Some(ctx(&e.0, e.1)),
        }
    } else {
        result.dir = Some(app.base_dir.clone());
    }
    result
}

/// fetch 后切到开发分支并快进，不重置：保留智能体此前在本地分支上的提交。
fn sync_branch(base: &Path, branch: &str) -> Result<(), (String, String)> {
    git(base, &["fetch", "origin", "--prune"]).map_err(|e| ("拉取远端".to_string(), e))?;
    let remote_ref = format!("refs/remotes/origin/{branch}");
    git(base, &["rev-parse", "--verify", "--quiet", &remote_ref]).map_err(|_| {
        (
            "检查远端分支".to_string(),
            format!("远端不存在分支 {branch}"),
        )
    })?;
    let local_ref = format!("refs/heads/{branch}");
    if git(base, &["rev-parse", "--verify", "--quiet", &local_ref]).is_ok() {
        git(base, &["checkout", branch]).map_err(|e| ("切换分支".to_string(), e))?;
        git(base, &["merge", "--ff-only", &remote_ref])
            .map_err(|e| ("快进更新分支".to_string(), e))?;
    } else {
        git(
            base,
            &[
                "checkout",
                "-b",
                branch,
                "--track",
                &format!("origin/{branch}"),
            ],
        )
        .map_err(|e| ("切换分支".to_string(), e))?;
    }
    Ok(())
}

fn create_worktree(
    base: &Path,
    branch: &str,
    node_id: &str,
) -> Result<(PathBuf, Option<String>), (String, String)> {
    let wt = worktree_dir(base, node_id).ok_or_else(|| {
        (
            "计算 worktree 目录".to_string(),
            format!("目录 {} 无效", base.display()),
        )
    })?;
    if wt.exists() {
        // 重试执行：先清掉上次残留
        let _ = git(
            base,
            &["worktree", "remove", "--force", &wt.to_string_lossy()],
        );
        let _ = std::fs::remove_dir_all(&wt);
    }
    if let Some(parent) = wt.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ("创建 worktree 上级目录".to_string(), e.to_string()))?;
    }
    let wt_str = wt.to_string_lossy().to_string();
    let porcelain = git(base, &["worktree", "list", "--porcelain"])
        .map_err(|e| ("列出 worktree".to_string(), e))?;
    if branch_occupied(&porcelain, branch) {
        let temp = format!("rnd-node/{node_id}");
        let remote_ref = format!("refs/remotes/origin/{branch}");
        git(
            base,
            &["worktree", "add", "-B", &temp, &wt_str, &remote_ref],
        )
        .map_err(|e| ("创建 worktree（临时分支）".to_string(), e))?;
        Ok((wt, Some(temp)))
    } else {
        git(base, &["worktree", "add", &wt_str, branch])
            .map_err(|e| ("创建 worktree".to_string(), e))?;
        Ok((wt, None))
    }
}

fn cleanup_app(app: &PrepareCodeApp) -> PrepareCodeAppResult {
    let mut result = PrepareCodeAppResult {
        app_id: app.app_id.clone(),
        ..Default::default()
    };
    let Some(wt) = app.worktree_dir.as_deref().filter(|d| !d.is_empty()) else {
        return result;
    };
    let base = Path::new(&app.base_dir);
    if let Err(e) = git(base, &["worktree", "remove", "--force", wt]) {
        result.error = Some(format!(
            "清理 worktree 失败（目录 {wt}，基础目录 {}）：{e}",
            app.base_dir
        ));
    }
    let _ = git(base, &["worktree", "prune"]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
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

    fn setup() -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "aione-prep-{}",
            std::process::id() as u128 * 1000 + rand_suffix()
        ));
        let bare = root.join("origin.git");
        let seed = root.join("seed");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&seed).unwrap();
        run(&bare, &["init", "--bare", "-b", "dev"]);
        run(&seed, &["init", "-b", "dev"]);
        std::fs::write(seed.join("a.txt"), "v1").unwrap();
        run(&seed, &["add", "."]);
        run(&seed, &["commit", "-m", "v1"]);
        run(&seed, &["remote", "add", "origin", bare.to_str().unwrap()]);
        run(&seed, &["push", "origin", "dev"]);
        (root, bare, seed)
    }

    fn rand_suffix() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    }

    fn app(root: &Path, bare: &Path) -> PrepareCodeApp {
        PrepareCodeApp {
            app_id: "a".into(),
            app_name: "应用".into(),
            base_dir: root.join("apps/a").display().to_string(),
            repository_url: bare.display().to_string(),
            branch: "dev".into(),
            worktree_dir: None,
        }
    }

    #[test]
    fn clean_sync_then_dirty_skip_does_not_reset() {
        let (root, bare, seed) = setup();
        let a = app(&root, &bare);
        let r = prepare_app(&a, "shared", "n1");
        assert_eq!(r.error, None);
        assert_eq!(r.sync.as_deref(), Some("synced"));
        assert_eq!(r.dir.as_deref(), Some(a.base_dir.as_str()));

        std::fs::write(Path::new(&a.base_dir).join("a.txt"), "local").unwrap();
        std::fs::write(seed.join("a.txt"), "v2").unwrap();
        run(&seed, &["commit", "-am", "v2"]);
        run(&seed, &["push", "origin", "dev"]);
        let r = prepare_app(&a, "shared", "n1");
        assert_eq!(r.sync.as_deref(), Some("skipped_dirty"));
        assert!(r.notice.unwrap().contains(&a.base_dir));
        assert_eq!(
            std::fs::read_to_string(Path::new(&a.base_dir).join("a.txt")).unwrap(),
            "local"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn worktree_uses_temp_branch_and_cleanup_removes_it() {
        let (root, bare, _seed) = setup();
        let mut a = app(&root, &bare);
        let r = prepare_app(&a, "worktree", "node9");
        assert_eq!(r.error, None);
        assert_eq!(r.temp_branch.as_deref(), Some("rnd-node/node9"));
        let wt = r.dir.clone().unwrap();
        assert!(Path::new(&wt).join("a.txt").exists());
        a.worktree_dir = Some(wt.clone());
        let c = cleanup_app(&a);
        assert_eq!(c.error, None);
        assert!(!Path::new(&wt).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn relative_base_dir_and_missing_branch_report_context() {
        let (root, bare, _seed) = setup();
        let mut a = app(&root, &bare);
        a.base_dir = "relative/a".into();
        assert!(prepare_app(&a, "shared", "n")
            .error
            .unwrap()
            .contains("绝对路径"));
        let mut b = app(&root, &bare);
        b.branch = "nope".into();
        let err = prepare_app(&b, "shared", "n").error.unwrap();
        assert!(
            err.contains("nope") && err.contains(&b.base_dir) && err.contains(&b.repository_url)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
