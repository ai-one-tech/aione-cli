use std::collections::HashSet;
use std::path::Path;

use anyhow::Context;
use chrono::{DateTime, Utc};
use r2d2::Pool;
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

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

/// 一条端口 -> 动态域名映射。`(target_kind, target_id, port)` 唯一。
/// `subdomain` 为 `None` 表示让 lt 服务器随机分配子域名；`last_url` 是上次
/// 成功分配到的完整公网 URL（隧道未起时也用于回显）。
#[derive(Debug, Clone, Serialize)]
pub struct PortTunnel {
    pub target_kind: String,
    pub target_id: String,
    pub port: u16,
    pub subdomain: Option<String>,
    pub last_url: Option<String>,
    pub enabled: bool,
    /// 是否随目标重新出现而自动拉起隧道。见 `MIGRATION_SQL` 里 `port_tunnels.auto_start` 的注释。
    pub auto_start: bool,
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

-- ----------------------------------------------------------------------------
-- 动态域名：端口 -> localtunnel 子域名映射
-- ----------------------------------------------------------------------------
-- 每个"卡片端口"一行，(target_kind, target_id, port) 唯一。target_kind /
-- target_id 复用 auto_start_entries 的寻址方式（action = command_id，
-- pm2 = 进程 name），跨 run 重启稳定。subdomain 为空表示让 lt 服务器随机分配。
-- last_url 缓存上次分配到的完整 URL，供 UI 在隧道未起时也能回显历史地址。
create table if not exists port_tunnels (
    target_kind text not null,
    target_id   text not null,
    port        integer not null,
    subdomain   text,
    last_url    text,
    enabled     integer not null default 1,
    -- 是否随目标（action run / pm2 进程）重新出现而自动拉起隧道；默认关闭。
    -- 与 `enabled`（"是否已配置域名"）是两回事：`enabled` 决定前端能不能看到
    -- /移除隧道，`auto_start` 才是探测循环里"要不要自动 ensure_tunnel"的开关。
    auto_start  integer not null default 0,
    created_at  text not null,
    updated_at  text not null,
    primary key (target_kind, target_id, port)
);

-- ----------------------------------------------------------------------------
-- 内网穿透（LocalTunnel 等）绑定历史：独立于 port_tunnels 的追加式历史表
-- ----------------------------------------------------------------------------
-- port_tunnels 是 "当前配置态"（同 target_kind/target_id/port 覆盖式 upsert），
-- 这张表是 "历史/审计态"：每次绑定尝试新增一行，通过 binding_key 与
-- port_tunnels 弱关联（无外键）。action/pm2 来源的 binding_key 与 port_tunnels
-- 主键同构（"<target_kind>:<target_id>:<port>"）；manual 来源的 binding_key
-- 是创建时生成的 uuid，"启动" 续绑定时复用同一个 binding_key。
create table if not exists intranet_tunnels (
    id           text primary key,               -- uuid
    binding_key  text not null,                   -- action/pm2: "<target_kind>:<target_id>:<port>"
                                                    -- manual: 首次创建时生成的 uuid，"启动"续绑定时复用
    source       text not null,                   -- 'manual' | 'action' | 'pm2'（创建入口：谁触发了这次绑定）
    provider     text not null default 'localtunnel', -- 内网穿透实现方式：目前只有 'localtunnel'，
                                                    -- 预留给未来 ngrok/frp 等扩展；自由文本而非 CHECK
                                                    -- 约束，新增方式不需要改表结构，只需后端白名单+
                                                    -- 前端 i18n 各加一项
    target_kind  text,                             -- action/pm2 来源必填；manual 为 null
    target_id    text,                             -- action/pm2 来源必填；manual 为 null
    name         text not null default '',         -- 用户填写的展示名；action/pm2 来源留空，前端回退显示 target_id
    forward_host text not null default '127.0.0.1',
    port         integer not null,
    subdomain    text,
    lt_host      text,                             -- 创建时快照的 settings.lt_host
    auto_start   integer not null default 0,       -- manual 来源由用户在编辑框里勾选；action/pm2 来源同步
                                                    -- 写入对应 port_tunnels.auto_start 的真实值（自启开关本身
                                                    -- 仍由 port_tunnels.auto_start 驱动，这里只是审计留痕）
    status       text not null default 'starting',-- 'starting' | 'running' | 'stopped' | 'error'
    last_url     text,
    error        text,
    created_at   text not null,
    updated_at   text not null
);
create index if not exists idx_intranet_tunnels_binding_key on intranet_tunnels(binding_key, created_at desc);
create index if not exists idx_intranet_tunnels_status on intranet_tunnels(status);
create index if not exists idx_intranet_tunnels_provider on intranet_tunnels(provider);
create index if not exists idx_intranet_tunnels_created on intranet_tunnels(created_at desc);

-- ----------------------------------------------------------------------------
-- 日志拆分存储 (PR 1 / 方案 B)
-- ----------------------------------------------------------------------------
-- `run_log_chunks` 是新日志存储表: 把单条 run 的 stdout/stderr 按字节阈值
-- (默认 64KB / chunk) 切成小块顺序写入, (run_id, stream, seq) 是唯一主键.
-- 写入路径 (后续 PR) 不再每 ≤1s 整段替换 runs.stdout/stderr (dev server
-- 100MB 日志会让单次 UPDATE 拖垮 SQLite WAL), 改为每个 chunk 一次小写入,
-- 受 chunk_bytes 阈值控制. 老库中可能没有这个表, create table if not exists
-- 保证幂等.
--
-- `runs_log_meta` 是轻量元信息表: 累计行数/字节数 + 最后 N 行 tail. tail
-- 字段用于 list 接口秒显示末尾片段, 避免 list 也得 JOIN chunks 才能展示.
-- 单 run 一行, primary key 直接复用 run_id.
--
-- 注意: 这一对表的写入/读取在后续 PR 才会接入, 本次 PR 仅创建 schema 不挂
-- 调用. 老库 (带 runs.stdout/stderr) 在 PR 4 才会做 DROP COLUMN 迁移, 中间
-- 三个 PR 维持双写以保证读路径不受影响.
create table if not exists run_log_chunks (
    run_id     text not null,
    stream     text not null,        -- 'stdout' | 'stderr'
    seq        integer not null,     -- 单调递增, 0..N, 每个 run+stream 独立计数
    content    text not null,        -- 该 chunk 完整文本 (trim 行尾换行)
    line_count integer not null,     -- content 中的有效行数
    byte_size  integer not null,     -- content 的字节数
    created_at text not null,
    primary key (run_id, stream, seq)
);
create index if not exists idx_run_log_chunks_run on run_log_chunks(run_id);

create table if not exists runs_log_meta (
    run_id            text primary key,
    stdout_line_total integer not null default 0,
    stderr_line_total integer not null default 0,
    stdout_byte_total integer not null default 0,
    stderr_byte_total integer not null default 0,
    stdout_tail       text not null default '',  -- 最后 N 行 (供 list 接口秒显示)
    stderr_tail       text not null default '',
    updated_at        text not null default ''
);

-- ---------------------------------------------------------------------------
-- agent_provider module
-- ---------------------------------------------------------------------------
-- 时间戳一律由 Rust 端用 `chrono::Utc::now().to_rfc3339()` 写入, 不在 DDL
-- 里用 `strftime(...)` DEFAULT: 两者格式不一致 (一个 `2026-08-28T13:37:19.531Z`,
-- 一个 `2026-08-28T13:37:19.531456+00:00`), 同瞬间在字符串严格小于比较下
-- 排序颠倒, 会让 `idx_ap_config_backups_lookup` 的 (created_at desc) 排序
-- 与 `cleanup_old_backups` 的保留期判断出现"DB 写入时间戳漂移"的诡异 bug。
-- 列定义 `not null` 由 Rust 端 `insert_*` 路径保证, 这里不挂 DEFAULT。

create table if not exists ap_agents (
    id text primary key,
    display_name text not null,
    kind text not null,
    binary_name text not null,
    version_arg text not null default '--version',
    website text,
    created_at text not null,
    updated_at text not null,
    -- 本地安装版本：定时器跑 `binary --version` 探测得到。可能为 NULL（未安装 / 探测失败）。
    installed_version text,
    -- 远端最新版本（来自 npm registry 或 GitHub releases，按 AGENT_REGISTRY 的 latest_version_source）。
    -- 拉取失败时保留上一次成功值（见 Q19 决策）。
    latest_version text,
    -- 上次成功拉取 latest_version 的时间（RFC3339 字符串）。仅后端用，前端不展示。
    latest_version_checked_at text,
    -- latest_version 拉取失败时的错误信息；成功时为 NULL。
    latest_version_error text,
    -- 后端算好的"是否需要升级"布尔派生值：installed_version != null && latest_version != null &&
    -- semver 解析成功 && installed < latest。NOT NULL DEFAULT 0 让前端只判断 true/false 即可。
    upgrade_available integer not null default 0
);

create table if not exists ap_agent_configs (
    id text primary key,
    agent_id text not null references ap_agents(id) on delete cascade,
    role text not null,
    format text not null,
    content text not null,
    content_hash text not null,
    version integer not null default 1,
    updated_at text not null,
    -- true = content has been touched by a write path (user edit / apply / restore),
    --       i.e. no longer the pristine seed from refresh.
    -- 0/1 because SQLite has no native boolean (matches ap_installations.status etc.).
    is_user_baseline integer not null default 0,
    unique (agent_id, role)
);

create table if not exists ap_providers (
    id text primary key,
    name text not null,
    protocol text not null,
    -- 多协议支持：JSON 数组，例如 ["openai","anthropic"]。
    -- 老行（迁移前）该列值由 ensure_column 兜底为 '["openai"]'；
    -- 单值回退在 map_provider 里用 protocol 列兜底。
    supported_protocols text not null default '["openai"]',
    base_url text not null,
    api_key text not null default '',
    website text,
    notes text,
    created_at text not null,
    updated_at text not null
);

create table if not exists ap_provider_models (
    id text primary key,
    provider_id text not null references ap_providers(id) on delete cascade,
    model_id text not null,
    label text,
    enabled integer not null default 1,
    last_seen_at text not null,
    -- 模型对应的协议。NULL = 未指定；fetch-models 会写入"拉取者协议"；
    -- 启用模型时可由后端启发式（infer_protocol_from_model_id）推断或手动覆盖。
    protocol text,
    unique (provider_id, model_id)
);

-- ap_agent_provider_bindings.provider_id 上的 `on delete restrict` 在删除
-- Provider 时需要先扫 bindings, 给该列建索引避免全表扫描。
create table if not exists ap_agent_provider_bindings (
    agent_id text primary key references ap_agents(id) on delete cascade,
    provider_id text not null references ap_providers(id) on delete restrict,
    default_model_id text not null,
    default_model_1m integer not null default 0,
    updated_at text not null
);
create index if not exists idx_ap_agent_provider_bindings_provider
    on ap_agent_provider_bindings(provider_id);

create table if not exists ap_agent_model_mappings (
    id text primary key,
    agent_id text not null references ap_agents(id) on delete cascade,
    source_model text not null,
    target_model text not null,
    extra_params text,
    created_at text not null,
    updated_at text not null,
    unique (agent_id, source_model)
);

create table if not exists ap_backup_operations (
    id text primary key,
    operation_type text not null,
    agent_id text,
    status text not null,
    created_at text not null,
    finished_at text,
    error text
);

create table if not exists ap_config_backups (
    id text primary key,
    agent_id text not null references ap_agents(id) on delete cascade,
    role text not null,
    format text not null,
    content text not null,
    content_hash text not null,
    reason text not null,
    operation_id text references ap_backup_operations(id) on delete set null,
    created_at text not null
);
create index if not exists idx_ap_config_backups_lookup
    on ap_config_backups(agent_id, role, created_at desc);

create table if not exists ap_installations (
    id text primary key,
    agent_id text not null references ap_agents(id) on delete cascade,
    kind text not null,
    action_run_id text,
    status text not null,
    started_at text not null,
    finished_at text,
    -- 触发 install/upgrade 前的 installed_version 快照；终态用来判断 upgrade
    -- 是否真的把版本推上去（老库由 ensure_ap_installations_prev_version_column ALTER 补齐）。
    prev_version text
);
-- list_installations(db, agent_id) 按 agent_id 过滤时用得到。
create index if not exists idx_ap_installations_agent on ap_installations(agent_id);

-- ----------------------------------------------------------------------------
-- runner::cli_invoker 统一 CLI 调用历史（design: 2026-10-09-cli-invoker-design.md）
-- ----------------------------------------------------------------------------
-- 每次调用 claude/codex/gemini/hermes 等本地 CLI 子进程落一行，供事后排查。
-- correlation_id 对应 monihub 下发协议里的 execution_id / test_id。
-- args 不含敏感信息（prompt 本身不落库，只落 flag）；env_keys 只记注入的
-- 环境变量 key，不记 value，避免把 api_key 等敏感值写进日志/数据库。
create table if not exists cli_invocations (
    id             text primary key,
    correlation_id text not null,
    purpose        text not null,              -- 'agent_task' | 'model_test'
    provider       text not null,
    binary         text not null,
    args           text not null,               -- JSON 数组
    env_keys       text not null default '[]',  -- JSON 数组，只含 key
    model_id       text,
    status         text not null,
    exit_code      integer,
    duration_ms    integer not null,
    stdout_tail    text not null default '',
    stderr_tail    text not null default '',
    error_message  text,
    started_at     text not null,
    finished_at    text not null,
    created_at     text not null,
    -- 下发时约定的空闲超时阈值，便于和 duration_ms 对比排查是否卡在超时边界。
    idle_timeout_seconds integer,
    -- 结果是否成功回传给 monihub server：'pending' | 'accepted' | 'failed'。
    -- 与 duration_ms/status 是两个独立维度——CLI 跑成功不代表结果传回去了，
    -- 这正是 2026-10-10 一次 404 排查里缺失的信息。
    report_status  text not null default 'pending',
    -- 最近一次回传尝试完成的时间（成功/失败都更新，不是只记成功）。
    reported_at    text,
    report_error   text
);
create index if not exists idx_cli_invocations_correlation
    on cli_invocations(correlation_id);
create index if not exists idx_cli_invocations_created
    on cli_invocations(created_at desc);
-- ----------------------------------------------------------------------------
-- Runner 控制面（跨进程桥接）
-- ----------------------------------------------------------------------------
-- Runner 客户端只在 master 进程里运行，而 HTTP 可能由多个 worker 子进程提供，
-- 内存状态无法共享，所以 Runner 页面所需的状态 / 控制命令 / 事件日志都走 sqlite。
-- runner_state：单行（id=1），Runner 当前状态快照（JSON）。
create table if not exists runner_state (
    id         integer primary key check (id = 1),
    data       text not null,
    updated_at text not null
);
-- runner_commands：HTTP 进程写入控制命令（restart/pause/resume），master 轮询消费。
create table if not exists runner_commands (
    id         integer primary key autoincrement,
    command    text not null,
    created_at text not null,
    handled_at text
);
-- runner_events：Runner 运行事件日志（连接/注册/心跳失败/任务下发等），保留最近若干条。
create table if not exists runner_events (
    id      integer primary key autoincrement,
    ts      text not null,
    level   text not null,
    message text not null
);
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
/// 方案 B (PR 4) 起不再持有 stdout/stderr 字段. 末尾片段由
/// `runs_log_meta.stdout_tail/stderr_tail` 提供 (list/get 接口已经走
/// LEFT JOIN 拿到 tail), 完整日志走 `run_log_chunks` + `Database::load_run_logs`.
/// 这两个字段冗余且会让 SQLite 单行膨胀, 一并删除.
pub struct RunRecord {
    pub id: String,
    pub command_id: String,
    pub action_name: Option<String>,
    pub group: Option<String>,
    pub rendered_command: String,
    pub cwd: Option<String>,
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

#[derive(Debug, Clone, serde::Serialize)]
pub struct SqlQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub row_count: usize,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

/// 单行日志, 携 rfc3339 字符串 created_at, 供前端 `useLogPagination`
/// 用最小 created_at 作 before_created_at 游标, 保证"已通过 WS 看到的
/// 行"不会在历史分页里被重复返回。
#[derive(Debug, Clone, Serialize)]
pub struct RunLogLine {
    pub seq: i64,
    pub created_at: String,
    pub data: String,
}

/// 分页接口 `GET /api/action-runs/:id/logs?before_created_at=X&limit=M`
/// 的返回结构. 后端按 (created_at, seq) 全局升序读 `run_log_chunks`,
/// 然后按 before_created_at 严格小于 + limit 切片; 一页内行按
/// (created_at, seq) 全局时序升序排列. `total_lines` 来自
/// `runs_log_meta` 的累计行数, 供前端判断是否还有更早历史.
#[derive(Debug, Clone, Serialize)]
pub struct RunLogSlice {
    pub run_id: String,
    pub total_lines: i64,
    pub has_more: bool,
    pub stdout_lines: Vec<RunLogLine>,
    pub stderr_lines: Vec<RunLogLine>,
}

const SQL_MAX_LEN: usize = 10 * 1024;
const SQL_MAX_ROWS: usize = 1000;

/// Reject any SQL statement that isn't a read-only SELECT/WITH query.
/// This is a best-effort textual filter; we additionally turn on
/// `PRAGMA query_only` so sqlite itself rejects writes even if a
/// statement slips through.
fn validate_select_sql(sql: &str) -> anyhow::Result<()> {
    let s = sql.trim();
    if s.is_empty() {
        anyhow::bail!("SQL is empty");
    }
    if s.len() > SQL_MAX_LEN {
        anyhow::bail!("SQL is too long (max {SQL_MAX_LEN} bytes)");
    }
    let head_re = regex::Regex::new(r"(?is)^\s*(?:--[^\n]*\n|/\*[^*]*\*/\s*)*(select|with)\b")
        .expect("valid regex");
    if !head_re.is_match(s) {
        anyhow::bail!("only SELECT / WITH queries are allowed");
    }
    let banned_re = regex::Regex::new(
        r"(?i)\b(insert|update|delete|drop|attach|detach|replace|create|alter|pragma|vacuum|reindex|begin|commit|rollback|savepoint|release)\b",
    )
    .expect("valid regex");
    if banned_re.is_match(s) {
        anyhow::bail!("only SELECT / WITH queries are allowed");
    }
    Ok(())
}

fn sql_value_to_json(v: rusqlite::types::Value) -> serde_json::Value {
    use rusqlite::types::Value as V;
    match v {
        V::Null => serde_json::Value::Null,
        V::Integer(i) => serde_json::json!(i),
        V::Real(f) => serde_json::json!(f),
        V::Text(t) => serde_json::Value::String(t),
        V::Blob(b) => serde_json::Value::String(format!("<blob {} bytes>", b.len())),
    }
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

    /// Run a read-only SELECT query against the aione database and
    /// return rows + columns for the SQL tool UI. Refuses any
    /// statement that isn't a SELECT/WITH (with both a textual
    /// filter and `PRAGMA query_only`).
    pub fn query_select(&self, sql: &str) -> anyhow::Result<SqlQueryResult> {
        validate_select_sql(sql)?;

        let conn = self.conn()?;
        // Belt and suspenders: even if a statement bypasses the
        // textual filter, sqlite will refuse to execute writes.
        conn.pragma_update(None, "query_only", "ON")?;

        let started = std::time::Instant::now();
        let mut stmt = conn.prepare(sql)?;
        let column_count = stmt.column_count();
        let columns: Vec<String> = (0..column_count)
            .map(|i| stmt.column_name(i).unwrap_or("").to_string())
            .collect();

        let mut rows: Vec<Vec<serde_json::Value>> = Vec::new();
        let mut truncated = false;
        let mut row_iter = stmt.query([])?;
        while let Some(row) = row_iter.next()? {
            if rows.len() >= SQL_MAX_ROWS {
                truncated = true;
                break;
            }
            let mut values = Vec::with_capacity(column_count);
            for i in 0..column_count {
                let v: rusqlite::types::Value = row.get(i)?;
                values.push(sql_value_to_json(v));
            }
            rows.push(values);
        }

        Ok(SqlQueryResult {
            columns,
            row_count: rows.len(),
            rows,
            truncated,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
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
        // 方案 B (PR 4): 老库兼容. 检测到 runs.stdout / runs.stderr 列还在则
        // DROP 掉, 之后 list / get 的 SELECT / INSERT 不再带这两列. rusqlite
        // 0.31 捆绑的 SQLite ≥ 3.45, 原生支持 ALTER TABLE DROP COLUMN, 无需走
        // 12-step 重建表. 失败仅记 warning 不阻断启动, 旧路径仍能跑 (虽然冗余).
        self.drop_runs_legacy_log_columns(&conn)?;
        self.drop_runs_parsed_column(&conn)?;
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
        // 行级落库依赖 run_log_chunks / runs_log_meta 两张表.
        // MIGRATION_SQL 已用 `create table if not exists` 保护, 但万一
        // 升级路径跑了非 Database::open 的代码 (如本地 sqlite3 手动建老
        // 库) 会跳过 migrate, 这里再做一次防御性检查.
        self.ensure_chunk_tables(&conn)?;
        // PR 3 (multi-user apply): 给 `ap_config_backups` 加 `target_user` 列 + 去重索引.
        // 老库迁移路径: 列缺失则 ALTER, 索引 `create index if not exists` 自动幂等.
        // 复用既有的"create index if not exists" 机制处理索引; 列的检查借
        // `pragma table_info` 兜底(老表已经带 target_user 时 ALTER 会报错,
        // 之前的 `ensure_runs_column` 也是相同套路).
        self.ensure_ap_backups_target_user_column(&conn)?;
        self.ensure_ap_backup_column(&conn, "operation_id", "text")?;
        self.ensure_ap_backup_column(&conn, "target_path", "text")?;
        self.ensure_ap_backup_column(&conn, "file_state", "text not null default 'present'")?;
        self.ensure_ap_backup_column(&conn, "source", "text not null default 'database'")?;
        // 多协议支持：ap_providers.supported_protocols + ap_provider_models.protocol
        self.ensure_ap_providers_supported_protocols_column(&conn)?;
        self.ensure_ap_providers_kind_column(&conn)?;
        // `ap_agent_configs.is_user_baseline`：种子默认 0, 任何 upsert 路径翻 1.
        // 老库走 ALTER + default 0 平滑升级; 老 seed 行保留 0 表示"出厂未基线化".
        self.ensure_ap_agent_configs_is_user_baseline_column(&conn)?;
        // `ap_agent_provider_bindings.default_model_1m`：默认模型的 1M 上下文开关。
        // 老库走 ALTER + default 0 平滑升级；缺列时按 false 处理。
        self.ensure_ap_bindings_default_model_1m_column(&conn)?;
        // `port_tunnels.auto_start`：端口自动拉起隧道开关，取代原来复用 `enabled`
        // 的隐式行为。老库走 ALTER + default 0 平滑升级。
        self.ensure_port_tunnels_auto_start_column(&conn)?;
        // ap_agents 版本探测五件套（installed_version / latest_version /
        // latest_version_checked_at / latest_version_error / upgrade_available）。
        // 老库走 ALTER + DEFAULT 0 平滑升级；老行 upgrade_available 由 default 0 回填。
        self.ensure_ap_agents_version_columns(&conn)?;
        // `ap_installations.prev_version`：install/upgrade 触发前把 ap_agents
        // 里那一刻的 installed_version 快照进来，终态时用它判断 upgrade 到底
        // 有没有把版本推上去（升级成败不再只看 shell 退出码）。老库走 ALTER。
        self.ensure_ap_installations_prev_version_column(&conn)?;
        // 4 个官方 provider 一次性 seed 到 ap_providers；DB 是 providers 的
        // 单一来源，list_providers 不再注入虚拟行。幂等 upsert 只覆盖元数据
        // 列，保留用户对官方行的 base_url / api_key / notes 编辑。
        if let Err(err) = self.seed_official_providers(&conn) {
            tracing::warn!(
                error = %err,
                "seed_official_providers failed; official rows may be missing from list"
            );
        }
        self.ensure_ap_provider_models_protocol_column(&conn)?;
        // upstream /v1/models 返回的 owned_by 字段 (例如 "openai" / "deepmind")
        // 落库, 前端列表第二行展示. 缺省为 NULL 表示该上游没返回此字段或老行.
        self.ensure_ap_provider_models_owned_by_column(&conn)?;
        // `cli_invocations` 结果回传可观测性：下发超时阈值 + 回传状态/时间/错误。
        // 老库走 ALTER 平滑升级；MIGRATION_SQL 已覆盖全新建库。
        self.ensure_cli_invocations_column(&conn, "idle_timeout_seconds", "integer")?;
        self.ensure_cli_invocations_column(
            &conn,
            "report_status",
            "text not null default 'pending'",
        )?;
        self.ensure_cli_invocations_column(&conn, "reported_at", "text")?;
        self.ensure_cli_invocations_column(&conn, "report_error", "text")?;
        conn.execute_batch(
            "create index if not exists idx_ap_backups_dedup
                 on ap_config_backups(agent_id, role, target_user, content_hash);",
        )?;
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

    /// 防御性补建行级落库依赖的两张表. MIGRATION_SQL 已经
    /// `create table if not exists`, 但作为兜底: 某些手工 pre-migrate
    /// 路径 (例如开发期 sqlite3 CLI 直接建老库) 会绕过 migrate,
    /// 此处再读 `sqlite_master` 兜一次.
    fn ensure_chunk_tables(&self, conn: &Connection) -> anyhow::Result<()> {
        const NEEDED: &[&str] = &["run_log_chunks", "runs_log_meta"];
        let mut stmt = conn.prepare("select name from sqlite_master where type='table'")?;
        let existing: HashSet<String> = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect();
        drop(stmt);
        for table in NEEDED {
            if !existing.contains(*table) {
                tracing::info!(table = table, "db: chunk table missing, creating");
            }
        }
        // 即便 NEEDED 都已存在, 仍然跑一次 MIGRATION_SQL 的 DDL 子集
        // 也能让 if not exists 自洽. 这里直接执行两段独立的 CREATE,
        // 不必再 execute_batch 整个 MIGRATION_SQL.
        conn.execute_batch(
            "create table if not exists run_log_chunks (
                 run_id     text not null,
                 stream     text not null,
                 seq        integer not null,
                 content    text not null,
                 line_count integer not null,
                 byte_size  integer not null,
                 created_at text not null,
                 primary key (run_id, stream, seq)
             );
             create index if not exists idx_run_log_chunks_run on run_log_chunks(run_id);
             create table if not exists runs_log_meta (
                 run_id            text primary key,
                 stdout_line_total integer not null default 0,
                 stderr_line_total integer not null default 0,
                 stdout_byte_total integer not null default 0,
                 stderr_byte_total integer not null default 0,
                 stdout_tail       text not null default '',
                 stderr_tail       text not null default '',
                 updated_at        text not null default ''
             );",
        )?;
        Ok(())
    }

    /// 启动期逐列检查 + 缺失则 ALTER TABLE ADD COLUMN. 老库升级路径.
    /// 见 `migrate` 调用方.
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

    /// PR 3: `ap_config_backups.target_user` 列. 老库迁移与
    /// `ensure_runs_column` 共用同一套"读 pragma table_info, 缺失再 ALTER" 套路.
    /// 列类型 `text` (nullable) 即可, NULL = 旧版单用户 apply 留下的行.
    fn ensure_ap_backups_target_user_column(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_config_backups)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "target_user" {
                return Ok(());
            }
        }
        // `pragma table_info` 已经确认列不存在, ALTER 必然成功; 但 SQLite
        // 老版本(< 3.35)不支持 ALTER TABLE ADD COLUMN 时仍可能报错, 走
        // warning 兜底 (与 `drop_runs_legacy_log_columns` 同模式).
        if let Err(err) = conn.execute(
            "alter table ap_config_backups add column target_user text",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE ap_config_backups ADD COLUMN target_user failed; \
                 multi-user apply (PR 3) will skip the per-user column"
            );
        }
        Ok(())
    }

