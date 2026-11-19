//! 对 `TermGridFile` 的纯函数式编辑操作：不碰文件系统，输入内存模型、原地修改。
//!
//! 语义遵循插件“按下标定位”的网格模型（cell 下标 = row * cols + col）：
//! - 新增：优先填第一个可见的空槽位，没有再补行；
//! - 删除（清空）：原位变回空占位，其他 cell 位置与 mergedCells 完全不动。

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_yaml::Value;

use super::error::TgError;
use super::model::{Cell, CommandSpec, Layout, TermGridFile, DEFAULT_MAX_OUTPUT_LINES};

const MAX_GRID_DIM: usize = 10;
const MAX_TITLE_CHARS: usize = 50;
const MAX_NAME_CHARS: usize = 100;
const MAX_FILE_NAME_CHARS: usize = 64;
const MAX_DELAY_MS: u64 = 60_000;
const MAX_ORDER: u64 = 9_999;

// =============================================================================
// 请求 / 视图共用的命令 DTO
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDto {
    pub default: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub win32: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub darwin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux: Option<String>,
}

impl CommandDto {
    fn into_spec(self) -> Result<CommandSpec, TgError> {
        if self.default.trim().is_empty() {
            return Err(TgError::bad_request("command.default must not be empty"));
        }
        let mut map = BTreeMap::new();
        map.insert("default".to_string(), self.default);
        for (key, value) in [
            ("win32", self.win32),
            ("darwin", self.darwin),
            ("linux", self.linux),
        ] {
            if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
                map.insert(key.to_string(), value);
            }
        }
        Ok(CommandSpec::Platform(map))
    }

    pub fn from_spec(spec: &CommandSpec) -> Self {
        match spec {
            CommandSpec::Simple(command) => Self {
                default: command.clone(),
                win32: None,
                darwin: None,
                linux: None,
            },
            CommandSpec::Platform(map) => Self {
                default: map.get("default").cloned().unwrap_or_default(),
                win32: map.get("win32").cloned(),
                darwin: map.get("darwin").cloned(),
                linux: map.get("linux").cloned(),
            },
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellInput {
    pub title: String,
    pub command: CommandDto,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub env_files: Option<Vec<String>>,
    #[serde(default)]
    pub border_color: Option<String>,
    #[serde(default)]
    pub delay: Option<u64>,
    /// 启动 / 显示顺序（≥1，小的在前）；缺省沿用槽位自带的 order。
    #[serde(default)]
    pub order: Option<u64>,
}

/// PATCH 语义：字段缺省 = 不改；`command` / `border_color` 显式 `null` = 清除。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellPatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub command: Option<Option<CommandDto>>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub env_files: Option<Vec<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub border_color: Option<Option<String>>,
    #[serde(default)]
    pub delay: Option<u64>,
    #[serde(default)]
    pub order: Option<u64>,
}

fn double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

// =============================================================================
// 校验（与插件 zod schema 等价，但只校验被触碰的字段，避免历史文件阻塞无关编辑）
// =============================================================================

pub fn validate_group_file_name(file: &str) -> Result<(), TgError> {
    let mut chars = file.chars();
    let first_ok = chars
        .next()
        .map_or(false, |c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !first_ok || !rest_ok || file.len() > MAX_FILE_NAME_CHARS {
        return Err(TgError::bad_request(
            "group file name must match ^[a-z0-9][a-z0-9_-]*$ and be at most 64 characters",
        ));
    }
    Ok(())
}

pub fn validate_display_name(name: &str) -> Result<String, TgError> {
    let name = name.trim();
    let len = name.chars().count();
    if len == 0 || len > MAX_NAME_CHARS {
        return Err(TgError::bad_request("group name must be 1-100 characters"));
    }
    Ok(name.to_string())
}

fn validate_title(title: &str) -> Result<String, TgError> {
    let title = title.trim();
    let len = title.chars().count();
    if len == 0 || len > MAX_TITLE_CHARS {
        return Err(TgError::bad_request("title must be 1-50 characters"));
    }
    Ok(title.to_string())
}

fn validate_color(color: &str) -> Result<String, TgError> {
    let bytes = color.as_bytes();
    if bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        Ok(color.to_string())
    } else {
        Err(TgError::bad_request("border_color must look like #rrggbb"))
    }
}

fn validate_delay(delay: u64) -> Result<u64, TgError> {
    if delay > MAX_DELAY_MS {
        return Err(TgError::bad_request("delay must be 0-60000 milliseconds"));
    }
    Ok(delay)
}

fn validate_order(order: u64) -> Result<u64, TgError> {
    if !(1..=MAX_ORDER).contains(&order) {
        return Err(TgError::bad_request("order must be an integer from 1 to 9999"));
    }
    Ok(order)
}

fn clean_cwd(cwd: Option<String>) -> String {
    cwd.map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| ".".to_string())
}

