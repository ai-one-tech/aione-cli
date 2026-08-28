use crate::agent_provider::AgentProviderDb;
use crate::db::Database;

#[test]
fn cleanup_old_backups_removes_rows_older_than_30_days() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("test.sqlite")).unwrap();

    // 先插入一个 agent 以满足 ap_config_backups.agent_id 的外键约束
    db.conn()
        .unwrap()
        .execute(
            "insert into ap_agents (id, display_name, kind, binary_name) \
             values ('a1', 'Test Agent', 'cli', 'a1')",
            [],
        )
        .unwrap();

    // 手动插入一条"35 天前"的备份
    db.conn()
        .unwrap()
        .execute(
            "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, created_at) \
             values ('old', 'a1', 'settings', 'json', '{}', 'h1', 'switch', strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-35 days'))",
            [],
        )
        .unwrap();
    // 插入一条"5 天前"的备份
    db.conn()
        .unwrap()
        .execute(
            "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, created_at) \
             values ('recent', 'a1', 'settings', 'json', '{}', 'h2', 'switch', strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-5 days'))",
            [],
        )
        .unwrap();

    let removed = db.cleanup_old_backups().unwrap();
    assert_eq!(removed, 1, "应只删除 35 天前那条");

    let count: i64 = db
        .conn()
        .unwrap()
        .query_row("select count(*) from ap_config_backups", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}