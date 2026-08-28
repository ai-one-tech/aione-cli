//! Placeholder. Filled in by later task.

use crate::agent_provider::configs::ConfigFormat;
use crate::db::Database;

/// Task 9 的 `current_binding_renders` 真实实现尚未提交；这里先放一个
/// 返回空 Vec 的桩函数让 Task 8（备份定时循环）能编译过。Task 9 落地时
/// 整体替换此文件即可。
#[allow(dead_code)]
pub fn current_binding_renders(
    _db: &Database,
) -> anyhow::Result<Vec<(String, String, ConfigFormat, String)>> {
    Ok(vec![])
}