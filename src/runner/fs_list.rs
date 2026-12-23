//! 目录浏览（`FsListRequest` → `FsListResponse`）：只读列出某个目录的直接子目录，
//! 供服务端在选择执行目录时逐级浏览本机目录。
//!
//! - 只读：只读取目录名称，不读文件内容、不创建/修改/删除任何内容。
//! - 只返回目录（不含文件），名称升序，默认不含隐藏目录（以 `.` 开头）。
//! - 路径先规范化（解析 `..`/符号链接）；任何错误信息都带完整绝对路径。
//! - 可浏览根目录：环境变量 [`FS_ROOT_ENV`] 非空时，只允许浏览该目录及其子孙目录；
//!   未配置则不限制（受 Runner 运行用户权限约束）。

use std::path::{Path, PathBuf};

use super::protocol::{FsDirEntry, FsFileEntry, FsListResponsePayload};

/// 可浏览根目录配置项（绝对路径）。未设置或为空表示不限制。
pub const FS_ROOT_ENV: &str = "AIONE_RUNNER_FS_ROOT";
/// 单次返回的子目录数量上限；超出时截断并标注 `truncated`。
pub const MAX_DIR_ENTRIES: usize = 500;

/// 处理一次目录浏览请求；失败时 `error` 非空（含绝对路径），`dirs` 为空。
pub fn handle_request(
    request_id: &str,
    path: Option<&str>,
    include_files: bool,
    view_root: Option<&str>,
) -> FsListResponsePayload {
    let root = browse_root_from_env();
    let opts = ListOptions {
        include_files,
        view_root: view_root
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(PathBuf::from),
    };
    list_entries(request_id, path, root.as_deref(), &opts)
}

/// 目录列举选项。
#[derive(Debug, Default, Clone)]
pub struct ListOptions {
    /// 同时返回文件；此时只隐藏 `.git`，其他点文件/目录正常展示。
    pub include_files: bool,
    /// 访问范围根目录（须为绝对路径，规范化后比较）。
    pub view_root: Option<PathBuf>,
}

pub(crate) fn browse_root_from_env() -> Option<PathBuf> {
    let raw = std::env::var(FS_ROOT_ENV).ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    // 根目录配置本身不可用时按"不限制"处理会放大暴露面，宁可用未规范化的原值参与比较
    Some(
        std::fs::canonicalize(raw)
            .map(strip_verbatim)
            .unwrap_or_else(|_| PathBuf::from(raw)),
    )
}

#[cfg(test)]
pub fn list_dirs(
    request_id: &str,
    path: Option<&str>,
    root: Option<&Path>,
) -> FsListResponsePayload {
    list_entries(request_id, path, root, &ListOptions::default())
}

