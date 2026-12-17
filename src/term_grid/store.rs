//! `.tg` 文件的落盘：路径解析、读取、原子写回。
//!
//! 文件名一律由“列出 `.term-grid/` 目录后按 stem 精确匹配”得到，绝不用调用方
//! 传入的字符串直接拼路径，因此不存在路径穿越；新建时另有严格的文件名正则。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_yaml::Value;
use uuid::Uuid;

use super::error::TgError;
use super::model::TermGridFile;
use super::{file_stem_of, tg_files};

pub fn find_group_path(project: &Path, file: &str) -> Result<PathBuf, TgError> {
    tg_files(project)?
        .into_iter()
        .find(|path| file_stem_of(path) == file)
        .ok_or_else(|| TgError::not_found(format!("group `{file}` not found")))
}

/// 新分组文件的目标路径；已存在则 409。目录不存在时在此处创建。
pub fn new_group_path(project: &Path, file: &str) -> Result<PathBuf, TgError> {
    let dir = project.join(".term-grid");
    let path = dir.join(format!("{file}.tg"));
    if path.exists() {
        return Err(TgError::conflict(format!("group `{file}` already exists")));
    }
    fs::create_dir_all(&dir)
        .with_context(|| format!("creating term-grid directory {}", dir.display()))?;
    Ok(path)
}

pub fn read_file(path: &Path) -> anyhow::Result<TermGridFile> {
    let content = fs::read_to_string(path)
        .with_context(|| format!("reading term-grid config {}", path.display()))?;
    serde_yaml::from_str(&content)
        .with_context(|| format!("parsing term-grid config {}", path.display()))
}

/// 同目录写临时文件再 rename 替换，插件的文件监听不会读到写了一半的内容。
pub fn write_file(path: &Path, file: &TermGridFile) -> anyhow::Result<()> {
    let yaml = to_sorted_yaml(file)?;
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("term-grid path has no parent directory"))?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        file_stem_of(path),
        Uuid::new_v4().simple()
    ));
    fs::write(&tmp, yaml).with_context(|| format!("writing {}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("replacing term-grid config {}", path.display()));
    }
    Ok(())
}

/// 与插件 `YAML.stringify(config, { sortMapEntries: true })` 对齐：递归按 key 排序，
/// 保证多端写回的 diff 稳定。
fn to_sorted_yaml(file: &TermGridFile) -> anyhow::Result<String> {
    let value = serde_yaml::to_value(file).context("serializing term-grid config")?;
    serde_yaml::to_string(&sort_value(value)).context("rendering term-grid config")
}

fn sort_value(value: Value) -> Value {
    match value {
        Value::Mapping(map) => {
            let mut entries: Vec<(Value, Value)> =
                map.into_iter().map(|(k, v)| (k, sort_value(v))).collect();
            entries.sort_by(|a, b| a.0.as_str().cmp(&b.0.as_str()));
            Value::Mapping(entries.into_iter().collect())
        }
        Value::Sequence(items) => Value::Sequence(items.into_iter().map(sort_value).collect()),
        other => other,
    }
}
