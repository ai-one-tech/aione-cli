//! 本地智能体管理。
//!
//! - `AGENT_REGISTRY` 是内置 agent 注册表（claude-code / codex / gemini-cli / hermes）。
//! - `scan_agents()` 对每个内置 agent 跑"binary_name + --version"探活，缓存
//!   discovered_version 到内存；用户后续可基于结果一键安装/升级。
//! - 用户可通过 `ap_agents(kind='custom')` 添加自定义 agent。
//!
//! 本文件的公开 API（[`list_agents`] / [`scan_agents`] / [`sync_registry_to_db`] /
//! [`create_custom_agent`] / [`delete_custom_agent`]）将在后续任务（HTTP API、agent 绑定、
//! 一键切换 Provider）中接入生产路径；当前仅单元测试引用，每个函数单独标
//! `#[allow(dead_code)]` 以抑制 rustc 噪声。

use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::process::Command;
use uuid::Uuid;

use crate::agent_provider::configs::ConfigFormat;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub display_name: String,
    pub kind: AgentKind,
    pub binary_name: String,
    pub version_arg: String,
    pub website: Option<String>,
    pub installed_version: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Builtin,
    Custom,
}

impl AgentKind {
    // Wired in Task 11: HTTP API layer (serializing / filtering).
    #[allow(dead_code)]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Custom => "custom",
        }
    }
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s {
            "builtin" => Ok(Self::Builtin),
            "custom" => Ok(Self::Custom),
            other => Err(anyhow::anyhow!("unknown kind: {other}")),
        }
    }
}

/// 内置 agent 静态注册表（命令清单在安装时使用）。
pub struct AgentSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub binary_name: &'static str,
    // Wired in Task 10: install/upgrade via action_runs.
    #[allow(dead_code)]
    pub install_cmd: &'static [&'static str],
    pub website: &'static str,
}

pub const AGENT_REGISTRY: &[AgentSpec] = &[
    AgentSpec {
        id: "claude-code",
        display_name: "Claude Code",
        binary_name: "claude",
        install_cmd: &["npm", "install", "-g", "@anthropic-ai/claude-code"],
        website: "https://docs.claude.com/en/docs/claude-code",
    },
    AgentSpec {
        id: "codex",
        display_name: "Codex CLI",
        binary_name: "codex",
        install_cmd: &["npm", "install", "-g", "@openai/codex"],
        website: "https://github.com/openai/codex",
    },
    AgentSpec {
        id: "gemini-cli",
        display_name: "Gemini CLI",
        binary_name: "gemini",
        install_cmd: &["npm", "install", "-g", "@google/gemini-cli"],
        website: "https://github.com/google-gemini/gemini-cli",
    },
    AgentSpec {
        id: "hermes",
        display_name: "Hermes",
        binary_name: "hermes",
        // curl | bash 走 bash -lc 自然解析管道, 等同于官方一行安装命令
        install_cmd: &[
            "curl",
            "-fsSL",
            "https://hermes-agent.nousresearch.com/install.sh",
            "|",
            "bash",
        ],
        website: "https://github.com/NousResearch/hermes-agent",
    },
];

/// 探测单个 binary 的版本（调用 `binary --version` 并 trim 首行）。
pub fn probe_version(binary: &str, version_arg: &str) -> Option<String> {
    let out = Command::new(binary).arg(version_arg).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout.lines().next().map(|s| s.trim().to_string())
}

