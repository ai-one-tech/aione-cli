//! `apply_for_users` — 多用户 apply 路径.
//!
//! 与 `bindings::apply_binding`（单用户流, 当前操作员身份）的差别:
//! - 同一份 rendered content 会写到 N 个 OS 用户的 home dir 下 (`target_path_for_user`).
//! - 每个 (user, role) 写入都是一个独立的 target, 即便内容相同也各做一次
//!   备份 (`record_backup` 端用 `target_user` 参与 dedup key, 见 `backups.rs`).
//! - 任何一个 user 失败 (如 home_dir 解析失败 / 父目录不可写 / 文件写失败)
//!   只在 `per_target` 表里写一条 `Err`, 不中断整体 apply; 调用方负责
//!   把表格渲染到 UI 让 operator 决定是否重试 / 还原.
//! - binding 表 (`ap_agent_provider_bindings`) 仍然按 (agent, provider,
//!   model) **唯一**落一份, 与是否多用户无关 — provider/model 选择是
//!   "binding" 的语义, 与"这台机器上有 N 个用户"正交. 失败/部分成功
//!   不会回滚 binding.
use crate::agent_provider::backups::{record_backup, NewBackup};
use crate::agent_provider::bindings::{target_path_for_user, Binding};
use crate::agent_provider::configs::{list_configs, render, upsert_config, UpsertConfig};
use crate::agent_provider::mappings::{list_mappings, mappings_to_lookup};
use crate::agent_provider::providers::get_provider;
use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize)]
pub struct MultiApplyRequest {
    pub provider_id: String,
    pub default_model_id: String,
    /// Restrict the apply to a subset of roles. `None` or an empty list
    /// means "all roles for this agent" (consistent with `preview::PreviewRequest`).
    pub roles: Option<Vec<String>>,
    pub usernames: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ApplyTargetStatus {
    Ok,
    Err,
}

#[derive(Debug, Clone, Serialize)]
pub struct PerTargetResult {
    pub username: String,
    pub role: String,
    pub path: String,
    pub status: ApplyTargetStatus,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiApplyResult {
    pub binding: Binding,
    pub per_target: Vec<PerTargetResult>,
}

/// Apply `req` (provider + model + usernames) to `agent_id` for every
/// (user, role) combination. See module docstring for the per-target
/// success/error semantics.
///
/// `binding` in the returned `MultiApplyResult` is the canonical
/// (provider, default_model) recorded in `ap_agent_provider_bindings` —
/// the same value every user sees. `per_target` is the per-(user, role)
/// write log that the UI displays.
pub fn apply_for_users(
    db: &Database,
    agent_id: &str,
    req: MultiApplyRequest,
) -> anyhow::Result<MultiApplyResult> {
    let provider = get_provider(db, &req.provider_id)?;
    let configs = list_configs(db, agent_id)?;
    let mappings = list_mappings(db, agent_id)?;
    let lookup = mappings_to_lookup(&mappings);

    // Mirror `bindings::apply_binding` (line 172): mapping source 命中 →
    // 用 target; 否则原样.
    let (resolved_model, _extra) = lookup
        .get(&req.default_model_id)
        .cloned()
        .unwrap_or_else(|| (req.default_model_id.clone(), None));

    let role_filter: Option<Vec<String>> = req
        .roles
        .as_ref()
        .filter(|r| !r.is_empty())
        .cloned();

    let mut per_target: Vec<PerTargetResult> = Vec::new();

    for cfg in &configs {
        if !role_passes(&cfg.role, role_filter.as_deref()) {
            continue;
        }

        // 一次性的 render: 所有 user 共享同一份 rendered content (provider /
        // model / role 内容一致; 只有目标 home 不同). 因此 hash 也只有一份,
        // 写盘后由 record_backup (内含同日+target_user dedup) 决定是否记行.
        let mut ctx: HashMap<&str, &str> = HashMap::new();
        ctx.insert("BASE_URL", provider.base_url.as_str());
        ctx.insert("API_KEY", provider.api_key.as_str());
        ctx.insert("MODEL", resolved_model.as_str());
        let rendered = render(&cfg.content, &ctx);

        for username in &req.usernames {
            let path = match target_path_for_user(agent_id, &cfg.role, username) {
                Some(p) => p,
                None => {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: String::new(),
                        status: ApplyTargetStatus::Err,
                        error: Some("no filesystem path configured".into()),
                    });
                    continue;
                }
            };

            // 备份"切换前"的内容 (这里就是 cfg.content — 上一次的源). 同
            // target_user 同日会幂等, 跨 user 不幂等 (正是 multi-user apply
            // 该有的行为 — 各自 home 都留有独立恢复点).
            let backup_res = record_backup(
                db,
                NewBackup {
                    agent_id: cfg.agent_id.clone(),
                    role: cfg.role.clone(),
                    format: cfg.format.clone(),
                    content: cfg.content.clone(),
                    reason: "switch".into(),
                    target_user: Some(username.clone()),
                },
            );
            if let Err(e) = backup_res {
                per_target.push(PerTargetResult {
                    username: username.clone(),
                    role: cfg.role.clone(),
                    path: path.clone(),
                    status: ApplyTargetStatus::Err,
                    error: Some(format!("backup failed: {e}")),
                });
                continue;
            }

            // 父目录: 失败也记为 Err, 不阻断其它 user.
            if let Some(parent) = std::path::Path::new(&path).parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: path.clone(),
                        status: ApplyTargetStatus::Err,
                        error: Some(format!("create_dir_all failed: {e}")),
                    });
                    continue;
                }
            }

            match std::fs::write(&path, &rendered) {
                Ok(()) => {
                    // 同步 db content — 与 bindings::apply_binding 行为一致.
                    // 注意: db 的 ap_agent_configs 只存一份 (agent, role), 与
                    // user 无关; 所以这步只跑一次, 但内层仍在 user 循环里,
                    // 简单起见每次都跑同一个 upsert — 同 expected_version=None
                    // 的幂等 UPDATE.
                    let upsert_res = upsert_config(
                        db,
                        agent_id,
                        UpsertConfig {
                            role: cfg.role.clone(),
                            format: cfg.format.as_str().into(),
                            content: rendered.clone(),
                            expected_version: None,
                        },
                    );
                    match upsert_res {
                        Ok(_) => {
                            per_target.push(PerTargetResult {
                                username: username.clone(),
                                role: cfg.role.clone(),
                                path: path.clone(),
                                status: ApplyTargetStatus::Ok,
                                error: None,
                            });
                        }
                        Err(e) => {
                            per_target.push(PerTargetResult {
                                username: username.clone(),
                                role: cfg.role.clone(),
                                path: path.clone(),
                                status: ApplyTargetStatus::Err,
                                error: Some(format!("upsert_config failed: {e}")),
                            });
                        }
                    }
                }
                Err(e) => {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: path.clone(),
                        status: ApplyTargetStatus::Err,
                        error: Some(e.to_string()),
                    });
                }
            }
        }
    }

    // UPSERT binding —— 与单用户 apply 行为一致, 一份 (agent, provider,
    // default_model) 写入. 没有 apply 用户数层面的语义: provider/model 是
    // "对哪些角色启用哪套凭据" 的全局决定, 与分发到几个 home 是正交的.
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_agent_provider_bindings (agent_id, provider_id, default_model_id, updated_at) \
         values (?1, ?2, ?3, ?4) \
         on conflict(agent_id) do update set provider_id = excluded.provider_id, \
         default_model_id = excluded.default_model_id, updated_at = excluded.updated_at",
        rusqlite::params![agent_id, req.provider_id, req.default_model_id, now],
    )?;

    Ok(MultiApplyResult {
        binding: Binding {
            agent_id: agent_id.into(),
            provider_id: req.provider_id,
            default_model_id: req.default_model_id,
            updated_at: now,
        },
        per_target,
    })
}

fn role_passes(role: &str, filter: Option<&[String]>) -> bool {
    match filter {
        None | Some([]) => true,
        Some(list) => list.iter().any(|r| r == role),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Non-Linux/macOS CI smoke: 编译期覆盖, 行为平台相关部分交给 Linux
    /// 测试矩阵. 这里仅验证 `role_passes` / `ApplyTargetStatus` 的纯逻辑.
    #[test]
    fn role_filter_logic_unit() {
        assert!(role_passes("settings", None));
        assert!(role_passes("settings", Some(&[])));
        assert!(role_passes("settings", Some(&["settings".into()])));
        assert!(!role_passes("settings", Some(&["other".into()])));
    }
}
