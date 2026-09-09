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

/// 把角色映射 (RoleModel) 转成可持久化的 `NewMapping` 行。
///
/// 复用 `ap_agent_model_mappings`:source_model=角色键 (sonnet/opus/…/subagent),
/// target_model=实际模型, extra_params={display_name, supports_1m}。
/// actual_model 为空的角色跳过——空角色在渲染时继承默认模型, 无需落库。
pub fn role_models_to_new_mappings(
    roles: &[crate::agent_provider::merge::RoleModel],
) -> Vec<NewMapping> {
    roles
        .iter()
        .filter(|r| !r.actual_model.trim().is_empty())
        .map(|r| NewMapping {
            source_model: r.role.clone(),
            target_model: r.actual_model.clone(),
            extra_params: Some(serde_json::json!({
                "display_name": r.display_name,
                "supports_1m": r.supports_1m,
            })),
        })
        .collect()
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
