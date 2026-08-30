//! Agent 模型映射。
//!
//! 每条映射 = (source_model → target_model + 可选 extra_params)。
//! extra_params 是 JSON 对象（如 {"temperature": 0.2, "top_p": 0.9, "max_tokens": 4096}），
//! 渲染时注入到请求 body。
//!
//! 本文件的公开 API（[`list_mappings`] / [`replace_mappings`] / [`mappings_to_lookup`]）
//! 将在后续任务（HTTP API、Binding 一键切换）中接入生产路径；当前仅单元测试引用，
//! 每个函数单独标 `#[allow(dead_code)]` 以抑制 rustc 噪声。

use crate::db::Database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelMapping {
    pub id: String,
    pub agent_id: String,
    pub source_model: String,
    pub target_model: String,
    pub extra_params: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewMapping {
    pub source_model: String,
    pub target_model: String,
    pub extra_params: Option<serde_json::Value>,
}

// --- helpers ---

/// 从 `ap_agent_model_mappings` 行解码 `ModelMapping`，集中处理 5 字段映射和
/// `extra_params` 的 JSON 反序列化（解析失败回退为 Null）。
fn map_mapping(row: &rusqlite::Row<'_>) -> rusqlite::Result<ModelMapping> {
    let params_text: Option<String> = row.get(4)?;
    let extra_params = params_text
        .as_deref()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap_or(serde_json::Value::Null));
    Ok(ModelMapping {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        source_model: row.get(2)?,
        target_model: row.get(3)?,
        extra_params,
    })
}

// Wired in Task 11: HTTP API layer (list endpoint).
#[allow(dead_code)]
pub fn list_mappings(db: &Database, agent_id: &str) -> anyhow::Result<Vec<ModelMapping>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, source_model, target_model, extra_params \
         from ap_agent_model_mappings where agent_id = ?1 order by source_model asc",
    )?;
    let rows = stmt.query_map([agent_id], map_mapping)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

// Wired in Task 11: HTTP API layer (editor submit).
#[allow(dead_code)]
pub fn replace_mappings(
    db: &Database,
    agent_id: &str,
    mappings: Vec<NewMapping>,
) -> anyhow::Result<Vec<ModelMapping>> {
    let mut conn = db.conn()?;
    let tx = conn.transaction()?;
    tx.execute(
        "delete from ap_agent_model_mappings where agent_id = ?1",
        [agent_id],
    )?;
    let now = chrono::Utc::now().to_rfc3339();
    for m in mappings {
        let id = Uuid::new_v4().to_string();
        let params_text = m
            .extra_params
            .as_ref()
            .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "null".into()));
        tx.execute(
            "insert into ap_agent_model_mappings (id, agent_id, source_model, target_model, extra_params, created_at, updated_at) \
             values (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            rusqlite::params![id, agent_id, m.source_model, m.target_model, params_text, now],
        )?;
    }
    tx.commit()?;
    list_mappings(db, agent_id)
}

/// 把映射表展平成 (source_model → target_model + extra_params) HashMap。
// Wired in Task 9: Binding apply path (render-time lookup).
#[allow(dead_code)]
pub fn mappings_to_lookup(
    mappings: &[ModelMapping],
) -> std::collections::HashMap<String, (String, Option<serde_json::Value>)> {
    mappings
        .iter()
        .map(|m| {
            (
                m.source_model.clone(),
                (m.target_model.clone(), m.extra_params.clone()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::agents::sync_registry_to_db;

    fn db_with_agent() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        (dir, db)
    }

    #[test]
    fn replace_then_list_round_trip() {
        let (_d, db) = db_with_agent();
        let mappings = replace_mappings(
            &db,
            "claude-code",
            vec![
                NewMapping {
                    source_model: "claude-opus-4".into(),
                    target_model: "gpt-4o".into(),
                    extra_params: Some(serde_json::json!({"temperature": 0.2})),
                },
                NewMapping {
                    source_model: "claude-sonnet-4".into(),
                    target_model: "gpt-3.5".into(),
                    extra_params: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(mappings.len(), 2);
        assert_eq!(mappings[0].source_model, "claude-opus-4");
        assert_eq!(
            mappings[0].extra_params.as_ref().unwrap()["temperature"],
            0.2
        );
    }

    #[test]
    fn replace_overwrites_existing() {
        let (_d, db) = db_with_agent();
        replace_mappings(
            &db,
            "claude-code",
            vec![NewMapping {
                source_model: "a".into(),
                target_model: "x".into(),
                extra_params: None,
            }],
        )
        .unwrap();
        replace_mappings(
            &db,
            "claude-code",
            vec![NewMapping {
                source_model: "b".into(),
                target_model: "y".into(),
                extra_params: None,
            }],
        )
        .unwrap();
        let list = list_mappings(&db, "claude-code").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].source_model, "b");
    }

    #[test]
    fn mappings_to_lookup_indexed_by_source() {
        let m = ModelMapping {
            id: "1".into(),
            agent_id: "a".into(),
            source_model: "x".into(),
            target_model: "y".into(),
            extra_params: Some(serde_json::json!({"k": "v"})),
        };
        let lookup = mappings_to_lookup(&[m]);
        let (target, params) = lookup.get("x").unwrap();
        assert_eq!(target, "y");
        assert_eq!(params.as_ref().unwrap()["k"], "v");
    }
}
