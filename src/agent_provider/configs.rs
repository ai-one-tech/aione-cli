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

// --- helpers ---

/// 从 `ap_agent_configs` 行解码 `AgentConfig`，集中处理 8 字段映射和
/// `ConfigFormat::parse` 错误转换。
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
    })
}

// Wired in Task 11: HTTP API layer (list endpoint).
#[allow(dead_code)]
pub fn list_configs(db: &Database, agent_id: &str) -> anyhow::Result<Vec<AgentConfig>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, role, format, content, content_hash, version, updated_at \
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
        "select id, agent_id, role, format, content, content_hash, version, updated_at \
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
#[allow(dead_code)]
pub fn upsert_config(db: &Database, agent_id: &str, req: UpsertConfig) -> anyhow::Result<AgentConfig> {
    let format = ConfigFormat::parse(&req.format)?;
    let content_hash = hash_content(&req.content);
    let now = chrono::Utc::now().to_rfc3339();
    let conn = db.conn()?;

    let existing: Option<(String, i64)> = conn
        .query_row(
            "select id, version from ap_agent_configs where agent_id = ?1 and role = ?2",
            [agent_id, &req.role],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();

    match existing {
        Some((id, version)) => {
            if let Some(expected) = req.expected_version {
                if expected != version {
                    anyhow::bail!("version conflict: expected {expected}, current {version}");
                }
            }
            let new_version = version + 1;
            conn.execute(
                "update ap_agent_configs set format = ?1, content = ?2, content_hash = ?3, version = ?4, updated_at = ?5 \
                 where id = ?6",
                rusqlite::params![format.as_str(), req.content, content_hash, new_version, now, id],
            )?;
        }
        None => {
            let new_id = Uuid::new_v4().to_string();
            conn.execute(
                "insert into ap_agent_configs (id, agent_id, role, format, content, content_hash, version, updated_at) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
                rusqlite::params![new_id, agent_id, req.role, format.as_str(), req.content, content_hash, now],
            )?;
        }
    }
    get_config(db, agent_id, &req.role)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        (dir, db)
    }

    #[test]
    fn hash_is_deterministic_and_prefixed() {
        let h1 = hash_content("hello");
        let h2 = hash_content("hello");
        assert_eq!(h1, h2);
        assert!(h1.starts_with("sha256:"));
        let diff = hash_content("world");
        assert_ne!(h1, diff);
    }

    #[test]
    fn render_replaces_known_keys_and_keeps_unknown() {
        let mut ctx = std::collections::HashMap::new();
        ctx.insert("BASE_URL", "https://x.com/v1");
        ctx.insert("MODEL", "gpt-4o");
        let tpl = r#"{"base_url":"{{BASE_URL}}","model":"{{MODEL}}","missing":"{{MISSING}}"}"#;
        let out = render(tpl, &ctx);
        assert!(out.contains("https://x.com/v1"));
        assert!(out.contains("gpt-4o"));
        assert!(out.contains("{{MISSING}}")); // 缺失保留
    }

    #[test]
    fn render_handles_adjacent_placeholders() {
        let mut ctx = std::collections::HashMap::new();
        ctx.insert("A", "X");
        ctx.insert("B", "Y");
        assert_eq!(render("{{A}}{{B}}", &ctx), "XY");
    }

    #[test]
    fn upsert_then_update_increments_version() {
        let (_d, db) = test_db();
        // 先建一个 agent
        crate::agent_provider::agents::sync_registry_to_db(&db).unwrap();
        let c1 = upsert_config(
            &db,
            "claude-code",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: "{\"k\":\"v1\"}".into(),
                expected_version: None,
            },
        )
        .unwrap();
        assert_eq!(c1.version, 1);

        let c2 = upsert_config(
            &db,
            "claude-code",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: "{\"k\":\"v2\"}".into(),
                expected_version: Some(1),
            },
        )
        .unwrap();
        assert_eq!(c2.version, 2);
        assert_eq!(c2.content, "{\"k\":\"v2\"}");

        // expected_version 不匹配 → 失败
        let err = upsert_config(
            &db,
            "claude-code",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: "x".into(),
                expected_version: Some(99),
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("version conflict"));
    }
}
