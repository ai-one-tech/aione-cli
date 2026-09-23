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

/// Provider 来源。`Custom` 是用户在 UI 建的，`Official` 是
/// [`official::OFFICIAL_PROVIDER_REGISTRY`] 通过 [`seed_official_providers`]
/// upsert 到 `ap_providers` 的行 —— DB 是单一来源，前端可编辑/删除。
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
    // DB 现在是 providers 的唯一来源 —— 4 条官方行由 `seed_official_providers`
    // 在 Database::open (migrate) 与 refresh_agents 端点一次性 upsert 进来,
    // 此处不再注入虚拟行.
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
    Ok(out)
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn get_provider(db: &Database, id: &str) -> anyhow::Result<Provider> {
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
    let conn = db.conn()?;
    conn.execute("delete from ap_providers where id = ?1", [id])?;
    Ok(())
}

/// 把 [`official::OFFICIAL_PROVIDER_REGISTRY`] 里的 4 条官方 provider upsert 到
/// `ap_providers`。DB 现在是 providers 的单一来源 — 列表接口不再注入虚拟行。
///
/// 幂等：
/// - `INSERT … ON CONFLICT(id) DO UPDATE` 在已存在的官方行上只覆盖元数据列
///   （`name` / `kind` / `protocol` / `supported_protocols` / `website`），
///   保留用户编辑过的 `base_url` / `api_key` / `notes`。
/// - 不存在的官方 id 则 insert 新行；`base_url` / `api_key` 留空字符串，
///   等用户后续编辑。
///
/// 返回新插入的行数（已有行的 update 不计入）。判断"是否新插入"靠 seed
/// 前的 `SELECT` —— 简洁可靠，避免依赖 `Connection::execute` 在
/// `ON CONFLICT DO UPDATE` 上的模糊语义。
pub fn seed_official_providers(db: &Database) -> anyhow::Result<usize> {
    let conn = db.conn()?;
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
        let now = chrono::Utc::now().to_rfc3339();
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
            rusqlite::params![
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
