//! Provider 启用的模型列表。
//!
//! 模型在 `fetch_provider_models` 后被 upsert 到 `ap_provider_models`；用户可
//! 单独 toggle enabled。`protocol` 列存"该模型所属协议"——由 fetch-models
//! 写入"拉取者协议"，或由启用接口用启发式（[`infer_protocol_from_model_id`]）
//! 补值。

use crate::db::Database;
use crate::agent_provider::providers::Protocol;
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
#[allow(dead_code)]
pub fn upsert_model(
    db: &Database,
    provider_id: &str,
    model_id: &str,
    label: Option<&str>,
    protocol: Option<&Protocol>,
    owned_by: Option<&str>,
) -> anyhow::Result<String> {
    let conn = db.conn()?;
    // 已存在则更新 label + last_seen_at + protocol + owned_by；否则插入新行
    // （id = uuid, enabled=1）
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
                 values (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7)",
                rusqlite::params![new_id, provider_id, model_id, label, now, protocol_str, owned_by],
            )?;
            new_id
        }
    };
    Ok(id)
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
#[allow(dead_code)]
pub fn upsert_models_from_list(
    db: &Database,
    provider_id: &str,
    models: Vec<(String, Option<String>)>,
    protocol: Option<&Protocol>,
) -> anyhow::Result<usize> {
    let mut n = 0;
    for (model_id, owned_by) in models {
        upsert_model(db, provider_id, &model_id, None, protocol, owned_by.as_deref())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::providers::{create_provider, NewProvider, Provider};

    /// 与 providers.rs::tests::test_db 同型，外加建一条 parent provider 行
    /// 满足 ap_provider_models.provider_id 的 FK 约束。
    fn db_with_provider() -> (tempfile::TempDir, Database, Provider) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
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
        (dir, db, p)
    }

    #[test]
    fn upsert_then_list_returns_models() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(
            &db,
            &p.id,
            vec![
                ("gpt-4o".into(), Some("openai".into())),
                ("gpt-3.5".into(), None),
            ],
            None,
        )
        .unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 2);
        let gpt4o = models.iter().find(|m| m.model_id == "gpt-4o").unwrap();
        assert_eq!(gpt4o.owned_by.as_deref(), Some("openai"));
        let gpt35 = models.iter().find(|m| m.model_id == "gpt-3.5").unwrap();
        assert_eq!(gpt35.owned_by, None);
    }

    #[test]
    fn upsert_dedups_same_model_id() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None).unwrap();
        upsert_models_from_list(
            &db,
            &p.id,
            vec![("gpt-4o".into(), Some("openai".into())), ("gpt-3.5".into(), None)],
            None,
        )
        .unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 2);
        // 第二次写入应更新 owned_by
        let gpt4o = models.iter().find(|m| m.model_id == "gpt-4o").unwrap();
        assert_eq!(gpt4o.owned_by.as_deref(), Some("openai"));
    }

    #[test]
    fn set_enabled_toggles_flag() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        let id = &models[0].id;
        assert!(models[0].enabled);
        set_enabled(&db, id, false).unwrap();
        let after = list_models_for_provider(&db, &p.id).unwrap();
        assert!(!after.is_empty() && !after[0].enabled);
    }

    #[test]
    fn upsert_then_list_persists_protocol() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(
            &db,
            &p.id,
            vec![
                ("gpt-4o".into(), None),
                ("claude-3.5-sonnet".into(), Some("anthropic".into())),
            ],
            Some(&Protocol::Anthropic),
        )
        .unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        // 不区分 model_id，所有行都被打上 Anthropic（fetch 时的语义就是
        // 一次 fetch 全是该协议）。
        for m in &models {
            assert_eq!(m.protocol, Some(Protocol::Anthropic));
        }
    }

    #[test]
    fn list_legacy_models_have_null_protocol_and_owned_by() {
        let (_d, db, p) = db_with_provider();
        let conn = db.conn().unwrap();
        conn.execute(
            "insert into ap_provider_models (id, provider_id, model_id, label, enabled, last_seen_at) \
             values ('m1', ?1, 'gpt-4o', NULL, 1, '2024-01-01')",
            [&p.id],
        )
        .unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].protocol, None);
        // 老行升级到带 owned_by 列的库之后, 列默认 NULL, 仍能被读出 None,
        // 不会因为 schema 不匹配炸掉 SELECT.
        assert_eq!(models[0].owned_by, None);
    }

    #[test]
    fn upsert_then_list_persists_owned_by() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(
            &db,
            &p.id,
            vec![
                ("gpt-4o".into(), Some("openai".into())),
                ("deepseek-v3".into(), Some("deepseek".into())),
            ],
            Some(&Protocol::Openai),
        )
        .unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        let gpt4o = models.iter().find(|m| m.model_id == "gpt-4o").unwrap();
        assert_eq!(gpt4o.owned_by.as_deref(), Some("openai"));
        let ds = models.iter().find(|m| m.model_id == "deepseek-v3").unwrap();
        assert_eq!(ds.owned_by.as_deref(), Some("deepseek"));
    }

    #[test]
    fn infer_protocol_claude_keyword_matches_anthropic() {
        assert_eq!(
            infer_protocol_from_model_id("claude-3.5-sonnet"),
            Protocol::Anthropic
        );
        assert_eq!(
            infer_protocol_from_model_id("Claude-3-Haiku"),
            Protocol::Anthropic
        );
    }

    #[test]
    fn infer_protocol_gemini_keyword_matches_gemini() {
        assert_eq!(
            infer_protocol_from_model_id("gemini-1.5-pro"),
            Protocol::Gemini
        );
    }

    #[test]
    fn infer_protocol_default_to_openai() {
        assert_eq!(infer_protocol_from_model_id("gpt-4o"), Protocol::Openai);
        assert_eq!(infer_protocol_from_model_id("o1-preview"), Protocol::Openai);
        assert_eq!(infer_protocol_from_model_id("my-custom-model"), Protocol::Openai);
    }

    #[test]
    fn set_protocol_overrides_existing_value() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        let id = &models[0].id;
        assert_eq!(models[0].protocol, None);
        set_protocol(&db, id, &Protocol::Anthropic).unwrap();
        let after = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(after[0].protocol, Some(Protocol::Anthropic));
    }
}
