//! Agent 配置文件管理。
//!
//! 每个 agent 可有 1 个或多个"配置文件"，role + format 标识。`content` 字段
//! 存原始字符串（含 `{{...}}` 占位符），由 `render` 替换为最终内容后写到
//! agent 的本地配置目录。
//!
//! 本文件的公开 API（[`list_configs`] / [`get_config`] / [`upsert_config`] /
//! [`render`] / [`hash_content`]）将在后续任务（HTTP API、Binding 一键切换、
//! 备份恢复）中接入生产路径；当前仅单元测试引用，每个函数单独标
//! `#[allow(dead_code)]` 以抑制 rustc 噪声。

use crate::db::Database;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    pub id: String,
    pub agent_id: String,
    pub role: String,
    pub format: ConfigFormat,
    pub content: String,
    pub content_hash: String,
    pub version: i64,
    pub updated_at: String,
    /// True iff content was last touched by a user / apply / restore path
    /// (i.e. NOT the pristine seed produced by `seed_builtin_configs`).
    /// Once flipped to true, `seed_builtin_configs` will never overwrite
    /// the row again. Wire payload from older clients may omit this field;
    /// `#[serde(default)]` keeps backward compat by deserializing to `false`.
    #[serde(default)]
    pub is_user_baseline: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ConfigFormat {
    Json,
    Toml,
}

impl ConfigFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Toml => "toml",
        }
    }
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s {
            "json" => Ok(Self::Json),
            "toml" => Ok(Self::Toml),
            other => Err(anyhow::anyhow!("unknown format: {other}")),
        }
    }
}

/// 对配置内容算 SHA-256，返回 `sha256:<hex>` 形式（用于 diff 检测 + 备份去重）。
pub fn hash_content(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("sha256:{:x}", hasher.finalize())
}

/// 落盘前对 content 做格式校验 / 兜底。
///
/// JSON 文件绝不允许写出 0 字节或纯空白 —— 下游消费者（Claude Code /
/// Codex CLI / Gemini CLI / Hermes 等）把空文件当成"非法 JSON"会直接报错
/// 启动失败。这里把"空白 / 空串"统一替换为 `"{}"`，保证磁盘上始终是合法
/// 的 JSON 文档（即使内容是占位空 object）。
///
/// TOML 不做兜底：codex 官方默认 `config.toml` 本来就是空字符串，强行改写
/// 会污染既有行为。
///
/// 其它格式也不做改动 —— 当前 builtin 表只有 JSON / TOML 两类。
pub fn sanitize_content_for_disk(format: &ConfigFormat, content: &str) -> String {
    match format {
        ConfigFormat::Json if content.trim().is_empty() => "{}".to_string(),
        _ => content.to_string(),
    }
}

// --- helpers ---

/// 从 `ap_agent_configs` 行解码 `AgentConfig`，集中处理 9 字段映射和
/// `ConfigFormat::parse` 错误转换。SELECT 列必须包含 `is_user_baseline`。
fn map_agent_config(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentConfig> {
    let format: String = row.get(3)?;
    let format = ConfigFormat::parse(&format).map_err(|e| {
        let msg = format!("invalid format in ap_agent_configs row: {e}");
        rusqlite::Error::ToSqlConversionFailure(msg.into())
    })?;
    Ok(AgentConfig {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        role: row.get(2)?,
        format,
        content: row.get(4)?,
        content_hash: row.get(5)?,
        version: row.get(6)?,
        updated_at: row.get(7)?,
        is_user_baseline: {
            let v: i64 = row.get(8)?;
            v != 0
        },
    })
}

// Wired in Task 11: HTTP API layer (list endpoint).
#[allow(dead_code)]
pub fn list_configs(db: &Database, agent_id: &str) -> anyhow::Result<Vec<AgentConfig>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, role, format, content, content_hash, version, updated_at, is_user_baseline \
         from ap_agent_configs where agent_id = ?1 order by role asc",
    )?;
    let rows = stmt.query_map([agent_id], map_agent_config)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

