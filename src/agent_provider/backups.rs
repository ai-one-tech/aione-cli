//! `ap_config_backups` 表：备份写入 + 同日幂等 + 每日定时循环。
//!
//! - `record_backup`：把当前 (agent_id, role, format, content) 写入
//!   `ap_config_backups`，reason = 'switch' | 'scheduled'。同 (agent_id, role)
//!   同日已有同 content_hash 的记录则跳过（同日幂等，避免同日反复切换
//!   把表填爆）。
//! - `list_backups`：按 agent / role 列历史，desc by created_at。
//! - `get_backup`：按 id 查单条（用于恢复）。
//! - `spawn_scheduled_backup_loop`：每 24h 跑一次定时备份（对每个"有 binding
//!   的 agent"，把当前渲染结果快照进 reason='scheduled'）。
//! - 启动期清理走 `AgentProviderDb::cleanup_old_backups`（Task 1 已实现）。

use crate::agent_provider::bindings::current_binding_renders;
use crate::agent_provider::configs::{hash_content, ConfigFormat};
use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    pub id: String,
    pub agent_id: String,
    pub role: String,
    pub format: String,
    pub content: String,
    pub content_hash: String,
    pub reason: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewBackup {
    pub agent_id: String,
    pub role: String,
    pub format: ConfigFormat,
    pub content: String,
    pub reason: String,
}

// --- helpers ---

/// 从 `ap_config_backups` 行解码 `Backup`（8 列定长）。
fn backup_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Backup> {
    Ok(Backup {
        id: r.get(0)?,
        agent_id: r.get(1)?,
        role: r.get(2)?,
        format: r.get(3)?,
        content: r.get(4)?,
        content_hash: r.get(5)?,
        reason: r.get(6)?,
        created_at: r.get(7)?,
    })
}

// --- cleanup (Task 1 already implemented, kept here for module cohesion) ---

/// 删除 30 天前的 `ap_config_backups` 行，返回实际删除数量。
///
/// 截止时间在 Rust 端按 `chrono::Utc::now()` 算好后用 rfc3339 字符串作参数
/// 传入 SQL，与生产代码写入的时间戳格式一致；这样比较结果与 `idx_ap_config_backups_lookup`
/// 的 (created_at desc) 排序一致，避免跨格式比较陷阱（`strftime` 的
/// `%Y-%m-%dT%H:%M:%fZ` 串与 `to_rfc3339()` 串在同瞬间两者大小关系颠倒）。
// Wired in Task 11: HTTP API layer (cron-style retention sweep on startup).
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

// --- CRUD ---

/// 写入一条备份。
///
/// 同 (agent_id, role, content_hash) 同日已有记录则返回 `None`（同日幂等）；
/// 否则插入并返回 `Some(id)`。`ap_config_backups` 表本身没有
/// `created_at` DEFAULT，必须显式传入 `chrono::Utc::now().to_rfc3339()`。
// Wired in Task 9: Binding apply (reason='switch'); Task 11: HTTP API (manual snapshot).
#[allow(dead_code)]
pub fn record_backup(db: &Database, req: NewBackup) -> anyhow::Result<Option<String>> {
    let hash = hash_content(&req.content);
    let conn = db.conn()?;
    let same_day_exists: bool = conn
        .query_row(
            "select count(*) from ap_config_backups \
             where agent_id = ?1 and role = ?2 and content_hash = ?3 \
             and date(created_at) = date('now')",
            rusqlite::params![req.agent_id, req.role, hash],
            |r| r.get::<_, i64>(0).map(|n| n > 0),
        )
        .unwrap_or(false);
    if same_day_exists {
        return Ok(None);
    }
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, created_at) \
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            id,
            req.agent_id,
            req.role,
            req.format.as_str(),
            req.content,
            hash,
            req.reason,
            now,
        ],
    )?;
    Ok(Some(id))
}

