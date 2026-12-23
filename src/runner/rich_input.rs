//! 富输入：图片落临时文件、把路径写进提示词。
//!
//! 图片以 base64 随任务下发；智能体 CLI 不统一支持图片参数，这里统一落到
//! `<临时目录>/aione-images/<execution_id>/`，在提示词里列出路径，让智能体用读取文件的工具查看。
//! 一轮结束后整目录删除。

use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD, Engine as _};

use super::protocol::RunnerImage;

fn image_root() -> PathBuf {
    std::env::temp_dir().join("aione-images")
}

fn execution_dir(execution_id: &str) -> PathBuf {
    image_root().join(execution_id)
}

fn ext_for(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

/// 是否可作为单层目录名（拒绝空串、`.`、`..`、路径分隔符与 NUL）。
fn safe_dir_name(name: &str) -> bool {
    !(name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']))
}

/// 把图片写入该执行的临时目录，返回各图片的绝对路径。
pub fn save_images(execution_id: &str, images: &[RunnerImage]) -> Result<Vec<PathBuf>, String> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    // execution_id 来自服务端，仍按单层目录名校验，避免写出临时目录
    if !safe_dir_name(execution_id) {
        return Err(format!("执行 id「{execution_id}」不能用作图片目录名"));
    }
    let dir = execution_dir(execution_id);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("创建图片临时目录 {} 失败：{e}", dir.display()))?;
    let stamp = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let mut paths = Vec::new();
    for (idx, image) in images.iter().enumerate() {
        let ext = ext_for(&image.mime).ok_or_else(|| {
            format!(
                "图片 {} 的类型 {} 不受支持（仅 png/jpeg/webp）",
                image.name, image.mime
            )
        })?;
        let bytes = STANDARD
            .decode(image.data_base64.as_bytes())
            .map_err(|e| format!("图片 {} 的 base64 内容无法解码：{e}", image.name))?;
        let path = dir.join(format!("{stamp}-{idx}.{ext}"));
        std::fs::write(&path, bytes)
            .map_err(|e| format!("写入图片 {} 失败：{e}", path.display()))?;
        paths.push(path);
    }
    Ok(paths)
}

/// 在提示词末尾追加图片路径说明；没有图片时原样返回。
pub fn append_image_paths(prompt: &str, paths: &[PathBuf]) -> String {
    if paths.is_empty() {
        return prompt.to_string();
    }
    let mut out = String::from(prompt);
    out.push_str("\n\n【用户附带了图片，请用读取文件的工具查看】\n");
    for path in paths {
        out.push_str(&format!("- {}\n", path.display()));
    }
    out
}

/// 删除该执行的图片临时目录；目录不存在视为成功。
pub fn cleanup(execution_id: &str) {
    if !safe_dir_name(execution_id) {
        return;
    }
    let dir: &Path = &execution_dir(execution_id);
    if let Err(e) = std::fs::remove_dir_all(dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(path = %dir.display(), error = %e, "清理图片临时目录失败");
        }
    }
}
