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
}
