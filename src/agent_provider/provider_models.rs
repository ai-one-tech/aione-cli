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
            false,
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
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None, false).unwrap();
        upsert_models_from_list(
            &db,
            &p.id,
            vec![("gpt-4o".into(), Some("openai".into())), ("gpt-3.5".into(), None)],
            None,
            false,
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
        // fetch-models 默认不启用, 先 set_enabled(true) 模拟用户手动启用
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None, false).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        let id = &models[0].id;
        assert!(!models[0].enabled, "新行默认应为 disabled, 由用户手动 toggle");
        set_enabled(&db, id, true).unwrap();
        let on = list_models_for_provider(&db, &p.id).unwrap();
        assert!(on[0].enabled);
        set_enabled(&db, id, false).unwrap();
        let after = list_models_for_provider(&db, &p.id).unwrap();
        assert!(!after[0].enabled);
    }

    #[test]
    fn upsert_preserves_existing_enabled_flag() {
        let (_d, db, p) = db_with_provider();
        // 首次 fetch (默认 disabled)
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None, false).unwrap();
        // 用户手动启用
        let id = list_models_for_provider(&db, &p.id).unwrap()[0].id.clone();
        set_enabled(&db, &id, true).unwrap();
        // 再次 fetch 同一条模型 —— update 分支不动 enabled, 用户之前的选择必须保留
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None, true).unwrap();
        let after = list_models_for_provider(&db, &p.id).unwrap();
        assert!(after[0].enabled, "二次 fetch 不应 reset 用户手动 enable 的状态");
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
            false,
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
            false,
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
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None, false).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        let id = &models[0].id;
        assert_eq!(models[0].protocol, None);
        set_protocol(&db, id, &Protocol::Anthropic).unwrap();
        let after = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(after[0].protocol, Some(Protocol::Anthropic));
    }

    // ---------------- add_model ----------------

    #[test]
    fn add_model_inserts_new_row() {
        let (_d, db, p) = db_with_provider();
        let new_id = add_model(
            &db,
            &p.id,
            "gpt-4o",
            Some("GPT-4o"),
            Some(&Protocol::Openai),
            Some("openai"),
            true,
        )
        .unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 1);
        let m = &models[0];
        assert_eq!(m.id, new_id);
        assert_eq!(m.provider_id, p.id);
        assert_eq!(m.model_id, "gpt-4o");
        assert_eq!(m.label.as_deref(), Some("GPT-4o"));
        assert!(m.enabled);
        assert_eq!(m.protocol, Some(Protocol::Openai));
        assert_eq!(m.owned_by.as_deref(), Some("openai"));
        // last_seen_at 必须非空, 由 add_model 自动写入
        assert!(!m.last_seen_at.is_empty());
    }

    #[test]
    fn add_model_conflict_when_exists() {
        let (_d, db, p) = db_with_provider();
        // 先用 upsert_models_from_list 模拟"上游已经有这条模型"
        upsert_models_from_list(&db, &p.id, vec![("gpt-4o".into(), None)], None, false).unwrap();
        // 再用 add_model 加同一条, 应被拒绝
        let err = add_model(
            &db,
            &p.id,
            "gpt-4o",
            None,
            Some(&Protocol::Openai),
            None,
            false,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("already exists"),
            "expected conflict, got: {err}"
        );
        // 列表行数应仍为 1, 且未被覆盖
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 1);
        assert!(!models[0].enabled, "add_model must not flip existing enabled (upsert 默认 disabled)");
    }

    #[test]
    fn add_model_explicit_protocol_overrides_heuristic() {
        let (_d, db, p) = db_with_provider();
        // model_id 含 claude, 启发式会落到 Anthropic; 但显式传 Openai 应被尊重
        add_model(
            &db,
            &p.id,
            "my-claude-fork",
            None,
            Some(&Protocol::Openai),
            None,
            false,
        )
        .unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models[0].protocol, Some(Protocol::Openai));
    }

    #[test]
    fn add_model_heuristic_inference_when_protocol_none() {
        let (_d, db, p) = db_with_provider();
        // protocol=None 时, 入库 protocol 列写 NULL (与 upsert_model 对齐).
        // 启发式推断应在 handler 层完成, 这里只验证 NULL 落库行为.
        add_model(&db, &p.id, "anything", None, None, None, false).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models[0].protocol, None);
    }

    #[test]
    fn add_model_default_enabled_false() {
        let (_d, db, p) = db_with_provider();
        add_model(&db, &p.id, "model-off", None, Some(&Protocol::Openai), None, false).unwrap();
        add_model(&db, &p.id, "model-on", None, Some(&Protocol::Openai), None, true).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        let off = models.iter().find(|m| m.model_id == "model-off").unwrap();
        let on = models.iter().find(|m| m.model_id == "model-on").unwrap();
        assert!(!off.enabled);
        assert!(on.enabled);
    }

    #[test]
    fn add_model_label_owned_by_optional() {
        let (_d, db, p) = db_with_provider();
        add_model(&db, &p.id, "bare", None, Some(&Protocol::Openai), None, false).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models[0].label, None);
        assert_eq!(models[0].owned_by, None);
    }
}
