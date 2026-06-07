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
    pub action_name: Option<String>,
    pub group: Option<String>,
    pub rendered_command: String,
    pub cwd: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
    pub state: String,
    pub parsed: Value,
    pub created_at: DateTime<Utc>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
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
                action_name text,
                group_name text,
                rendered_command text not null,
                cwd text,
                stdout text not null,
                stderr text not null,
                status integer not null,
                state text not null default 'exited',
                parsed text not null,
                created_at text not null,
                started_at text not null default '',
                finished_at text,
                updated_at text not null default ''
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
        self.ensure_runs_column(&conn, "state", "text not null default 'exited'")?;
        self.ensure_runs_column(&conn, "action_name", "text")?;
        self.ensure_runs_column(&conn, "group_name", "text")?;
        self.ensure_runs_column(&conn, "started_at", "text not null default ''")?;
        self.ensure_runs_column(&conn, "finished_at", "text")?;
        self.ensure_runs_column(&conn, "updated_at", "text not null default ''")?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "update runs set started_at = created_at where started_at = ''",
            [],
        )?;
        conn.execute(
            "update runs set updated_at = created_at where updated_at = ''",
            [],
        )?;
        conn.execute(
            "update runs set finished_at = created_at where finished_at is null and state != 'running'",
            [],
        )?;
        conn.execute(
            "update runs set updated_at = ?1 where updated_at = ''",
            params![now],
        )?;
        Ok(())
    }

    fn ensure_runs_column(
        &self,
        conn: &Connection,
        name: &str,
        definition: &str,
    ) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("pragma table_info(runs)")?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for column in columns {
            if column? == name {
                return Ok(());
            }
        }
        conn.execute(
            &format!("alter table runs add column {name} {definition}"),
            [],
        )?;
        Ok(())
    }

    pub fn insert_run(&self, run: &RunResponse) -> anyhow::Result<()> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "insert into runs (id, command_id, action_name, group_name, rendered_command, cwd, stdout, stderr, status, state, parsed, created_at, started_at, finished_at, updated_at) values (?1, ?2, null, null, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?10, ?10)",
            params![
                run.id,
                run.command_id,
                run.rendered_command,
                run.cwd.as_ref().map(|p| p.display().to_string()),
                run.stdout,
                run.stderr,
                run.status,
                if run.status == 0 { "exited" } else { "failed" },
                serde_json::to_string(&run.parsed)?,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn insert_started_run(
        &self,
        run: &RunResponse,
        action_name: &str,
        group: &str,
        started_at: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let timestamp = started_at.to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "insert into runs (id, command_id, action_name, group_name, rendered_command, cwd, stdout, stderr, status, state, parsed, created_at, started_at, finished_at, updated_at) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'running', ?10, ?11, ?11, null, ?11)",
            params![
                run.id,
                run.command_id,
                action_name,
                group,
                run.rendered_command,
                run.cwd.as_ref().map(|p| p.display().to_string()),
                run.stdout,
                run.stderr,
                run.status,
                serde_json::to_string(&run.parsed)?,
                timestamp,
            ],
        )?;
        Ok(())
    }

    pub fn update_run_output(
        &self,
        id: &str,
        stdout: &str,
        stderr: &str,
        parsed: &Value,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "update runs set stdout = ?2, stderr = ?3, parsed = ?4, updated_at = ?5 where id = ?1",
            params![
                id,
                stdout,
                stderr,
                serde_json::to_string(parsed)?,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn finish_run(
        &self,
        run: &RunResponse,
        state: &str,
        finished_at: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let timestamp = finished_at.to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "update runs set stdout = ?2, stderr = ?3, status = ?4, state = ?5, parsed = ?6, finished_at = ?7, updated_at = ?7 where id = ?1",
            params![
                run.id,
                run.stdout,
                run.stderr,
                run.status,
                state,
                serde_json::to_string(&run.parsed)?,
                timestamp,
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
            let mut stmt = conn.prepare("select id, command_id, action_name, group_name, rendered_command, cwd, stdout, stderr, status, state, parsed, created_at, started_at, finished_at, updated_at from runs where command_id = ?1 order by started_at desc limit ?2")?;
            let rows = stmt.query_map(params![command_id, limit], map_run)?;
            for row in rows {
                records.push(row?);
            }
        } else {
            let mut stmt = conn.prepare("select id, command_id, action_name, group_name, rendered_command, cwd, stdout, stderr, status, state, parsed, created_at, started_at, finished_at, updated_at from runs order by started_at desc limit ?1")?;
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
    let parsed_str: String = row.get(10)?;
    let created_at_str: String = row.get(11)?;
    let started_at_str: String = row.get(12)?;
    let finished_at_str: Option<String> = row.get(13)?;
    let updated_at_str: String = row.get(14)?;
    Ok(RunRecord {
        id: row.get(0)?,
        command_id: row.get(1)?,
        action_name: row.get(2)?,
        group: row.get(3)?,
        rendered_command: row.get(4)?,
        cwd: row.get(5)?,
        stdout: row.get(6)?,
        stderr: row.get(7)?,
        status: row.get(8)?,
        state: row.get(9)?,
        parsed: serde_json::from_str(&parsed_str).unwrap_or(Value::Null),
        created_at: parse_datetime(&created_at_str),
        started_at: parse_datetime(&started_at_str),
        finished_at: finished_at_str.map(|value| parse_datetime(&value)),
        updated_at: parse_datetime(&updated_at_str),
    })
}

fn parse_datetime(value: &str) -> DateTime<Utc> {
    value.parse().unwrap_or_else(|_| Utc::now())
}
