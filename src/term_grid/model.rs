//! `.tg` 文件的完整类型化模型，读路径与写路径共用同一套结构。
//!
//! 字段与插件 aione-termgrid 的 `shared/schema.ts` 对齐；每一层都带 `extra`
//! 兜底，插件日后新增的字段会被原样保留，不会因 aione-cli 写回而丢失。
//! 可选字段一律用 `Option`，保证“文件里原本有什么就写回什么”，避免无意义的 diff。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_yaml::Value;

pub type Extra = BTreeMap<String, Value>;

pub const DEFAULT_MAX_OUTPUT_LINES: u64 = 5000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TermGridFile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub layout: Layout,
    #[serde(default)]
    pub cells: Vec<Cell>,
    /// 合并单元格只读不改，保留为原始 YAML 值以保证无损回写。
    #[serde(default, rename = "mergedCells")]
    pub merged_cells: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(
        default,
        rename = "initialDelay",
        skip_serializing_if = "Option::is_none"
    )]
    pub initial_delay: Option<u64>,
    #[serde(
        default,
        rename = "maxOutputLines",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_output_lines: Option<u64>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Layout {
    #[serde(default)]
    pub rows: usize,
    #[serde(default)]
    pub cols: usize,
    #[serde(
        default,
        rename = "colWidths",
        skip_serializing_if = "Option::is_none"
    )]
    pub col_widths: Option<Vec<f64>>,
    #[serde(
        default,
        rename = "rowHeights",
        skip_serializing_if = "Option::is_none"
    )]
    pub row_heights: Option<Vec<f64>>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cell {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(
        default,
        rename = "borderColor",
        skip_serializing_if = "Option::is_none"
    )]
    pub border_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// 历史遗留的单数写法，只读兼容；用户在 Web 端改 envFiles 时迁移掉。
    #[serde(default, rename = "envFile", skip_serializing_if = "Option::is_none")]
    pub env_file: Option<String>,
    #[serde(
        default,
        rename = "envFiles",
        alias = "env_files",
        skip_serializing_if = "Option::is_none"
    )]
    pub env_files: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<u64>,
    #[serde(default, rename = "colSpan", skip_serializing_if = "Option::is_none")]
    pub col_span: Option<u64>,
    #[serde(default, rename = "rowSpan", skip_serializing_if = "Option::is_none")]
    pub row_span: Option<u64>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// 读取时兼容手写的纯字符串；Web 端写入时一律规范化为平台对象。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CommandSpec {
    Simple(String),
    Platform(BTreeMap<String, String>),
}

impl CommandSpec {
    /// 当前平台应执行的命令：先找平台键，再回退 `default`。
    pub fn resolve_for_current_platform(&self) -> Option<String> {
        match self {
            CommandSpec::Simple(command) => Some(command.clone()),
            CommandSpec::Platform(commands) => commands
                .get(platform_key())
                .or_else(|| commands.get("default"))
                .cloned(),
        }
    }

    /// 所有平台的命令都是空白时视为没有命令。
    pub fn is_blank(&self) -> bool {
        match self {
            CommandSpec::Simple(command) => command.trim().is_empty(),
            CommandSpec::Platform(commands) => commands.values().all(|v| v.trim().is_empty()),
        }
    }
}

impl Cell {
    /// 空槽位 = 没有任何可执行命令的 cell（插件里的“空占位”）。
    pub fn is_empty(&self) -> bool {
        self.command.as_ref().map_or(true, CommandSpec::is_blank)
    }

    /// 单数 `envFile` 与 `envFiles` 合并后的有序列表。
    pub fn merged_env_files(&self) -> Vec<String> {
        self.env_file
            .iter()
            .chain(self.env_files.iter().flatten())
            .cloned()
            .collect()
    }
}

fn platform_key() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "win32"
    }
    #[cfg(target_os = "macos")]
    {
        "darwin"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        "linux"
    }
}