pub fn list_entries(
    request_id: &str,
    path: Option<&str>,
    root: Option<&Path>,
    opts: &ListOptions,
) -> FsListResponsePayload {
    let requested = path.map(str::trim).filter(|p| !p.is_empty());
    let target = match requested {
        Some(raw) => PathBuf::from(raw),
        None => default_dir(root),
    };
    let shown = target.display().to_string();
    let fail = |message: String| FsListResponsePayload {
        request_id: request_id.to_string(),
        path: shown.clone(),
        parent: None,
        dirs: Vec::new(),
        files: Vec::new(),
        truncated: false,
        error: Some(message),
    };

    if !target.is_absolute() {
        return fail(format!("路径必须是绝对路径：{shown}"));
    }
    let canonical = match std::fs::canonicalize(&target) {
        Ok(p) => strip_verbatim(p),
        Err(error) => return fail(format!("目录不存在或不可访问：{shown}（{error}）")),
    };
    let abs = canonical.display().to_string();
    if let Some(root) = root {
        if !canonical.starts_with(root) {
            return fail(format!(
                "目录 {abs} 超出可浏览根目录 {}（由 {FS_ROOT_ENV} 配置）",
                root.display()
            ));
        }
    }
    if let Some(view_root) = opts.view_root.as_deref() {
        match std::fs::canonicalize(view_root).map(strip_verbatim) {
            Ok(view_root) if canonical.starts_with(&view_root) => {}
            Ok(view_root) => {
                return fail(format!(
                    "目录 {abs} 超出查看目录 {}（可能经符号链接指向目录外）",
                    view_root.display()
                ))
            }
            Err(error) => {
                return fail(format!(
                    "查看目录不存在或不可访问：{}（{error}）",
                    view_root.display()
                ))
            }
        }
    }
    let read = match std::fs::read_dir(&canonical) {
        Ok(read) => read,
        Err(error) => return fail(format!("无权限读取目录：{abs}（{error}）")),
    };

    let mut names: Vec<String> = Vec::new();
    let mut files: Vec<FsFileEntry> = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let hidden = if opts.include_files {
            name == ".git"
        } else {
            name.starts_with('.')
        };
        if hidden {
            continue;
        }
        // `Path::metadata` 跟随符号链接；读不到元信息的条目直接跳过，不让单个坏条目拖垮整次浏览
        let Ok(meta) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir() {
            names.push(name);
        } else if opts.include_files && meta.is_file() {
            let symlink = entry.file_type().map(|t| t.is_symlink()).unwrap_or(false);
            files.push(FsFileEntry {
                name,
                size: meta.len(),
                symlink,
            });
        }
    }
    names.sort();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    // 目录与文件合计不超过上限，目录优先保留
    let truncated = names.len() + files.len() > MAX_DIR_ENTRIES;
    names.truncate(MAX_DIR_ENTRIES);
    files.truncate(MAX_DIR_ENTRIES.saturating_sub(names.len()));

    // 已在可浏览根目录或文件系统根时没有"上一级"
    let parent = canonical
        .parent()
        .filter(|p| root.is_none_or(|r| p.starts_with(r)))
        .filter(|p| {
            opts.view_root
                .as_deref()
                .and_then(|v| std::fs::canonicalize(v).ok())
                .map(strip_verbatim)
                .is_none_or(|v| p.starts_with(v))
        })
        .map(|p| p.display().to_string());

    FsListResponsePayload {
        request_id: request_id.to_string(),
        path: abs,
        parent,
        dirs: names.into_iter().map(|name| FsDirEntry { name }).collect(),
        files,
        truncated,
        error: None,
    }
}

/// 未指定路径时的起点：Runner 进程的当前目录（即任务不指定工作目录时 CLI 的启动目录），
/// 取不到则用用户主目录；配置了可浏览根目录且起点在根之外时回到根目录。
fn default_dir(root: Option<&Path>) -> PathBuf {
    let base = std::env::current_dir()
        .ok()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR));
    match root {
        Some(root) if !base.starts_with(root) => root.to_path_buf(),
        _ => base,
    }
}