/// 根据 agent_id 在内置注册表里查 spec。找不到返回 None。
/// 公开后给 api.rs 的 SSE handler 做「install 进程退出后再 probe 一次」用。
pub fn spec_for(agent_id: &str) -> Option<&'static AgentSpec> {
    AGENT_REGISTRY.iter().find(|s| s.id == agent_id)
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn sync_registry_to_db(db: &Database) -> anyhow::Result<()> {
    let conn = db.conn()?;
    let now = chrono::Utc::now().to_rfc3339();
    for spec in AGENT_REGISTRY {
        conn.execute(
            "insert into ap_agents (id, display_name, kind, binary_name, version_arg, website, created_at, updated_at) \
             values (?1, ?2, 'builtin', ?3, '--version', ?4, ?5, ?5) \
             on conflict(id) do update set display_name=excluded.display_name, binary_name=excluded.binary_name, website=excluded.website, updated_at=excluded.updated_at",
            rusqlite::params![spec.id, spec.display_name, spec.binary_name, spec.website, now],
        )?;
    }
    Ok(())
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn scan_agents(db: &Database) -> anyhow::Result<Vec<Agent>> {
    let agents = list_agents(db)?;
    Ok(agents
        .into_iter()
        .map(|mut a| {
            a.installed_version = probe_version(&a.binary_name, &a.version_arg);
            a
        })
        .collect())
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn list_agents(db: &Database) -> anyhow::Result<Vec<Agent>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, display_name, kind, binary_name, version_arg, website, created_at, updated_at \
         from ap_agents order by kind asc, display_name asc",
    )?;
    let rows = stmt.query_map([], |r| {
        let kind: String = r.get(2)?;
        let kind = AgentKind::parse(&kind).map_err(|e| {
            let msg = format!("invalid kind in ap_agents row: {e}");
            rusqlite::Error::ToSqlConversionFailure(msg.into())
        })?;
        Ok(Agent {
            id: r.get(0)?,
            display_name: r.get(1)?,
            kind,
            binary_name: r.get(3)?,
            version_arg: r.get(4)?,
            website: r.get(5)?,
            installed_version: None,
            created_at: r.get(6)?,
            updated_at: r.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewCustomAgent {
    pub id: Option<String>,
    pub display_name: String,
    pub binary_name: String,
    pub version_arg: Option<String>,
    pub website: Option<String>,
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn create_custom_agent(db: &Database, new: NewCustomAgent) -> anyhow::Result<Agent> {
    let id = new.id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let now = chrono::Utc::now().to_rfc3339();
    let version_arg = new.version_arg.unwrap_or_else(|| "--version".into());
    let conn = db.conn()?;
    conn.execute(
        "insert into ap_agents (id, display_name, kind, binary_name, version_arg, website, created_at, updated_at) \
         values (?1, ?2, 'custom', ?3, ?4, ?5, ?6, ?6)",
        rusqlite::params![id, new.display_name, new.binary_name, version_arg, new.website, now],
    )?;
    list_agents(db)?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| anyhow::anyhow!("agent not found after insert"))
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn delete_custom_agent(db: &Database, id: &str) -> anyhow::Result<()> {
    let conn = db.conn()?;
    let n = conn.execute(
        "delete from ap_agents where id = ?1 and kind = 'custom'",
        [id],
    )?;
    if n == 0 {
        anyhow::bail!("custom agent '{id}' not found");
    }
    Ok(())
}

/// 返回 builtin agent 的官方默认 (content, format) 元组。
///
/// 与 [`crate::agent_provider::official::render_official_config`] 共享同一份
/// 字符串字面量（[`OFFICIAL_DEFAULT_*`](crate::agent_provider::official) 常量）；
/// seed 路径只关心「写 DB 时的初始 content + format」，所以直接返回
/// `(String, ConfigFormat)` 而不是 `OfficialRender` 枚举 —— 后者还会携带
/// Delete / Unsupported 分支，与 seed 语义不符。
///
/// 未覆盖的 (agent_id, role) 返回 `None`。custom agent 没有官方默认，亦返回
/// `None`（由调用方按「custom 不 seed」处理）。
pub fn builtin_default_content(
    agent_id: &str,
    role: &str,
) -> Option<(String, ConfigFormat)> {
    use crate::agent_provider::official;
    match (agent_id, role) {
        ("claude-code", "settings") => Some((
            official::OFFICIAL_DEFAULT_CLAUDE_SETTINGS.to_string(),
            ConfigFormat::Json,
        )),
        ("codex", "auth") => Some((
            official::OFFICIAL_DEFAULT_CODEX_AUTH.to_string(),
            ConfigFormat::Json,
        )),
        ("codex", "config") => Some((
            official::OFFICIAL_DEFAULT_CODEX_CONFIG.to_string(),
            ConfigFormat::Toml,
        )),
        ("gemini-cli", "settings") => Some((
            official::OFFICIAL_DEFAULT_GEMINI_SETTINGS.to_string(),
            ConfigFormat::Json,
        )),
        ("hermes", "config") => Some((
            official::OFFICIAL_DEFAULT_HERMES_CONFIG.to_string(),
            ConfigFormat::Json,
        )),
        _ => None,
    }
}

/// 把 builtin agent 的官方默认配置 seed 到 `ap_agent_configs`。
///
/// 行为契约：
/// - 只 seed **不存在**的 `(agent_id, role)` 行 —— 用户的修改是 source of truth，
///   任何已有行 MUST NOT 被修改（由 `Scenario: Refresh skips configs that already exist`
///   强制）。
/// - 遍历 [`AGENT_REGISTRY`] 的每个 builtin spec；custom agent 不参与。
/// - 用 `bindings::builtin_roles_for_agent` 解析 (role, format)；通过
///   [`builtin_default_content`] 取官方默认字符串。
/// - 失败路径走 `tracing::warn!` + 继续 —— seed 失败不允许阻塞 refresh 响应。
/// - **只 INSERT 不存在行,绝不动已有行**(`already_exists` 检查)。即使已有
///   行的 content 是空 `{}`(用户从磁盘 refresh-baseline 后清空过),这里
///   也不会再覆盖 —— 用户已有的基线是 source of truth。
/// - 与 apply 路径(mark_touched / upsert_config)正交: apply 只翻
///   `is_user_baseline` 标记, 不动 content。
///
/// 返回成功 seed 的行数（仅供日志/调试；HTTP 响应体不需要）。
pub fn seed_builtin_configs(db: &Database) -> anyhow::Result<usize> {
    use crate::agent_provider::bindings;
    use crate::agent_provider::configs::hash_content;

    let now = chrono::Utc::now().to_rfc3339();
    let mut inserted = 0usize;

    for spec in AGENT_REGISTRY {
        let agent_id = spec.id;
        // 防御性：DB 里也许还没有 ap_agents 行（极端：手动 truncate 表的场景）。
        // 用 INSERT-or-not-exists 写法跳过；后续 sync_registry_to_db 会兜底。
        let roles = bindings::builtin_roles_for_agent(agent_id);
        for (role, _format) in roles {
            // 只 seed 不存在行 —— 用 SQLite RETURNING 一步拿「目标行是否存在」。
            // 若存在 → existing 行为；不存在 → INSERT 后回读新行。
            let already_exists: bool = db.conn()?.query_row(
                "select exists(select 1 from ap_agent_configs where agent_id = ?1 and role = ?2)",
                rusqlite::params![agent_id, &role],
                |r| r.get(0),
            )?;
            if already_exists {
                continue;
            }
            let Some((content, fmt)) = builtin_default_content(agent_id, &role) else {
                tracing::warn!(
                    agent_id,
                    role,
                    "builtin_default_content returned None for a registered role; skipping seed"
                );
                continue;
            };
            let new_id = Uuid::new_v4().to_string();
            let content_hash = hash_content(&content);
            // seed 出来的行永远是 "出厂 seed 默认", flag = false。
            // 一旦被用户编辑 / apply / restore 触碰, upsert_config 会把它翻成 true。
            let result = db.conn()?.execute(
                "insert into ap_agent_configs \
                 (id, agent_id, role, format, content, content_hash, version, updated_at, is_user_baseline) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, 0)",
                rusqlite::params![
                    new_id,
                    agent_id,
                    &role,
                    fmt.as_str(),
                    content,
                    content_hash,
                    now
                ],
            );
            match result {
                Ok(_) => {
                    tracing::info!(
                        agent_id,
                        role,
                        "seeded builtin config from official default"
                    );
                    inserted += 1;
                }
                Err(err) => {
                    // 单行失败不阻塞 —— warn 后继续后续 (agent, role)。
                    // 可能的失败场景：unique constraint 冲突（理论不会，already_exists 已
                    // 检查过；可能是并发 refresh）、磁盘临时不可用（ap_agent_configs 不
                    // 涉及磁盘，纯 DB 失败可能是事务冲突）。这里不返回 Err，让 refresh
                    // 整体继续。
                    tracing::warn!(
                        agent_id,
                        role,
                        error = %err,
                        "failed to seed builtin config; continuing"
                    );
                }
            }
        }
    }

    Ok(inserted)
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
    fn agent_registry_has_four_builtins() {
        assert_eq!(AGENT_REGISTRY.len(), 4);
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "claude-code"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "codex"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "gemini-cli"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "hermes"));
    }

    #[test]
    fn probe_version_returns_none_for_missing_binary() {
        assert!(probe_version("definitely_not_a_real_binary_xyz_123", "--version").is_none());
    }

    #[test]
    fn probe_version_reads_stdout_first_line() {
        // `sh --version` 在多数系统存在
        if let Some(v) = probe_version("sh", "--version") {
            assert!(!v.is_empty());
        }
    }

    #[test]
    fn sync_registry_to_db_creates_four_rows() {
        let (_d, db) = test_db();
        sync_registry_to_db(&db).unwrap();
        let agents = list_agents(&db).unwrap();
        assert_eq!(agents.len(), 4);
        assert!(agents.iter().all(|a| a.kind == AgentKind::Builtin));
    }

    #[test]
    fn create_and_delete_custom_agent() {
        let (_d, db) = test_db();
        let a = create_custom_agent(
            &db,
            NewCustomAgent {
                id: Some("my-agent".into()),
                display_name: "My Agent".into(),
                binary_name: "my-agent".into(),
                version_arg: None,
                website: None,
            },
        )
        .unwrap();
        assert_eq!(a.kind, AgentKind::Custom);
        delete_custom_agent(&db, "my-agent").unwrap();
        assert!(list_agents(&db).unwrap().iter().all(|a| a.id != "my-agent"));
    }

    #[test]
    fn delete_rejects_builtin() {
        let (_d, db) = test_db();
        sync_registry_to_db(&db).unwrap();
        let err = delete_custom_agent(&db, "claude-code").unwrap_err();
        assert!(err.to_string().contains("not found"));
    }

    #[test]
    fn builtin_default_content_covers_all_registered_roles() {
        // builtin_roles_for_agent 的每个 (role, format) 都 MUST 命中 builtin_default_content。
        // 防止 AGENT_REGISTRY / builtin_roles_for_agent / builtin_default_content 三处漂移。
        for spec in AGENT_REGISTRY {
            let roles = crate::agent_provider::bindings::builtin_roles_for_agent(spec.id);
            for (role, _fmt) in &roles {
                let got = builtin_default_content(spec.id, role);
                assert!(
                    got.is_some(),
                    "builtin_default_content missing for {}/{}",
                    spec.id,
                    role
                );
            }
        }
    }

    #[test]
    fn seed_builtin_configs_only_seeds_missing_rows() {
        let (_d, db) = test_db();
        sync_registry_to_db(&db).unwrap();

        let inserted = seed_builtin_configs(&db).unwrap();
        // 首次 seed: claude(settings) + codex(auth, config) + gemini(settings) + hermes(config) = 5
        assert_eq!(inserted, 5);

        // 关键断言: seed 出来的 5 行 is_user_baseline 都应为 false (= 出厂默认)。
        let configs = crate::agent_provider::configs::list_configs(&db, "claude-code").unwrap();
        assert_eq!(configs.len(), 1);
        assert!(!configs[0].is_user_baseline);
        let codex_configs = crate::agent_provider::configs::list_configs(&db, "codex").unwrap();
        assert_eq!(codex_configs.len(), 2);
        assert!(codex_configs.iter().all(|c| !c.is_user_baseline));

        // 第二次 seed MUST NOT 再插任何行（虽然 refreshed_at 已更新）
        let inserted_again = seed_builtin_configs(&db).unwrap();
        assert_eq!(inserted_again, 0);
    }

    #[test]
    fn seed_builtin_configs_does_not_overwrite_user_edited_configs() {
        let (_d, db) = test_db();
        sync_registry_to_db(&db).unwrap();
        seed_builtin_configs(&db).unwrap();

        // 用户编辑了 claude-code/settings
        let user_content = r#"{"env":{"MY_KEY":"abc"}}"#;
        crate::agent_provider::configs::upsert_config(
            &db,
            "claude-code",
            crate::agent_provider::configs::UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: user_content.into(),
                expected_version: Some(1),
            },
            false,
        )
        .unwrap();

        // 再次 refresh → seed MUST NOT 覆盖用户内容, 且 flag 保持 true。
        let _ = seed_builtin_configs(&db).unwrap();

        let cfg = crate::agent_provider::configs::get_config(&db, "claude-code", "settings").unwrap();
        assert_eq!(cfg.content, user_content);
        assert_eq!(cfg.version, 2, "version was bumped by upsert, not reset by seed");
        assert!(
            cfg.is_user_baseline,
            "用户编辑后 is_user_baseline 应为 true, seed 不应翻回 false"
        );
    }
}
