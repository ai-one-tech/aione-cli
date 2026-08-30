//! LLM Provider 实体。
//!
//! Provider 是"上游 LLM 服务"的抽象：拥有 name / protocol / base_url / api_key，
//! 1 个 Provider 可被多个 agent 绑定。
//!
//! 本文件的公开 API（[`list_providers`] / [`get_provider`] / [`create_provider`] /
//! [`update_provider`] / [`delete_provider`]）将在后续任务（HTTP API、agent 绑定、
//! 一键切换 Provider）中接入生产路径；当前仅单元测试引用，每个函数单独标
//! `#[allow(dead_code)]` 以抑制 rustc 噪声。

use crate::agent_provider::official;
use crate::db::Database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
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
    /// 解析 JSON 数组字符串（`["openai","anthropic"]`）为 `Vec<Protocol>`.
    /// 任何元素无法识别都会返回 Err；空数组 `[]` 是合法值.
    pub fn parse_list(raw: &str) -> anyhow::Result<Vec<Self>> {
        let v: Vec<String> = serde_json::from_str(raw)
            .map_err(|e| anyhow::anyhow!("invalid supported_protocols JSON: {e}"))?;
        v.iter().map(|s| Self::parse(s)).collect()
    }
    /// 将 `&[Protocol]` 序列化为紧凑 JSON 数组（与 DB default 形态一致）.
    /// 仅在序列化失败时退化为 `[]`，调用方可继续运行。
    pub fn encode_list(items: &[Self]) -> String {
        let s: Vec<&'static str> = items.iter().map(|p| p.as_str()).collect();
        serde_json::to_string(&s).unwrap_or_else(|_| "[]".into())
    }
}

/// Provider 来源。`Custom` 是用户在 UI 建的，`Official` 是 [`official::OFFICIAL_PROVIDER_REGISTRY`]
/// 里注入的虚拟行（不入 DB）。`update_provider` / `delete_provider` 拒绝对官方 id 操作。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    #[default]
    Custom,
    Official,
}