/// Windows 的 `canonicalize` 会返回 `\\?\C:\...`，对用户展示/回传时去掉该前缀。
pub(crate) fn strip_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.display().to_string();
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            if !rest.starts_with("UNC\\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("aione-cli-fslist-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(std::fs::canonicalize(&dir).expect("canonicalize"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn lists_only_directories_sorted_ascending_without_hidden() {
        let tmp = TempDir::new();
        for d in ["b", "a", "c", ".hidden"] {
            std::fs::create_dir(tmp.0.join(d)).unwrap();
        }
        std::fs::write(tmp.0.join("file.txt"), "x").unwrap();
        let res = list_dirs("r1", tmp.0.to_str(), None);
        assert!(res.error.is_none(), "{:?}", res.error);
        let names: Vec<&str> = res.dirs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b", "c"]);
        assert!(!res.truncated);
        assert_eq!(res.request_id, "r1");
        assert_eq!(res.path, tmp.0.display().to_string());
        assert!(res.parent.is_some());
    }

    #[test]
    fn missing_directory_reports_absolute_path() {
        let tmp = TempDir::new();
        let missing = tmp.0.join("nope");
        let res = list_dirs("r1", missing.to_str(), None);
        let error = res.error.expect("error");
        assert!(error.contains(&missing.display().to_string()), "{error}");
        assert!(res.dirs.is_empty());
    }

    #[test]
    fn relative_path_is_rejected() {
        let res = list_dirs("r1", Some("relative/dir"), None);
        assert!(res.error.expect("error").contains("relative/dir"));
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_directory_reports_permission_error_with_path() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new();
        let locked = tmp.0.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let res = list_dirs("r1", locked.to_str(), None);
        // root 用户不受权限位限制，此时无法构造无权限场景
        if res.error.is_some() {
            assert!(res
                .error
                .as_deref()
                .unwrap()
                .contains(&locked.display().to_string()));
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn truncates_when_over_limit() {
        let tmp = TempDir::new();
        for i in 0..(MAX_DIR_ENTRIES + 3) {
            std::fs::create_dir(tmp.0.join(format!("d{i:04}"))).unwrap();
        }
        let res = list_dirs("r1", tmp.0.to_str(), None);
        assert_eq!(res.dirs.len(), MAX_DIR_ENTRIES);
        assert!(res.truncated);
    }

    #[test]
    fn root_restriction_blocks_outside_and_hides_parent_at_root() {
        let tmp = TempDir::new();
        let inside = tmp.0.join("inside");
        std::fs::create_dir(&inside).unwrap();
        std::fs::create_dir(inside.join("child")).unwrap();

        // 根目录自身：可浏览，但没有上一级
        let at_root = list_dirs("r1", inside.to_str(), Some(&inside));
        assert!(at_root.error.is_none());
        assert!(at_root.parent.is_none());
        // 根目录之下：有上一级
        let child = inside.join("child");
        let below = list_dirs("r1", child.to_str(), Some(&inside));
        assert_eq!(below.parent.as_deref(), inside.to_str());
        // 根目录之外：被拒绝并指出根目录
        let outside = list_dirs("r1", tmp.0.to_str(), Some(&inside));
        let error = outside.error.expect("error");
        assert!(error.contains("超出可浏览根目录") && error.contains(FS_ROOT_ENV));
    }

    #[test]
    fn default_start_uses_current_dir_or_root() {
        let res = list_dirs("r1", None, None);
        assert!(res.error.is_none(), "{:?}", res.error);
        assert!(!res.path.is_empty());
    }

    #[test]
    fn include_files_lists_files_with_size_and_hides_only_dot_git() {
        let tmp = TempDir::new();
        std::fs::create_dir(tmp.0.join("src")).unwrap();
        std::fs::create_dir(tmp.0.join(".git")).unwrap();
        std::fs::create_dir(tmp.0.join(".github")).unwrap();
        std::fs::write(tmp.0.join("b.txt"), "hello").unwrap();
        std::fs::write(tmp.0.join(".env"), "A=1").unwrap();
        let opts = ListOptions {
            include_files: true,
            view_root: Some(tmp.0.clone()),
        };
        let res = list_entries("r1", tmp.0.to_str(), None, &opts);
        assert!(res.error.is_none(), "{:?}", res.error);
        let dirs: Vec<&str> = res.dirs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(dirs, vec![".github", "src"]);
        let files: Vec<(&str, u64)> = res
            .files
            .iter()
            .map(|f| (f.name.as_str(), f.size))
            .collect();
        assert_eq!(files, vec![(".env", 3), ("b.txt", 5)]);
        // 不带 include_files 时行为不变：只有非隐藏目录
        let plain = list_dirs("r1", tmp.0.to_str(), None);
        assert!(plain.files.is_empty());
        assert_eq!(plain.dirs.len(), 1);
    }

    #[test]
    fn view_root_blocks_outside_path() {
        let tmp = TempDir::new();
        let inside = tmp.0.join("inside");
        std::fs::create_dir(&inside).unwrap();
        let opts = ListOptions {
            include_files: true,
            view_root: Some(inside.clone()),
        };
        let res = list_entries("r1", tmp.0.to_str(), None, &opts);
        assert!(res.error.expect("error").contains("超出查看目录"));
        // 根目录自身没有上一级
        let at_root = list_entries("r1", inside.to_str(), None, &opts);
        assert!(at_root.error.is_none() && at_root.parent.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_dir_pointing_outside_view_root_is_rejected() {
        let tmp = TempDir::new();
        let inside = tmp.0.join("inside");
        let outside = tmp.0.join("outside");
        std::fs::create_dir(&inside).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, inside.join("link")).unwrap();
        let opts = ListOptions {
            include_files: true,
            view_root: Some(inside.clone()),
        };
        let res = list_entries("r1", inside.join("link").to_str(), None, &opts);
        assert!(res.error.is_some());
    }
}