fn clean_env(env: BTreeMap<String, String>) -> Result<Option<BTreeMap<String, String>>, TgError> {
    if env.keys().any(|k| k.trim().is_empty() || k.contains('=')) {
        return Err(TgError::bad_request(
            "env keys must be non-empty and must not contain '='",
        ));
    }
    Ok(Some(env))
}

fn clean_env_files(files: Vec<String>) -> Option<Vec<String>> {
    Some(
        files
            .into_iter()
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty())
            .collect(),
    )
}

// =============================================================================
// 网格几何
// =============================================================================

/// 被其他 cell 的合并区域或 colSpan/rowSpan 覆盖、因此不会渲染的槽位下标。
pub fn hidden_indices(file: &TermGridFile) -> HashSet<usize> {
    let (rows, cols) = (file.layout.rows, file.layout.cols);
    let mut hidden = HashSet::new();
    if rows == 0 || cols == 0 {
        return hidden;
    }
    let mut cover = |r0: usize, c0: usize, r1: usize, c1: usize| {
        for r in r0..=r1.min(rows - 1) {
            for c in c0..=c1.min(cols - 1) {
                if (r, c) != (r0, c0) {
                    hidden.insert(r * cols + c);
                }
            }
        }
    };
    for (index, cell) in file.cells.iter().enumerate() {
        let (r, c) = (index / cols, index % cols);
        let col_span = cell.col_span.unwrap_or(1).max(1) as usize;
        let row_span = cell.row_span.unwrap_or(1).max(1) as usize;
        if col_span > 1 || row_span > 1 {
            cover(r, c, r + row_span - 1, c + col_span - 1);
        }
    }
    for merged in &file.merged_cells {
        let get = |key: &str| {
            merged
                .get(key)
                .and_then(Value::as_u64)
                .map(|v| v as usize)
        };
        if let (Some(r0), Some(c0), Some(r1), Some(c1)) = (
            get("startRow"),
            get("startCol"),
            get("endRow"),
            get("endCol"),
        ) {
            if r0 < rows && c0 < cols {
                cover(r0, c0, r1, c1);
            }
        }
    }
    hidden
}

