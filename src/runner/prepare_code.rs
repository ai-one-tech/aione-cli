//! 流水线代码目录准备（`PrepareCodeRequest` → `PrepareCodeResponse`）。
//!
//! - `prepare`：在应用基础目录里克隆（不存在时）、`fetch`、切到开发分支并快进；
//!   首次克隆/检出失败整体报错；已有目录更新失败（网络、远端分支缺失等）不报错，
//!   沿用本地上次更新成功的分支并返回 `sync = update_failed`；
//!   工作区有未提交改动时不拉取、不重置，只给出提示；`worktree` 模式再为节点建独立 worktree，
//!   开发分支已被占用时用以节点 id 命名的临时分支。
//! - `cleanup`：节点成功结束后移除 worktree。
//! - 凭证不由服务端下发，沿用本机已有的 git 访问方式（ssh 密钥、credential helper）。
//! - 所有错误信息都带仓库地址、分支、绝对目录与失败环节。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::protocol::{
    PrepareCodeApp, PrepareCodeAppResult, PrepareCodeRequestPayload, PrepareCodeResponsePayload,
};

/// 本 Runner 的代码根目录：环境变量 `AIONE_CODE_ROOT`（须为绝对路径）优先，
/// 否则 `~/.aione/workspaces`。注册时上报给服务端，由服务端在其下统一规划各应用目录。
pub fn code_root() -> Option<String> {
    if let Ok(v) = std::env::var("AIONE_CODE_ROOT") {
        let v = v.trim().trim_end_matches('/').to_string();
        if Path::new(&v).is_absolute() {
            return Some(v);
        }
        tracing::warn!(value = %v, "AIONE_CODE_ROOT 不是绝对路径，已忽略");
    }
    dirs::home_dir().map(|h| h.join(".aione").join("workspaces").display().to_string())
}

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

/// 网络类 git 命令（clone / fetch）的超时；需明显小于服务端等待 Runner 响应的 600 秒。
const GIT_NETWORK_TIMEOUT: Duration = Duration::from_secs(240);
/// 本地 git 命令（status / checkout / worktree 等）的超时。
const GIT_LOCAL_TIMEOUT: Duration = Duration::from_secs(60);

/// ssh 连接参数：禁止交互、限制建连时间，并用心跳让半开连接在约 45 秒内断开，
/// 避免 `git fetch` 在网络抖动后永远挂起。用户已配置 `GIT_SSH_COMMAND` 时不覆盖。
const DEFAULT_GIT_SSH_COMMAND: &str =
    "ssh -o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=15 -o ServerAliveCountMax=3";

