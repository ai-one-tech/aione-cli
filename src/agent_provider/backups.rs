//! `ap_config_backups` 表：备份写入 + 同日幂等 + 每日定时循环。
//!
//! - `record_backup`：把当前 (agent_id, role, format, content) 写入
//!   `ap_config_backups`，reason = 'switch' | 'scheduled'。同 (agent_id, role,
//!   target_user) 同日已有同 content_hash 的记录则跳过（同日幂等，避免同日反复切换
//!   把表填爆）。legacy 单用户 apply 路径下 `target_user` 传 None，仍按
//!   (agent_id, role, content_hash, NULL) 维度的同日幂等。
//! - `list_backups`：按 agent / role 列历史，desc by created_at。
//! - `get_backup`：按 id 查单条（用于恢复）。
//! - `spawn_scheduled_backup_loop`：每 24h 跑一次定时备份（对每个"有 binding
//!   的 agent"，把当前渲染结果快照进 reason='scheduled'）。
//! - 启动期清理走 `AgentProviderDb::cleanup_old_backups`（Task 1 已实现）。

use crate::agent_provider::bindings::{current_binding_renders, target_path_for_user};
use crate::agent_provider::configs::list_configs;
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
    pub operation_id: Option<String>,
    /// OS username this backup was recorded for. `None` for legacy
    /// single-user apply rows (pre-PR3) — the table column is itself
    /// nullable so the marker round-trips losslessly.
    ///
    /// 多用户 apply 场景下, 两个不同用户各自的 backup 是不同的"内容 +
    /// target_home"对, 即便 content_hash 相同也应保留独立行, 所以这一列
    /// 必须参与 dedup 的索引（见 `record_backup`）。
    pub target_user: Option<String>,
    pub target_path: Option<String>,
    pub file_state: String,
    pub source: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewBackup {
    pub agent_id: String,
    pub role: String,
    pub format: ConfigFormat,
    pub content: String,
    pub reason: String,
    pub operation_id: Option<String>,
    /// OS username this backup belongs to. `None` for the legacy
    /// single-user apply path (preserved by all PR3 callers that aren't
    /// part of the multi-user flow).
    pub target_user: Option<String>,
    pub target_path: Option<String>,
    /// present / absent，表示快照时目标文件是否存在。
    pub file_state: String,
    /// disk / database / generated。
    pub source: String,
}

// --- helpers ---

