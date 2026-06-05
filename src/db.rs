use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Context;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::Value;

use crate::command::RunResponse;

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Serialize)]
pub struct RunRecord {
    pub id: String,
    pub command_id: String,
    pub rendered_command: String,
    pub cwd: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
    pub parsed: Value,
    pub created_at: DateTime<Utc>,
}

impl Database {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening database {}", path.display()))?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            r#"
            create table if not exists runs (
                id text primary key,
                command_id text not null,
                rendered_command text not null,
                cwd text,
                stdout text not null,
                stderr text not null,
                status integer not null,
                parsed text not null,
                created_at text not null
            );
            create table if not exists sessions (
                id text primary key,
                name text not null,
                cwd text,
                env text not null,
                created_at text not null,
                updated_at text not null
            );
            "#,
        )?;
        Ok(())
    }

    pub fn insert_run(&self, run: &RunResponse) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "insert into runs (id, command_id, rendered_command, cwd, stdout, stderr, status, parsed, created_at) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                run.id,
                run.command_id,
                run.rendered_command,
                run.cwd.as_ref().map(|p| p.display().to_string()),
                run.stdout,
                run.stderr,
                run.status,
                serde_json::to_string(&run.parsed)?,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn list_runs(
        &self,
        command_id: Option<&str>,
        limit: i64,
    ) -> anyhow::Result<Vec<RunRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut records = Vec::new();
        if let Some(command_id) = command_id {
            let mut stmt = conn.prepare("select id, command_id, rendered_command, cwd, stdout, stderr, status, parsed, created_at from runs where command_id = ?1 order by created_at desc limit ?2")?;
            let rows = stmt.query_map(params![command_id, limit], map_run)?;
            for row in rows {
                records.push(row?);
            }
        } else {
            let mut stmt = conn.prepare("select id, command_id, rendered_command, cwd, stdout, stderr, status, parsed, created_at from runs order by created_at desc limit ?1")?;
            let rows = stmt.query_map(params![limit], map_run)?;
            for row in rows {
                records.push(row?);
            }
        }
        Ok(records)
    }

    pub fn upsert_session(
        &self,
        id: &str,
        name: &str,
        cwd: Option<&str>,
        env_json: &str,
    ) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "insert into sessions (id, name, cwd, env, created_at, updated_at) values (?1, ?2, ?3, ?4, ?5, ?5)
             on conflict(id) do update set name=excluded.name, cwd=excluded.cwd, env=excluded.env, updated_at=excluded.updated_at",
            params![id, name, cwd, env_json, now],
        )?;
        Ok(())
    }

    pub fn delete_session(&self, id: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("delete from sessions where id = ?1", params![id])?;
        Ok(())
    }
}

fn map_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRecord> {
    let parsed_str: String = row.get(7)?;
    let created_at_str: String = row.get(8)?;
    Ok(RunRecord {
        id: row.get(0)?,
        command_id: row.get(1)?,
        rendered_command: row.get(2)?,
        cwd: row.get(3)?,
        stdout: row.get(4)?,
        stderr: row.get(5)?,
        status: row.get(6)?,
        parsed: serde_json::from_str(&parsed_str).unwrap_or(Value::Null),
        created_at: created_at_str.parse().unwrap_or_else(|_| Utc::now()),
    })
}