    fn ensure_ap_backup_column(
        &self,
        conn: &Connection,
        name: &str,
        definition: &str,
    ) -> anyhow::Result<()> {
        let exists: bool = conn.query_row(
            "select count(*) > 0 from pragma_table_info(\'ap_config_backups\') where name = ?1",
            [name],
            |r| r.get(0),
        )?;
        if !exists {
            conn.execute(
                &format!("alter table ap_config_backups add column {name} {definition}"),
                [],
            )?;
        }
        Ok(())
    }

    /// 升级成败版本校验：给 `ap_installations` 加 `prev_version` 列，存下触发
    /// install/upgrade 前那一刻的 installed_version。终态校验时对比它与重新
    /// 探测到的版本，判断 upgrade 是否真的推进了版本。老行为 NULL（无快照，
    /// 校验回落到"是否已达 latest"）。
    fn ensure_ap_installations_prev_version_column(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_installations)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "prev_version" {
                return Ok(());
            }
        }
        if let Err(err) = conn.execute(
            "alter table ap_installations add column prev_version text",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE ap_installations ADD COLUMN prev_version failed; \
                 upgrade version-verification will fall back to latest-only check"
            );
        }
        Ok(())
    }

    /// 多协议支持：给 `ap_providers` 加 `supported_protocols` 列. 老行被
    /// default `'["openai"]'` 回填（等价于原本仅支持单协议）。读时仍由
    /// `map_provider` 在 JSON 解析失败时回退到 `protocol` 单值列。
    fn ensure_ap_providers_supported_protocols_column(
        &self,
        conn: &Connection,
    ) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_providers)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "supported_protocols" {
                return Ok(());
            }
        }
        if let Err(err) = conn.execute(
            "alter table ap_providers add column supported_protocols \
             text not null default '[\"openai\"]'",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE ap_providers ADD COLUMN supported_protocols failed; \
                 multi-protocol provider support will be unavailable"
            );
        }
        Ok(())
    }

    /// 官方 provider 支持：给 `ap_providers` 加 `kind` 列. 老行被
    /// default `'custom'` 回填, 即"非官方用户自建 provider". 后续任务
    /// 在创建官方 provider 时写入 `'official'`, 由前端区分展示.
    fn ensure_ap_providers_kind_column(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_providers)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "kind" {
                return Ok(());
            }
        }
        if let Err(err) = conn.execute(
            "alter table ap_providers add column kind text not null default 'custom'",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE ap_providers ADD COLUMN kind failed; \
                 official provider support will be unavailable"
            );
        }
        Ok(())
    }

    /// `ap_agent_configs.is_user_baseline`：标记一行是否曾被写入路径
    /// (user edit / apply / restore) 触碰过。0 = 出厂 seed 默认,
    /// 1 = 用户基线。seed_builtin_configs 只插 0; upsert_config 任何
    /// 路径都把它翻 1。
    fn ensure_ap_agent_configs_is_user_baseline_column(
        &self,
        conn: &Connection,
    ) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_agent_configs)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "is_user_baseline" {
                return Ok(());
            }
        }
        if let Err(err) = conn.execute(
            "alter table ap_agent_configs \
             add column is_user_baseline integer not null default 0",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE ap_agent_configs ADD COLUMN is_user_baseline failed; \
                 legacy databases will keep the column-less schema (seeded baseline \
                 flag will be missing — apply paths will still work but may treat \
                 unedited rows as 'baseline' instead of 'pristine')"
            );
        }
        Ok(())
    }

    /// `ap_agent_provider_bindings.default_model_1m`:默认模型是否启用 1M
    /// 上下文。0 = 不启用, 1 = 启用 (渲染时给默认模型追加小写 `[1m]` 后缀,
    /// Claude Code 会剥掉并加 `anthropic-beta: context-1m-2025-08-07` 头)。
    /// 老库回填 0 = 不启用, 与历史「不写 1M」行为一致。失败仅 warn:缺列时
    /// 绑定读取按 false 处理, 不阻断 Database::open。
    fn ensure_ap_bindings_default_model_1m_column(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_agent_provider_bindings)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "default_model_1m" {
                return Ok(());
            }
        }
        if let Err(err) = conn.execute(
            "alter table ap_agent_provider_bindings \
             add column default_model_1m integer not null default 0",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE ap_agent_provider_bindings ADD COLUMN default_model_1m \
                 failed; legacy databases will treat the default-model 1M toggle as off"
            );
        }
        Ok(())
    }

    /// `port_tunnels.auto_start`：端口"随目标启动自动拉起隧道"开关，取代之前
    /// "只要配置过域名就自动拉起"的隐式行为（原来复用 `enabled` 列驱动）。
    /// 老库走 ALTER + DEFAULT 0 平滑升级：升级前已配置的端口默认视为"不自动
    /// 启动"，需要用户显式在编辑弹窗里勾选，行为收紧但不会有安全影响。
    fn ensure_port_tunnels_auto_start_column(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(port_tunnels)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "auto_start" {
                return Ok(());
            }
        }
        if let Err(err) = conn.execute(
            "alter table port_tunnels add column auto_start integer not null default 0",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE port_tunnels ADD COLUMN auto_start failed; legacy databases \
                 will keep treating every configured port tunnel as non-auto-start"
            );
        }
        Ok(())
    }

    /// `ap_agents` 版本探测五件套：`installed_version` (本地 binary 探测)
    /// / `latest_version` (远端 latest) / `latest_version_checked_at`
    /// (上次成功拉取时间) / `latest_version_error` (拉取失败信息)
    /// / `upgrade_available` (后端算好的"是否需要升级" 派生布尔)。
    /// 老库升级路径：分 5 次 `pragma table_info` 检查 + `ALTER TABLE ADD
    /// COLUMN`，每条失败仅 warn 不阻断 —— 缺这几列时 update_available
    /// 探针会无值，前端徽标按 false 处理，但不会让 Database::open 崩。
    fn ensure_ap_agents_version_columns(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_agents)")?;
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        let has: std::collections::HashSet<&str> = columns.iter().map(|s| s.as_str()).collect();

        // 本地安装版本：定时器跑 `binary --version` 探测得到。NULL = 未安装或探测失败。
        if !has.contains("installed_version") {
            if let Err(err) = conn.execute(
                "alter table ap_agents add column installed_version text",
                [],
            ) {
                tracing::warn!(
                    error = %err,
                    "ALTER TABLE ap_agents ADD COLUMN installed_version failed; \
                     agent-version probe will skip the installed-version cache"
                );
            }
        }
        // 远端最新版本（来自 npm registry 或 GitHub releases）。失败保留上一次成功值。
        if !has.contains("latest_version") {
            if let Err(err) =
                conn.execute("alter table ap_agents add column latest_version text", [])
            {
                tracing::warn!(
                    error = %err,
                    "ALTER TABLE ap_agents ADD COLUMN latest_version failed; \
                     remote-version probe will skip the latest-version cache"
                );
            }
        }
        // 上次成功拉取 latest_version 的时间（RFC3339）。仅后端用，前端不展示。
        if !has.contains("latest_version_checked_at") {
            if let Err(err) = conn.execute(
                "alter table ap_agents add column latest_version_checked_at text",
                [],
            ) {
                tracing::warn!(
                    error = %err,
                    "ALTER TABLE ap_agents ADD COLUMN latest_version_checked_at failed; \
                     remote-version freshness tracking will be unavailable"
                );
            }
        }
        // latest_version 拉取失败时的错误信息；成功时为 NULL。
        if !has.contains("latest_version_error") {
            if let Err(err) = conn.execute(
                "alter table ap_agents add column latest_version_error text",
                [],
            ) {
                tracing::warn!(
                    error = %err,
                    "ALTER TABLE ap_agents ADD COLUMN latest_version_error failed; \
                     last remote-probe error will not be persisted"
                );
            }
        }
        // 后端算好的"是否需要升级" 派生布尔：NOT NULL DEFAULT 0。
        if !has.contains("upgrade_available") {
            if let Err(err) = conn.execute(
                "alter table ap_agents add column upgrade_available \
                 integer not null default 0",
                [],
            ) {
                tracing::warn!(
                    error = %err,
                    "ALTER TABLE ap_agents ADD COLUMN upgrade_available failed; \
                     upgrade-badge state will fall back to client-side recompute"
                );
            }
        }
        Ok(())
    }

    /// 启动期把 `OFFICIAL_PROVIDER_REGISTRY` 里的 4 条官方 provider
    /// upsert 到 `ap_providers`。幂等；详见
    /// [`crate::agent_provider::providers::seed_official_providers`]。
    /// 失败仅 warning，不阻断启动 —— 用户后续可走 `refresh_agents` 端点
    /// 兜底重试。
    fn seed_official_providers(&self, conn: &Connection) -> anyhow::Result<usize> {
        use crate::agent_provider::{official, providers::Protocol};
        let mut inserted = 0usize;
        for spec in official::OFFICIAL_PROVIDER_REGISTRY {
            let existed_before: bool = conn
                .query_row(
                    "select exists(select 1 from ap_providers where id = ?1)",
                    [spec.id],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            let supported = vec![spec.protocol];
            let encoded = Protocol::encode_list(&supported);
            let now = Utc::now().to_rfc3339();
            conn.execute(
                "insert into ap_providers \
                 (id, name, kind, protocol, supported_protocols, base_url, api_key, website, notes, created_at, updated_at) \
                 values (?1, ?2, 'official', ?3, ?4, '', '', ?5, NULL, ?6, ?6) \
                 on conflict(id) do update set \
                   name = excluded.name, \
                   kind = excluded.kind, \
                   protocol = excluded.protocol, \
                   supported_protocols = excluded.supported_protocols, \
                   website = excluded.website, \
                   updated_at = excluded.updated_at",
                params![
                    spec.id,
                    spec.display_name,
                    spec.protocol.as_str(),
                    encoded,
                    if spec.website.is_empty() { None } else { Some(spec.website) },
                    now,
                ],
            )?;
            if !existed_before {
                inserted += 1;
            }
        }
        Ok(inserted)
    }

    /// 多协议支持：给 `ap_provider_models` 加 `protocol` 列 (nullable)。
    /// NULL = 旧行 / 未指定；后端在启用模型时可用 `infer_protocol_from_model_id`
    /// 启发式补值，或在 fetch-models 时写入"拉取者协议"。
    fn ensure_ap_provider_models_protocol_column(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_provider_models)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "protocol" {
                return Ok(());
            }
        }
        if let Err(err) = conn.execute(
            "alter table ap_provider_models add column protocol text",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE ap_provider_models ADD COLUMN protocol failed; \
                 per-model protocol routing will be unavailable"
            );
        }
        Ok(())
    }

    /// 给 `ap_provider_models` 加 `owned_by` 列 (nullable)。存上游 `/v1/models`
    /// 返回的 `owned_by` 字段；缺省 NULL 表示该上游没返回此字段或老行未补值。
    fn ensure_ap_provider_models_owned_by_column(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(ap_provider_models)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == "owned_by" {
                return Ok(());
            }
        }
        if let Err(err) = conn.execute(
            "alter table ap_provider_models add column owned_by text",
            [],
        ) {
            tracing::warn!(
                error = %err,
                "ALTER TABLE ap_provider_models ADD COLUMN owned_by failed; \
                 upstream owned_by metadata will be unavailable"
            );
        }
        Ok(())
    }

    /// `cli_invocations` 的 4 个结果回传可观测性列（`idle_timeout_seconds`/
    /// `report_status`/`reported_at`/`report_error`）共用同一套老库升级套路：
    /// `pragma_table_info` 判断是否存在, 缺失则 ALTER。表名固定, 按
    /// `ensure_ap_backup_column` 的模式抽成单个按列名/定义入参的通用函数。
    fn ensure_cli_invocations_column(
        &self,
        conn: &Connection,
        name: &str,
        definition: &str,
    ) -> anyhow::Result<()> {
        let exists: bool = conn.query_row(
            "select count(*) > 0 from pragma_table_info('cli_invocations') where name = ?1",
            [name],
            |r| r.get(0),
        )?;
        if !exists {
            if let Err(err) = conn.execute(
                &format!("alter table cli_invocations add column {name} {definition}"),
                [],
            ) {
                tracing::warn!(
                    error = %err,
                    column = name,
                    "ALTER TABLE cli_invocations ADD COLUMN failed; \
                     result-report observability for this column will be unavailable"
                );
            }
        }
        Ok(())
    }

    /// 方案 B (PR 4): 把方案 A 之前的 `runs.stdout` / `runs.stderr` 两列 DROP 掉.
    /// 老库 (PR 1 之前) 还保留这两列, 而且很可能塞了数十 MB 的文本 (Vite dev
    /// server 之类), DROP 之后单行大小立即恢复正常. 启动期 migrate 调用一次,
    /// 幂等: 已 DROP 的库返回 false, 跳过 SQL.
    fn drop_runs_legacy_log_columns(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(runs)")?;
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for col in ["stdout", "stderr"] {
            if columns.iter().any(|c| c == col) {
                tracing::info!(
                    column = col,
                    "dropping legacy runs.{col} column (PR 4 migration)"
                );
                // ALTER TABLE ... DROP COLUMN 在 SQLite ≥ 3.35 原生支持.
                // 老版本 SQLite 会报语法错误, 这里降级为 warning 不阻断启动.
                if let Err(err) = conn.execute(&format!("alter table runs drop column {col}"), []) {
                    tracing::warn!(
                        column = col,
                        error = %err,
                        "DROP COLUMN failed (likely SQLite < 3.35); legacy column retained"
                    );
                }
            }
        }
        Ok(())
    }

    /// `runs.parsed` 是一个只写不读的死列（唯一携带它的 `RunResponse`
    /// 只在无人调用的遗留 `/api/commands/:id/run` 上返回，真正被前端/MCP
    /// 使用的 `RunRecord`/`ActionRunSnapshot` 都不带这个字段）。与
    /// `drop_runs_legacy_log_columns` 同一套模式：老库真实存在这一列时
    /// DROP 掉，新库因为 `MIGRATION_SQL` 仍然建出这一列（保留 DDL 作为
    /// 历史快照，不单独改），也会在这里被立刻 DROP。
    fn drop_runs_parsed_column(&self, conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(runs)")?;
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        if columns.iter().any(|c| c == "parsed") {
            tracing::info!("dropping dead runs.parsed column");
            if let Err(err) = conn.execute("alter table runs drop column parsed", []) {
                tracing::warn!(
                    error = %err,
                    "DROP COLUMN failed (likely SQLite < 3.35); parsed column retained"
                );
            }
        }
        Ok(())
    }

    pub fn insert_run(&self, run: &RunResponse) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn()?;
        // 方案 B (PR 4): insert 时不再写 stdout / stderr 列, 只占位空字符串.
        // DROP COLUMN 迁移跑完后这两列消失, 这里就不带列名了.
        conn.execute(
            "insert into runs (id, command_id, action_name, group_name, rendered_command, cwd, status, state, created_at, started_at, finished_at, updated_at) values (?1, ?2, null, null, ?3, ?4, ?5, ?6, ?7, ?7, ?7, ?7)",
            params![
                run.id,
                run.command_id,
                run.rendered_command,
                run.cwd.as_ref().map(|p| p.display().to_string()),
                run.status,
                if run.status == 0 { "exited" } else { "failed" },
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
        // PR 4: 不再写 stdout/stderr 列.
        conn.execute(
            "insert into runs (id, command_id, action_name, group_name, rendered_command, cwd, status, state, created_at, started_at, finished_at, updated_at, user_username) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?8, ?8, null, ?8, ?9)",
            params![
                run.id,
                run.command_id,
                action_name,
                group,
                run.rendered_command,
                run.cwd.as_ref().map(|p| p.display().to_string()),
                run.status,
                timestamp,
                user_username,
            ],
        )?;
        Ok(())
    }

    // ===== 日志拆分存储 (PR 1 / 方案 B) =====
    //
    // 下面这一组函数把 stdout/stderr 从 `runs` 表搬到独立的 `run_log_chunks`
    // 表, 按 (run_id, stream, seq) 切块存储; 元信息 (累计行数 / 字节数 /
    // 最后 N 行 tail) 走 `runs_log_meta` 单行表.
    //
    // PR 4 起旧的 `update_run_output` / `clear_run_logs` 函数彻底删除,
    // 写入侧只有 `append_run_log_chunk` (单 chunk INSERT) + `set_run_log_tail`
    // (tail 写入) + `finish_run` (不带 stdout/stderr 列的 terminal 行).

    /// 写入单个日志 chunk. `stream` 仅接受 "stdout" / "stderr", 其它值
    /// 直接返回错误, 避免脏数据进入 `(run_id, stream, seq)` 主键空间.
    /// meta 表通过 `INSERT ... ON CONFLICT DO UPDATE` 累加计数; 该函数
    /// 是 `spawn_blocking` 的目标, 内部用事务保证 chunk 行与 meta 行的
    /// 一致性, 即便中途 panic 也不会出现"有 chunk 无 meta"或反之.
    ///
    /// `on conflict do update` 兜底: rehydrate 场景下重新追写同一 seq
    /// 的 chunk 时, 该 SQL 不会失败, 而是覆盖已有内容, 避免主键冲突.
    ///
    /// 行级生产路径: `ActionRunManager::chunk_writer` worker 拉批后调
    /// 一次本方法写一个 chunk 行 + 累加 meta. reader (spawn_reader)
    /// 不再走 `replace_run_output` 整段覆盖, 改成逐行 fetch_add seq
    /// 再异步入队, 此方法是落库唯一入口. 配套测试:
    /// `append_run_log_chunk_inserts_and_accumulates_meta` /
    /// `_rejects_bad_stream` / `_overwrites_on_conflict`.
    pub fn append_run_log_chunk(
        &self,
        run_id: &str,
        stream: &str,
        seq: i64,
        content: &str,
        line_count: i64,
        byte_size: usize,
        // rfc3339 时间戳. 由调用方提供以保证与 `ActionRunEvent.created_at`
        // 共用同一份字面量 —— 历史分页 (`load_run_logs` /
        // `useLogPagination`) 拿 liveLogs.created_at 当 before_created_at
        // 游标, SQL 严格小于比较才不会把同一行又重复拉回来。
        created_at: &str,
    ) -> anyhow::Result<()> {
        if stream != "stdout" && stream != "stderr" {
            anyhow::bail!(
                "append_run_log_chunk: stream must be 'stdout' or 'stderr', got {stream:?}"
            );
        }
        let conn = self.conn()?;
        // 用 `BEGIN IMMEDIATE` 而非默认的 DEFERRED：这个事务先 SELECT
        // (`already_exists` 探测) 再 INSERT，如果用 DEFERRED，其他连接在
        // 本连接 SELECT 之后、INSERT 之前提交了写入，本连接的读快照就会
        // 过期，写入时立刻返回 `SQLITE_BUSY_SNAPSHOT`（表现为 "database
        // is locked"）——这种 busy 不会被 `busy_timeout` 重试（重试也没用，
        // 只有重开事务才能解决），因此高并发落库场景（如重启后 rehydrate
        // 快速回放历史日志导致大量并发 fallback 写）下会立刻报错并丢行。
        // IMMEDIATE 在事务开始时就抢写锁，冲突时是普通 `SQLITE_BUSY`，能
        // 正常走 `busy_timeout` 的等待重试。
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        // `run_log_chunks` 的 upsert 本身是幂等的 (相同 seq 重复写只是覆盖成
        // 相同内容), 但 `runs_log_meta` 的行数/字节数是累加语义, 不能对同一个
        // (run_id, stream, seq) 重复计数——否则 rehydrate 阶段把整个日志文件
        // 重新 drain 一遍 (为了统一新启动/重启后两条路径的 tail 逻辑) 会让
        // meta 计数虚高。这里先探测这一行是不是全新插入, 只有全新插入时才
        // 累加 meta, 已存在的行只覆盖 content。
        let already_exists: bool = tx.query_row(
            "select exists(select 1 from run_log_chunks where run_id = ?1 and stream = ?2 and seq = ?3)",
            params![run_id, stream, seq],
            |row| row.get(0),
        )?;
        tx.execute(
            "insert into run_log_chunks(run_id, stream, seq, content, line_count, byte_size, created_at)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             on conflict(run_id, stream, seq) do update set
                 content = excluded.content,
                 line_count = excluded.line_count,
                 byte_size = excluded.byte_size,
                 created_at = excluded.created_at",
            params![
                run_id,
                stream,
                seq,
                content,
                line_count,
                byte_size as i64,
                created_at,
            ],
        )?;
        if !already_exists {
            // meta 行: stream 选择性累加. 一次 SQL 同时处理 stdout / stderr 两条分支,
            // 避免在 Rust 里 if-else 分两次拼接. on conflict 时通过已存值 + 增量更新
            // 实现 "累加" 而非 "覆盖".
            tx.execute(
                "insert into runs_log_meta(
                     run_id,
                     stdout_line_total, stderr_line_total,
                     stdout_byte_total, stderr_byte_total,
                     updated_at
                 ) values (
                     ?1,
                     case when ?2 = 'stdout' then ?3 else 0 end,
                     case when ?2 = 'stderr' then ?3 else 0 end,
                     case when ?2 = 'stdout' then ?4 else 0 end,
                     case when ?2 = 'stderr' then ?4 else 0 end,
                     ?5
                 )
                 on conflict(run_id) do update set
                     stdout_line_total = runs_log_meta.stdout_line_total
                         + case when ?2 = 'stdout' then ?3 else 0 end,
                     stderr_line_total = runs_log_meta.stderr_line_total
                         + case when ?2 = 'stderr' then ?3 else 0 end,
                     stdout_byte_total = runs_log_meta.stdout_byte_total
                         + case when ?2 = 'stdout' then ?4 else 0 end,
                     stderr_byte_total = runs_log_meta.stderr_byte_total
                         + case when ?2 = 'stderr' then ?4 else 0 end,
                     updated_at = ?5",
                params![
                    run_id,
                    stream,
                    line_count,
                    byte_size as i64,
                    Utc::now().to_rfc3339(),
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 清空单个 run 在新表里的全部日志: 删 `run_log_chunks` 行 + 删
    /// `runs_log_meta` 行. 用事务保证两步要么都成功要么都不发生, 避免
    /// 出现"meta 行还在但 chunks 行被删"的不一致状态. 不动 `runs`
    /// 表本身, 因此正在运行的 run 调用后, 后续的 `append_run_log_chunk`
    /// 会从 seq=0 重新开始累计.
    pub fn clear_run_logs_v2(&self, run_id: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "delete from run_log_chunks where run_id = ?1",
            params![run_id],
        )?;
        tx.execute(
            "delete from runs_log_meta where run_id = ?1",
            params![run_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 方案 B (PR 4): `update_run_output` 的替代路径. 把内存中累积的
    /// 整段 stdout/stderr 按 `chunk_bytes` 阈值切块, 写入 `run_log_chunks`,
    /// 并把末尾片段同步到 `runs_log_meta.tail` 供 list 接口秒显示.
    ///
    /// 与 `append_run_log_chunk` 的关键区别:
    /// - `append_run_log_chunk` 按 `(run_id, stream, seq)` 累加, 适合
    ///   spawn_reader 阶段逐块追加新数据;
    /// - `replace_run_output` 是覆盖式写入, 对应旧 `update_run_output`
    ///   整段重写语义, 适用于 flush_run 把内存缓冲一次刷盘的场景.
    /// `clear_run_logs_v2` 先清掉旧 chunks, 再从头写入, 保证 seq 0..M
    /// 始终代表"当前 flush 时刻"的完整内容.
    /// 行级落库路径切到 spawn_reader → chunk_writer 之后, 整段覆盖
    /// 入口不再被生产代码调用. 保留实现以备回退 / debug 时手工
    /// rebuild 一个 run 的 chunks.
    #[allow(dead_code)]
    pub fn replace_run_output(
        &self,
        run_id: &str,
        stdout: &str,
        stderr: &str,
        tail_lines: usize,
        chunk_bytes: usize,
    ) -> anyhow::Result<()> {
        let chunk_bytes = chunk_bytes.max(1);
        let conn = self.conn()?;
        let tx = conn.unchecked_transaction()?;
        // 旧 chunks 全部清除; meta 行保留 (尾片段等下覆盖).
        tx.execute(
            "delete from run_log_chunks where run_id = ?1",
            params![run_id],
        )?;
        // 把 stdout / stderr 按字节阈值切块, 每块独立 INSERT. 行数按块内
        // 换行字符数估算 (空字符串视作 0 行). 这样 list 路径通过
        // `runs_log_meta` 累加的 total_lines 仍然准确.
        for (stream, content) in [("stdout", stdout), ("stderr", stderr)] {
            let bytes = content.as_bytes();
            if bytes.is_empty() {
                continue;
            }
            let mut seq: i64 = 0;
            let mut start = 0usize;
            while start < bytes.len() {
                let mut end = (start + chunk_bytes).min(bytes.len());
                // 切到字符边界, 避免多字节 UTF-8 切坏.
                while end < bytes.len() && !content.is_char_boundary(end) {
                    end -= 1;
                }
                let slice = &content[start..end];
                let line_count = slice.bytes().filter(|&b| b == b'\n').count() as i64;
                tx.execute(
                    "insert into run_log_chunks(run_id, stream, seq, content, line_count, byte_size, created_at)
                     values (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        run_id,
                        stream,
                        seq,
                        slice,
                        line_count,
                        (end - start) as i64,
                        Utc::now().to_rfc3339(),
                    ],
                )?;
                seq += 1;
                start = end;
            }
        }
        // meta 行: 用累计值覆盖. line_total = 行数, byte_total = 字节数,
        // tail = 末尾 `tail_lines` 行 (供 list 秒显示).
        let stdout_line_total = stdout.bytes().filter(|&b| b == b'\n').count() as i64;
        let stderr_line_total = stderr.bytes().filter(|&b| b == b'\n').count() as i64;
        let stdout_tail = last_n_lines(stdout, tail_lines);
        let stderr_tail = last_n_lines(stderr, tail_lines);
        tx.execute(
            "insert into runs_log_meta(
                 run_id, stdout_line_total, stderr_line_total,
                 stdout_byte_total, stderr_byte_total,
                 stdout_tail, stderr_tail, updated_at
             ) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             on conflict(run_id) do update set
                 stdout_line_total = excluded.stdout_line_total,
                 stderr_line_total = excluded.stderr_line_total,
                 stdout_byte_total = excluded.stdout_byte_total,
                 stderr_byte_total = excluded.stderr_byte_total,
                 stdout_tail = excluded.stdout_tail,
                 stderr_tail = excluded.stderr_tail,
                 updated_at = excluded.updated_at",
            params![
                run_id,
                stdout_line_total,
                stderr_line_total,
                stdout.len() as i64,
                stderr.len() as i64,
                stdout_tail,
                stderr_tail,
                Utc::now().to_rfc3339(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 加载指定 run 的日志分片. `before_created_at` 是可选的"上界游标" ——
    /// 严格小于比较保证"已通过 WS 实时推送看到的行" (前端用
    /// liveLogs.created_at 当作游标传入) 不会在历史分页里被重复返回。
    ///
    /// - `before_created_at`: Some 时, 取 created_at 严格小于它的行里
    ///   **最靠近游标** 的一页 (即紧挨着调用方已经看到的内容往前翻一页),
    ///   而不是该 run 最早的一页 —— 否则长时间运行的 run 每次向上滚动
    ///   都会跳回到日志开头, 而不是紧接着当前可见内容往前翻. 为此按
    ///   (created_at, seq) 降序取够 chunk_rows_limit 个 chunk 后再倒序
    ///   拼回时间正序, 取尾部 limit 行 (离游标最近的一批).
    ///   None 时从头开始 (即返回该 run 的最早历史) —— 用于 liveLogs 还
    ///   是空的边界情况 (还没收到任何实时行, 没有"已看到的内容"可对齐).
    /// - `limit`: 最多取 M 行 (>=1).
    ///
    /// SQL 用 chunk-level limit (chunk_rows_limit = max(limit*4, 200))
    /// 防止超大 run 全部 chunks 都拉进内存 —— 仅读够拼出 limit 行的
    /// chunks 即可. 行级 created_at 取 chunk 的 created_at, 同 chunk
    /// 内多行共享.
    ///
    /// 返回的 `total_lines` 来自 `runs_log_meta` 累计; `has_more` 在
    /// "实际拉到的 chunks 数量达到 chunk_rows_limit" 或"窗口内剩余行数
    /// 超过本页 limit" 时为 true (意味着游标以下还有更早的行没返回).
    pub fn load_run_logs(
        &self,
        run_id: &str,
        before_created_at: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<RunLogSlice> {
        let conn = self.conn()?;
        let (total, byte_total): (i64, i64) = conn
            .query_row(
                "select coalesce(stdout_line_total, 0) + coalesce(stderr_line_total, 0),
                        coalesce(stdout_byte_total, 0) + coalesce(stderr_byte_total, 0)
                 from runs_log_meta where run_id = ?1",
                params![run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap_or((0, 0));
        // 早退判据用 byte_total 而非 line_total: 历史上 line_count 曾按 chunk
        // content 里的 '\n' 计数, 而每条 content 是"不含换行的单行", 使
        // line_total 恒为 0 —— 若继续用它早退, 分页接口对所有流式 run 永远
        // 返回空. byte_total 始终按 content.len() 累加, 可靠反映"是否真有日志",
        // 也能让 line_count 修复前已落库的旧 run 继续翻出历史.
        if byte_total <= 0 {
            return Ok(RunLogSlice {
                run_id: run_id.to_string(),
                total_lines: 0,
                has_more: false,
                stdout_lines: Vec::new(),
                stderr_lines: Vec::new(),
            });
        }
        let limit_clamped = limit.max(1);
        // chunk_rows_limit 不能用 `limit_clamped * 4` 直接算, 因为 limit_clamped
        // 是 usize, 在测试里可能被传 usize::MAX 等大值, 乘法溢出后 as i64
        // 也只是得到一个错值. 这里用 saturating 限制上限到 i64::MAX 范围内.
        let chunk_rows_limit = (limit_clamped as i64).saturating_mul(4).max(200);

        // 有游标时 (Some) 需要"离游标最近的一页", 所以按 (created_at, seq)
        // **降序** 拉 chunk_rows_limit 个 chunk (离游标最近的先来), 之后
        // 在内存里 reverse 回时间正序. 没有游标时 (None) 语义是"从头开始",
        // 保持原来的升序 + 直接截头.
        // 用单独定义的 row 解析函数 + match 分支, 避免两条 query_map 调
        // 用各自的匿名 closure 被推导成不同类型.
        fn parse_chunk_row(
            row: &rusqlite::Row<'_>,
        ) -> rusqlite::Result<(String, i64, String, String)> {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        }
        // prepare 一个 statement, 根据 before_created_at 是否存在选用不同的
        // SQL 文本 —— query_map 借用的 Statement 必须在循环期间持续存活, 而
        // if let/match 分支里 prepare 会让 Statement 在分支结束时 drop, 借
        // 用失效. 所以 prepare 写在 match 外面, 只在 match 里挑 SQL.
        let has_cursor = before_created_at.is_some();
        let sql = match before_created_at {
            Some(_) => {
                "select stream, seq, content, created_at from run_log_chunks
                 where run_id = ?1 and created_at < ?2
                 order by created_at desc, seq desc
                 limit ?3"
            }
            None => {
                "select stream, seq, content, created_at from run_log_chunks
                 where run_id = ?1
                 order by created_at asc, seq asc
                 limit ?2"
            }
        };
        let mut stmt = conn.prepare(sql)?;
        let mut stmt = match before_created_at {
            Some(before) => {
                stmt.query_map(params![run_id, before, chunk_rows_limit], parse_chunk_row)?
            }
            None => stmt.query_map(params![run_id, chunk_rows_limit], parse_chunk_row)?,
        };

        // 一次扫描拼成 chunk 行流 (仍是 SQL 返回的顺序: 有游标时降序, 无
        // 游标时升序). MappedRows::next() 返回 Result<T, _>, 通过 take
        // 消费掉整个游标来模拟 while-let-Ok, 出错直接 `?` 冒泡.
        let mut chunk_rows: Vec<(String, i64, String, String)> = Vec::new();
        for row_result in (&mut stmt).take(usize::MAX) {
            chunk_rows.push(row_result?);
        }
        let chunk_count = chunk_rows.len();
        // 有游标时 SQL 是降序 (离游标最近的 chunk 排最前), reverse 回
        // 时间正序, 这样下面展开出的 all_lines 才是"该 run 全局升序"的
        // 一段连续窗口, 而不是把离游标最近的内容拼到最前面.
        if has_cursor {
            chunk_rows.reverse();
        }
        let mut all_lines: Vec<(String, i64, &'static str, String)> = Vec::new();
        for (stream, seq, content, created_at) in chunk_rows {
            let stream_ref: &'static str = match stream.as_str() {
                "stdout" => "stdout",
                _ => "stderr",
            };
            for line in content.lines() {
                all_lines.push((created_at.clone(), seq, stream_ref, line.to_string()));
            }
        }

        let total_built = all_lines.len();
        let take = total_built.min(limit_clamped);
        // 无游标 (从头读): 取窗口最前面的 `take` 行 (最早历史).
        // 有游标 (向上翻页): 取窗口最靠后的 `take` 行 —— 即离游标最近的
        // 一页, 而不是这个 chunk_rows_limit 窗口里最早的一页. 否则 pageSize
        // 远小于窗口总行数时, 翻页会一直卡在窗口最早的一小段, 永远碰不到
        // 紧挨游标的内容.
        let start = if has_cursor { total_built - take } else { 0 };
        let mut stdout_lines: Vec<RunLogLine> = Vec::new();
        let mut stderr_lines: Vec<RunLogLine> = Vec::new();
        for (created_at, seq, stream, line) in all_lines.into_iter().skip(start).take(take) {
            let entry = RunLogLine {
                seq,
                created_at,
                data: line,
            };
            match stream {
                "stdout" => stdout_lines.push(entry),
                _ => stderr_lines.push(entry),
            }
        }
        // has_more: 当拉到 chunk_rows_limit 个 chunks 时, 还可能存在更早
        // chunks (即更早 created_at 的行), 此时 has_more=true. 有游标时
        // 还要额外判断: 即便 chunk 数没有触及 chunk_rows_limit (即游标以下
        // 的 chunks 已经读全了), 但这批 chunks 展开出的行数超过本页 limit
        // 时, 窗口里离游标更远的那部分行还没返回, 同样需要 has_more=true.
        let has_more = chunk_count as i64 >= chunk_rows_limit || (has_cursor && total_built > take);
        Ok(RunLogSlice {
            run_id: run_id.to_string(),
            total_lines: total,
            has_more,
            stdout_lines,
            stderr_lines,
        })
    }
    /// 写入 / 覆盖 `runs_log_meta.tail` 字段. 在 run 结束时由
    /// `finish_persist_run` 调用一次 — 把内存里 stdout / stderr 缓冲的
    /// 最后 N 行写入 meta 行, 供 list 接口 `LEFT JOIN runs_log_meta` 时
    /// 秒显示末尾片段, 不用再回放 `run_log_chunks`.
    ///
    /// 设计上 PR 3 才会在 list 路径真正切到读 tail 字段; PR 2 期间该
    /// 函数被调用但消费侧暂未使用, 写入是冗余的 (但无害).
    ///
    /// PR 4 方案 B 起生产路径 (`replace_run_output` / `finish_run`) 直接
    /// 写入 `runs_log_meta.tail`, 此处独立 tail 写入 API 当前无生产调用点
    /// (仅测试用), 方法保留为 PR 3 list 路径切换时的兜底入口.
    #[allow(dead_code)]
    pub fn set_run_log_tail(
        &self,
        run_id: &str,
        stdout_tail: &str,
        stderr_tail: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "insert into runs_log_meta(
                 run_id, stdout_line_total, stderr_line_total,
                 stdout_byte_total, stderr_byte_total,
                 stdout_tail, stderr_tail, updated_at
             ) values (
                 ?1, 0, 0, 0, 0, ?2, ?3, ?4
             )
             on conflict(run_id) do update set
                 stdout_tail = excluded.stdout_tail,
                 stderr_tail = excluded.stderr_tail,
                 updated_at = excluded.updated_at",
            params![run_id, stdout_tail, stderr_tail, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// flush_run 周期同步的元数据写入路径. 与 `set_run_log_tail` 的差别:
    /// 这里把 stdout/stderr 的整段文本拿来算总行数/总字节数 + tail
    /// 末段, 一次性覆盖 `runs_log_meta`. chunks 子表由 spawn_reader
    /// 异步追加, 这里不碰, 避免和增量路径打架. `load_run_logs` 通过
    /// meta.total_lines 配合 chunk 顺序读分页, 行为保持一致.
    ///
    /// 当前阶段唯一调用点是 `action::flush_run`, 注释保留 dead_code
    /// 抑制直到 PR 4 切流之后再打开.
    pub fn update_run_output_meta(
        &self,
        run_id: &str,
        stdout: &str,
        stderr: &str,
        tail_lines: usize,
    ) -> anyhow::Result<()> {
        let stdout_line_total = stdout.bytes().filter(|&b| b == b'\n').count() as i64;
        let stderr_line_total = stderr.bytes().filter(|&b| b == b'\n').count() as i64;
        let stdout_tail = last_n_lines(stdout, tail_lines);
        let stderr_tail = last_n_lines(stderr, tail_lines);
        let conn = self.conn()?;
        conn.execute(
            "insert into runs_log_meta(
                 run_id, stdout_line_total, stderr_line_total,
                 stdout_byte_total, stderr_byte_total,
                 stdout_tail, stderr_tail, updated_at
             ) values (
                 ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
             )
             on conflict(run_id) do update set
                 stdout_line_total = excluded.stdout_line_total,
                 stderr_line_total = excluded.stderr_line_total,
                 stdout_byte_total = excluded.stdout_byte_total,
                 stderr_byte_total = excluded.stderr_byte_total,
                 stdout_tail = excluded.stdout_tail,
                 stderr_tail = excluded.stderr_tail,
                 updated_at = excluded.updated_at",
            params![
                run_id,
                stdout_line_total,
                stderr_line_total,
                stdout.len() as i64,
                stderr.len() as i64,
                stdout_tail,
                stderr_tail,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// 方案 B (PR 4): finish_run 不再写 stdout / stderr 列. 终端行的
    /// `stdout` / `stderr` 已经由 PR 2 阶段 `spawn_reader` 在 chunks 子表
    /// 落库完毕, 元信息 `runs_log_meta.tail` 也已写入. 该函数只更新元
    /// 数据 (status / state / parsed / finished_at), 不再触发整段 UPDATE,
    /// 单次写入字节数大幅下降. `RunResponse` 仍保留 stdout/stderr 字段
    /// 是因为动作执行期 spawn_waiter 在 spawn_reader 失败兜底时还会用
    /// 这两个字段构造 (例如 read_to_end 走完的整段), 但这里不再持久化.
    pub fn finish_run(
        &self,
        run: &RunResponse,
        state: &str,
        finished_at: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let timestamp = finished_at.to_rfc3339();
        let conn = self.conn()?;
        conn.execute(
            "update runs set status = ?2, state = ?3, finished_at = ?4, updated_at = ?4 where id = ?1",
            params![run.id, run.status, state, timestamp],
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
        // 方案 B (PR 3) 起 list 不再 trim — LEFT JOIN 后 stdout/stderr 已是
        // runs_log_meta.tail (固定 N 行). 参数保留仅为 API 兼容, PR 4 清理.
        _log_lines: usize,
    ) -> anyhow::Result<Vec<RunRecord>> {
        let command_ids: Option<Vec<String>> = None;
        self.list_runs_filtered(command_id, command_ids.as_deref(), limit, _log_lines)
    }

    pub fn list_runs_filtered(
        &self,
        command_id: Option<&str>,
        command_ids: Option<&[String]>,
        limit: i64,
        // 方案 B (PR 3) 起 list 不再 trim, 参数保留仅为 API 兼容.
        _log_lines: usize,
    ) -> anyhow::Result<Vec<RunRecord>> {
        let conn = self.conn()?;
        let mut records = Vec::new();
        // 方案 B (PR 4): 单表 SELECT, 不再 LEFT JOIN. 列顺序对应 map_run.
        // 末尾片段由调用方按需通过 load_run_logs 拉取.
        let base_columns = "r.id, r.command_id, r.action_name, r.group_name, r.rendered_command, r.cwd, r.status, r.state, r.created_at, r.started_at, r.finished_at, r.updated_at, r.user_username";
        if let Some(ids) = command_ids {
            if ids.is_empty() {
                return Ok(records);
            }
            let placeholders = std::iter::repeat("?")
                .take(ids.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "select {base} from runs r                  where r.command_id in ({placeholders}) order by r.started_at desc limit ?{n}",
                base = base_columns,
                placeholders = placeholders,
                n = ids.len() + 1,
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut bound_params: Vec<&dyn rusqlite::ToSql> =
                ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
            bound_params.push(&limit);
            // 方案 B (PR 3): LEFT JOIN 后 stdout / stderr 已是 runs_log_meta.tail
            // (固定 N 行, 默认 200), 不再 trim — list 接口调 log_lines=0 时若
            // 走 trim 会把 tail 清空.
            let rows = stmt.query_map(rusqlite::params_from_iter(bound_params), map_run)?;
            for row in rows {
                records.push(row?);
            }
        } else if let Some(command_id) = command_id {
            let mut stmt = conn.prepare(&format!(
                "select {base} from runs r                  where r.command_id = ?1 order by r.started_at desc limit ?2",
                base = base_columns
            ))?;
            let rows = stmt.query_map(params![command_id, limit], map_run)?;
            for row in rows {
                records.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(&format!(
                "select {base} from runs r                  order by r.started_at desc limit ?1",
                base = base_columns
            ))?;
            let rows = stmt.query_map(params![limit], map_run)?;
            for row in rows {
                records.push(row?);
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
        let mut stmt = conn.prepare(
            "select r.id, r.command_id, r.action_name, r.group_name, r.rendered_command,                     r.cwd, r.status, r.state, r.created_at, r.started_at,                     r.finished_at, r.updated_at, r.user_username              from runs r where r.id = ?1",
        )?;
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
    ///
    /// 方案 B (PR 1) 之后, 完整日志存储在 `run_log_chunks` 表, 元信息在
    /// `runs_log_meta` 表. 仅删 `runs` 会留下孤儿 (chunks/meta 行未被回收,
    /// 长期占用磁盘). 这里把三张表的删除放进一个事务, 先收集待删 id, 再
    /// 按 id 批量 DELETE chunks / meta, 最后 DELETE runs, 保证要么全删要么
    /// 全不删 (崩溃恢复时下次重试也是一致状态).
    pub fn delete_runs_older_than(&self, days: u32) -> anyhow::Result<usize> {
        let cutoff = (Utc::now() - chrono::Duration::days(days as i64)).to_rfc3339();
        let conn = self.conn()?;
        // 同 `append_run_log_chunk`：先 SELECT 再 DELETE，DEFERRED 事务下
        // 快照过期会直接报 "database is locked" 且不会被 busy_timeout 重
        // 试。IMMEDIATE 让冲突走正常的 busy 重试。
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;

        // 1) 先收集要删的 run_id. 用事务里的语句, 避免与并发写入打架 —
        //    即使中间有新的 INSERT, 也不会被这次清理误删 (cutoff 是固定值).
        let mut stmt = tx.prepare(
            "select id from runs where coalesce(finished_at, started_at, created_at) < ?1",
        )?;
        let ids: Vec<String> = stmt
            .query_map(params![cutoff], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        if ids.is_empty() {
            tx.commit()?;
            return Ok(0);
        }

        // 2) 批量 DELETE run_log_chunks. 用 `IN (?, ?, ...)` 走参数绑定避免
        //    拼接 SQL 注入. 注意 ids 数量上限是 runs 表的总行数, 即便万级
        //    SQLite 也撑得住; 真要更稳可以分批 999 一组 (SQLITE_MAX_VARIABLE_NUMBER
        //    默认 32766), 这里先不优化.
        let placeholders = std::iter::repeat("?")
            .take(ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let chunks_sql = format!("delete from run_log_chunks where run_id in ({placeholders})");
        let chunks_params: Vec<&dyn rusqlite::ToSql> =
            ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        tx.execute(&chunks_sql, rusqlite::params_from_iter(chunks_params))?;

        // 3) 批量 DELETE runs_log_meta.
        let meta_sql = format!("delete from runs_log_meta where run_id in ({placeholders})");
        let meta_params: Vec<&dyn rusqlite::ToSql> =
            ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        tx.execute(&meta_sql, rusqlite::params_from_iter(meta_params))?;

        // 4) DELETE runs (最后一步, 返回受影响行数).
        let deleted = tx.execute(
            "delete from runs where coalesce(finished_at, started_at, created_at) < ?1",
            params![cutoff],
        )?;

        tx.commit()?;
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

    // -----------------------------------------------------------------------
    // port_tunnels：端口 -> 动态域名映射
    // -----------------------------------------------------------------------

    fn map_port_tunnel(row: &rusqlite::Row<'_>) -> rusqlite::Result<PortTunnel> {
        Ok(PortTunnel {
            target_kind: row.get(0)?,
            target_id: row.get(1)?,
            port: row.get::<_, i64>(2)? as u16,
            subdomain: row.get(3)?,
            last_url: row.get(4)?,
            enabled: row.get::<_, i64>(5)? != 0,
            auto_start: row.get::<_, i64>(6)? != 0,
        })
    }

    /// 全部映射，供 `PortManager` 启动时装载 + 探测循环比对。
    pub fn list_all_port_tunnels(&self) -> anyhow::Result<Vec<PortTunnel>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select target_kind, target_id, port, subdomain, last_url, enabled, auto_start \
             from port_tunnels order by target_kind, target_id, port",
        )?;
        let rows = stmt.query_map([], Self::map_port_tunnel)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// 某目标的全部端口映射，供 `GET /api/port-tunnels` 初始渲染。
    pub fn list_port_tunnels_for_target(
        &self,
        target_kind: &str,
        target_id: &str,
    ) -> anyhow::Result<Vec<PortTunnel>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select target_kind, target_id, port, subdomain, last_url, enabled, auto_start \
             from port_tunnels where target_kind = ?1 and target_id = ?2 order by port",
        )?;
        let rows = stmt.query_map(params![target_kind, target_id], Self::map_port_tunnel)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_port_tunnel(
        &self,
        target_kind: &str,
        target_id: &str,
        port: u16,
    ) -> anyhow::Result<Option<PortTunnel>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select target_kind, target_id, port, subdomain, last_url, enabled, auto_start \
             from port_tunnels where target_kind = ?1 and target_id = ?2 and port = ?3",
        )?;
        let mut rows = stmt.query_map(
            params![target_kind, target_id, port as i64],
            Self::map_port_tunnel,
        )?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    /// 新增/更新一条端口映射。落库即视为 `enabled = 1`（用户显式配置了域名）。
    /// `subdomain = None` 表示随机分配。`auto_start` 是独立的"随目标启动自动拉起
    /// 隧道"开关，由调用方（编辑弹窗里的勾选框）显式传入。写入不覆盖 `last_url`
    /// （由隧道分配后单独更新）。
    pub fn upsert_port_tunnel(
        &self,
        target_kind: &str,
        target_id: &str,
        port: u16,
        subdomain: Option<&str>,
        auto_start: bool,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "insert into port_tunnels \
                (target_kind, target_id, port, subdomain, last_url, enabled, auto_start, created_at, updated_at) \
             values (?1, ?2, ?3, ?4, null, 1, ?5, ?6, ?6) \
             on conflict(target_kind, target_id, port) do update set \
                subdomain = excluded.subdomain, \
                enabled = 1, \
                auto_start = excluded.auto_start, \
                updated_at = excluded.updated_at",
            params![target_kind, target_id, port as i64, subdomain, auto_start as i64, now],
        )?;
        Ok(())
    }

    /// 记录隧道最近一次分配到的公网 URL。
    pub fn update_port_tunnel_url(
        &self,
        target_kind: &str,
        target_id: &str,
        port: u16,
        url: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update port_tunnels set last_url = ?4, updated_at = ?5 \
             where target_kind = ?1 and target_id = ?2 and port = ?3",
            params![target_kind, target_id, port as i64, url, now],
        )?;
        Ok(())
    }

    pub fn delete_port_tunnel(
        &self,
        target_kind: &str,
        target_id: &str,
        port: u16,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "delete from port_tunnels where target_kind = ?1 and target_id = ?2 and port = ?3",
            params![target_kind, target_id, port as i64],
        )?;
        Ok(())
    }
}

// -----------------------------------------------------------------------
// intranet_tunnels：内网穿透绑定历史（追加式，与 port_tunnels 弱关联）
// -----------------------------------------------------------------------

/// 绑定尝试的运行状态。落库为 snake_case 文本，供前端直接按值渲染徽章。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntranetTunnelStatus {
    /// lt 已 spawn，尚未解析到分配的 URL。
    Starting,
    /// 已拿到公网 URL，隧道可用。
    Running,
    /// 用户主动停止 / 目标消失 / lt 进程异常退出。
    Stopped,
    /// lt 未安装 / spawn 失败等。
    Error,
}

impl IntranetTunnelStatus {
    /// 未识别的旧值兜底为 `Starting`（与建表 `default 'starting'` 保持一致），
    /// 不应该发生，但避免因为脏数据 panic。
    fn from_db_str(value: &str) -> Self {
        match value {
            "running" => IntranetTunnelStatus::Running,
            "stopped" => IntranetTunnelStatus::Stopped,
            "error" => IntranetTunnelStatus::Error,
            _ => IntranetTunnelStatus::Starting,
        }
    }
}

/// 一条内网穿透绑定历史行。
#[derive(Debug, Clone, Serialize)]
pub struct IntranetTunnelRecord {
    pub id: String,
    pub binding_key: String,
    pub source: String,
    pub provider: String,
    pub target_kind: Option<String>,
    pub target_id: Option<String>,
    pub name: String,
    pub forward_host: String,
    pub port: u16,
    pub subdomain: Option<String>,
    pub lt_host: Option<String>,
    pub auto_start: bool,
    pub status: IntranetTunnelStatus,
    pub last_url: Option<String>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// `open_intranet_tunnel_attempt` 的输入。不含 `id`：主键由该方法内部生成，
/// 因为"是否真的要新增一行"要等查完最新一行的状态才能决定，调用方拿不到
/// 提前分配 id 的意义。
pub struct NewIntranetTunnel<'a> {
    pub source: &'a str,
    pub provider: &'a str,
    pub target_kind: Option<&'a str>,
    pub target_id: Option<&'a str>,
    pub name: &'a str,
    pub forward_host: &'a str,
    pub port: u16,
    pub subdomain: Option<&'a str>,
    pub lt_host: Option<&'a str>,
    pub auto_start: bool,
    pub binding_key: &'a str,
}

impl Database {
    fn map_intranet_tunnel(row: &rusqlite::Row<'_>) -> rusqlite::Result<IntranetTunnelRecord> {
        let status: String = row.get(12)?;
        let created_at_str: String = row.get(15)?;
        let updated_at_str: String = row.get(16)?;
        Ok(IntranetTunnelRecord {
            id: row.get(0)?,
            binding_key: row.get(1)?,
            source: row.get(2)?,
            provider: row.get(3)?,
            target_kind: row.get(4)?,
            target_id: row.get(5)?,
            name: row.get(6)?,
            forward_host: row.get(7)?,
            port: row.get::<_, i64>(8)? as u16,
            subdomain: row.get(9)?,
            lt_host: row.get(10)?,
            auto_start: row.get::<_, i64>(11)? != 0,
            status: IntranetTunnelStatus::from_db_str(&status),
            last_url: row.get(13)?,
            error: row.get(14)?,
            created_at: parse_datetime(&created_at_str),
            updated_at: parse_datetime(&updated_at_str),
        })
    }

    /// 全部历史行，供「内网穿透」面板列表使用；前端自行做 Tab/字段筛选。
    pub fn list_intranet_tunnels(&self) -> anyhow::Result<Vec<IntranetTunnelRecord>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select id, binding_key, source, provider, target_kind, target_id, name, \
             forward_host, port, subdomain, lt_host, auto_start, status, last_url, error, \
             created_at, updated_at \
             from intranet_tunnels order by created_at desc",
        )?;
        let rows = stmt.query_map([], Self::map_intranet_tunnel)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_intranet_tunnel(&self, id: &str) -> anyhow::Result<Option<IntranetTunnelRecord>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select id, binding_key, source, provider, target_kind, target_id, name, \
             forward_host, port, subdomain, lt_host, auto_start, status, last_url, error, \
             created_at, updated_at \
             from intranet_tunnels where id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], Self::map_intranet_tunnel)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    /// 若该 binding_key 最新一行仍处于非终态（starting/running/error）则视为
    /// 同一次绑定尝试的延续，直接返回该行（不新增行）；只有最新行是 'stopped'
    /// 或该 binding_key 尚无记录时才真正 INSERT 新行。避免探测循环的自愈重试
    /// （lt 未安装时每 tick 都会重新尝试 spawn）刷屏历史表。
    pub fn open_intranet_tunnel_attempt(
        &self,
        new: NewIntranetTunnel<'_>,
    ) -> anyhow::Result<IntranetTunnelRecord> {
        let conn = self.conn()?;
        {
            let mut stmt = conn.prepare(
                "select id, binding_key, source, provider, target_kind, target_id, name, \
                 forward_host, port, subdomain, lt_host, auto_start, status, last_url, error, \
                 created_at, updated_at \
                 from intranet_tunnels where binding_key = ?1 order by created_at desc limit 1",
            )?;
            let mut rows = stmt.query_map(params![new.binding_key], Self::map_intranet_tunnel)?;
            if let Some(row) = rows.next() {
                let existing = row?;
                if existing.status != IntranetTunnelStatus::Stopped {
                    return Ok(existing);
                }
            }
        }
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "insert into intranet_tunnels \
                (id, binding_key, source, provider, target_kind, target_id, name, \
                 forward_host, port, subdomain, lt_host, auto_start, status, last_url, error, \
                 created_at, updated_at) \
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'starting', null, null, ?13, ?13)",
            params![
                id,
                new.binding_key,
                new.source,
                new.provider,
                new.target_kind,
                new.target_id,
                new.name,
                new.forward_host,
                new.port as i64,
                new.subdomain,
                new.lt_host,
                new.auto_start as i64,
                now,
            ],
        )?;
        drop(conn);
        self.get_intranet_tunnel(&id)?
            .ok_or_else(|| anyhow::anyhow!("intranet_tunnels row missing right after insert"))
    }

    // 按 binding_key 更新"该 binding_key 最新一行"，供 PortManager 的 hook 使用
    // （PortManager 内部按 target_kind/target_id/port 寻址，不持有历史行 id）。

    pub fn mark_intranet_tunnel_active_by_key(
        &self,
        binding_key: &str,
        url: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update intranet_tunnels set status = 'running', last_url = ?2, error = null, \
             updated_at = ?3 \
             where id = (select id from intranet_tunnels where binding_key = ?1 \
                         order by created_at desc limit 1)",
            params![binding_key, url, now],
        )?;
        Ok(())
    }

    pub fn mark_intranet_tunnel_error_by_key(
        &self,
        binding_key: &str,
        error: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update intranet_tunnels set status = 'error', error = ?2, updated_at = ?3 \
             where id = (select id from intranet_tunnels where binding_key = ?1 \
                         order by created_at desc limit 1)",
            params![binding_key, error, now],
        )?;
        Ok(())
    }

    pub fn mark_intranet_tunnel_stopped_by_key(&self, binding_key: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update intranet_tunnels set status = 'stopped', updated_at = ?2 \
             where id = (select id from intranet_tunnels where binding_key = ?1 \
                         order by created_at desc limit 1)",
            params![binding_key, now],
        )?;
        Ok(())
    }

    // 手动来源专用：manager 直接持有 row id，不需要按 binding_key 反查最新行。

    pub fn mark_intranet_tunnel_active(&self, id: &str, url: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update intranet_tunnels set status = 'running', last_url = ?2, error = null, \
             updated_at = ?3 where id = ?1",
            params![id, url, now],
        )?;
        Ok(())
    }

    pub fn mark_intranet_tunnel_error(&self, id: &str, error: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update intranet_tunnels set status = 'error', error = ?2, updated_at = ?3 \
             where id = ?1",
            params![id, error, now],
        )?;
        Ok(())
    }

    pub fn mark_intranet_tunnel_stopped(&self, id: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update intranet_tunnels set status = 'stopped', updated_at = ?2 where id = ?1",
            params![id, now],
        )?;
        Ok(())
    }

    /// 编辑手动隧道的静态字段（名称/转发地址/端口/子域名前缀/自动启动）。
    /// 只订正这一行的展示配置，不触碰 `status`/`last_url`——不会影响正在跑的
    /// lt 子进程，调用方（`update_intranet_tunnel` handler）已经把「运行中/
    /// 启动中禁止编辑」的限制挡在前面了。
    pub fn update_intranet_tunnel_fields(
        &self,
        id: &str,
        name: &str,
        forward_host: &str,
        port: u16,
        subdomain: Option<&str>,
        auto_start: bool,
    ) -> anyhow::Result<()> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update intranet_tunnels set name = ?2, forward_host = ?3, port = ?4, \
             subdomain = ?5, auto_start = ?6, updated_at = ?7 where id = ?1",
            params![
                id,
                name,
                forward_host,
                port as i64,
                subdomain,
                auto_start as i64,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn delete_intranet_tunnel(&self, id: &str) -> anyhow::Result<()> {
        let conn = self.conn()?;
        conn.execute("delete from intranet_tunnels where id = ?1", params![id])?;
        Ok(())
    }

    /// 启动期调用：把所有仍是 'starting'/'running' 的历史行清成 'stopped'
    /// （重启后旧 lt 子进程必然已退出）。与 `runs` 表的 `reconcile_running_runs`
    /// 同一模式：进程重启即视为旧任务失联，直接判定终态，不做存活探测。
    pub fn reconcile_stale_intranet_tunnels(&self) -> anyhow::Result<usize> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339();
        let updated = conn.execute(
            "update intranet_tunnels set status = 'stopped', updated_at = ?1 \
             where status in ('starting', 'running')",
            params![now],
        )?;
        Ok(updated)
    }

    /// 取 source='manual' 且 auto_start=1 的每个 binding_key 最新一行
    /// （GROUP BY binding_key HAVING max(created_at)，避免同一逻辑隧道的
    /// 历史行被重复拉起）。
    pub fn list_auto_start_intranet_tunnels(&self) -> anyhow::Result<Vec<IntranetTunnelRecord>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "select t.id, t.binding_key, t.source, t.provider, t.target_kind, t.target_id, \
             t.name, t.forward_host, t.port, t.subdomain, t.lt_host, t.auto_start, t.status, \
             t.last_url, t.error, t.created_at, t.updated_at \
             from intranet_tunnels t \
             inner join ( \
                 select binding_key, max(created_at) as max_created_at \
                 from intranet_tunnels \
                 where source = 'manual' and auto_start = 1 \
                 group by binding_key \
             ) latest on latest.binding_key = t.binding_key \
                       and latest.max_created_at = t.created_at \
             where t.source = 'manual' and t.auto_start = 1",
        )?;
        let rows = stmt.query_map([], Self::map_intranet_tunnel)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

/// 方案 B (PR 4): map_run 改为单表 `runs` 版本, 不再 LEFT JOIN.
/// 末尾片段由调用方按需通过 `Database::load_run_logs` 拉取 (分页),
/// RunRecord 只承载元信息 (id / command_id / action_name / exit_code /
/// started_at 等). 这样 list / get 返回的 record 不再冗余带日志,
/// 单行体积可控.
fn map_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRecord> {
    // 列顺序见 list_runs_filtered / get_run 的 SELECT. 老库 (DROP COLUMN 之前)
    // 仍有 stdout / stderr 列, 但 migrate() 在打开 DB 时先做 DROP COLUMN,
    // 之后 SELECT 拿到的就是新表结构, 列索引从这里开始是 PR 4 之后的稳定态.
    let state: String = row.get(7)?;
    let created_at_str: String = row.get(8)?;
    let started_at_str: String = row.get(9)?;
    let finished_at_str: Option<String> = row.get(10)?;
    let updated_at_str: String = row.get(11)?;
    let user_username: Option<String> = row.get(12)?;
    Ok(RunRecord {
        id: row.get(0)?,
        command_id: row.get(1)?,
        action_name: row.get(2)?,
        group: row.get(3)?,
        rendered_command: row.get(4)?,
        cwd: row.get(5)?,
        status: row.get(6)?,
        state,
        created_at: parse_datetime(&created_at_str),
        started_at: parse_datetime(&started_at_str),
        finished_at: finished_at_str.map(|value| parse_datetime(&value)),
        updated_at: parse_datetime(&updated_at_str),
        user_username,
    })
}

// 方案 B (PR 4): trim_logs + take_last_lines 删除. RunRecord 不再带 stdout/stderr,
// list/get 也已经不再 trim (PR 3 起就走 LEFT JOIN tail, 现在彻底单表).

/// 取字符串末尾 N 行 (`\n` 分隔). 行数不足时返回原串; 末尾无换行
/// 也按完整行处理. 用于 `replace_run_output` 的 tail 字段填充.
fn last_n_lines(content: &str, n: usize) -> String {
    if n == 0 || content.is_empty() {
        return String::new();
    }
    let mut lines: Vec<&str> = content.split('\n').collect();
    // 末尾 split 出的空串 (源串以 \n 结尾) 直接丢弃.
    if lines.last().map(|s| s.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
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