#[allow(dead_code)] // Wired in follow-up tasks (api response, bindings, frontend).
impl ProviderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Custom => "custom",
            Self::Official => "official",
        }
    }
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s {
            "custom" => Ok(Self::Custom),
            "official" => Ok(Self::Official),
            // 防御性兜底：老行 / 手工脏数据 / 未来加新值时回退到 Custom —
            // 与列 DEFAULT 一致，保留测试兼容.
            other => Err(anyhow::anyhow!("unknown provider kind: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// 来源：自定义建出来的还是官方注入行。后续 apply/preview/model-op 路径按这个分支.
    pub kind: ProviderKind,
    /// provider 支持的协议集合。执行端（fetch-models / test-provider）从
    /// 这里挑一个去拼 URL 与鉴权头，按"模型协议 > 主协议" 优先级解析.
    pub supported_protocols: Vec<Protocol>,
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
    pub supported_protocols: Vec<String>,
    pub base_url: String,
    pub api_key: Option<String>,
    pub website: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateProvider {
    pub name: Option<String>,
    pub supported_protocols: Option<Vec<String>>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub website: Option<String>,
    pub notes: Option<String>,
}

// --- helpers ---

/// 从 `ap_providers` 行解码 `Provider`，集中处理字段映射和协议解析。
///
/// `supported_protocols` 是 JSON 数组字符串。解析失败或空数组 → 回退
/// 到 `protocol` 列单值（兼容手工脏数据 / 老库）。`protocol` 列同时也
/// 保留主协议信息（首项），用于既有调用点。
///
/// `kind` 缺列 / 脏数据时回退到 `ProviderKind::Custom`：与列 DEFAULT 一致，
/// 保留测试兼容（即使 pre-migration 的库也能跑通）。
fn map_provider(row: &rusqlite::Row<'_>) -> rusqlite::Result<Provider> {
    let kind_str: Option<String> = row.get(2)?;
    let protocol_str: String = row.get(3)?;
    let supported_json: String = row.get(4)?;
    let mut supported_protocols =
        Protocol::parse_list(&supported_json).unwrap_or_default();
    if supported_protocols.is_empty() {
        let parsed = Protocol::parse(&protocol_str).map_err(|e| {
            let msg = format!("invalid protocol in ap_providers row: {e}");
            rusqlite::Error::ToSqlConversionFailure(msg.into())
        })?;
        supported_protocols = vec![parsed];
    }
    let kind = match kind_str {
        Some(s) => ProviderKind::parse(&s).unwrap_or_default(),
        None => ProviderKind::default(),
    };
    Ok(Provider {
        id: row.get(0)?,
        name: row.get(1)?,
        kind,
        supported_protocols,
        base_url: row.get(5)?,
        api_key: row.get(6)?,
        website: row.get(7)?,
        notes: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn list_providers(db: &Database) -> anyhow::Result<Vec<Provider>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, name, kind, protocol, supported_protocols, base_url, api_key, website, notes, created_at, updated_at \
         from ap_providers order by created_at desc",
    )?;
    let rows = stmt.query_map([], map_provider)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    out.extend(
        official::OFFICIAL_PROVIDER_REGISTRY
            .iter()
            .map(official_to_provider),
    );
    Ok(out)
}

/// 把 `OfficialProviderSpec` 投射成 `Provider`，写路径不需要这些行（id 不在 DB 中），
/// 但读路径（list/get）和 UI 都要它们。`base_url` / `api_key` 留空串（官方走
/// `render_official_config`，不查 URL）；`website` 空串 → `None` 避免空 anchor。
fn official_to_provider(spec: &official::OfficialProviderSpec) -> Provider {
    let now = chrono::Utc::now().to_rfc3339();
    Provider {
        id: spec.id.to_string(),
        name: spec.display_name.to_string(),
        kind: ProviderKind::Official,
        supported_protocols: vec![spec.protocol],
        base_url: String::new(),
        api_key: String::new(),
        website: if spec.website.is_empty() {
            None
        } else {
            Some(spec.website.to_string())
        },
        notes: None,
        created_at: now.clone(),
        updated_at: now,
    }
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn get_provider(db: &Database, id: &str) -> anyhow::Result<Provider> {
    // 官方 provider 在注册表里不入 DB；命中直接走 `official_to_provider`，
    // 避免查不到时 `query_row` 返回 `QueryReturnedNoRows` 把官方当 404.
    if let Some(spec) = official::spec_for(id) {
        return Ok(official_to_provider(spec));
    }
    let conn = db.conn()?;
    conn.query_row(
        "select id, name, kind, protocol, supported_protocols, base_url, api_key, website, notes, created_at, updated_at \
         from ap_providers where id = ?1",
        [id],
        map_provider,
    )
    .map_err(Into::into)
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn create_provider(db: &Database, new: NewProvider) -> anyhow::Result<Provider> {
    // 防御性：user 在 UI 里手输 "official:claude-code" 或撞上官方 display_name
    // 都不允许，避免 list 出现「同样 id/名字」两行打 UI 的情况.
    if official::OFFICIAL_PROVIDER_REGISTRY
        .iter()
        .any(|s| s.id == new.name || s.display_name == new.name)
    {
        anyhow::bail!("name collides with an official provider");
    }
    let supported: Vec<Protocol> = new
        .supported_protocols
        .iter()
        .map(|s| Protocol::parse(s))
        .collect::<anyhow::Result<_>>()?;
    if supported.is_empty() {
        anyhow::bail!("supported_protocols must contain at least one protocol");
    }
    let encoded = Protocol::encode_list(&supported);
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let conn = db.conn()?;
    conn.execute(
        "insert into ap_providers (id, name, protocol, supported_protocols, base_url, api_key, website, notes, created_at, updated_at) \
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        rusqlite::params![
            id,
            new.name,
            supported[0].as_str(),
            encoded,
            new.base_url,
            new.api_key.unwrap_or_default(),
            new.website,
            new.notes,
            now,
        ],
    )?;
    get_provider(db, &id)
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn update_provider(db: &Database, id: &str, patch: UpdateProvider) -> anyhow::Result<Provider> {
    if official::is_official_id(id) {
        anyhow::bail!("official provider cannot be updated");
    }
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
    if let Some(p) = &patch.supported_protocols {
        let supported: Vec<Protocol> = p
            .iter()
            .map(|s| Protocol::parse(s))
            .collect::<anyhow::Result<_>>()?;
        if supported.is_empty() {
            anyhow::bail!("supported_protocols must contain at least one protocol");
        }
        let encoded = Protocol::encode_list(&supported);
        sets.push("protocol = ?");
        values.push(Box::new(supported[0].as_str().to_string()));
        sets.push("supported_protocols = ?");
        values.push(Box::new(encoded));
    }
    push_opt!("base_url", patch.base_url.clone());
    push_opt!("api_key", patch.api_key.clone());
    push_opt!("website", patch.website.clone());
    push_opt!("notes", patch.notes.clone());

    sets.push("updated_at = ?");
    values.push(Box::new(now));

    values.push(Box::new(id.to_string()));
    let sql = format!("update ap_providers set {} where id = ?", sets.join(", "));
    let params: Vec<&dyn rusqlite::ToSql> = values.iter().map(|b| b.as_ref()).collect();
    conn.execute(&sql, params.as_slice())?;
    get_provider(db, id)
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn delete_provider(db: &Database, id: &str) -> anyhow::Result<()> {
    if official::is_official_id(id) {
        anyhow::bail!("official provider cannot be deleted");
    }
    let conn = db.conn()?;
    conn.execute("delete from ap_providers where id = ?1", [id])?;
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
    fn create_and_get_provider_round_trip() {
        let (_d, db) = test_db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "Test".into(),
                supported_protocols: vec!["openai".into()],
                base_url: "https://example.com/v1".into(),
                api_key: Some("sk-xxx".into()),
                website: None,
                notes: Some("test".into()),
            },
        )
        .unwrap();
        assert_eq!(p.name, "Test");
        assert_eq!(p.supported_protocols, vec![Protocol::Openai]);
        assert_eq!(p.base_url, "https://example.com/v1");
        assert_eq!(p.api_key, "sk-xxx");

        let fetched = get_provider(&db, &p.id).unwrap();
        assert_eq!(fetched, p);
    }

    #[test]
    fn update_provider_patches_fields() {
        let (_d, db) = test_db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "Old".into(),
                supported_protocols: vec!["openai".into()],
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
        assert_eq!(updated.supported_protocols, vec![Protocol::Openai]);
    }

    #[test]
    fn delete_provider_removes_row() {
        let (_d, db) = test_db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "X".into(),
                supported_protocols: vec!["anthropic".into()],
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

    #[test]
    fn create_provider_persists_supported_protocols() {
        let (_d, db) = test_db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "Multi".into(),
                supported_protocols: vec!["openai".into(), "anthropic".into()],
                base_url: "https://example.com".into(),
                api_key: None,
                website: None,
                notes: None,
            },
        )
        .unwrap();
        assert_eq!(
            p.supported_protocols,
            vec![Protocol::Openai, Protocol::Anthropic]
        );
        // 主协议列（首项）也同步写入
        let conn = db.conn().unwrap();
        let protocol_str: String = conn
            .query_row(
                "select protocol from ap_providers where id = ?1",
                [&p.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(protocol_str, "openai");
    }

    #[test]
    fn create_provider_rejects_empty_supported_protocols() {
        let (_d, db) = test_db();
        let err = create_provider(
            &db,
            NewProvider {
                name: "Empty".into(),
                supported_protocols: vec![],
                base_url: "https://x".into(),
                api_key: None,
                website: None,
                notes: None,
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("at least one protocol"));
    }

    #[test]
    fn update_provider_replaces_supported_protocols() {
        let (_d, db) = test_db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "P".into(),
                supported_protocols: vec!["openai".into()],
                base_url: "https://x".into(),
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
                supported_protocols: Some(vec!["anthropic".into(), "gemini".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            updated.supported_protocols,
            vec![Protocol::Anthropic, Protocol::Gemini]
        );
    }

    #[test]
    fn legacy_row_falls_back_to_protocol_column() {
        let (_d, db) = test_db();
        // 模拟手工脏数据：supported_protocols 是 '[]'，真实单协议信息只在 protocol 列
        let conn = db.conn().unwrap();
        conn.execute(
            "insert into ap_providers (id, name, protocol, supported_protocols, base_url, api_key, website, notes, created_at, updated_at) \
             values ('legacy', 'L', 'anthropic', '[]', 'https://x', '', NULL, NULL, '2024-01-01', '2024-01-01')",
            [],
        )
        .unwrap();
        let p = get_provider(&db, "legacy").unwrap();
        assert_eq!(p.supported_protocols, vec![Protocol::Anthropic]);
    }

    #[test]
    fn list_providers_includes_official_entries() {
        let (_d, db) = test_db();
        // 用户先建一个 custom provider
        let p = create_provider(
            &db,
            NewProvider {
                name: "Custom".into(),
                supported_protocols: vec!["openai".into()],
                base_url: "https://x".into(),
                api_key: None,
                website: None,
                notes: None,
            },
        )
        .unwrap();
        let list = list_providers(&db).unwrap();
        assert_eq!(list.len(), 5); // 1 custom + 4 official
        let official: Vec<&Provider> = list
            .iter()
            .filter(|x| x.kind == ProviderKind::Official)
            .collect();
        assert_eq!(official.len(), 4);
        assert!(official.iter().any(|x| x.id == "official:claude-code"));
        let custom: Vec<&Provider> = list
            .iter()
            .filter(|x| x.kind == ProviderKind::Custom)
            .collect();
        assert_eq!(custom.len(), 1);
        assert_eq!(custom[0].id, p.id);
    }

    #[test]
    fn get_provider_returns_official_by_id() {
        let (_d, db) = test_db();
        let p = get_provider(&db, "official:claude-code").unwrap();
        assert_eq!(p.kind, ProviderKind::Official);
        assert_eq!(p.name, "Claude Code Official");
        assert_eq!(p.supported_protocols, vec![Protocol::Anthropic]);
        assert_eq!(p.base_url, "");
    }

    #[test]
    fn update_provider_rejects_official_id() {
        let (_d, db) = test_db();
        let err = update_provider(
            &db,
            "official:codex",
            UpdateProvider {
                name: Some("Hacked".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("official"));
    }

    #[test]
    fn delete_provider_rejects_official_id() {
        let (_d, db) = test_db();
        let err = delete_provider(&db, "official:hermes").unwrap_err();
        assert!(err.to_string().contains("official"));
    }
}

impl Default for UpdateProvider {
    fn default() -> Self {
        Self {
            name: None,
            supported_protocols: None,
            base_url: None,
            api_key: None,
            website: None,
            notes: None,
        }
    }
}