fn placeholder(index: usize, cols: usize, used_ids: &mut HashSet<String>) -> Cell {
    let base = format!("cell-{}-{}", index / cols, index % cols);
    let mut id = base.clone();
    let mut suffix = 1;
    while used_ids.contains(&id) {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    used_ids.insert(id.clone());
    Cell {
        id,
        title: format!("Terminal {}", index + 1),
        border_color: None,
        cwd: Some(".".to_string()),
        command: None,
        env: None,
        env_file: None,
        env_files: None,
        order: Some(index as u64 + 1),
        delay: Some(0),
        col_span: None,
        row_span: None,
        extra: BTreeMap::new(),
    }
}

fn used_ids(file: &TermGridFile) -> HashSet<String> {
    file.cells.iter().map(|c| c.id.clone()).collect()
}

// =============================================================================
// 编辑操作
// =============================================================================

/// 新建分组文件的初始内容：2×2 空占位，与插件 `DEFAULT_CONFIG` 一致。
pub fn new_group_file(display_name: &str) -> Result<TermGridFile, TgError> {
    let name = validate_display_name(display_name)?;
    let mut used = HashSet::new();
    let cells = (0..4).map(|i| placeholder(i, 2, &mut used)).collect();
    Ok(TermGridFile {
        name,
        layout: Layout {
            rows: 2,
            cols: 2,
            col_widths: None,
            row_heights: None,
            extra: BTreeMap::new(),
        },
        cells,
        merged_cells: Vec::new(),
        language: Some("zh".to_string()),
        initial_delay: Some(2000),
        max_output_lines: Some(DEFAULT_MAX_OUTPUT_LINES),
        extra: BTreeMap::new(),
    })
}

pub fn rename_group(file: &mut TermGridFile, name: &str) -> Result<(), TgError> {
    file.name = validate_display_name(name)?;
    Ok(())
}

fn fill_cell(cell: &mut Cell, input: CellInput) -> Result<(), TgError> {
    cell.title = validate_title(&input.title)?;
    cell.command = Some(input.command.into_spec()?);
    cell.cwd = Some(clean_cwd(input.cwd));
    cell.env = input.env.map(clean_env).transpose()?.flatten();
    cell.env_file = None;
    cell.env_files = input.env_files.and_then(clean_env_files);
    cell.border_color = input.border_color.as_deref().map(validate_color).transpose()?;
    cell.delay = Some(validate_delay(input.delay.unwrap_or(0))?);
    if let Some(order) = input.order {
        cell.order = Some(validate_order(order)?);
    }
    Ok(())
}

/// 新增 cell，返回它所在的槽位下标。
pub fn add_cell(file: &mut TermGridFile, input: CellInput) -> Result<usize, TgError> {
    let (rows, cols) = (file.layout.rows, file.layout.cols);
    if rows == 0 || cols == 0 {
        return Err(TgError::conflict(
            "the file has an invalid layout; fix it in the TermGrid plugin first",
        ));
    }
    let total = rows * cols;
    if file.cells.len() > total {
        return Err(TgError::conflict(
            "the file has more cells than its layout can hold; fix it in the TermGrid plugin first",
        ));
    }

    let hidden = hidden_indices(file);
    if let Some(index) = file
        .cells
        .iter()
        .enumerate()
        .position(|(i, c)| c.is_empty() && !hidden.contains(&i))
    {
        fill_cell(&mut file.cells[index], input)?;
        return Ok(index);
    }

    let mut used = used_ids(file);
    // 布局里还没写出的尾部槽位：被合并区域盖住的补空占位，第一个可见槽位放新 cell。
    while file.cells.len() < total {
        let index = file.cells.len();
        let mut cell = placeholder(index, cols, &mut used);
        if hidden.contains(&index) {
            file.cells.push(cell);
            continue;
        }
        fill_cell(&mut cell, input)?;
        file.cells.push(cell);
        return Ok(index);
    }

    if rows >= MAX_GRID_DIM {
        return Err(TgError::bad_request(
            "the grid is full (10 rows); clear a cell or use the TermGrid plugin to rearrange",
        ));
    }
    file.layout.rows += 1;
    // 行数变化后旧的行高比例失效，与插件改布局时一致。
    file.layout.row_heights = None;
    let index = total;
    let mut cell = placeholder(index, cols, &mut used);
    fill_cell(&mut cell, input)?;
    file.cells.push(cell);
    for i in (total + 1)..(total + cols) {
        file.cells.push(placeholder(i, cols, &mut used));
    }
    Ok(index)
}

fn find_cell_mut<'a>(file: &'a mut TermGridFile, id: &str) -> Result<&'a mut Cell, TgError> {
    file.cells
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| TgError::not_found(format!("cell `{id}` not found")))
}

pub fn update_cell(file: &mut TermGridFile, id: &str, patch: CellPatch) -> Result<(), TgError> {
    let cell = find_cell_mut(file, id)?;
    let mut touched = false;
    if let Some(title) = patch.title {
        cell.title = validate_title(&title)?;
        touched = true;
    }
    if let Some(command) = patch.command {
        cell.command = command.map(CommandDto::into_spec).transpose()?;
        touched = true;
    }
    if let Some(cwd) = patch.cwd {
        cell.cwd = Some(clean_cwd(Some(cwd)));
        touched = true;
    }
    if let Some(env) = patch.env {
        cell.env = clean_env(env)?;
        touched = true;
    }
    if let Some(env_files) = patch.env_files {
        cell.env_files = clean_env_files(env_files);
        cell.env_file = None;
        touched = true;
    }
    if let Some(color) = patch.border_color {
        cell.border_color = color.as_deref().map(validate_color).transpose()?;
        touched = true;
    }
    if let Some(delay) = patch.delay {
        cell.delay = Some(validate_delay(delay)?);
        touched = true;
    }
    if let Some(order) = patch.order {
        cell.order = Some(validate_order(order)?);
        touched = true;
    }
    if !touched {
        return Err(TgError::bad_request("no fields to update"));
    }
    Ok(())
}

/// 清空 cell：位置、id、order、span 不变，内容回到空占位。
pub fn clear_cell(file: &mut TermGridFile, id: &str) -> Result<(), TgError> {
    let index = file
        .cells
        .iter()
        .position(|c| c.id == id)
        .ok_or_else(|| TgError::not_found(format!("cell `{id}` not found")))?;
    let cell = &mut file.cells[index];
    cell.title = format!("Terminal {}", index + 1);
    cell.command = None;
    cell.env = None;
    cell.env_file = None;
    cell.env_files = None;
    cell.border_color = None;
    cell.cwd = Some(".".to_string());
    cell.delay = Some(0);
    Ok(())
}
