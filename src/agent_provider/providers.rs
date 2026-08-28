//! LLM Provider 实体。
//!
//! Provider 是"上游 LLM 服务"的抽象：拥有 name / protocol / base_url / api_key，
//! 1 个 Provider 可被多个 agent 绑定。
//!
//! 本文件的全部公开 API（[`list_providers`] / [`get_provider`] / [`create_provider`] /
//! [`update_provider`] / [`delete_provider`]）将在后续任务（HTTP API、agent 绑定、
//! 一键切换 Provider）中接入生产路径；当前仅单元测试引用，因此整体加
//! `#[allow(dead_code)]` 抑制 rustc 噪声。

#![allow(dead_code)]

use crate::db::Database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Openai,
    Anthropic,
    Gemini,
    Custom,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Custom => "custom",
        }
    }
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s {
            "openai" => Ok(Self::Openai),
            "anthropic" => Ok(Self::Anthropic),
            "gemini" => Ok(Self::Gemini),
            "custom" => Ok(Self::Custom),
            other => Err(anyhow::anyhow!("unknown protocol: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub protocol: Protocol,
    pub base_url: String,
    pub api_key: String,
    pub website: Option<String>,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewProvider {
    pub name: String,
    pub protocol: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub website: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateProvider {
    pub name: Option<String>,
    pub protocol: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub website: Option<String>,
    pub notes: Option<String>,
}

pub fn list_providers(db: &Database) -> anyhow::Result<Vec<Provider>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, name, protocol, base_url, api_key, website, notes, created_at, updated_at \
         from ap_providers order by created_at asc",
    )?;
    let rows = stmt.query_map([], |r| {
        let protocol: String = r.get(2)?;
        let protocol = Protocol::parse(&protocol).map_err(|e| {
            let msg = format!("invalid protocol in ap_providers row: {e}");
            rusqlite::Error::ToSqlConversionFailure(msg.into())
        })?;
        Ok(Provider {
            id: r.get(0)?,
            name: r.get(1)?,
            protocol,
            base_url: r.get(3)?,
            api_key: r.get(4)?,
            website: r.get(5)?,
            notes: r.get(6)?,
            created_at: r.get(7)?,
            updated_at: r.get(8)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn get_provider(db: &Database, id: &str) -> anyhow::Result<Provider> {
    let conn = db.conn()?;
    conn.query_row(
        "select id, name, protocol, base_url, api_key, website, notes, created_at, updated_at \
         from ap_providers where id = ?1",
        [id],
        |r| {
            let protocol: String = r.get(2)?;
            let protocol = Protocol::parse(&protocol).map_err(|e| {
                let msg = format!("invalid protocol in ap_providers row: {e}");
                rusqlite::Error::ToSqlConversionFailure(msg.into())
            })?;
            Ok(Provider {
                id: r.get(0)?,
                name: r.get(1)?,
                protocol,
                base_url: r.get(3)?,
                api_key: r.get(4)?,
                website: r.get(5)?,
                notes: r.get(6)?,
                created_at: r.get(7)?,
                updated_at: r.get(8)?,
            })
        },
    )
    .map_err(Into::into)
}

pub fn create_provider(db: &Database, new: NewProvider) -> anyhow::Result<Provider> {
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let conn = db.conn()?;
    conn.execute(
        "insert into ap_providers (id, name, protocol, base_url, api_key, website, notes, created_at, updated_at) \
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        rusqlite::params![
            id,
            new.name,
            Protocol::parse(&new.protocol)?.as_str(),
            new.base_url,
            new.api_key.unwrap_or_default(),
            new.website,
            new.notes,
            now,
        ],
    )?;
    get_provider(db, &id)
}

pub fn update_provider(db: &Database, id: &str, patch: UpdateProvider) -> anyhow::Result<Provider> {
    let now = chrono::Utc::now().to_rfc3339();
    let conn = db.conn()?;
    let mut sets: Vec<&'static str> = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    macro_rules! push_opt {
        ($col:literal, $val:expr) => {
            if let Some(v) = $val {
                sets.push(concat!($col, " = ?"));
                values.push(Box::new(v));
            }
        };
    }
    push_opt!("name", patch.name.clone());
    if let Some(p) = &patch.protocol {
        sets.push("protocol = ?");
        values.push(Box::new(Protocol::parse(p)?.as_str().to_string()));
    }
    push_opt!("base_url", patch.base_url.clone());
    push_opt!("api_key", patch.api_key.clone());
    push_opt!("website", patch.website.clone());
    push_opt!("notes", patch.notes.clone());

    sets.push("updated_at = ?");
    values.push(Box::new(now));

    values.push(Box::new(id.to_string()));
    let sql = format!(
        "update ap_providers set {} where id = ?",
        sets.join(", ")
    );
    let params: Vec<&dyn rusqlite::ToSql> = values.iter().map(|b| b.as_ref()).collect();
    conn.execute(&sql, params.as_slice())?;
    get_provider(db, id)
}

pub fn delete_provider(db: &Database, id: &str) -> anyhow::Result<()> {
    let conn = db.conn()?;
    conn.execute("delete from ap_providers where id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        (dir, db)
    }

    #[test]
    fn create_and_get_provider_round_trip() {
        let (_d, db) = db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "Test".into(),
                protocol: "openai".into(),
                base_url: "https://example.com/v1".into(),
                api_key: Some("sk-xxx".into()),
                website: None,
                notes: Some("test".into()),
            },
        )
        .unwrap();
        assert_eq!(p.name, "Test");
        assert_eq!(p.protocol, Protocol::Openai);
        assert_eq!(p.base_url, "https://example.com/v1");
        assert_eq!(p.api_key, "sk-xxx");

        let fetched = get_provider(&db, &p.id).unwrap();
        assert_eq!(fetched, p);
    }

    #[test]
    fn update_provider_patches_fields() {
        let (_d, db) = db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "Old".into(),
                protocol: "openai".into(),
                base_url: "https://old.example.com".into(),
                api_key: None,
                website: None,
                notes: None,
            },
        )
        .unwrap();
        let updated = update_provider(
            &db,
            &p.id,
            UpdateProvider {
                name: Some("New".into()),
                base_url: Some("https://new.example.com".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.name, "New");
        assert_eq!(updated.base_url, "https://new.example.com");
        assert_eq!(updated.protocol, Protocol::Openai);
    }

    #[test]
    fn delete_provider_removes_row() {
        let (_d, db) = db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "X".into(),
                protocol: "anthropic".into(),
                base_url: "https://x".into(),
                api_key: None,
                website: None,
                notes: None,
            },
        )
        .unwrap();
        delete_provider(&db, &p.id).unwrap();
        assert!(get_provider(&db, &p.id).is_err());
    }
}

impl Default for UpdateProvider {
    fn default() -> Self {
        Self {
            name: None,
            protocol: None,
            base_url: None,
            api_key: None,
            website: None,
            notes: None,
        }
    }
}