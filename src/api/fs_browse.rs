//! `GET /api/fs/dirs`：浏览服务器目录，供 Web 端的目录选择器使用。
//!
//! 默认只列子目录名；`include_files=true` 时连同文件名一起列出（文件选择模式）。不读任何文件内容；接口挂在认证中间件之后，不扩大现有权限面
//! （aione-cli 本身就能在服务器上执行任意 shell 命令）。

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use axum::extract::Query;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::ApiError;

const MAX_ENTRIES: usize = 2000;

#[derive(Debug, Deserialize)]
pub struct DirsQuery {
    /// 缺省或 `~` = 服务端用户的 home；`~/x` 会展开；其余必须是绝对路径。
    path: Option<String>,
    #[serde(default)]
    show_hidden: bool,
    /// 文件选择模式：同时列出文件。
    #[serde(default)]
    include_files: bool,
}

#[derive(Debug, Serialize)]
pub struct DirEntryView {
    name: String,
    path: String,
    is_dir: bool,
    has_term_grid: bool,
}

#[derive(Debug, Serialize)]
pub struct DirListing {
    path: String,
    parent: Option<String>,
    entries: Vec<DirEntryView>,
    truncated: bool,
}

pub async fn list_dirs(Query(query): Query<DirsQuery>) -> Result<Json<DirListing>, ApiError> {
    let listing = tokio::task::spawn_blocking(move || list(query)).await??;
    Ok(Json(listing))
}

fn list(query: DirsQuery) -> Result<DirListing, ApiError> {
    let requested = resolve_requested(query.path.as_deref())?;
    let mut path = fs::canonicalize(&requested).map_err(|err| io_error(&requested, err))?;
    // 文件选择模式下输入框里常是一个文件路径：回退到它所在的目录。
    if query.include_files && path.is_file() {
        if let Some(parent) = path.parent() {
            path = parent.to_path_buf();
        }
    }
    if !path.is_dir() {
        return Err(ApiError::bad_request("path is not a directory"));
    }

    let mut entries = Vec::new();
    for entry in fs::read_dir(&path).map_err(|err| io_error(&path, err))? {
        // 单个子项读取失败（如损坏的符号链接）直接跳过，不让整个列表失败。
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if !query.show_hidden && name.starts_with('.') {
            continue;
        }
        let child = entry.path();
        // `fs::metadata` 会跟随符号链接，指向目录的链接同样算目录。
        let Ok(meta) = fs::metadata(&child) else {
            continue;
        };
        let is_dir = meta.is_dir();
        if !is_dir && !(query.include_files && meta.is_file()) {
            continue;
        }
        entries.push(DirEntryView {
            is_dir,
            has_term_grid: is_dir && child.join(".term-grid").is_dir(),
            path: child.to_string_lossy().to_string(),
            name,
        });
    }
    // 目录在前，文件在后，各自按名称不区分大小写排序。
    entries.sort_by_key(|entry| (!entry.is_dir, entry.name.to_lowercase()));
    let truncated = entries.len() > MAX_ENTRIES;
    entries.truncate(MAX_ENTRIES);

    Ok(DirListing {
        parent: path.parent().map(|p| p.to_string_lossy().to_string()),
        path: path.to_string_lossy().to_string(),
        entries,
        truncated,
    })
}

fn resolve_requested(path: Option<&str>) -> Result<PathBuf, ApiError> {
    let path = path.map(str::trim).unwrap_or("");
    if path.is_empty() || path == "~" {
        return home_dir();
    }
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        return Ok(home_dir()?.join(rest));
    }
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(ApiError::bad_request(
            "path must be absolute or start with ~",
        ));
    }
    Ok(path)
}

fn home_dir() -> Result<PathBuf, ApiError> {
    dirs::home_dir().ok_or_else(|| ApiError::bad_request("cannot resolve home directory"))
}

fn io_error(path: &Path, err: std::io::Error) -> ApiError {
    match err.kind() {
        ErrorKind::PermissionDenied => {
            ApiError::forbidden(&format!("permission denied: {}", path.display()))
        }
        ErrorKind::NotFound => {
            ApiError::not_found(&format!("directory does not exist: {}", path.display()))
        }
        _ => ApiError::bad_request(&format!("cannot read {}: {err}", path.display())),
    }
}