fn git_timeout(args: &[&str]) -> Duration {
    match args.first().copied() {
        Some("clone") | Some("fetch") => GIT_NETWORK_TIMEOUT,
        _ => GIT_LOCAL_TIMEOUT,
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    run_git(dir, args, git_timeout(args))
}

fn run_git(dir: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", DEFAULT_GIT_SSH_COMMAND);
    }
    // 独立进程组：超时时连同 git 派生的 ssh 等子进程一并结束
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| format!("无法执行 git：{e}"))?;
    let pid = child.id();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(r) = stdout.as_mut() {
            let _ = r.read_to_string(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(r) = stderr.as_mut() {
            let _ = r.read_to_string(&mut buf);
        }
        buf
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                kill_process_group(&mut child, pid);
                let _ = child.wait();
                let _ = out_handle.join();
                let _ = err_handle.join();
                return Err(format!(
                    "git {} 执行超过 {} 秒未完成，已终止（目录 {}，请检查到远端仓库的网络与 ssh 连通性）",
                    args.join(" "),
                    timeout.as_secs(),
                    dir.display()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("等待 git 结束失败：{e}")),
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    if status.success() {
        Ok(stdout.trim().to_string())
    } else {
        Err(stderr.chars().take(1500).collect())
    }
}

fn kill_process_group(child: &mut Child, pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{pid}")])
            .status();
    }
    #[cfg(not(unix))]
    let _ = pid;
    let _ = child.kill();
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
    let fresh = !base.join(".git").exists();
    if fresh {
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
        result.cloned = true;
    }
    // 应用的仓库地址可能被修改：保证 origin 指向服务端下发的当前地址（不动工作区）
    match git(base, &["remote", "get-url", "origin"]) {
        Ok(cur) if cur.trim() != app.repository_url.trim() => {
            if let Err(e) = git(base, &["remote", "set-url", "origin", &app.repository_url]) {
                result.error = Some(ctx("更新 origin 地址", e));
                return result;
            }
        }
        Ok(_) => {}
        Err(e) => {
            result.error = Some(ctx("读取 origin 地址", e));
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
        Ok(_) => match sync_branch(base, &app.branch) {
            Ok(()) => result.sync = Some("synced".into()),
            // 首次检出失败：没有可用代码，直接失败
            Err(e) if fresh => {
                result.error = Some(ctx(&e.0, e.1));
                return result;
            }
            // 更新失败：本地已有该分支时沿用上次更新成功的代码，由服务端展示「更新失败」
            Err(e) => {
                let local_ref = format!("refs/heads/{}", app.branch);
                let usable = git(base, &["rev-parse", "--verify", "--quiet", &local_ref]).is_ok()
                    && git(base, &["checkout", &app.branch]).is_ok();
                if !usable {
                    result.error = Some(ctx(&e.0, e.1));
                    return result;
                }
                result.sync = Some("update_failed".into());
                result.notice = Some(format!(
                    "更新失败，使用上次更新成功的代码继续：{}",
                    ctx(&e.0, e.1)
                ));
            }
        },
    }
    cleanup_stale_branch_dirs(base);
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

/// 清理同一应用下旧分支留下的目录（`<应用编码>@<其他分支段>`，与当前目录同级）。
/// 只清理「工作区干净、没有未推送提交、没有节点 worktree」的目录，否则保留并记 warn。
fn cleanup_stale_branch_dirs(current: &Path) {
    let (Some(parent), Some(name)) = (current.parent(), current.file_name()) else {
        return;
    };
    let name = name.to_string_lossy().to_string();
    let Some((code, _)) = name.split_once('@') else {
        return;
    };
    let prefix = format!("{code}@");
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let other = entry.file_name().to_string_lossy().to_string();
        let dir = entry.path();
        if other == name || !other.starts_with(&prefix) || !dir.join(".git").exists() {
            continue;
        }
        let wt_root = parent.join(".aione-worktrees").join(&other);
        let has_worktrees = std::fs::read_dir(&wt_root)
            .map(|mut r| r.next().is_some())
            .unwrap_or(false);
        let clean = matches!(
            (
                git(&dir, &["status", "--porcelain"]),
                git(&dir, &["log", "--branches", "--not", "--remotes", "--oneline"]),
            ),
            (Ok(d), Ok(u)) if d.is_empty() && u.is_empty()
        );
        if has_worktrees || !clean {
            tracing::warn!(dir = %dir.display(), "旧分支目录有未提交/未推送内容或节点 worktree，已保留未清理");
            continue;
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {
                let _ = std::fs::remove_dir_all(&wt_root);
                tracing::info!(dir = %dir.display(), "已清理旧分支目录");
            }
            Err(e) => tracing::warn!(dir = %dir.display(), error = %e, "清理旧分支目录失败"),
        }
    }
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

    #[cfg(unix)]
    #[test]
    fn run_git_超时后终止进程() {
        let dir = std::env::temp_dir();
        // 假的 ssh：挂起不返回，模拟半开连接
        let started = Instant::now();
        let r = run_git(
            &dir,
            &["-c", "alias.hang=!sleep 30", "hang"],
            Duration::from_millis(500),
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(r.unwrap_err().contains("已终止"));
    }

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
    fn first_checkout_reports_cloned_and_failure_is_fatal() {
        let (root, bare, _seed) = setup();
        let a = app(&root, &bare);
        let r = prepare_app(&a, "shared", "n1");
        assert!(r.cloned && r.error.is_none());
        // 再次准备同一目录：不是首次检出
        assert!(!prepare_app(&a, "shared", "n1").cloned);

        // 仓库不可达且目录不存在：首次检出失败，整体报错
        let mut broken = app(&root, &bare);
        broken.base_dir = root.join("apps/b").display().to_string();
        broken.repository_url = root.join("not-exist.git").display().to_string();
        let r = prepare_app(&broken, "shared", "n1");
        assert!(r.error.unwrap().contains("克隆仓库失败"));
        assert!(r.dir.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn update_failure_keeps_last_good_code_and_continues() {
        let (root, bare, _seed) = setup();
        let a = app(&root, &bare);
        assert_eq!(prepare_app(&a, "shared", "n1").error, None);
        // 远端不可达：已有目录更新失败，沿用上次更新成功的代码
        std::fs::rename(&bare, root.join("moved.git")).unwrap();
        let r = prepare_app(&a, "shared", "n1");
        assert_eq!(r.error, None);
        assert_eq!(r.sync.as_deref(), Some("update_failed"));
        assert_eq!(r.dir.as_deref(), Some(a.base_dir.as_str()));
        assert!(r.notice.unwrap().contains("使用上次更新成功的代码继续"));
        assert_eq!(
            std::fs::read_to_string(Path::new(&a.base_dir).join("a.txt")).unwrap(),
            "v1"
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
    fn stale_branch_dirs_are_cleaned_only_when_clean_and_origin_is_repaired() {
        let (root, bare, _seed) = setup();
        let mk = |n: &str| {
            let mut a = app(&root, &bare);
            a.base_dir = root.join(format!("wf/{n}")).display().to_string();
            a
        };
        let cur = mk("app@dev-1");
        let clean_old = mk("app@old-2");
        let dirty_old = mk("app@old-3");
        // 旧分支目录用 clone 直接造，避免 prepare 本身触发清理
        for a in [&clean_old, &dirty_old] {
            std::fs::create_dir_all(Path::new(&a.base_dir).parent().unwrap()).unwrap();
            run(
                &root,
                &["clone", bare.to_str().unwrap(), a.base_dir.as_str()],
            );
        }
        std::fs::write(Path::new(&dirty_old.base_dir).join("a.txt"), "wip").unwrap();
        assert_eq!(prepare_app(&cur, "shared", "n").error, None);
        // origin 被改错后，再次准备应被修正
        git(
            Path::new(&cur.base_dir),
            &["remote", "set-url", "origin", "/nonexistent/x.git"],
        )
        .unwrap();
        assert_eq!(prepare_app(&cur, "shared", "n").error, None);
        assert_eq!(
            git(Path::new(&cur.base_dir), &["remote", "get-url", "origin"]).unwrap(),
            cur.repository_url
        );
        assert!(!Path::new(&clean_old.base_dir).exists());
        assert!(Path::new(&dirty_old.base_dir).exists());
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
