//! 文件读取（`FsReadRequest` → `FsReadResponse`）：只读读取代码目录内的单个文本文件，
//! 供平台在线预览。
//!
//! - 路径与查看根目录都先规范化（解析 `..`/符号链接），文件必须位于根目录内，
//!   并同时遵守 [`super::fs_list::FS_ROOT_ENV`] 配置的可浏览根目录。
//! - 超过 `max_bytes` 不读取内容，返回 `reason=too_large`；含 NUL 字节或不是合法 UTF-8
//!   返回 `reason=binary`。其余失败 `error` 非空且带完整绝对路径。

use std::io::Read;
use std::path::Path;

use super::fs_list::{browse_root_from_env, strip_verbatim};
use super::protocol::FsReadResponsePayload;

pub fn handle_request(
    request_id: &str,
    path: &str,
    view_root: &str,
    max_bytes: u64,
) -> FsReadResponsePayload {
    let env_root = browse_root_from_env();
    read_text(request_id, path, view_root, env_root.as_deref(), max_bytes)
}

pub fn read_text(
    request_id: &str,
    path: &str,
    view_root: &str,
    env_root: Option<&Path>,
    max_bytes: u64,
) -> FsReadResponsePayload {
    let respond =
        |size: u64, content: Option<String>, reason: Option<&str>, error: Option<String>| {
            FsReadResponsePayload {
                request_id: request_id.to_string(),
                path: path.to_string(),
                size,
                content,
                reason: reason.map(str::to_string),
                error,
            }
        };
    let fail = |message: String| respond(0, None, None, Some(message));

    if !Path::new(path).is_absolute() || !Path::new(view_root).is_absolute() {
        return fail(format!(
            "路径必须是绝对路径：{path}（查看目录 {view_root}）"
        ));
    }
    let canonical = match std::fs::canonicalize(path) {
        Ok(p) => strip_verbatim(p),
        Err(error) => return fail(format!("文件不存在或不可访问：{path}（{error}）")),
    };
    let abs = canonical.display().to_string();
    let root = match std::fs::canonicalize(view_root) {
        Ok(p) => strip_verbatim(p),
        Err(error) => return fail(format!("查看目录不存在或不可访问：{view_root}（{error}）")),
    };
    if !canonical.starts_with(&root) {
        return fail(format!(
            "文件 {abs} 超出查看目录 {}（可能经符号链接指向目录外）",
            root.display()
        ));
    }
    if let Some(env_root) = env_root {
        if !canonical.starts_with(env_root) {
            return fail(format!(
                "文件 {abs} 超出可浏览根目录 {}（由 {} 配置）",
                env_root.display(),
                super::fs_list::FS_ROOT_ENV
            ));
        }
    }
    let meta = match std::fs::metadata(&canonical) {
        Ok(m) => m,
        Err(error) => return fail(format!("无法读取文件信息：{abs}（{error}）")),
    };
    if !meta.is_file() {
        return fail(format!("不是普通文件：{abs}"));
    }
    let size = meta.len();
    if size > max_bytes {
        return respond(size, None, Some("too_large"), None);
    }
    let mut buf = Vec::with_capacity(size as usize);
    let read =
        std::fs::File::open(&canonical).and_then(|f| f.take(max_bytes + 1).read_to_end(&mut buf));
    if let Err(error) = read {
        return fail(format!("无权限读取文件：{abs}（{error}）"));
    }
    // 读取期间文件被追加而超限
    if buf.len() as u64 > max_bytes {
        return respond(buf.len() as u64, None, Some("too_large"), None);
    }
    if buf.contains(&0) {
        return respond(size, None, Some("binary"), None);
    }
    match String::from_utf8(buf) {
        Ok(text) => respond(size, Some(text), None, None),
        Err(_) => respond(size, None, Some("binary"), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("aione-cli-fsread-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(std::fs::canonicalize(&dir).expect("canonicalize"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn read(tmp: &TempDir, rel: &str, max: u64) -> FsReadResponsePayload {
        let root = tmp.0.to_str().unwrap();
        read_text("r1", tmp.0.join(rel).to_str().unwrap(), root, None, max)
    }

    #[test]
    fn reads_utf8_text() {
        let tmp = TempDir::new();
        std::fs::write(tmp.0.join("a.txt"), "你好\nworld").unwrap();
        let res = read(&tmp, "a.txt", 1024);
        assert!(res.error.is_none(), "{:?}", res.error);
        assert_eq!(res.content.as_deref(), Some("你好\nworld"));
        assert!(res.reason.is_none());
        assert_eq!(res.size, "你好\nworld".len() as u64);
    }

    #[test]
    fn rejects_binary_and_too_large_without_content() {
        let tmp = TempDir::new();
        std::fs::write(tmp.0.join("a.bin"), [1u8, 0, 2]).unwrap();
        std::fs::write(tmp.0.join("b.dat"), [0xffu8, 0xfe, 0xfd]).unwrap();
        std::fs::write(tmp.0.join("big.txt"), "x".repeat(100)).unwrap();
        for name in ["a.bin", "b.dat"] {
            let res = read(&tmp, name, 1024);
            assert_eq!(res.reason.as_deref(), Some("binary"), "{name}");
            assert!(res.content.is_none() && res.error.is_none());
        }
        let res = read(&tmp, "big.txt", 10);
        assert_eq!(res.reason.as_deref(), Some("too_large"));
        assert_eq!(res.size, 100);
        assert!(res.content.is_none());
    }

    #[test]
    fn rejects_path_outside_root_and_missing_file() {
        let tmp = TempDir::new();
        let inside = tmp.0.join("inside");
        std::fs::create_dir(&inside).unwrap();
        std::fs::write(tmp.0.join("secret.txt"), "s").unwrap();
        let res = read_text(
            "r1",
            tmp.0.join("secret.txt").to_str().unwrap(),
            inside.to_str().unwrap(),
            None,
            1024,
        );
        assert!(res.error.expect("error").contains("超出查看目录"));
        let res = read(&tmp, "nope.txt", 1024);
        assert!(res.error.expect("error").contains("nope.txt"));
        let res = read_text("r1", "rel.txt", tmp.0.to_str().unwrap(), None, 1024);
        assert!(res.error.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_pointing_outside_root() {
        let tmp = TempDir::new();
        let inside = tmp.0.join("inside");
        std::fs::create_dir(&inside).unwrap();
        std::fs::write(tmp.0.join("secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(tmp.0.join("secret.txt"), inside.join("link.txt")).unwrap();
        let res = read_text(
            "r1",
            inside.join("link.txt").to_str().unwrap(),
            inside.to_str().unwrap(),
            None,
            1024,
        );
        assert!(res.error.expect("error").contains("超出查看目录"));
    }

    #[test]
    fn directory_is_not_a_file() {
        let tmp = TempDir::new();
        std::fs::create_dir(tmp.0.join("d")).unwrap();
        let res = read(&tmp, "d", 1024);
        assert!(res.error.expect("error").contains("不是普通文件"));
    }
}
