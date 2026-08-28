//! Provider 启用的模型列表。
//!
//! 模型在 `fetch_provider_models` 后被 upsert 到 `ap_provider_models`；用户可
//! 单独 toggle enabled。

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
}

// --- helpers ---

/// 从 `ap_provider_models` 行解码 `ProviderModel`，集中处理 6 字段映射和 enabled i64→bool。
fn map_provider_model(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProviderModel> {
    Ok(ProviderModel {
        id: row.get(0)?,
        provider_id: row.get(1)?,
        model_id: row.get(2)?,
        label: row.get(3)?,
        enabled: row.get::<_, i64>(4)? != 0,
        last_seen_at: row.get(5)?,
    })
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn list_models_for_provider(db: &Database, provider_id: &str) -> anyhow::Result<Vec<ProviderModel>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, provider_id, model_id, label, enabled, last_seen_at \
         from ap_provider_models where provider_id = ?1 order by model_id asc",
    )?;
    let rows = stmt.query_map([provider_id], map_provider_model)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn upsert_model(db: &Database, provider_id: &str, model_id: &str, label: Option<&str>) -> anyhow::Result<String> {
    let conn = db.conn()?;
    // 已存在则更新 label + last_seen_at；否则插入新行（id = uuid, enabled=1）
    let exists: Option<String> = conn
        .query_row(
            "select id from ap_provider_models where provider_id = ?1 and model_id = ?2",
            [provider_id, model_id],
            |r| r.get(0),
        )
        .ok();
    let now = chrono::Utc::now().to_rfc3339();
    let id = match exists {
        Some(id) => {
            conn.execute(
                "update ap_provider_models set label = ?1, last_seen_at = ?2 where id = ?3",
                rusqlite::params![label, now, id],
            )?;
            id
        }
        None => {
            let new_id = Uuid::new_v4().to_string();
            conn.execute(
                "insert into ap_provider_models (id, provider_id, model_id, label, enabled, last_seen_at) \
                 values (?1, ?2, ?3, ?4, 1, ?5)",
                rusqlite::params![new_id, provider_id, model_id, label, now],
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

/// 从 upstream 拉取模型列表（按 provider.protocol 拼路径）并 upsert。
///
/// 当前 task 实现一个"接受 `model_ids: Vec<String>`"的可注入版本，方便测试；
/// `fetch_provider_models_from_upstream` 在 test_runner.rs 实现真正的 HTTP。
// Wired in Task 11: HTTP API layer.
#[allow(dead_code)]
pub fn upsert_models_from_list(
    db: &Database,
    provider_id: &str,
    model_ids: Vec<String>,
) -> anyhow::Result<usize> {
    let mut n = 0;
    for m in model_ids {
        upsert_model(db, provider_id, &m, None)?;
        n += 1;
    }
    Ok(n)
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
                protocol: "openai".into(),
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
        upsert_models_from_list(&db, &p.id, vec!["gpt-4o".into(), "gpt-3.5".into()]).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 2);
        assert!(models.iter().any(|m| m.model_id == "gpt-4o"));
    }

    #[test]
    fn upsert_dedups_same_model_id() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(&db, &p.id, vec!["gpt-4o".into()]).unwrap();
        upsert_models_from_list(&db, &p.id, vec!["gpt-4o".into(), "gpt-3.5".into()]).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 2);
    }

    #[test]
    fn set_enabled_toggles_flag() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(&db, &p.id, vec!["gpt-4o".into()]).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        let id = &models[0].id;
        assert!(models[0].enabled);
        set_enabled(&db, id, false).unwrap();
        let after = list_models_for_provider(&db, &p.id).unwrap();
        assert!(!after.is_empty() && !after[0].enabled);
    }
}
