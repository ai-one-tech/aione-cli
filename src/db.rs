use std::collections::{HashSet, VecDeque};
use std::path::Path;

use anyhow::Context;
use chrono::{DateTime, Utc};
use r2d2::Pool;
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::Value;

use crate::command::RunResponse;

/// Connection pool for SQLite. With WAL + `busy_timeout` set on every
/// connection via `SqliteConnectionManager::with_init`, multiple readers
/// can hold separate connections at the same time and SQLite handles
/// their concurrency internally — the previous global `Mutex<Connection>`
/// forced every DB call to queue behind a single thread, which is what
/// made `/api/auto-start` spend 21s waiting on a chatty action's
/// per-line `update_run_output` writes.
///
/// Pool size 8 is a deliberate compromise: SQLite's write throughput
/// flattens well before 8 concurrent writers (single-writer file), but
/// 8 concurrent readers is plenty for our polling + SSE fan-out and keeps
/// the resident set bounded.
pub type DbPool = Pool<SqliteConnectionManager>;

#[derive(Clone)]
pub struct Database {
    pool: DbPool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProbeEvent {
    pub id: String,
    pub app_id: String,
    pub session_id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub source: Option<String>,
    pub level: Option<String>,
    pub message: Option<String>,
    pub location: Option<String>,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct ProbeEventFilter {
    pub app_id: Option<String>,
    pub session_id: Option<String>,
    pub event_type: Option<String>,
    pub level: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub q: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProbeSessionSummary {
    pub app_id: String,
    pub session_id: String,
    pub event_count: i64,
    pub first_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AutoStartEntry {
    pub target_kind: String,
    pub target_id: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Single source of truth for the database schema. Both the initial
/// pool-bootstrap connection and `Database::migrate` run this exact
/// DDL, so the schema is consistent regardless of which connection
/// happens to apply it first. Keep this list ordered: tables first,
/// then indexes, since SQLite allows indexes to be created before the
/// table they reference (but only in the same `execute_batch` call).
const MIGRATION_SQL: &str = r#"
create table if not exists runs (
    id text primary key,
    command_id text not null,
    action_name text,
    group_name text,
    rendered_command text not null,
    cwd text,
    stdout text not null,
    stderr text not null,
    status integer not null,
    state text not null default 'exited',
    parsed text not null,
    created_at text not null,
    started_at text not null default '',
    finished_at text,
    updated_at text not null default ''
);
create table if not exists sessions (
    id text primary key,
    name text not null,
    cwd text,
    env text not null,
    created_at text not null,
    updated_at text not null default ''
);
create table if not exists probe_events (
    id text primary key,
    app_id text not null,
    session_id text not null,
    type text not null,
    source text,
    level text,
    message text,
    location text,
    payload text not null default '{}',
    created_at text not null
);
create index if not exists idx_probe_events_app on probe_events(app_id);
create index if not exists idx_probe_events_session on probe_events(session_id);
create index if not exists idx_probe_events_created on probe_events(created_at);
create index if not exists idx_probe_events_type on probe_events(type);
create index if not exists idx_runs_finished_at on runs(finished_at);
create index if not exists idx_runs_started_at on runs(started_at);
-- 覆盖 WHERE command_id = ? / IN (...) ORDER BY started_at DESC 的查询。
-- 之前没有该索引，导致每次按分组 / term-grid link 过滤 runs 时都做全表扫描；
-- 数据量大时（数千条 runs 行）查询会明显变慢。复合索引让 SQLite 先按
-- command_id 定位行，再就地按 started_at 倒序取 LIMIT N，省掉临时排序。
create index if not exists idx_runs_command_started on runs(command_id, started_at desc);
create table if not exists auto_start_entries (
    target_kind text not null,
    target_id text not null,
    enabled integer not null default 0,
    created_at text not null,
    updated_at text not null,
    primary key (target_kind, target_id)
);
create index if not exists idx_auto_start_enabled on auto_start_entries(enabled);
"#;

/// Build the SQLite connection pool. WAL is enabled per-connection
/// because rusqlite's `OpenFlags` does not include it; without WAL the
/// pool only buys us bounded-connection reuse, not real read/write
/// concurrency. `busy_timeout` makes callers wait briefly for the
/// write lock instead of erroring immediately when a writer is mid-
/// transaction — that is what kept the previous single-mutex design
/// from deadlocking under bursts.
fn build_pool(path: &Path) -> anyhow::Result<DbPool> {
    let manager = SqliteConnectionManager::file(path).with_init(|c| {
        c.execute_batch(
            "PRAGMA journal_mode=WAL;             PRAGMA synchronous=NORMAL;             PRAGMA busy_timeout=5000;             PRAGMA foreign_keys=ON;",
        )
    });
    Pool::builder()
        .max_size(8)
        .build(manager)
        .context("building sqlite connection pool")
}

#[derive(Debug, Clone, Serialize)]
pub struct RunRecord {
    pub id: String,
    pub command_id: String,
    pub action_name: Option<String>,
    pub group: Option<String>,
    pub rendered_command: String,
    pub cwd: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
    pub state: String,
    pub created_at: DateTime<Utc>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
    /// OS username this run was switched to, if any. `None` means the
    /// Action ran as the service user. Stored as plaintext because the
    /// value already exists in `/etc/passwd` — adding another layer of
    /// indirection would just push the secret around.
    pub user_username: Option<String>,
}

/// `get_running_runs_with_pid` 返回的轻量视图：服务重启后用于
/// `ActionRunManager::rehydrate` 探测 detached 子进程是否仍存活。
/// 不携带 stdout/stderr 等大字段——历史日志走 `log_file` 文件读取。
#[derive(Debug, Clone)]
pub struct RunningRunHandle {
    pub id: String,
    pub command_id: String,
    pub action_name: Option<String>,
    pub group: Option<String>,
    pub rendered_command: String,
    pub cwd: Option<String>,
    pub pid: Option<i32>,
    pub log_file: Option<String>,
    pub started_at: DateTime<Utc>,
}

impl Database {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Self {
            pool: build_pool(path)?,
        };
        db.migrate()?;
        Ok(db)
    }

    /// Acquire a pooled connection. Callers should `?` the error and not
    /// hold the connection across `.await` points — rusqlite's
    /// `Connection` is blocking and would stall the tokio worker.
    #[inline]
    pub fn conn(&self) -> anyhow::Result<r2d2::PooledConnection<SqliteConnectionManager>> {
        Ok(self.pool.get()?)
    }

    fn migrate(&self) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute_batch(MIGRATION_SQL)?;
        // 运行时高频查询用到的索引补偿。`MIGRATION_SQL` 已经包含
        // `create index if not exists`，但 (a) 升级老库时 MIGRATION_SQL
        // 不会执行"已存在"的索引；(b) 未来新增索引时若忘记放进
        // MIGRATION_SQL，旧库永远补不上。`ensure_indexes` 显式列出
        // 期望存在的索引名，缺哪个补哪个，并打印 info 日志，便于
        // 运维确认启动期已经为 `runs` 表补齐索引。
        self.ensure_indexes(&conn)?;
        self.ensure_runs_column(&conn, "state", "text not null default 'exited'")?;
        self.ensure_runs_column(&conn, "action_name", "text")?;
        self.ensure_runs_column(&conn, "group_name", "text")?;
        self.ensure_runs_column(&conn, "started_at", "text not null default ''")?;
        self.ensure_runs_column(&conn, "finished_at", "text")?;
        self.ensure_runs_column(&conn, "updated_at", "text not null default ''")?;
        self.ensure_runs_column(&conn, "user_username", "text")?;
        // 跨重启存活：detached 子进程需要把 PID 与日志文件路径持久化，
        // `reconcile_running_runs` 才能在启动期做 `kill(pid, 0)` 探活并
        // 重新 tail 日志文件。两列均为可空，向后兼容老库。
        self.ensure_runs_column(&conn, "pid", "integer")?;
        self.ensure_runs_column(&conn, "log_file", "text")?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update runs set started_at = created_at where started_at = ''",
            [],
        )?;
        conn.execute(
            "update runs set updated_at = created_at where updated_at = ''",
            [],
        )?;
        conn.execute(
            "update runs set finished_at = created_at where finished_at is null and state != 'running'",
            [],
        )?;
        conn.execute(
            "update runs set updated_at = ?1 where updated_at = ''",
            params![now],
        )?;
        Ok(())
    }

    /// 启动期检查运行时查询强依赖的索引是否存在，缺失则补建。每条
    /// `CREATE INDEX` 都带 `IF NOT EXISTS`，重复执行幂等；本方法本质
    /// 是把"哪些索引是查询性能必需"集中显式列出，避免依赖运维手工
    /// `CREATE INDEX` 或依赖 MIGRATION_SQL 的隐式行为。日志走
    /// `tracing::info!`，方便启动期观察。
    fn ensure_indexes(&self, conn: &Connection) -> anyhow::Result<()> {
        // 期望存在的索引 -> 建表语句。
        // 注意：`CREATE INDEX` 内的列名 / 排序方向一旦写入就锁定，
        // 后续想改要么 DROP 再 CREATE（影响在线查询），要么新增一个
        // 不同名的索引。所以这里新增条目时务必起新名（如
        // `idx_runs_command_started_v2`），不要覆盖历史定义。
        const EXPECTED_INDEXES: &[(&str, &str)] = &[
            (
                "idx_runs_command_started",
                "create index if not exists idx_runs_command_started                  on runs(command_id, started_at desc)",
            ),
        ];
        let existing = self.list_indexes(conn, "runs")?;
        for (name, ddl) in EXPECTED_INDEXES {
            if existing.contains(*name) {
                continue;
            }
            tracing::info!(
                index = name,
                table = "runs",
                "db: missing runtime-required index, creating it now",
            );
            conn.execute_batch(ddl)?;
        }
        Ok(())
    }

    fn list_indexes(&self, conn: &Connection, table: &str) -> anyhow::Result<HashSet<String>> {
        // `pragma index_list(<table>)` 返回该表上所有索引名（不含
        // 自动创建的 sqlite_autoindex_* 主键索引的某些场景，但这里
        // 我们关心的全是显式索引，无影响）。
        let mut stmt = conn.prepare(&format!("pragma index_list({table})"))?;
        let names = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(names.into_iter().collect())
    }

    fn ensure_runs_column(
        &self,
        conn: &Connection,
        name: &str,
        definition: &str,
    ) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(runs)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == name {
                return Ok(());
            }
        }
        conn.execute(
            &format!("alter table runs add column {name} {definition}"),
            [],
        )?;
        Ok(())
    }