// Wired in Task 11: HTTP API layer (single-config lookup).
#[allow(dead_code)]
pub fn get_config(db: &Database, agent_id: &str, role: &str) -> anyhow::Result<AgentConfig> {
    let conn = db.conn()?;
    conn.query_row(
        "select id, agent_id, role, format, content, content_hash, version, updated_at, is_user_baseline \
         from ap_agent_configs where agent_id = ?1 and role = ?2",
        [agent_id, role],
        map_agent_config,
    )
    .map_err(Into::into)
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertConfig {
    pub role: String,
    pub format: String,
    pub content: String,
    pub expected_version: Option<i64>,
}

// Wired in Task 9: Binding apply path (and Task 11: HTTP API editor).
//
// `write_to_disk` 控制是否在 DB 写入成功后，把 `req.content` 落到 builtin 路径
// 对应的磁盘配置文件（如 `~/.claude/settings.json`）。设计动机：
// - `api::update_agent_config` (PUT /configs/:role) 传 `true`：用户在设置面板里
//   改的「全局配置」要同时落 DB + 磁盘，使设置面板成为该 agent 的全局配置界面。
// - `apply_binding` / `multi_user_apply` / `preview` / `backups::restore_backup` 等
//   自身已处理落盘的路径传 `false`，避免「落盘二次副作用」。
// - custom agent / 未注册 role 不命中 builtin 路径表 → 静默跳过落盘。
//
// 失败语义：DB 写入成功后磁盘写入失败时，**回滚 DB**（DELETE 新行 / UPDATE 回到
// 旧 content / version），让 DB 不留「version 已 bump 但磁盘未更新」的不一致。
// 返回 Err 时错误信息含 "disk write failed" 以便前端 toast 区分。
// spec: agents-refresh-seed-configs/config-edit-persistence § Disk write failure
#[allow(dead_code)]
pub fn upsert_config(
    db: &Database,
    agent_id: &str,
    req: UpsertConfig,
    write_to_disk: bool,
) -> anyhow::Result<AgentConfig> {
    let format = ConfigFormat::parse(&req.format)?;
    let content_hash = hash_content(&req.content);
    let now = chrono::Utc::now().to_rfc3339();
    let conn = db.conn()?;

    // 读出旧值以便回滚 —— UPDATE 路径要还原到 (content, format, version, is_user_baseline)
    // 四元组, INSERT 路径在失败时直接 DELETE 新行。
    let existing: Option<(String, i64, String, String, bool)> = conn
        .query_row(
            "select id, version, content, format, is_user_baseline \
             from ap_agent_configs where agent_id = ?1 and role = ?2",
            [agent_id, &req.role],
            |r| {
                let baseline: i64 = r.get(4)?;
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, baseline != 0))
            },
        )
        .ok();

    let new_id: String = match existing.as_ref() {
        Some((id, _, _, _, _)) => id.clone(),
        None => Uuid::new_v4().to_string(),
    };

    match &existing {
        Some((id, version, _, _, _)) => {
            if let Some(expected) = req.expected_version {
                if expected != *version {
                    anyhow::bail!("version conflict: expected {expected}, current {version}");
                }
            }
            let new_version = version + 1;
            // 任何 upsert 路径（编辑器保存 / apply / restore）都把 flag 翻 1。
            // 「最近一次写入发生过」的标记,与 seed 默认区分开。
            conn.execute(
                "update ap_agent_configs \
                 set format = ?1, content = ?2, content_hash = ?3, version = ?4, \
                     updated_at = ?5, is_user_baseline = 1 \
                 where id = ?6",
                rusqlite::params![
                    format.as_str(),
                    req.content,
                    content_hash,
                    new_version,
                    now,
                    id
                ],
            )?;
        }
        None => {
            conn.execute(
                "insert into ap_agent_configs \
                 (id, agent_id, role, format, content, content_hash, version, updated_at, is_user_baseline) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, 1)",
                rusqlite::params![
                    new_id.clone(),
                    agent_id,
                    &req.role,
                    format.as_str(),
                    req.content,
                    content_hash,
                    now
                ],
            )?;
        }
    }

    // DB 写入成功后再尝试落盘 —— 失败时回滚 DB（保留旧的 content / version /
    // is_user_baseline），让 DB 与磁盘保持一致。注意:回滚路径必须把 flag
    // 还原成失败前的值,不能写 1 —— 否则「磁盘写失败」反而把"未基线化"的行
    // 误标成"用户基线",污染 Step 2 的 merge 决策。
    if write_to_disk {
        if let Err(err) =
            write_config_to_disk_if_builtin(agent_id, &req.role, &format, &req.content)
        {
            tracing::warn!(
                agent_id,
                role = %req.role,
                error = %err,
                "disk write failed; rolling back DB change"
            );
            let conn = db.conn()?;
            match &existing {
                Some((id, version, content, prev_format, prev_baseline)) => {
                    conn.execute(
                        "update ap_agent_configs \
                         set format = ?1, content = ?2, content_hash = ?3, version = ?4, \
                             updated_at = ?5, is_user_baseline = ?6 \
                         where id = ?7",
                        rusqlite::params![
                            prev_format,
                            content,
                            hash_content(content),
                            version,
                            now,
                            if *prev_baseline { 1i64 } else { 0i64 },
                            id
                        ],
                    )?;
                }
                None => {
                    // INSERT 的新行 → 直接删
                    conn.execute("delete from ap_agent_configs where id = ?1", [&new_id])?;
                }
            }
            anyhow::bail!("disk write failed: {err}");
        }
    }

    get_config(db, agent_id, &req.role)
}

