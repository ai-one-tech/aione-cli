//! Provider 启用的模型列表。
//!
//! 模型在 `fetch_provider_models` 后被 upsert 到 `ap_provider_models`；用户可
//! 单独 toggle enabled。`protocol` 列存"该模型所属协议"——由 fetch-models
//! 写入"拉取者协议"，或由启用接口用启发式（[`infer_protocol_from_model_id`]）
//! 补值。

use crate::agent_provider::providers::Protocol;
use crate::db::Database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderModel {
    pub id: String,
    pub provider_id: String,
    pub model_id: String,
    pub label: Option<String>,
    pub enabled: bool,
    pub last_seen_at: String,
    /// 该模型所属协议。`None` = 未指定（老行 / 旧数据）。
    /// 多协议 provider 下，决定 fetch-models / test-provider 走哪条 URL 模板。
    pub protocol: Option<Protocol>,
    /// 上游 `/v1/models` 返回的 `owned_by` 字段 (例如 "openai" / "deepmind")。
    /// `None` = 上游未返回 / 老行 / 旧数据。前端列表第二行据此展示归属方。
    pub owned_by: Option<String>,
}

// --- helpers ---

/// 从 `ap_provider_models` 行解码 `ProviderModel`。
///
/// 列顺序需与所有 SELECT 语句保持一致：`id, provider_id, model_id, label,
/// enabled, last_seen_at, protocol, owned_by`。
fn map_provider_model(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProviderModel> {
    let protocol_str: Option<String> = row.get(6)?;
    let protocol = match protocol_str.as_deref() {
        None => None,
        Some(s) => Some(Protocol::parse(s).map_err(|e| {
            let msg = format!("invalid protocol in ap_provider_models row: {e}");
            rusqlite::Error::ToSqlConversionFailure(msg.into())
        })?),
    };
    Ok(ProviderModel {
        id: row.get(0)?,
        provider_id: row.get(1)?,
        model_id: row.get(2)?,
        label: row.get(3)?,
        enabled: row.get::<_, i64>(4)? != 0,
        last_seen_at: row.get(5)?,
        protocol,
        owned_by: row.get(7)?,
    })
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn list_models_for_provider(
    db: &Database,
    provider_id: &str,
) -> anyhow::Result<Vec<ProviderModel>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, provider_id, model_id, label, enabled, last_seen_at, protocol, owned_by \
         from ap_provider_models where provider_id = ?1 order by model_id asc",
    )?;
    let rows = stmt.query_map([provider_id], map_provider_model)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 按 id 查一个模型（test_provider 路由用它解析"模型协议"）。
#[allow(dead_code)]
pub fn get_model(db: &Database, id: &str) -> anyhow::Result<Option<ProviderModel>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, provider_id, model_id, label, enabled, last_seen_at, protocol, owned_by \
         from ap_provider_models where id = ?1",
    )?;
    let mut rows = stmt.query([id])?;
    if let Some(row) = rows.next()? {
        Ok(Some(map_provider_model(row)?))
    } else {
        Ok(None)
    }
}

// Wired in Task 11: HTTP API layer.
//
// `enabled` 仅控制「新行 insert」的默认值。已存在的行 update 时不动 enabled
// 字段 —— fetch-models 反复拉取同一模型时, 用户之前手动 toggle 过的开关
// 必须保留. fetch_provider_models handler 传 `false` 让「拉取」路径默认
// 不启用任何模型, 用户在 UI 上手动按需启用.
#[allow(dead_code)]
pub fn upsert_model(
    db: &Database,
    provider_id: &str,
    model_id: &str,
    label: Option<&str>,
    protocol: Option<&Protocol>,
    owned_by: Option<&str>,
    enabled: bool,
) -> anyhow::Result<String> {
    let conn = db.conn()?;
    let exists: Option<String> = conn
        .query_row(
            "select id from ap_provider_models where provider_id = ?1 and model_id = ?2",
            [provider_id, model_id],
            |r| r.get(0),
        )
        .ok();
    let now = chrono::Utc::now().to_rfc3339();
    let protocol_str = protocol.map(|p| p.as_str());
    let id = match exists {
        Some(id) => {
            conn.execute(
                "update ap_provider_models set label = ?1, last_seen_at = ?2, protocol = ?3, owned_by = ?4 where id = ?5",
                rusqlite::params![label, now, protocol_str, owned_by, id],
            )?;
            id
        }
        None => {
            let new_id = Uuid::new_v4().to_string();
            conn.execute(
                "insert into ap_provider_models (id, provider_id, model_id, label, enabled, last_seen_at, protocol, owned_by) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    new_id,
                    provider_id,
                    model_id,
                    label,
                    enabled as i64,
                    now,
                    protocol_str,
                    owned_by,
                ],
            )?;
            new_id
        }
    };
    Ok(id)
}