    pub fn insert_run(&self, run: &RunResponse) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn()?;
        conn.execute(
            "insert into runs (id, command_id, action_name, group_name, rendered_command, cwd, stdout, stderr, status, state, parsed, created_at, started_at, finished_at, updated_at) values (?1, ?2, null, null, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?10, ?10)",
            params![
                run.id,
                run.command_id,
                run.rendered_command,
                run.cwd.as_ref().map(|p| p.display().to_string()),
                run.stdout,
                run.stderr,
                run.status,
                if run.status == 0 { "exited" } else { "failed" },
                serde_json::to_string(&run.parsed)?,
                now,
            ],
        )?;
        Ok(())
    }

    /// Variant of `insert_started_run` that records the OS user the
    /// child was switched to, if any. Used by the action runner so
    /// audits can reconstruct which credentials were exercised.
    pub fn insert_started_run_for_user(
        &self,
        run: &RunResponse,
        action_name: &str,
        group: &str,
        started_at: DateTime<Utc>,
        user_username: Option<&str>,
    ) -> anyhow::Result<()> {
        let timestamp = started_at.to_rfc3339();
        let conn = self.conn()?;
        conn.execute(
            "insert into runs (id, command_id, action_name, group_name, rendered_command, cwd, stdout, stderr, status, state, parsed, created_at, started_at, finished_at, updated_at, user_username) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'running', ?10, ?11, ?11, null, ?11, ?12)",
            params![
                run.id,
                run.command_id,
                action_name,
                group,
                run.rendered_command,
                run.cwd.as_ref().map(|p| p.display().to_string()),
                run.stdout,
                run.stderr,
                run.status,
                serde_json::to_string(&run.parsed)?,
                timestamp,
                user_username,
            ],
        )?;
        Ok(())
    }

    pub fn update_run_output(
        &self,
        id: &str,
        stdout: &str,
        stderr: &str,
        parsed: &Value,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "update runs set stdout = ?2, stderr = ?3, parsed = ?4, updated_at = ?5 where id = ?1",
            params![
                id,
                stdout,
                stderr,
                serde_json::to_string(parsed)?,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// 把指定 run 的 stdout/stderr 全部清空，并刷新 updated_at。不修改
    /// `state` / `status` / `parsed` 等其它列，因此正在运行的 run 也能
    /// 调用：其内存缓冲区由 `ActionRunManager::clear_logs` 同步清空，
    /// 下次 `update_run_output` / `finish_run` 落库时会覆盖此处的空值，
    /// 不会影响后续的解析与持久化路径。
    pub fn clear_run_logs(&self, id: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "update runs set stdout = '', stderr = '', updated_at = ?2 where id = ?1",
            params![id, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn finish_run(
        &self,
        run: &RunResponse,
        state: &str,
        finished_at: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let timestamp = finished_at.to_rfc3339();
        let conn = self.conn()?;
        conn.execute(
            "update runs set stdout = ?2, stderr = ?3, status = ?4, state = ?5, parsed = ?6, finished_at = ?7, updated_at = ?7 where id = ?1",
            params![
                run.id,
                run.stdout,
                run.stderr,
                run.status,
                state,
                serde_json::to_string(&run.parsed)?,
                timestamp,
            ],
        )?;
        Ok(())
    }
    /// 记录 detached 子进程的 PID 与日志文件路径，使服务重启后仍可被
    /// `reconcile_running_runs` 通过 `kill(pid, 0)` 探活并重新 tail 日志。
    /// `pid` 为可空是为了兼容未升级到 detached 模式的旧记录。
    pub fn update_run_pid(&self, id: &str, pid: i32, log_file: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "update runs set pid = ?2, log_file = ?3, updated_at = ?4 where id = ?1",
            params![id, pid, log_file, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// 拉取所有仍处于 `running` 状态的 run，附带 PID 与日志文件路径，用于
    /// `ActionRunManager::rehydrate` 在服务启动时做存活探测。`pid IS NULL`
    /// 的记录（来自旧版本）也会一并返回，由调用方按"无法探活"处理。
    pub fn get_running_runs_with_pid(&self) -> anyhow::Result<Vec<RunningRunHandle>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select id, command_id, action_name, group_name, rendered_command, cwd, pid, log_file, started_at from runs where state = 'running' order by started_at asc",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(RunningRunHandle {
                id: row.get(0)?,
                command_id: row.get(1)?,
                action_name: row.get(2)?,
                group: row.get(3)?,
                rendered_command: row.get(4)?,
                cwd: row.get(5)?,
                pid: row.get(6)?,
                log_file: row.get(7)?,
                started_at: parse_datetime(&row.get::<_, String>(8)?),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// 强制将一条 `running` 状态的 run 标记为 `abandoned`，由
    /// `rehydrate` 在 `kill(pid, 0)` 判定进程已死时调用。
    pub fn mark_run_abandoned(&self, id: &str) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn()?;
        conn.execute(
            "update runs set state = 'abandoned', finished_at = coalesce(finished_at, ?2), updated_at = ?2 where id = ?1",
            params![id, now],
        )?;
        Ok(())
    }

    /// Fetch runs filtered by `command_id` (single) or `command_ids` (multiple).
    /// When `command_ids` is `Some` with at least one entry, an `IN (?,?,...)`
    /// clause is emitted with parameter binding to avoid SQL injection. When
    /// both are `None`, every recent run is returned (existing behaviour).
    pub fn list_runs(
        &self,
        command_id: Option<&str>,
        limit: i64,
        log_lines: usize,
    ) -> anyhow::Result<Vec<RunRecord>> {
        let command_ids: Option<Vec<String>> = None;
        self.list_runs_filtered(command_id, command_ids.as_deref(), limit, log_lines)
    }

    pub fn list_runs_filtered(
        &self,
        command_id: Option<&str>,
        command_ids: Option<&[String]>,
        limit: i64,
        log_lines: usize,
    ) -> anyhow::Result<Vec<RunRecord>> {
        let conn = self.conn()?;
        let mut records = Vec::new();
        let base_columns = "id, command_id, action_name, group_name, rendered_command, cwd, stdout, stderr, status, state, created_at, started_at, finished_at, updated_at, user_username";
        if let Some(ids) = command_ids {
            if ids.is_empty() {
                return Ok(records);
            }
            let placeholders = std::iter::repeat("?")
                .take(ids.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "select {base} from runs where command_id in ({placeholders}) order by started_at desc limit ?{n}",
                base = base_columns,
                placeholders = placeholders,
                n = ids.len() + 1,
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut bound_params: Vec<&dyn rusqlite::ToSql> =
                ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
            bound_params.push(&limit);
            let rows = stmt.query_map(rusqlite::params_from_iter(bound_params), map_run)?;
            for row in rows {
                let mut record = row?;
                record.trim_logs(log_lines);
                records.push(record);
            }
        } else if let Some(command_id) = command_id {
            let mut stmt = conn.prepare(&format!(
                "select {base} from runs where command_id = ?1 order by started_at desc limit ?2",
                base = base_columns
            ))?;
            let rows = stmt.query_map(params![command_id, limit], map_run)?;
            for row in rows {
                let mut record = row?;
                record.trim_logs(log_lines);
                records.push(record);
            }
        } else {
            let mut stmt = conn.prepare(&format!(
                "select {base} from runs order by started_at desc limit ?1",
                base = base_columns
            ))?;
            let rows = stmt.query_map(params![limit], map_run)?;
            for row in rows {
                let mut record = row?;
                record.trim_logs(log_lines);
                records.push(record);
            }
        }
        Ok(records)
    }

    /// Fetch a single run by id. Used by `ActionRunManager::get` to fall
    /// back to SQLite for completed runs that have been released from
    /// memory. Returns `Ok(None)` when the row no longer exists (e.g. the
    /// retention sweep pruned it).
    pub fn get_run(&self, id: &str) -> anyhow::Result<Option<RunRecord>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare("select id, command_id, action_name, group_name, rendered_command, cwd, stdout, stderr, status, state, created_at, started_at, finished_at, updated_at, user_username from runs where id = ?1")?;
        let mut rows = stmt.query_map(params![id], map_run)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn upsert_session(
        &self,
        id: &str,
        name: &str,
        cwd: Option<&str>,
        env_json: &str,
    ) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn()?;
        conn.execute(
            "insert into sessions (id, name, cwd, env, created_at, updated_at) values (?1, ?2, ?3, ?4, ?5, ?5)
             on conflict(id) do update set name=excluded.name, cwd=excluded.cwd, env=excluded.env, updated_at=excluded.updated_at",
            params![id, name, cwd, env_json, now],
        )?;
        Ok(())
    }

    pub fn delete_session(&self, id: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute("delete from sessions where id = ?1", params![id])?;
        Ok(())
    }

    pub fn insert_probe_event(&self, event: &ProbeEvent) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "insert into probe_events (id, app_id, session_id, type, source, level, message, location, payload, created_at) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                event.id,
                event.app_id,
                event.session_id,
                event.event_type,
                event.source,
                event.level,
                event.message,
                event.location,
                serde_json::to_string(&event.payload)?,
                event.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_probe_events(
        &self,
        filter: &ProbeEventFilter,
        limit: i64,
        offset: i64,
    ) -> anyhow::Result<Vec<ProbeEvent>> {
        let conn = self.conn()?;
        let mut sql = String::from(
            "select id, app_id, session_id, type, source, level, message, location, payload, created_at from probe_events where 1 = 1",
        );
        let mut bindings: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

        if let Some(app_id) = &filter.app_id {
            sql.push_str(" and app_id = ?");
            bindings.push(Box::new(app_id.clone()));
        }
        if let Some(session_id) = &filter.session_id {
            sql.push_str(" and session_id = ?");
            bindings.push(Box::new(session_id.clone()));
        }
        if let Some(event_type) = &filter.event_type {
            sql.push_str(" and type = ?");
            bindings.push(Box::new(event_type.clone()));
        }
        if let Some(level) = &filter.level {
            sql.push_str(" and level = ?");
            bindings.push(Box::new(level.clone()));
        }
        if let Some(since) = &filter.since {
            sql.push_str(" and created_at >= ?");
            bindings.push(Box::new(since.to_rfc3339()));
        }
        if let Some(until) = &filter.until {
            sql.push_str(" and created_at <= ?");
            bindings.push(Box::new(until.to_rfc3339()));
        }
        if let Some(q) = &filter.q {
            sql.push_str(" and message like ?");
            bindings.push(Box::new(format!("%{q}%")));
        }
        sql.push_str(" order by created_at desc limit ? offset ?");
        bindings.push(Box::new(limit));
        bindings.push(Box::new(offset));

        let params: Vec<&dyn rusqlite::ToSql> = bindings.iter().map(|b| b.as_ref()).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params.as_slice(), map_probe_event)?;
        let mut records = Vec::new();
        for row in rows {
            records.push(row?);
        }
        Ok(records)
    }

    pub fn get_probe_event(&self, id: &str) -> anyhow::Result<Option<ProbeEvent>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare("select id, app_id, session_id, type, source, level, message, location, payload, created_at from probe_events where id = ?1")?;
        let mut rows = stmt.query_map(params![id], map_probe_event)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn list_probe_apps(&self) -> anyhow::Result<Vec<String>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare("select distinct app_id from probe_events order by app_id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut apps = Vec::new();
        for row in rows {
            apps.push(row?);
        }
        Ok(apps)
    }

    pub fn list_probe_sessions(
        &self,
        app_id: Option<&str>,
    ) -> anyhow::Result<Vec<ProbeSessionSummary>> {
        let conn = self.conn()?;
        let mut records = Vec::new();
        if let Some(app_id) = app_id {
            let mut stmt = conn.prepare(
                "select app_id, session_id, count(*), min(created_at), max(created_at) from probe_events where app_id = ?1 group by app_id, session_id order by max(created_at) desc",
            )?;
            let rows = stmt.query_map(params![app_id], map_probe_session_summary)?;
            for row in rows {
                records.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "select app_id, session_id, count(*), min(created_at), max(created_at) from probe_events group by app_id, session_id order by max(created_at) desc",
            )?;
            let rows = stmt.query_map([], map_probe_session_summary)?;
            for row in rows {
                records.push(row?);
            }
        }
        Ok(records)
    }

    pub fn delete_probe_events_older_than(&self, days: u32) -> anyhow::Result<usize> {
        let cutoff = (Utc::now() - chrono::Duration::days(days as i64)).to_rfc3339();
        let conn = self.conn()?;
        let deleted = conn.execute(
            "delete from probe_events where created_at < ?1",
            params![cutoff],
        )?;
        Ok(deleted)
    }

    /// Delete `runs` rows whose `finished_at` (falling back to `started_at`
    /// / `created_at` for legacy rows) is older than `days` days. Returns the
    /// number of rows removed. Used by the periodic cleanup task in `main.rs`
    /// to bound the on-disk history that backs the `/api/runs` and
    /// `/api/action-runs` endpoints.
    pub fn delete_runs_older_than(&self, days: u32) -> anyhow::Result<usize> {
        let cutoff = (Utc::now() - chrono::Duration::days(days as i64)).to_rfc3339();
        let conn = self.conn()?;
        let deleted = conn.execute(
            "delete from runs where coalesce(finished_at, started_at, created_at) < ?1",
            params![cutoff],
        )?;
        Ok(deleted)
    }

    /// Reconcile `runs` rows left in `state='running'` because a previous
    /// aione-cli process died (panic, OOM, SIGKILL) before `finish_run` could
    /// record a terminal status. Such rows are write-half-finished: the child
    /// process may have been killed by `PR_SET_PDEATHSIG` on Linux, but aione
    /// lost its handle (stdout/stderr pipes + `Child` wait task) and can no
    /// longer control them, so the row is materially "abandoned" from this
    /// service's point of view.
    ///
    /// Marks each affected row as `state='abandoned'`, stamps
    /// `finished_at = now` so the retention sweep can pick it up on its next
    /// pass, and bumps `updated_at`. Returns the affected ids for logging /
    /// SSE reconciliation events.
    ///
    /// `grace_secs` only marks rows whose `started_at` is older than
    /// `now - grace_secs`. With the default `0` (see
    /// `AppSettings::runs_reconcile_grace_secs`) every leftover `running`
    /// row is reclaimed immediately. A non-zero grace gives a short window
    /// during which a sub-second restart-and-rejoin can keep a row
    /// `running`, but should be used with care: aione already lost its
    /// child handle, so a "still running" label is misleading.
    pub fn reconcile_running_runs(&self, grace_secs: u64) -> anyhow::Result<Vec<String>> {
        let now = Utc::now();
        let cutoff = (now - chrono::Duration::seconds(grace_secs as i64)).to_rfc3339();
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select id from runs where state = 'running' and coalesce(started_at, created_at) < ?1",
        )?;
        let ids: Vec<String> = stmt
            .query_map(params![cutoff], |row| row.get::<_, String>(0))?
            .filter_map(|row| row.ok())
            .collect();
        if ids.is_empty() {
            return Ok(ids);
        }
        let now_str = now.to_rfc3339();
        // Build the `id = ? OR id = ? OR ...` placeholder list so we can
        // release each affected id from a single transaction.
        let placeholders = std::iter::repeat("?")
            .take(ids.len())
            .collect::<Vec<_>>()
            .join(" OR id = ");
        let sql = format!(
            "update runs set state = 'abandoned', \
             finished_at = coalesce(finished_at, ?1), \
             updated_at = ?1 \
             where id = {placeholders}",
        );
        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(ids.len() + 1);
        params.push(&now_str);
        for id in &ids {
            params.push(id);
        }
        conn.execute(&sql, params.as_slice())?;
        Ok(ids)
    }

    /// 跨重启存活版本：`rehydrate` 在服务启动时调用，遍历所有 `running`
    /// 行并按子进程是否仍存活判定是否标记 `abandoned`：
    ///
    /// - `pid IS NOT NULL` 且 `is_alive(pid) == true` → 保留 `running`，
    ///   由 `ActionRunManager` 重新接管；
    /// - `pid IS NOT NULL` 且进程已死 → 立即 `abandoned`；
    /// - `pid IS NULL`（旧记录）→ 退回 `grace_secs` 时间窗口判定，行为与
    ///   `reconcile_running_runs` 保持一致。
    pub fn reconcile_running_runs_by_pid<F>(
        &self,
        grace_secs: u64,
        is_alive: F,
    ) -> anyhow::Result<Vec<String>>
    where
        F: Fn(i32) -> bool,
    {
        let handles = self.get_running_runs_with_pid()?;
        let mut abandoned = Vec::new();
        for handle in handles {
            let live = match handle.pid {
                Some(pid) => is_alive(pid),
                None => {
                    // 没有 PID 信息的旧记录：复用 grace 判定，
                    // 避免一刀切把所有老记录都改成 abandoned。
                    let now = Utc::now();
                    let cutoff = now - chrono::Duration::seconds(grace_secs as i64);
                    handle.started_at < cutoff
                }
            };
            if !live {
                self.mark_run_abandoned(&handle.id)?;
                abandoned.push(handle.id);
            }
        }
        Ok(abandoned)
    }

    /// 列出所有自启动条目。用于启动钩子扫描以及前端徽章渲染。
    pub fn list_auto_start_entries(&self) -> anyhow::Result<Vec<AutoStartEntry>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select target_kind, target_id, enabled, created_at, updated_at \
             from auto_start_entries order by target_kind, target_id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(AutoStartEntry {
                target_kind: row.get(0)?,
                target_id: row.get(1)?,
                enabled: row.get::<_, i64>(2)? != 0,
                created_at: parse_datetime(&row.get::<_, String>(3)?),
                updated_at: parse_datetime(&row.get::<_, String>(4)?),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// 写入或更新一条自启动配置。`enabled = false` 也保留记录，便于审计
    /// "曾经被设置过" 的历史；前端如想彻底删除可调 DELETE。
    pub fn upsert_auto_start_entry(
        &self,
        target_kind: &str,
        target_id: &str,
        enabled: bool,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "insert into auto_start_entries (target_kind, target_id, enabled, created_at, updated_at) \
             values (?1, ?2, ?3, ?4, ?4) \
             on conflict(target_kind, target_id) do update set \
                enabled = excluded.enabled, \
                updated_at = excluded.updated_at",
            params![target_kind, target_id, enabled as i64, now],
        )?;
        Ok(())
    }

    /// 删除指定 target 的自启动配置（取消勾选时使用）。
    #[allow(dead_code)]
    pub fn delete_auto_start_entry(
        &self,
        target_kind: &str,
        target_id: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "delete from auto_start_entries where target_kind = ?1 and target_id = ?2",
            params![target_kind, target_id],
        )?;
        Ok(())
    }

    /// 联动清理：当 action / term_grid cell 被删除时调用，移除对应的自启动记录。
    /// `target_id` 可以是 action.id，也可以是 term-grid:{link}:{cell}。
    pub fn delete_auto_start_entries_for_target(&self, target_id: &str) -> anyhow::Result<usize> {
        let conn = self.conn()?;
        let deleted = conn.execute(
            "delete from auto_start_entries where target_id = ?1",
            params![target_id],
        )?;
        Ok(deleted)
    }
}

fn map_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRecord> {
    let created_at_str: String = row.get(10)?;
    let started_at_str: String = row.get(11)?;
    let finished_at_str: Option<String> = row.get(12)?;
    let updated_at_str: String = row.get(13)?;
    let user_username: Option<String> = row.get(14)?;
    Ok(RunRecord {
        id: row.get(0)?,
        command_id: row.get(1)?,
        action_name: row.get(2)?,
        group: row.get(3)?,
        rendered_command: row.get(4)?,
        cwd: row.get(5)?,
        stdout: row.get(6)?,
        stderr: row.get(7)?,
        status: row.get(8)?,
        state: row.get(9)?,
        created_at: parse_datetime(&created_at_str),
        started_at: parse_datetime(&started_at_str),
        finished_at: finished_at_str.map(|value| parse_datetime(&value)),
        updated_at: parse_datetime(&updated_at_str),
        user_username,
    })
}

impl RunRecord {
    pub fn trim_logs(&mut self, log_lines: usize) {
        if log_lines == 0 {
            self.stdout.clear();
            self.stderr.clear();
            return;
        }
        self.stdout = take_last_lines(&self.stdout, log_lines);
        self.stderr = take_last_lines(&self.stderr, log_lines);
    }
}

fn take_last_lines(output: &str, limit: usize) -> String {
    let mut lines = VecDeque::with_capacity(limit.min(64));
    for line in output.lines() {
        if lines.len() == limit {
            lines.pop_front();
        }
        lines.push_back(line);
    }
    lines.into_iter().collect::<Vec<_>>().join("\n")
}

fn parse_datetime(value: &str) -> DateTime<Utc> {
    value.parse().unwrap_or_else(|_| Utc::now())
}

fn map_probe_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProbeEvent> {
    let payload_str: String = row.get(8)?;
    let created_at_str: String = row.get(9)?;
    Ok(ProbeEvent {
        id: row.get(0)?,
        app_id: row.get(1)?,
        session_id: row.get(2)?,
        event_type: row.get(3)?,
        source: row.get(4)?,
        level: row.get(5)?,
        message: row.get(6)?,
        location: row.get(7)?,
        payload: serde_json::from_str(&payload_str).unwrap_or(Value::Null),
        created_at: parse_datetime(&created_at_str),
    })
}

fn map_probe_session_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProbeSessionSummary> {
    let count: i64 = row.get(2)?;
    let first_at_str: String = row.get(3)?;
    let last_at_str: String = row.get(4)?;
    Ok(ProbeSessionSummary {
        app_id: row.get(0)?,
        session_id: row.get(1)?,
        event_count: count,
        first_at: parse_datetime(&first_at_str),
        last_at: parse_datetime(&last_at_str),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        (dir, db)
    }

    fn sample_event(app_id: &str, session_id: &str, level: &str, message: &str) -> ProbeEvent {
        ProbeEvent {
            id: uuid::Uuid::new_v4().to_string(),
            app_id: app_id.to_string(),
            session_id: session_id.to_string(),
            event_type: "log".to_string(),
            source: Some("manual".to_string()),
            level: Some(level.to_string()),
            message: Some(message.to_string()),
            location: None,
            payload: serde_json::json!({}),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn inserts_and_lists_probe_events() {
        let (_dir, db) = test_db();
        db.insert_probe_event(&sample_event("demo", "s1", "info", "hello"))
            .unwrap();
        db.insert_probe_event(&sample_event("demo", "s2", "error", "boom"))
            .unwrap();
        db.insert_probe_event(&sample_event("other", "s3", "info", "hi"))
            .unwrap();

        let all = db
            .list_probe_events(&ProbeEventFilter::default(), 10, 0)
            .unwrap();
        assert_eq!(all.len(), 3);

        let filtered = db
            .list_probe_events(
                &ProbeEventFilter {
                    app_id: Some("demo".to_string()),
                    level: Some("error".to_string()),
                    ..Default::default()
                },
                10,
                0,
            )
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].message.as_deref(), Some("boom"));

        let keyword = db
            .list_probe_events(
                &ProbeEventFilter {
                    q: Some("hel".to_string()),
                    ..Default::default()
                },
                10,
                0,
            )
            .unwrap();
        assert_eq!(keyword.len(), 1);
    }

    #[test]
    fn ensure_indexes_creates_missing_runtime_indexes() {
        // 模拟一个老库：只跑了 `MIGRATION_SQL` 的建表，但没有
        // `idx_runs_command_started`。`ensure_indexes` 应当补建。
        let (_dir, db) = test_db();
        let conn = db.conn().unwrap();
        conn.execute_batch("drop index if exists idx_runs_command_started")
            .unwrap();
        // 确认确实删掉了
        let before = db.list_indexes(&conn, "runs").unwrap();
        assert!(!before.contains("idx_runs_command_started"));
        // 重新跑 migrate 应触发补偿
        db.migrate().unwrap();
        let after = db.list_indexes(&conn, "runs").unwrap();
        assert!(
            after.contains("idx_runs_command_started"),
            "expected idx_runs_command_started after migrate, got: {:?}",
            after
        );
    }

    #[test]
    fn ensure_indexes_is_idempotent() {
        // 第二次跑 migrate 不应报错、也不应重复创建（`if not exists`
        // + HashSet 已存在跳过）。
        let (_dir, db) = test_db();
        db.migrate().unwrap();
        db.migrate().unwrap();
        let conn = db.conn().unwrap();
        let names = db.list_indexes(&conn, "runs").unwrap();
        assert!(names.contains("idx_runs_command_started"));
    }

    #[test]
    fn lists_probe_apps_and_sessions() {
        let (_dir, db) = test_db();
        db.insert_probe_event(&sample_event("demo", "s1", "info", "a"))
            .unwrap();
        db.insert_probe_event(&sample_event("demo", "s1", "info", "b"))
            .unwrap();
        db.insert_probe_event(&sample_event("other", "s2", "info", "c"))
            .unwrap();

        let apps = db.list_probe_apps().unwrap();
        assert_eq!(apps, vec!["demo".to_string(), "other".to_string()]);

        let sessions = db.list_probe_sessions(Some("demo")).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].event_count, 2);
    }

    #[test]
    fn deletes_probe_events_older_than_retention() {
        let (_dir, db) = test_db();
        let mut old_event = sample_event("demo", "s1", "info", "old");
        old_event.created_at = Utc::now() - chrono::Duration::days(30);
        db.insert_probe_event(&old_event).unwrap();
        db.insert_probe_event(&sample_event("demo", "s1", "info", "new"))
            .unwrap();

        let deleted = db.delete_probe_events_older_than(14).unwrap();
        assert_eq!(deleted, 1);

        let remaining = db
            .list_probe_events(&ProbeEventFilter::default(), 10, 0)
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].message.as_deref(), Some("new"));
    }

    #[test]
    fn deletes_runs_older_than_retention() {
        let (_dir, db) = test_db();
        let now = Utc::now();
        let old_started = now - chrono::Duration::days(30);
        let mut old = sample_run_response();
        old.id = "old-run".into();
        db.insert_started_run_for_user(&old, "demo", "tools", old_started, None)
            .unwrap();
        db.finish_run(&old, "exited", old_started).unwrap();

        let recent_started = now - chrono::Duration::days(2);
        let mut recent = sample_run_response();
        recent.id = "recent-run".into();
        db.insert_started_run_for_user(&recent, "demo", "tools", recent_started, None)
            .unwrap();
        db.finish_run(&recent, "exited", recent_started).unwrap();

        let deleted = db.delete_runs_older_than(7).unwrap();
        assert_eq!(deleted, 1, "only the 30-day-old row should be pruned");

        let remaining = db.list_runs(None, 10, 0).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "recent-run");
    }

    #[test]
    fn reconciles_running_runs_to_abandoned() {
        // Simulate the situation the service hits on a hard restart:
        // `runs` rows left in `state='running'` because the previous aione
        // process died before `finish_run` could record a terminal state.
        let (_dir, db) = test_db();
        let now = Utc::now();
        let orphan_started = now - chrono::Duration::seconds(600);
        let mut orphan = sample_run_response();
        orphan.id = "orphan-run".into();
        db.insert_started_run_for_user(&orphan, "demo", "tools", orphan_started, None)
            .unwrap();

        // Grace=0 reclaims every leftover `running` row.
        let reclaimed = db.reconcile_running_runs(0).unwrap();
        assert_eq!(reclaimed, vec!["orphan-run".to_string()]);
        let record = db.get_run("orphan-run").unwrap().expect("row present");
        assert_eq!(record.state, "abandoned");
        // `finished_at` 是 SQLite 文本列经过 `parse_datetime` 反序列化得到的
        // `DateTime<Utc>`；SQLite 端写入的是 `now.to_rfc3339()`。反序列化后
        // 通常会丢掉纳秒精度，所以这里用秒级窗口比对，避免伪 flaky。
        let finished = record.finished_at.expect("finished_at should be set");
        let delta = (finished - now).num_seconds().abs();
        assert!(delta <= 1, "finished_at should match `now` within 1s, got delta={delta}");

        // Grace>0 lets recently-started rows survive a brief restart.
        let fresh_started = now - chrono::Duration::seconds(1);
        let mut fresh = sample_run_response();
        fresh.id = "fresh-run".into();
        db.insert_started_run_for_user(&fresh, "demo", "tools", fresh_started, None)
            .unwrap();

        let kept = db.reconcile_running_runs(60).unwrap();
        assert!(kept.is_empty(), "fresh row should be inside grace window");
        let still_running = db.get_run("fresh-run").unwrap().expect("row present");
        assert_eq!(still_running.state, "running");

        // Drop the grace window to flush the fresh row too.
        let reclaimed_again = db.reconcile_running_runs(0).unwrap();
        assert_eq!(reclaimed_again, vec!["fresh-run".to_string()]);
        let now_record = db.get_run("fresh-run").unwrap().expect("row present");
        assert_eq!(now_record.state, "abandoned");
    }

    #[test]
    fn reconciles_by_pid_keeps_live_and_reaps_dead() {
        let (_dir, db) = test_db();
        let now = Utc::now();
        let mut live = sample_run_response();
        live.id = "live-run".into();
        db.insert_started_run_for_user(&live, "demo", "tools", now, None)
            .unwrap();
        // PID 1234 视为"存活"。
        db.update_run_pid("live-run", 1234, "/tmp/live-run.log")
            .unwrap();

        let mut dead = sample_run_response();
        dead.id = "dead-run".into();
        db.insert_started_run_for_user(&dead, "demo", "tools", now, None)
            .unwrap();
        // PID 5678 视为"已退出"。

        let reclaimed = db
            .reconcile_running_runs_by_pid(0, |pid| pid == 1234)
            .unwrap();
        assert_eq!(reclaimed, vec!["dead-run".to_string()]);

        let live_row = db.get_run("live-run").unwrap().expect("row present");
        assert_eq!(live_row.state, "running");
        let dead_row = db.get_run("dead-run").unwrap().expect("row present");
        assert_eq!(dead_row.state, "abandoned");
    }

    #[test]
    fn reconciles_by_pid_falls_back_to_grace_when_pid_missing() {
        // 没有 PID 的旧记录必须仍按 grace 窗口判定，不能被一刀切。
        let (_dir, db) = test_db();
        let old_started = Utc::now() - chrono::Duration::seconds(600);
        let mut old = sample_run_response();
        old.id = "old-orphan".into();
        db.insert_started_run_for_user(&old, "demo", "tools", old_started, None)
            .unwrap();

        // grace=0 立即回收
        let reclaimed = db.reconcile_running_runs_by_pid(0, |_| true).unwrap();
        assert_eq!(reclaimed, vec!["old-orphan".to_string()]);

        // 新插入、同样无 PID 的记录在 grace=60 下应当保留。
        let fresh_started = Utc::now();
        let mut fresh = sample_run_response();
        fresh.id = "fresh-orphan".into();
        db.insert_started_run_for_user(&fresh, "demo", "tools", fresh_started, None)
            .unwrap();
        let kept = db.reconcile_running_runs_by_pid(60, |_| false).unwrap();
        assert!(kept.is_empty(), "fresh row should survive grace window");
        assert_eq!(
            db.get_run("fresh-orphan").unwrap().unwrap().state,
            "running"
        );
    }

    #[test]
    fn update_run_pid_persists_pid_and_log_file() {
        let (_dir, db) = test_db();
        let now = Utc::now();
        let mut run = sample_run_response();
        run.id = "with-pid".into();
        db.insert_started_run_for_user(&run, "demo", "tools", now, None)
            .unwrap();

        db.update_run_pid("with-pid", 4242, "/var/log/aione/with-pid.log")
            .unwrap();

        let handles = db.get_running_runs_with_pid().unwrap();
        let row = handles
            .iter()
            .find(|h| h.id == "with-pid")
            .expect("handle present");
        assert_eq!(row.pid, Some(4242));
        assert_eq!(row.log_file.as_deref(), Some("/var/log/aione/with-pid.log"));
    }

    fn sample_run_response() -> RunResponse {
        RunResponse {
            id: uuid::Uuid::new_v4().to_string(),
            command_id: "demo".into(),
            rendered_command: "echo demo".into(),
            cwd: None,
            stdout: "demo\n".into(),
            stderr: String::new(),
            status: 0,
            parsed: serde_json::json!({ "type": "raw", "text": "demo" }),
        }
    }
}