/// 若 (agent_id, role) 命中 builtin 路径表，把 content 写到对应磁盘文件。
/// 未命中（custom agent / 未注册 role）静默返回 `Ok(())` —— custom 不落盘。
///
/// 父目录若不存在会自动创建（`mkdir -p`）。
///
/// `format` 用于 [`sanitize_content_for_disk`] 兜底：JSON 文件不会写出
/// 空白内容（统一写 `"{}"`），避免下游 CLI 启动失败。
pub fn write_config_to_disk_if_builtin(
    agent_id: &str,
    role: &str,
    format: &ConfigFormat,
    content: &str,
) -> anyhow::Result<()> {
    let Some(path) = crate::agent_provider::bindings::target_path_for(agent_id, role) else {
        return Ok(());
    };
    let p = std::path::Path::new(&path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let payload = sanitize_content_for_disk(format, content);
    std::fs::write(p, payload.as_bytes())?;
    Ok(())
}

/// 把 content 中的 `{{KEY}}` 占位符替换为 ctx 中的值；缺失 KEY 保留原样。
/// 单次 char 迭代：扫到 `{{` 后开始收 key，遇到 `}}` 结束。
// Wired in Task 9: Binding apply (render before write), Task 8: backup, Task 11: API preview.
#[allow(dead_code)]
pub fn render(content: &str, ctx: &std::collections::HashMap<&str, &str>) -> String {
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' && chars.peek() == Some(&'{') {
            chars.next(); // consume second '{'
            let mut key = String::new();
            while let Some(&nc) = chars.peek() {
                if nc == '}' {
                    chars.next();
                    if chars.peek() == Some(&'}') {
                        chars.next();
                        break;
                    } else {
                        // 单 '}' 视为 key 的一部分继续收
                        key.push('}');
                        continue;
                    }
                }
                key.push(nc);
                chars.next();
            }
            let trimmed = key.trim();
            if let Some(v) = ctx.get(trimmed) {
                out.push_str(v);
            } else {
                out.push_str("{{");
                out.push_str(&key);
                out.push_str("}}");
            }
        } else {
            out.push(c);
        }
    }
    out
}
