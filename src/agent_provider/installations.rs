//! 白名单安装/升级。
//!
//! 复用 `state.inner.action_runs.run(...)`：把 install_cmd 包装成
//! `CommandDefinition { command, env, cwd }`，跑完整子进程生命周期。
//! 期间把每次"安装/升级"事件写到 `ap_installations`，关联 action_run_id。
//!
//! 本期只支持白名单（`AGENT_REGISTRY` 中存在的 builtin agent）；custom
//! agent 的 install/upgrade 由用户在前端填好 command 后再触发（不在本任务范围）。
//! `trigger_install` 由 Task 11 的 HTTP API 触发；当前仅测试间接覆盖 db 写入逻辑。

use crate::action::{ActionRunManager, ActionRunRequest};
use crate::config::{ActionType, CommandDefinition, ParserDefinition};
use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

use super::agents::{spec_for, AgentSpec};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installation {
    pub id: String,
    pub agent_id: String,
    pub kind: String,
    pub action_run_id: Option<String>,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstallRequest {
    pub kind: InstallKind,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallKind {
    Install,
    Upgrade,
}

// Wired in Task 11: HTTP API (install_agent / upgrade_agent).
#[allow(dead_code)]
fn command_def_for(spec: &AgentSpec) -> CommandDefinition {
    CommandDefinition {
        id: format!("ap-install-{}", spec.id),
        name: format!("Install/Upgrade {}", spec.display_name),
        group: "agent_provider".into(),
        action_type: ActionType::Shell,
        description: spec.website.into(),
        cwd: None,
        env: BTreeMap::new(),
        env_file: None,
        env_files: Vec::new(),
        command: spec.install_cmd.join(" "),
        params: BTreeMap::new(),
        parser: ParserDefinition::default(),
        user_credential_id: None,
    }
}

// Wired in Task 11 (HTTP API install_agent/upgrade_agent). Task 3 added idempotency + status watcher.
#[allow(dead_code)]
pub async fn trigger_install(
    db: &Database,
    runs: &ActionRunManager,
    agent_id: &str,
    req: InstallRequest,
) -> anyhow::Result<Installation> {
    let spec = spec_for(agent_id).ok_or_else(|| anyhow::anyhow!("unknown agent '{agent_id}'"))?;
    let kind_str = match req.kind {
        InstallKind::Install => "install",
        InstallKind::Upgrade => "upgrade",
    };

    // 幂等检查：同 agent_id + kind 已有 running → 直接返回
    if let Some(existing) = find_running_installation(db, agent_id, kind_str)? {
        return Ok(existing);
    }

    let def = command_def_for(spec);
    let started = runs.run(def, ActionRunRequest::default()).await?;

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_installations (id, agent_id, kind, action_run_id, status, started_at) \
         values (?1, ?2, ?3, ?4, 'running', ?5)",
        rusqlite::params![id, agent_id, kind_str, started.meta.id, now],
    )?;

    // status worker：终态后写库（与 SSE handler 双保险）
    let installation_id = id.clone();
    let runs_clone = runs.clone();
    let db_clone = db.clone();
    let run_id = started.meta.id.clone();
    tokio::spawn(async move {
        status_watcher(runs_clone, db_clone, run_id, installation_id).await;
    });

    Ok(Installation {
        id,
        agent_id: agent_id.into(),
        kind: kind_str.into(),
        action_run_id: Some(started.meta.id),
        status: "running".into(),
        started_at: now,
        finished_at: None,
    })
}

// Wired in Task 11: HTTP API (list installations for an agent).
#[allow(dead_code)]
pub fn list_installations(db: &Database, agent_id: &str) -> anyhow::Result<Vec<Installation>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, kind, action_run_id, status, started_at, finished_at \
         from ap_installations where agent_id = ?1 order by started_at desc",
    )?;
    let rows = stmt.query_map([agent_id], |r| {
        Ok(Installation {
            id: r.get(0)?,
            agent_id: r.get(1)?,
            kind: r.get(2)?,
            action_run_id: r.get(3)?,
            status: r.get(4)?,
            started_at: r.get(5)?,
            finished_at: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 自愈：把「僵尸 running」安装记录收敛到终态。
///
/// `status_watcher` 只活在进程内存里，aione-cli 一旦重启，之前留在
/// `ap_installations` 里的 `running` 行就永远没人收尾——前端据此判断
/// 「安装中」，于是 2s 轮询永不停止（就是 hermes 卡在"安装中"的根因）。
///
/// 这里在每次读取列表前做一次对账：
/// 1. 该记录关联的 action run 若仍在内存中且处于 Running/Stopping，
///    说明确实在装，保持 running 不动；
/// 2. run 有终态快照 → 直接按 run 状态映射；
/// 3. run 已经查不到（典型的重启后遗留）→ 实测二进制：
///    `probe_version` 有输出即认定装好了记 `success`，否则记 `failed`
///    （前端随即回落到"未安装"）。
///
/// 全程 best-effort：单条失败只记 warning，不影响列表返回。
pub async fn reconcile_stale_installations(
    db: &Database,
    runs: &ActionRunManager,
    agent_id: &str,
) -> anyhow::Result<()> {
    use crate::action::ActionRunStatus;

    let running: Vec<Installation> = list_installations(db, agent_id)?
        .into_iter()
        .filter(|i| i.status == "running")
        .collect();
    if running.is_empty() {
        return Ok(());
    }

    // probe 需要 fork 子进程，同一次对账里最多做一次，多条僵尸记录共用。
    let mut probed: Option<bool> = None;

    for inst in running {
        let mut resolved: Option<&'static str> = None;

        if let Some(run_id) = &inst.action_run_id {
            if let Ok(snap) = runs.get(run_id, crate::action::LogInclusion::None).await {
                match snap.meta.status {
                    // 真的还在装，别动它。
                    ActionRunStatus::Running | ActionRunStatus::Stopping => continue,
                    ActionRunStatus::Exited => resolved = Some("success"),
                    ActionRunStatus::Failed | ActionRunStatus::Abandoned => {
                        resolved = Some("failed")
                    }
                    ActionRunStatus::Stopped => resolved = Some("stopped"),
                }
            }
        }

        // run 已经不可查（重启后最常见）：以"二进制到底在不在"为准。
        let status = match resolved {
            Some(s) => s,
            None => {
                let installed = match probed {
                    Some(v) => v,
                    None => {
                        let v = probe_installed(db, agent_id).await;
                        probed = Some(v);
                        v
                    }
                };
                if installed {
                    "success"
                } else {
                    "failed"
                }
            }
        };

        let now = chrono::Utc::now().to_rfc3339();
        if let Err(e) = mark_finished(db, &inst.id, status, &now) {
            tracing::warn!(
                error = %e,
                installation_id = %inst.id,
                agent_id = %agent_id,
                "reconcile stale installation failed"
            );
        } else {
            tracing::info!(
                installation_id = %inst.id,
                agent_id = %agent_id,
                status,
                "reconciled stale running installation"
            );
        }
    }

    Ok(())
}

/// 实测 agent 二进制是否可用。`probe_version` 会 fork 子进程，
/// 放到 blocking 池里跑，避免阻塞 tokio worker。
async fn probe_installed(db: &Database, agent_id: &str) -> bool {
    let Ok(agents) = super::agents::list_agents(db) else {
        return false;
    };
    let Some(agent) = agents.into_iter().find(|a| a.id == agent_id) else {
        return false;
    };
    tokio::task::spawn_blocking(move || {
        super::agents::probe_version(&agent.binary_name, &agent.version_arg).is_some()
    })
    .await
    .unwrap_or(false)
}

// Wired in Task 3 (status_watcher) and Task 5 (SSE stream_installation_logs).
#[allow(dead_code)]
pub fn mark_finished(
    db: &Database,
    installation_id: &str,
    status: &str,
    finished_at: &str,
) -> anyhow::Result<()> {
    let conn = db.conn()?;
    let n = conn.execute(
        "update ap_installations set status = ?2, finished_at = ?3 \
         where id = ?1 and status = 'running'",
        rusqlite::params![installation_id, status, finished_at],
    )?;
    if n == 0 {
        anyhow::bail!("installation '{installation_id}' not found or already terminal");
    }
    Ok(())
}

// Wired in Task 5 (SSE stream_installation_logs handler).
#[allow(dead_code)]
pub fn get_installation(
    db: &Database,
    installation_id: &str,
) -> anyhow::Result<Option<Installation>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, kind, action_run_id, status, started_at, finished_at \
         from ap_installations where id = ?1",
    )?;
    let mut rows = stmt.query([installation_id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    Ok(Some(Installation {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        kind: row.get(2)?,
        action_run_id: row.get(3)?,
        status: row.get(4)?,
        started_at: row.get(5)?,
        finished_at: row.get(6)?,
    }))
}

fn find_running_installation(
    db: &Database,
    agent_id: &str,
    kind: &str,
) -> anyhow::Result<Option<Installation>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, kind, action_run_id, status, started_at, finished_at \
         from ap_installations \
         where agent_id = ?1 and kind = ?2 and status = 'running' \
         order by started_at desc limit 1",
    )?;
    let mut rows = stmt.query(rusqlite::params![agent_id, kind])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    Ok(Some(Installation {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        kind: row.get(2)?,
        action_run_id: row.get(3)?,
        status: row.get(4)?,
        started_at: row.get(5)?,
        finished_at: row.get(6)?,
    }))
}

async fn status_watcher(
    runs: ActionRunManager,
    db: Database,
    run_id: String,
    installation_id: String,
) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let snap = match runs.get(&run_id, crate::action::LogInclusion::None).await {
            Ok(s) => s,
            Err(_) => {
                // run 已不在内存（可能被清掉），break 让 SSE handler 兜底
                break;
            }
        };
        use crate::action::ActionRunStatus;
        let ap_status = match snap.meta.status {
            ActionRunStatus::Running | ActionRunStatus::Stopping => continue,
            ActionRunStatus::Exited => "success",
            ActionRunStatus::Failed => "failed",
            ActionRunStatus::Stopped => "stopped",
            ActionRunStatus::Abandoned => "failed",
        };
        let now = chrono::Utc::now().to_rfc3339();
        if let Err(e) = mark_finished(&db, &installation_id, ap_status, &now) {
            tracing::warn!(
                error = %e,
                installation_id = %installation_id,
                "status_watcher mark_finished failed"
            );
        }
        break;
    }
}