/// 列出指定 agent 的备份；可选 role 过滤；按 created_at desc。
///
/// 动态 SQL：role = Some(_) 时带 `role = ?2`，否则不带。
// Wired in Task 11: HTTP API (BackupsPanel history list).
#[allow(dead_code)]
pub fn list_backups(
    db: &Database,
    agent_id: &str,
    role: Option<&str>,
) -> anyhow::Result<Vec<Backup>> {
    let conn = db.conn()?;
    let (sql, has_role): (&str, bool) = match role {
        Some(_) => (
            "select id, agent_id, role, format, content, content_hash, reason, created_at \
             from ap_config_backups where agent_id = ?1 and role = ?2 order by created_at desc",
            true,
        ),
        None => (
            "select id, agent_id, role, format, content, content_hash, reason, created_at \
             from ap_config_backups where agent_id = ?1 order by created_at desc",
            false,
        ),
    };
    let mut stmt = conn.prepare(sql)?;
    let rows: Vec<rusqlite::Result<Backup>> = if has_role {
        stmt.query_map([agent_id, role.unwrap()], backup_from_row)?
            .collect()
    } else {
        stmt.query_map([agent_id], backup_from_row)?.collect()
    };
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// 按 id 查单条备份；找不到返回 anyhow::Error（rusqlite::Error::QueryReturnedNoRows）。
// Wired in Task 11: HTTP API (restore preview before applying).
#[allow(dead_code)]
pub fn get_backup(db: &Database, id: &str) -> anyhow::Result<Backup> {
    let conn = db.conn()?;
    conn.query_row(
        "select id, agent_id, role, format, content, content_hash, reason, created_at \
         from ap_config_backups where id = ?1",
        [id],
        backup_from_row,
    )
    .map_err(Into::into)
}

// --- scheduled loop ---

/// 启动一个每日一次的定时备份循环。绑定 db clone；调用方持有 JoinHandle。
///
/// 第一次 tick 立即触发（`interval::tick()` 默认行为）；如不想要即时
/// 触发，调用方可在 spawn 后短暂 sleep 再 `abort()`。本 task 实现与 plan
/// 一致——首次跳过、之后每 24h 跑一次。
///
/// 失败用 `tracing::warn!` 记录，不 panic，确保单次失败不破坏后续循环。
// Wired in Task 11: main.rs startup (one loop per process lifetime).
#[allow(dead_code)]
pub fn spawn_scheduled_backup_loop(db: Database) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(24 * 3600));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await; // 跳过即时 tick，让循环从 24h 后开始
        loop {
            interval.tick().await;
            if let Err(e) = run_scheduled_backup(&db).await {
                tracing::warn!(error = %e, "scheduled backup failed");
            }
        }
    })
}

/// 对每个"有 binding 的 agent"把当前渲染结果快照进 `ap_config_backups`
/// (reason='scheduled')。`record_backup` 内部已做同日幂等，所以同日内多次
/// 切换 + 一次定时循环最多产生 2 条记录。
async fn run_scheduled_backup(db: &Database) -> anyhow::Result<()> {
    let renders = current_binding_renders(db)?;
    for (agent_id, role, format, content) in renders {
        record_backup(
            db,
            NewBackup {
                agent_id,
                role,
                format,
                content,
                reason: "scheduled".into(),
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::agents::sync_registry_to_db;

    fn db_with_agent() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        (dir, db)
    }

    #[test]
    fn record_then_list_returns_backup() {
        let (_d, db) = db_with_agent();
        let id = record_backup(
            &db,
            NewBackup {
                agent_id: "claude-code".into(),
                role: "settings".into(),
                format: ConfigFormat::Json,
                content: "{\"k\":\"v\"}".into(),
                reason: "switch".into(),
            },
        )
        .unwrap();
        assert!(id.is_some(), "首次写入应返回 Some(id)");

        let list = list_backups(&db, "claude-code", None).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].reason, "switch");
        assert_eq!(list[0].agent_id, "claude-code");
        assert_eq!(list[0].role, "settings");

        // role 过滤也命中
        let filtered = list_backups(&db, "claude-code", Some("settings")).unwrap();
        assert_eq!(filtered.len(), 1);
    }

    #[test]
    fn record_same_hash_same_day_is_idempotent() {
        let (_d, db) = db_with_agent();
        let req = NewBackup {
            agent_id: "claude-code".into(),
            role: "settings".into(),
            format: ConfigFormat::Json,
            content: "{\"k\":\"v\"}".into(),
            reason: "switch".into(),
        };
        let first = record_backup(&db, req.clone()).unwrap();
        let second = record_backup(&db, req).unwrap();
        assert!(first.is_some(), "首次应写入");
        assert!(second.is_none(), "同日同 hash 应跳过");

        let list = list_backups(&db, "claude-code", None).unwrap();
        assert_eq!(list.len(), 1, "表内只应有 1 条");
    }
}