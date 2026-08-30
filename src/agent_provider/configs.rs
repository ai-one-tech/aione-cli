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

    // 读出旧值以便回滚 —— UPDATE 路径要还原到 (content, format, version) 三元组，
    // INSERT 路径在失败时直接 DELETE 新行。
    let existing: Option<(String, i64, String, String)> = conn
        .query_row(
            "select id, version, content, format from ap_agent_configs where agent_id = ?1 and role = ?2",
            [agent_id, &req.role],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok();

    let new_id: String = match existing.as_ref() {
        Some((id, _, _, _)) => id.clone(),
        None => Uuid::new_v4().to_string(),
    };

    match &existing {
        Some((id, version, _, _)) => {
            if let Some(expected) = req.expected_version {
                if expected != *version {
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
            conn.execute(
                "insert into ap_agent_configs (id, agent_id, role, format, content, content_hash, version, updated_at) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
                rusqlite::params![new_id.clone(), agent_id, &req.role, format.as_str(), req.content, content_hash, now],
            )?;
        }
    }

    // DB 写入成功后再尝试落盘 —— 失败时回滚 DB（保留旧的 content / version），
    // 让 DB 与磁盘保持一致。
    if write_to_disk {
        if let Err(err) = write_config_to_disk_if_builtin(agent_id, &req.role, &req.content) {
            tracing::warn!(
                agent_id,
                role = %req.role,
                error = %err,
                "disk write failed; rolling back DB change"
            );
            let conn = db.conn()?;
            match &existing {
                Some((id, version, content, prev_format)) => {
                    conn.execute(
                        "update ap_agent_configs set format = ?1, content = ?2, content_hash = ?3, version = ?4, updated_at = ?5 \
                         where id = ?6",
                        rusqlite::params![prev_format, content, hash_content(content), version, now, id],
                    )?;
                }
                None => {
                    // INSERT 的新行 → 直接删
                    conn.execute(
                        "delete from ap_agent_configs where id = ?1",
                        [&new_id],
                    )?;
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
pub fn write_config_to_disk_if_builtin(
    agent_id: &str,
    role: &str,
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
    std::fs::write(p, content)?;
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
            false,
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
            false,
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
            false,
        )
        .unwrap_err();
        assert!(err.to_string().contains("version conflict"));
    }

    #[test]
    fn upsert_writes_disk_file_for_builtin_agent() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        // 用 set_var("HOME", ...) 让 builtin_target_paths 解析到 tmp 目录。
        // 注意：dirs::home_dir 在 Linux 下读 $HOME，set_var 在同一进程生效。
        let prev_home = std::env::var_os("HOME");
        // SAFETY: 测试串行执行；同进程内 set_var 不跨线程 race。
        unsafe {
            std::env::set_var("HOME", home);
        }
        let result = std::panic::catch_unwind(|| {
            let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
            crate::agent_provider::agents::sync_registry_to_db(&db).unwrap();

            let new_content = r#"{"env":{"ANTHROPIC_BASE_URL":"https://proxy.example"}}"#;
            let cfg = upsert_config(
                &db,
                "claude-code",
                UpsertConfig {
                    role: "settings".into(),
                    format: "json".into(),
                    content: new_content.into(),
                    expected_version: None,
                },
                true,
            )
            .unwrap();
            assert_eq!(cfg.content, new_content);
            assert_eq!(cfg.version, 1);

            let path = home.join(".claude/settings.json");
            assert!(path.exists(), "expected disk file at {}", path.display());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), new_content);
        });
        // 恢复 HOME，避免污染后续测试
        match prev_home {
            Some(v) => unsafe { std::env::set_var("HOME", v) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        if let Err(e) = result {
            std::panic::resume_unwind(e);
        }
    }

    #[test]
    fn upsert_skips_disk_for_custom_agent() {
        let (_d, db) = test_db();
        // custom agent: builtin_target_paths("custom-id", "settings") 返回 None
        crate::agent_provider::agents::create_custom_agent(
            &db,
            crate::agent_provider::agents::NewCustomAgent {
                id: Some("my-agent".into()),
                display_name: "My Agent".into(),
                binary_name: "my-agent".into(),
                version_arg: None,
                website: None,
            },
        )
        .unwrap();

        let cfg = upsert_config(
            &db,
            "my-agent",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: r#"{"x":1}"#.into(),
                expected_version: None,
            },
            true,
        )
        .unwrap();
        assert_eq!(cfg.version, 1);
        // 不能断言文件不存在（其它 agent 可能写过 ~/.claude/settings.json），
        // 但我们可以确认 custom agent 的 role 在 builtin_target_paths 里返回 None：
        assert!(crate::agent_provider::bindings::target_path_for("my-agent", "settings").is_none());
    }
}
