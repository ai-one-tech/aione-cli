//! 面向 Web / MCP 的分组视图：把 `TermGridFile` 投影成前端可直接渲染的结构。
//!
//! 视图包含空槽位（空占位不会出现在 action 列表里，但要能被新增/编辑），
//! 并跳过被合并区域覆盖、实际不会渲染的槽位。

use std::collections::BTreeMap;

use serde::Serialize;

use crate::config::TermGridLink;

use super::edit::{hidden_indices, CommandDto};
use super::error::TgError;
use super::model::TermGridFile;
use super::{action_id, file_stem_of, store, tg_files};

#[derive(Debug, Clone, Serialize)]
pub struct GroupView {
    pub file: String,
    pub name: String,
    pub rows: usize,
    pub cols: usize,
    /// 文件解析失败时的原因；此时 `cells` 为空，所有写操作会返回 409。
    pub error: Option<String>,
    pub cells: Vec<CellView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CellView {
    /// 槽位下标（row * cols + col）。
    pub index: usize,
    pub id: String,
    pub title: String,
    pub empty: bool,
    pub command: Option<CommandDto>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub env_files: Vec<String>,
    pub border_color: Option<String>,
    pub delay: u64,
    /// 启动 / 显示顺序；缺省按插件 schema 的默认值 1。
    pub order: u64,
    /// 非空 cell 才有，对应 action 列表里的 id。
    pub action_id: Option<String>,
}

pub fn group_view(link: &TermGridLink, file: &str, model: &TermGridFile) -> GroupView {
    let hidden = hidden_indices(model);
    let cells = model
        .cells
        .iter()
        .enumerate()
        .filter(|(index, _)| !hidden.contains(index))
        .map(|(index, cell)| {
            let empty = cell.is_empty();
            CellView {
                index,
                id: cell.id.clone(),
                title: cell.title.clone(),
                empty,
                command: cell.command.as_ref().map(CommandDto::from_spec),
                cwd: cell.cwd.clone(),
                env: cell.env.clone().unwrap_or_default(),
                env_files: cell.merged_env_files(),
                border_color: cell.border_color.clone(),
                delay: cell.delay.unwrap_or(0),
                order: cell.order.unwrap_or(1),
                action_id: (!empty).then(|| action_id(&link.id, file, &cell.id)),
            }
        })
        .collect();
    GroupView {
        file: file.to_string(),
        name: model.name.clone(),
        rows: model.layout.rows,
        cols: model.layout.cols,
        error: None,
        cells,
    }
}

pub fn list_groups(link: &TermGridLink) -> Result<Vec<GroupView>, TgError> {
    let mut groups = Vec::new();
    for path in tg_files(&link.path)? {
        let file = file_stem_of(&path);
        groups.push(match store::read_file(&path) {
            Ok(model) => group_view(link, &file, &model),
            Err(err) => GroupView {
                file: file.clone(),
                name: file,
                rows: 0,
                cols: 0,
                error: Some(format!("{err:#}")),
                cells: Vec::new(),
            },
        });
    }
    Ok(groups)
}