/// 用户显式"新增单条模型"。与 `upsert_model` 的区别：
///
/// - `upsert_model` 是 fetch-models 的同步语义：已存在静默更新（不动 enabled），
///   适合批量从上游拉取时合并去重。
/// - `add_model` 是用户点 "+" 的语义：先探查 `(provider_id, model_id)` 是否
///   已存在，已存在则直接 `Err("model already exists: ...")`，由 handler 映射
///   为 409 让前端提示；不静默覆盖，避免用户误操作吞掉手动 toggle 的 enabled 状态。
///
/// `enabled` 由调用方显式传入（默认 false —— 用户场景是"先添加再决定启用"）。
/// `protocol` 传 `None` 时写 SQL NULL（与 `upsert_model` 一致）；调用方若想做
/// 启发式推断，请在 handler 层用 [`infer_protocol_from_model_id`] 解析后再传
/// 入 `Some(&p)`，本函数不内置推断。
///
/// 返回新行的 `id`。
#[allow(dead_code)]
pub fn add_model(
    db: &Database,
    provider_id: &str,
    model_id: &str,
    label: Option<&str>,
    protocol: Option<&Protocol>,
    owned_by: Option<&str>,
    enabled: bool,
) -> anyhow::Result<String> {
    let conn = db.conn()?;
    // 探查唯一约束 (provider_id, model_id)，已存在时直接拒绝，
    // 不走 upsert 静默更新路径，避免破坏 enabled / 用户的协议覆盖。
    let exists: Option<String> = conn
        .query_row(
            "select id from ap_provider_models where provider_id = ?1 and model_id = ?2",
            [provider_id, model_id],
            |r| r.get(0),
        )
        .ok();
    if exists.is_some() {
        anyhow::bail!("model already exists: {model_id}");
    }
    let now = chrono::Utc::now().to_rfc3339();
    let protocol_str = protocol.map(|p| p.as_str());
    let new_id = Uuid::new_v4().to_string();
    conn.execute(
        "insert into ap_provider_models (id, provider_id, model_id, label, enabled, last_seen_at, protocol, owned_by) \
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            new_id,
            provider_id,
            model_id,
            label,
            enabled as i64,
            now,
            protocol_str,
            owned_by,
        ],
    )?;
    Ok(new_id)
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn set_enabled(db: &Database, id: &str, enabled: bool) -> anyhow::Result<()> {
    let conn = db.conn()?;
    conn.execute(
        "update ap_provider_models set enabled = ?1 where id = ?2",
        rusqlite::params![enabled as i64, id],
    )?;
    Ok(())
}

/// 仅更新某行的 `protocol` 列。启用接口用它实现"用户手动覆盖协议"。
#[allow(dead_code)]
pub fn set_protocol(db: &Database, id: &str, protocol: &Protocol) -> anyhow::Result<()> {
    let conn = db.conn()?;
    conn.execute(
        "update ap_provider_models set protocol = ?1 where id = ?2",
        rusqlite::params![protocol.as_str(), id],
    )?;
    Ok(())
}

/// 批量 upsert（fetch-models 走这里）。`protocol` 传 None 表示"不写入
/// protocol 列 / 用 NULL 覆盖"。调用方在拿到 upstream 返回的模型 id 时
/// 通常传 `Some(&fetch_protocol)`，把"拉取者协议"写入。
///
/// 入参 `models` 是 `(model_id, owned_by)` 元组列表：`owned_by` 对应上游
/// `/v1/models` 响应里的 `owned_by` 字段 (例如 "openai" / "deepmind")，
/// 上游缺省时传 `None`。落库后供前端列表第二行展示。
///
/// `enabled` 仅控制「首次插入」的新行默认是否启用。已存在行 update 时
/// 不动 enabled (保留用户手动 toggle 过的状态). fetch_provider_models
/// handler 固定传 `false`, 让「拉取」路径不自动启用任何模型.
#[allow(dead_code)]
pub fn upsert_models_from_list(
    db: &Database,
    provider_id: &str,
    models: Vec<(String, Option<String>)>,
    protocol: Option<&Protocol>,
    enabled: bool,
) -> anyhow::Result<usize> {
    let mut n = 0;
    for (model_id, owned_by) in models {
        upsert_model(
            db,
            provider_id,
            &model_id,
            None,
            protocol,
            owned_by.as_deref(),
            enabled,
        )?;
        n += 1;
    }
    Ok(n)
}

/// 从 model_id 启发式推断所属协议。
///
/// - 含 `claude`（大小写不敏感）→ `Anthropic`
/// - 含 `gemini` → `Gemini`
/// - 其他 → `Openai`（含 `gpt-4o` / `o1-preview` / 自定义名）
///
/// `custom` 不会由本函数返回，必须由调用方显式指定。
pub fn infer_protocol_from_model_id(model_id: &str) -> Protocol {
    let lower = model_id.to_ascii_lowercase();
    if lower.contains("claude") {
        Protocol::Anthropic
    } else if lower.contains("gemini") {
        Protocol::Gemini
    } else {
        Protocol::Openai
    }
}
