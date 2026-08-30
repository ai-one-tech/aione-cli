//! 一键切换的端到端集成测试。
//!
//! 覆盖路径：
//! - get_binding 在未 apply 时返回 None

use crate::agent_provider::agents::sync_registry_to_db;
use crate::agent_provider::bindings::get_binding;
use crate::db::Database;

#[test]
fn get_binding_returns_none_when_no_binding_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("test.sqlite")).unwrap();
    sync_registry_to_db(&db).unwrap();

    let b = get_binding(&db, "claude-code").unwrap();
    assert!(b.is_none(), "未 apply 时 binding 应为 None");
}