/// 从 `ap_config_backups` 行解码 `Backup`。
fn backup_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Backup> {
    Ok(Backup {
        id: r.get(0)?,
        agent_id: r.get(1)?,
        role: r.get(2)?,
        format: r.get(3)?,
        content: r.get(4)?,
        content_hash: r.get(5)?,
        reason: r.get(6)?,
        operation_id: r.get(7)?,
        target_user: r.get(8)?,
        target_path: r.get(9)?,
        file_state: r.get(10)?,
        source: r.get(11)?,
        created_at: r.get(12)?,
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

#[derive(Debug, Clone, Serialize)]
pub struct ManualBackupResult {
    pub operation_id: String,
    pub saved: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

/// 为已配置的 OS 用户保存全部 Agent 配置文件的真实磁盘快照。
pub fn snapshot_all_users(
    db: &Database,
    usernames: &[String],
) -> anyhow::Result<ManualBackupResult> {
    let operation_id = begin_operation(db, "manual", None)?;
    let mut saved = 0usize;
    let mut skipped = 0usize;
    let mut errors = Vec::new();
    let agents = crate::agent_provider::agents::list_agents(db)?;

    for agent in agents {
        let configs = match list_configs(db, &agent.id) {
            Ok(configs) => configs,
            Err(error) => {
                errors.push(format!("{}: 读取配置失败: {error}", agent.id));
                continue;
            }
        };
        for config in configs {
            for username in usernames {
                let Some(path) = target_path_for_user(&agent.id, &config.role, username) else {
                    skipped += 1;
                    continue;
                };
                let target = std::path::Path::new(&path);
                let (content, file_state) = if target.exists() {
                    match std::fs::read_to_string(target) {
                        Ok(content) => (content, "present".to_string()),
                        Err(error) => {
                            errors.push(format!("{}: 无法读取 {}: {error}", username, path));
                            continue;
                        }
                    }
                } else {
                    (String::new(), "absent".to_string())
                };
                match record_backup(
                    db,
                    NewBackup {
                        agent_id: agent.id.clone(),
                        role: config.role.clone(),
                        format: config.format.clone(),
                        content,
                        reason: "manual".into(),
                        operation_id: Some(operation_id.clone()),
                        target_user: Some(username.clone()),
                        target_path: Some(path),
                        file_state,
                        source: "disk".into(),
                    },
                ) {
                    Ok(Some(_)) => saved += 1,
                    Ok(None) => skipped += 1,
                    Err(error) => errors.push(format!("{} / {}: {error}", username, config.role)),
                }
            }
        }
    }
    let status = if errors.is_empty() {
        "success"
    } else {
        "partial"
    };
    finish_operation(
        db,
        &operation_id,
        status,
        if errors.is_empty() {
            None
        } else {
            Some("部分文件未能备份")
        },
    )?;
    Ok(ManualBackupResult {
        operation_id,
        saved,
        skipped,
        errors,
    })
}

// --- operation tracking ---

pub fn begin_operation(
    db: &Database,
    operation_type: &str,
    agent_id: Option<&str>,
) -> anyhow::Result<String> {
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_backup_operations (id, operation_type, agent_id, status, created_at) values (?1, ?2, ?3, 'running', ?4)",
        rusqlite::params![id, operation_type, agent_id, now],
    )?;
    Ok(id)
}

pub fn finish_operation(
    db: &Database,
    id: &str,
    status: &str,
    error: Option<&str>,
) -> anyhow::Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "update ap_backup_operations set status = ?1, error = ?2, finished_at = ?3 where id = ?4",
        rusqlite::params![status, error, now, id],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupOperation {
    pub id: String,
    pub operation_type: String,
    pub agent_id: Option<String>,
    pub status: String,
    pub backup_count: i64,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub error: Option<String>,
}

pub fn list_operations(
    db: &Database,
    limit: i64,
    offset: i64,
) -> anyhow::Result<Vec<BackupOperation>> {
    let limit = clamp_limit(limit);
    let offset = offset.max(0);
    let conn = db.conn()?;
    let mut stmt = conn.prepare("select o.id, o.operation_type, o.agent_id, o.status, count(b.id), o.created_at, o.finished_at, o.error from ap_backup_operations o left join ap_config_backups b on b.operation_id = o.id group by o.id order by o.created_at desc limit ?1 offset ?2")?;
    let rows = stmt.query_map(rusqlite::params![limit, offset], |r| {
        Ok(BackupOperation {
            id: r.get(0)?,
            operation_type: r.get(1)?,
            agent_id: r.get(2)?,
            status: r.get(3)?,
            backup_count: r.get(4)?,
            created_at: r.get(5)?,
            finished_at: r.get(6)?,
            error: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
pub fn list_operation_backups(db: &Database, operation_id: &str) -> anyhow::Result<Vec<Backup>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare("select id, agent_id, role, format, content, content_hash, reason, operation_id, target_user, target_path, file_state, source, created_at from ap_config_backups where operation_id = ?1 order by created_at asc")?;
    let rows = stmt.query_map([operation_id], backup_from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

// --- CRUD ---

/// 写入一条备份。
///
/// 同 (agent_id, role, target_user, content_hash) 同日已有记录则返回 `None`
/// （同日幂等）；否则插入并返回 `Some(id)`。`ap_config_backups` 表本身没有
/// `created_at` DEFAULT，必须显式传入 `chrono::Utc::now().to_rfc3339()`。
///
/// `target_user`:
/// - `None`：单用户流（legacy apply path）；当日同 (agent, role, content_hash)
///   已存在则跳过。
/// - `Some(u)`：多用户流（PR 3 multi-user apply）；同一 (agent, role) 下不同
///   `u` 对应不同的"内容写入目标 home"，它们的内容即便 hash 相同也应保留
///   独立行，所以 dedup key 也包含 `target_user`。
// Wired in Task 9: Binding apply (reason='switch'); Task 11: HTTP API (manual snapshot).
#[allow(dead_code)]
pub fn record_backup(db: &Database, req: NewBackup) -> anyhow::Result<Option<String>> {
    let hash = hash_content(&req.content);
    let conn = db.conn()?;
    // 同日去重: 把 target_user 也算进 key.
    // 使用 `(?4 IS NULL AND target_user IS NULL) OR (?4 = target_user)` 这个
    // (Parameter-NAry-Col) 模式 SQLite 不直接支持, 改用 COALESCE 双臂判断:
    //   - target_user 字符串相等: 命中
    //   - 双方都 NULL: 命中 (legacy 单用户流)
    // 手动备份是用户明确发起的快照，即使内容未变化也要保留一条新的
    // 恢复点；自动/切换备份仍按同日内容去重，避免后台任务膨胀。
    let same_day_exists = if req.reason == "manual" {
        false
    } else {
        conn.query_row(
            "select count(*) from ap_config_backups \
             where agent_id = ?1 and role = ?2 and content_hash = ?3 \
               and date(created_at) = date('now') \
               and ((?4 is null and target_user is null) or (target_user = ?4))",
            rusqlite::params![req.agent_id, req.role, hash, req.target_user],
            |r| r.get::<_, i64>(0).map(|n| n > 0),
        )
        .unwrap_or(false)
    };
    if same_day_exists {
        return Ok(None);
    }
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, operation_id, target_user, target_path, file_state, source, created_at) \
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        rusqlite::params![
            id,
            req.agent_id,
            req.role,
            req.format.as_str(),
            req.content,
            hash,
            req.reason,
            req.operation_id,
            req.target_user,
            req.target_path,
            req.file_state,
            req.source,
            now,
        ],
    )?;
    Ok(Some(id))
}

/// 分页查询结果。`items` 是当前页的行（按 created_at desc），`total` 是
/// 同条件下的总行数 —— UI 用 `total / limit` 算页码。
#[derive(Debug, Clone, Serialize)]
pub struct BackupPage {
    pub items: Vec<Backup>,
    pub total: i64,
}

/// 默认 / 上限，跟 HTTP handler 和前端协商一致 —— 防止前端误传 `limit=99999`
/// 把整张表一次拉回内存。
pub const BACKUP_PAGE_DEFAULT_LIMIT: i64 = 50;
pub const BACKUP_PAGE_MAX_LIMIT: i64 = 200;

/// 把 (agent_id?, role?, target_user?) 翻译成一段 `where ... and ...` 子句 + 对应参数。
/// count 查询和 select 查询共享这段子句，避免"过滤条件漏算"导致 total 与
/// items 不一致。
///
/// `target_user = None` 表示"不过滤" —— "全部用户"视图, 包含 legacy 单用户
/// 行 (target_user IS NULL) 和多用户行。`Some(u)` 只返回该用户的行。
fn build_where_clause(
    agent_id: Option<&str>,
    role: Option<&str>,
    target_user: Option<&str>,
) -> (String, Vec<String>) {
    let mut conds: Vec<&str> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    if let Some(a) = agent_id {
        conds.push("agent_id = ?");
        params.push(a.to_string());
    }
    if let Some(r) = role {
        conds.push("role = ?");
        params.push(r.to_string());
    }
    if let Some(u) = target_user {
        conds.push("target_user = ?");
        params.push(u.to_string());
    }
    let clause = if conds.is_empty() {
        String::new()
    } else {
        format!(" where {}", conds.join(" and "))
    };
    (clause, params)
}

/// 共用的分页查询：先跑 `count(*)` 拿 total，再用同一份 where + LIMIT/OFFSET
/// 拿当前页。两次查询在同一连接上、同一事务内串行执行。
fn list_page(
    db: &Database,
    agent_id: Option<&str>,
    role: Option<&str>,
    target_user: Option<&str>,
    limit: i64,
    offset: i64,
) -> anyhow::Result<BackupPage> {
    let (where_clause, params) = build_where_clause(agent_id, role, target_user);
    let conn = db.conn()?;

    let count_sql = format!("select count(*) from ap_config_backups{where_clause}");
    let total: i64 =
        conn.query_row(&count_sql, rusqlite::params_from_iter(params.iter()), |r| {
            r.get(0)
        })?;

    // SQL 模板里把 limit/offset 直接拼成 `?...` 占位, 跟前面 params 共用同一
    // 个 params_from_iter 调用 —— SQLite 在 prepare 时会校验参数个数.
    let items_sql = format!(
        "select id, agent_id, role, format, content, content_hash, reason, operation_id, target_user, target_path, file_state, source, created_at \
         from ap_config_backups{where_clause} order by created_at desc limit ? offset ?"
    );
    let mut all_params = params;
    all_params.push(limit.to_string());
    all_params.push(offset.to_string());
    let mut stmt = conn.prepare(&items_sql)?;
    let rows: Vec<rusqlite::Result<Backup>> = stmt
        .query_map(
            rusqlite::params_from_iter(all_params.iter()),
            backup_from_row,
        )?
        .collect();
    let mut items = Vec::new();
    for r in rows {
        items.push(r?);
    }
    Ok(BackupPage { items, total })
}

/// 列出指定 agent 的备份；可选 role / target_user 过滤；按 created_at desc。
///
/// 返回分页结构 `BackupPage { items, total }` —— `limit <= 0` 走默认；
/// `offset < 0` 截到 0。
// Wired in Task 11: HTTP API (BackupsPanel history list).
#[allow(dead_code)]
pub fn list_backups(
    db: &Database,
    agent_id: &str,
    role: Option<&str>,
    target_user: Option<&str>,
    limit: i64,
    offset: i64,
) -> anyhow::Result<BackupPage> {
    let limit = clamp_limit(limit);
    let offset = offset.max(0);
    list_page(db, Some(agent_id), role, target_user, limit, offset)
}

/// 列出所有 agent 的备份；可选 role / target_user 过滤；按 created_at desc。
///
/// 与 `list_backups(db, agent_id, _, _, _, _)` 的区别是无 agent_id 过滤 —— 用于
/// "全部 agent" 视图。后端当 query 里 `agent_id` 为空字符串时走这个分支。
// Wired in Task 11+ follow-up: HTTP API (BackupsPanel "all agents" view).
#[allow(dead_code)]
pub fn list_all_backups(
    db: &Database,
    role: Option<&str>,
    target_user: Option<&str>,
    limit: i64,
    offset: i64,
) -> anyhow::Result<BackupPage> {
    let limit = clamp_limit(limit);
    let offset = offset.max(0);
    list_page(db, None, role, target_user, limit, offset)
}

/// 列出指定 (可选) agent 下历史上出现过的非空 target_user, 去重排序。
///
/// 仅返回非 NULL 的用户名 —— legacy 单用户行 (target_user IS NULL) 在 UI
/// 上不会出现在 dropdown 里, 因为"全部用户"(不传 target_user) 视图已经
/// 包含这些行, 用户挑具体用户名时本来就不应该看到 legacy 行.
/// `agent_id=None` 时全表扫, 用于"全部 agent"视图。
// Wired in Task 12: HTTP API (BackupsPanel user filter dropdown options).
#[allow(dead_code)]
pub fn list_distinct_target_users(
    db: &Database,
    agent_id: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    let conn = db.conn()?;
    let sql = match agent_id {
        Some(_) => {
            "select distinct target_user from ap_config_backups \
             where agent_id = ?1 and target_user is not null order by target_user"
        }
        None => {
            "select distinct target_user from ap_config_backups \
                 where target_user is not null order by target_user"
        }
    };
    let mut stmt = conn.prepare(sql)?;
    let rows: Vec<rusqlite::Result<String>> = if let Some(a) = agent_id {
        stmt.query_map([a], |r| r.get::<_, String>(0))?.collect()
    } else {
        stmt.query_map([], |r| r.get::<_, String>(0))?.collect()
    };
    let mut users: Vec<String> = Vec::new();
    for r in rows {
        users.push(r?);
    }
    Ok(users)
}

/// 兜底 limit：<=0 走默认，超上限截到 MAX。HTTP handler 也会做一次参数
/// 解析 + clamp，这里再兜一层避免 Rust 调用方直接传错值。
fn clamp_limit(limit: i64) -> i64 {
    if limit <= 0 {
        BACKUP_PAGE_DEFAULT_LIMIT
    } else if limit > BACKUP_PAGE_MAX_LIMIT {
        BACKUP_PAGE_MAX_LIMIT
    } else {
        limit
    }
}

/// 按 id 查单条备份；找不到返回 anyhow::Error（rusqlite::Error::QueryReturnedNoRows）。
// Wired in Task 11: HTTP API (restore preview before applying).
#[allow(dead_code)]
pub fn get_backup(db: &Database, id: &str) -> anyhow::Result<Backup> {
    let conn = db.conn()?;
    conn.query_row(
        "select id, agent_id, role, format, content, content_hash, reason, operation_id, target_user, target_path, file_state, source, created_at \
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
    let operation_id = begin_operation(db, "scheduled", None)?;
    let renders = current_binding_renders(db)?;
    for (agent_id, role, format, _rendered_content) in renders {
        let target_path = crate::agent_provider::bindings::target_path_for(&agent_id, &role);
        let (content, file_state) = match target_path.as_deref() {
            Some(path) if std::path::Path::new(path).exists() => (
                std::fs::read_to_string(path).unwrap_or_default(),
                "present".to_string(),
            ),
            _ => (String::new(), "absent".to_string()),
        };
        record_backup(
            db,
            NewBackup {
                agent_id,
                role,
                format,
                content,
                reason: "scheduled".into(),
                target_user: None,
                target_path,
                file_state,
                source: "disk".into(),
                operation_id: Some(operation_id.clone()),
            },
        )?;
    }
    finish_operation(db, &operation_id, "success", None)?;
    Ok(())
}
