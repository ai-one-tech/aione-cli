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

    // 升级成败版本校验：先把这一刻 ap_agents 里的 installed_version 快照下来，
    // 终态时和重新探测到的版本对比，判断 upgrade 是否真的推进了版本。
    // 查不到（行不存在 / 未装）就是 None，校验会回落到"是否已达 latest"。
    let prev_version: Option<String> = db
        .conn()?
        .query_row(
            "select installed_version from ap_agents where id = ?1",
            rusqlite::params![agent_id],
            |r| r.get(0),
        )
        .ok()
        .flatten();

    let def = command_def_for(spec);
    let started = runs.run(def, ActionRunRequest::default()).await?;

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_installations (id, agent_id, kind, action_run_id, status, started_at, prev_version) \
         values (?1, ?2, ?3, ?4, 'running', ?5, ?6)",
        rusqlite::params![id, agent_id, kind_str, started.meta.id, now, prev_version],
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

        // 与 status_watcher / SSE 一致：success 还要过版本校验，避免重启自愈
        // 时把「跑完但版本没升上去」的 upgrade 误判成功。probe 走 blocking 池。
        let final_status = {
            let db2 = db.clone();
            let iid = inst.id.clone();
            let raw = status.to_string();
            tokio::task::spawn_blocking(move || verify_terminal_status(&db2, &iid, &raw))
                .await
                .unwrap_or_else(|_| status.to_string())
        };

        let now = chrono::Utc::now().to_rfc3339();
        if let Err(e) = mark_finished(db, &inst.id, &final_status, &now) {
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
                status = %final_status,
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

/// 结合版本探测，把 action run 的原始终态收敛为对外的安装状态字符串。
///
/// 这是 install/upgrade「是否成功」的唯一判定入口（status_watcher 与 SSE
/// `stream_installation_logs` 都走它），取代过去「shell 退出 0 就算成功」的
/// 天真映射：
/// - 非 success 的 raw（failed/stopped/running）原样返回，不动 DB。
/// - 找不到 builtin spec 的自定义 agent：原样返回（无从校验）。
/// - install：探测到 binary → success 并写回真实版本；探测不到 → failed 并清空
///   `installed_version`（避免「已安装 X.Y.Z」+ 实际不可用的僵尸态）。
/// - upgrade：探测到的新版本相对升级前(`prev_version`)是否推进、或是否已达
///   `latest_version`，决定 success/failed —— 命令跑完但版本原地没动且仍低于
///   latest 时判 failed（正是「报成功但没真升级」的场景）。
///
/// 版本比对全部走严格 semver；prev / latest 缺失或解析失败时，本着「信息不
/// 全不冤枉判失败」的原则从宽（避免镜像 registry 滞后等造成误报）。
///
/// 内部会 fork 子进程跑 `binary --version`；调用方若在 async 上下文，应放到
/// blocking 池里执行（见 status_watcher）。
pub fn verify_terminal_status(db: &Database, installation_id: &str, raw_status: &str) -> String {
    verify_terminal_status_with_reason(db, installation_id, raw_status).0
}

pub fn verify_terminal_status_with_reason(
    db: &Database,
    installation_id: &str,
    raw_status: &str,
) -> (String, Option<String>) {
    if raw_status != "success" {
        let err = if raw_status == "failed" {
            Some("进程异常退出，详情请查看终端日志。".to_string())
        } else {
            None
        };
        return (raw_status.to_string(), err);
    }
    // 读安装记录的 agent_id / kind / prev_version。
    let row: Option<(String, String, Option<String>)> = db.conn().ok().and_then(|conn| {
        conn.query_row(
            "select agent_id, kind, prev_version from ap_installations where id = ?1",
            rusqlite::params![installation_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()
    });
    let Some((agent_id, kind, prev_version)) = row else {
        return (raw_status.to_string(), None);
    };
    let Some(spec) = super::agents::spec_for(&agent_id) else {
        return (raw_status.to_string(), None);
    };

    // 内置 agent 的 version_arg 统一 "--version"（见 sync_registry_to_db）。
    match super::agents::probe_version(spec.binary_name, "--version") {
        None => {
            // 退出 0 但 binary --version 探测不到：install/upgrade 都视为失败，
            // 清空 installed_version 让前端回到「未安装」。
            tracing::warn!(
                agent_id = %agent_id,
                binary = %spec.binary_name,
                kind = %kind,
                "install/upgrade 进程退出 0 但 binary --version 探测失败，标记 failed"
            );
            if let Err(e) = super::agents::persist_installed_version(db, &agent_id, None) {
                tracing::warn!(agent_id = %agent_id, error = %e, "verify_terminal_status: clear installed_version failed");
            }
            (
                "failed".to_string(),
                Some("命令执行完成，但未能探测到可执行文件或版本号解析失败，请检查 PATH 与环境配置。".to_string()),
            )
        }
        Some(now_ver) => {
            // 探测到的真实版本一律写回（无论成败判定如何）。
            if let Err(e) = super::agents::persist_installed_version(db, &agent_id, Some(&now_ver))
            {
                tracing::warn!(agent_id = %agent_id, error = %e, "verify_terminal_status: persist installed_version failed");
            }

            // install 只要 binary 可用即成功（首次安装无「推进版本」语义）。
            if kind != "upgrade" {
                return ("success".to_string(), None);
            }

            // upgrade：判断版本是否真的推进 / 是否已达 latest。
            let latest: Option<String> = db.conn().ok().and_then(|conn| {
                conn.query_row(
                    "select latest_version from ap_agents where id = ?1",
                    rusqlite::params![agent_id],
                    |r| r.get(0),
                )
                .ok()
                .flatten()
            });

            let now_v = semver::Version::parse(now_ver.trim()).ok();
            let prev_v = prev_version
                .as_deref()
                .and_then(|s| semver::Version::parse(s.trim()).ok());
            let latest_v = latest
                .as_deref()
                .and_then(|s| semver::Version::parse(s.trim()).ok());

            let upgraded = match now_v {
                // probe_version 只返回合法 semver，这里几乎必为 Some；万一
                // 解析不出就从宽算成功（binary --version 毕竟跑通了）。
                None => true,
                Some(now) => match prev_v {
                    Some(prev) => {
                        if now < prev {
                            false // 降级/异常
                        } else if now > prev {
                            true // 真的升上去了
                        } else {
                            // 版本没动：只有本来就 >= latest（已是最新、重装同版本）
                            // 才算成功；否则就是「跑完了但没升上去」→ 失败。
                            // latest 缺失/解析失败时信息不全，不冤枉判失败。
                            latest_v.as_ref().map_or(true, |l| now >= *l)
                        }
                    }
                    // 没有升级前快照（老记录）：以「是否已达 latest」兜底，
                    // latest 也缺失则从宽算成功。
                    None => latest_v.as_ref().map_or(true, |l| now >= *l),
                },
            };

            if upgraded {
                ("success".to_string(), None)
            } else {
                tracing::warn!(
                    agent_id = %agent_id,
                    prev = ?prev_version,
                    now = %now_ver,
                    latest = ?latest,
                    "upgrade 进程退出 0 但版本未推进且低于 latest，标记 failed"
                );
                let latest_str = latest.as_deref().unwrap_or("最新版本");
                let err_msg = format!(
                    "升级命令执行完成，但当前生效的版本仍为 {now_ver}（未推进至 {latest_str}）。若系统中存在多个同名可执行文件，请检查 PATH 优先级与路径配置。",
                );
                ("failed".to_string(), Some(err_msg))
            }
        }
    }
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
        let raw_status = match snap.meta.status {
            ActionRunStatus::Running | ActionRunStatus::Stopping => continue,
            ActionRunStatus::Exited => "success",
            ActionRunStatus::Failed => "failed",
            ActionRunStatus::Stopped => "stopped",
            ActionRunStatus::Abandoned => "failed",
        };
        // 版本校验：升级/安装到底有没有生效，不再只看 shell 退出码。
        // verify_terminal_status 会 fork 子进程跑 `--version`，放 blocking 池里跑。
        let ap_status = {
            let db2 = db.clone();
            let iid = installation_id.clone();
            let raw = raw_status.to_string();
            tokio::task::spawn_blocking(move || verify_terminal_status(&db2, &iid, &raw))
                .await
                .unwrap_or_else(|_| raw_status.to_string())
        };
        let now = chrono::Utc::now().to_rfc3339();
        if let Err(e) = mark_finished(&db, &installation_id, &ap_status, &now) {
            tracing::warn!(
                error = %e,
                installation_id = %installation_id,
                "status_watcher mark_finished failed"
            );
        }
        break;
    }
}
