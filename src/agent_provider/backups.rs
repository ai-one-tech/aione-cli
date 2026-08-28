//! `ap_config_backups` 表的清理与保留策略。
//!
//! 后续任务会在切换 Provider / 应用配置时写入备份行；这里只暴露保留期
//! 清理入口，调用方传入 [`crate::db::Database`] 引用即可。

use crate::db::Database;

/// 删除 30 天前的 `ap_config_backups` 行，返回实际删除数量。
///
/// 截止时间在 Rust 端按 `chrono::Utc::now()` 算好后用 rfc3339 字符串作参数
/// 传入 SQL，与生产代码写入的时间戳格式一致；这样比较结果与 `idx_ap_config_backups_lookup`
/// 的 (created_at desc) 排序一致，避免跨格式比较陷阱（`strftime` 的
/// `%Y-%m-%dT%H:%M:%fZ` 串与 `to_rfc3339()` 串在同瞬间两者大小关系颠倒）。
// 当前仅测试调用；后续任务（启动期 retention 调度）会接到生产路径。
// 保留 pub 以便那时直接调用，不复制实现。
#[allow(dead_code)]
pub fn cleanup_old_backups(db: &Database) -> anyhow::Result<usize> {
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339();
    let conn = db.conn()?;
    let n = conn.execute(
        "delete from ap_config_backups where created_at < ?1",
        rusqlite::params![cutoff],
    )?;
    Ok(n)
}
