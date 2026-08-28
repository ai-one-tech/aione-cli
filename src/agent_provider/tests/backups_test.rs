use crate::agent_provider::backups;
use crate::db::Database;

#[test]
fn cleanup_old_backups_removes_rows_older_than_30_days() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("test.sqlite")).unwrap();

    // 先插入一个 agent 以满足 ap_config_backups.agent_id 的外键约束.
    // ap_agents.created_at / updated_at 没有 DDL DEFAULT, 这里手动传 rfc3339.
    let now_ts = chrono::Utc::now().to_rfc3339();
    db.conn()
        .unwrap()
        .execute(
            "insert into ap_agents (id, display_name, kind, binary_name, created_at, updated_at) \
             values ('a1', 'Test Agent', 'cli', 'a1', ?1, ?1)",
            rusqlite::params![now_ts],
        )
        .unwrap();

    // 手动插入一条"35 天前"的备份，与生产路径一致用 `chrono::Utc::now().to_rfc3339()`.
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(35)).to_rfc3339();
    let recent_ts = (chrono::Utc::now() - chrono::Duration::days(5)).to_rfc3339();
    db.conn()
        .unwrap()
        .execute(
            "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, created_at) \
             values ('old', 'a1', 'settings', 'json', '{}', 'h1', 'switch', ?1)",
            rusqlite::params![old_ts],
        )
        .unwrap();
    db.conn()
        .unwrap()
        .execute(
            "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, created_at) \
             values ('recent', 'a1', 'settings', 'json', '{}', 'h2', 'switch', ?1)",
            rusqlite::params![recent_ts],
        )
        .unwrap();

    let removed = backups::cleanup_old_backups(&db).unwrap();
    assert_eq!(removed, 1, "应只删除 35 天前那条");

    let count: i64 = db
        .conn()
        .unwrap()
        .query_row("select count(*) from ap_config_backups", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
    let remaining_id: String = db
        .conn()
        .unwrap()
        .query_row("select id from ap_config_backups", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining_id, "recent", "保留下来的应是 5 天前那条");
}
