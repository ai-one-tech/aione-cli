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
use crate::agent_provider::bindings::{
    mark_touched, render_for_apply, target_path_for_user, Binding,
};
use crate::agent_provider::configs::list_configs;
use crate::agent_provider::mappings::{replace_mappings, role_models_to_new_mappings};
use crate::agent_provider::merge;
use crate::agent_provider::providers::{get_provider, ProviderKind};
use crate::db::Database;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct MultiApplyRequest {
    pub provider_id: String,
    pub default_model_id: String,
    /// Restrict the apply to a subset of roles. `None` or an empty list
    /// means "all roles for this agent" (consistent with `preview::PreviewRequest`).
    pub roles: Option<Vec<String>>,
    pub usernames: Vec<String>,
    /// 按角色的模型映射 (sonnet/opus/fable/haiku/subagent → 实际模型 + 是否 1M)。
    /// 仅 anthropic 系 (claude-code) 消费;其它 agent 忽略。空 → 全部继承默认模型。
    #[serde(default)]
    pub role_mappings: Vec<merge::RoleModel>,
    /// 默认模型是否启用 1M 上下文 (给默认模型追加小写 `[1m]` 后缀)。
    #[serde(default)]
    pub default_model_1m: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ApplyTargetStatus {
    Ok,
    Err,
    /// 官方 provider 在 (agent, role) 上没有覆盖策略 —— apply 跳过,
    /// 不算成功也不算失败, 由 UI 据此区分"未恢复"的格子.
    Skipped,
}

/// official 切换的"做了什么"。Custom 永远是 `write`; official 由
/// [`crate::agent_provider::official::render_official_config`] 决定,
/// 与 [`crate::agent_provider::bindings::PathAction`] 同义, 这里复刻一份
/// 是为了不让 multi_user_apply 复用 bindings 的私有类型.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ApplyAction {
    Write,
    Delete,
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct PerTargetResult {
    pub username: String,
    pub role: String,
    pub path: String,
    pub status: ApplyTargetStatus,
    pub action: ApplyAction,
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
///
/// **官方 provider 不依赖 DB 中的 `ap_agent_configs` 行** —— 即使从来没
/// 在「配置文件」区手动添加, 也能"恢复官方". 原因: `render_official_config`
/// 只用 (agent_id, role) 二元组就出结果, 不需要模板占位符. 我们从
/// `builtin_target_paths_unix`/`builtin_target_paths_windows` 拿到该 agent
/// 的所有 builtin (agent, role) 组合, 逐个走官方渲染策略.
pub fn apply_for_users(
    db: &Database,
    agent_id: &str,
    req: MultiApplyRequest,
) -> anyhow::Result<MultiApplyResult> {
    let provider = get_provider(db, &req.provider_id)?;
    let operation_id =
        crate::agent_provider::backups::begin_operation(db, "switch", Some(agent_id))?;

    // 按角色映射的解析上下文, 与 `bindings::apply_binding` 一致:默认模型 +
    // 默认 1M + 各角色覆盖。仅 claude-code 的 settings render 会展开 roles。
    let res = merge::ModelResolution {
        default_model: req.default_model_id.clone(),
        default_1m: req.default_model_1m,
        roles: req.role_mappings.clone(),
    };

    let role_filter: Option<Vec<String>> = req.roles.as_ref().filter(|r| !r.is_empty()).cloned();

    let mut per_target: Vec<PerTargetResult> = Vec::new();

    // 官方 provider 走 builtin roles, 不依赖 DB configs.
    let builtin_roles: Vec<(String, crate::agent_provider::configs::ConfigFormat)> =
        if provider.kind == ProviderKind::Official {
            crate::agent_provider::bindings::builtin_roles_for_agent(agent_id)
        } else {
            Vec::new()
        };
    let configs = if provider.kind == ProviderKind::Official {
        // 构造与 DB AgentConfig 同形的内存行, 给 render_for_apply / 备份 /
        // upsert_config 路径用. content = "" / format = 官方规格里的格式.
        builtin_roles
            .iter()
            .map(|(role, fmt)| crate::agent_provider::configs::AgentConfig {
                id: format!("builtin:{role}"),
                agent_id: agent_id.to_string(),
                role: role.clone(),
                format: fmt.clone(),
                content: String::new(),
                content_hash: String::new(),
                version: 0,
                updated_at: String::new(),
                // 内存占位行, 不代表用户基线。
                is_user_baseline: false,
            })
            .collect()
    } else {
        list_configs(db, agent_id)?
    };

    for cfg in &configs {
        if !role_passes(&cfg.role, role_filter.as_deref()) {
            continue;
        }

        // official 下未覆盖的 (agent, role) → 整条跳过, 每个 username 记一条 Skipped.
        let Some(rendered) = render_for_apply(&provider, cfg, &res) else {
            for username in &req.usernames {
                per_target.push(PerTargetResult {
                    username: username.clone(),
                    role: cfg.role.clone(),
                    path: String::new(),
                    status: ApplyTargetStatus::Skipped,
                    action: ApplyAction::Skipped,
                    error: None,
                });
            }
            continue;
        };

        let backup_reason = match provider.kind {
            ProviderKind::Custom => "switch",
            ProviderKind::Official => "switch-to-official",
        };

        for username in &req.usernames {
            let path = match target_path_for_user(agent_id, &cfg.role, username) {
                Some(p) => p,
                None => {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: String::new(),
                        status: ApplyTargetStatus::Err,
                        action: ApplyAction::Skipped,
                        error: Some("no filesystem path configured".into()),
                    });
                    continue;
                }
            };

            // 备份"切换前"的内容 (这里就是 cfg.content — 上一次的源). 同
            // target_user 同日会幂等, 跨 user 不幂等 (正是 multi-user apply
            // 该有的行为 — 各自 home 都留有独立恢复点). official 切换时
            // reason 用 `switch-to-official`, 与单用户流对齐, 备份面板能
            // 区分"恢复官方" vs 普通切换.
            let backup_res = record_backup(
                db,
                NewBackup {
                    agent_id: cfg.agent_id.clone(),
                    role: cfg.role.clone(),
                    format: cfg.format.clone(),
                    content: std::fs::read_to_string(&path).unwrap_or_default(),
                    reason: backup_reason.into(),
                    target_user: Some(username.clone()),
                    target_path: Some(path.clone()),
                    file_state: if std::path::Path::new(&path).exists() {
                        "present".into()
                    } else {
                        "absent".into()
                    },
                    source: "disk".into(),
                    operation_id: Some(operation_id.clone()),
                },
            );
            if let Err(e) = backup_res {
                per_target.push(PerTargetResult {
                    username: username.clone(),
                    role: cfg.role.clone(),
                    path: path.clone(),
                    status: ApplyTargetStatus::Err,
                    action: ApplyAction::Skipped,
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
                        action: ApplyAction::Skipped,
                        error: Some(format!("create_dir_all failed: {e}")),
                    });
                    continue;
                }
            }

            // 落盘: custom / official.Write 走 write 路径;
            // official.Delete 走 fs::remove_file (不存在则静默跳过, 与单用户流对齐).
            // JSON 文件不允许写出空白内容, 经 sanitize_content_for_disk 兜底为 "{}".
            let write_result: std::io::Result<()> = match rendered.action {
                crate::agent_provider::bindings::PathAction::Write => {
                    let payload = crate::agent_provider::configs::sanitize_content_for_disk(
                        &cfg.format,
                        &rendered.content,
                    );
                    std::fs::write(&path, payload)
                }
                crate::agent_provider::bindings::PathAction::Delete => {
                    let p = std::path::Path::new(&path);
                    if p.exists() {
                        std::fs::remove_file(p).map(|_| ())
                    } else {
                        Ok(())
                    }
                }
            };
            let action_kind = match rendered.action {
                crate::agent_provider::bindings::PathAction::Write => ApplyAction::Write,
                crate::agent_provider::bindings::PathAction::Delete => ApplyAction::Delete,
            };

            match write_result {
                Ok(()) => {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: path.clone(),
                        status: ApplyTargetStatus::Ok,
                        action: action_kind,
                        error: None,
                    });
                }
                Err(e) => {
                    per_target.push(PerTargetResult {
                        username: username.clone(),
                        role: cfg.role.clone(),
                        path: path.clone(),
                        status: ApplyTargetStatus::Err,
                        action: action_kind,
                        error: Some(e.to_string()),
                    });
                }
            }
        }

        // DB 同步: 与单用户 apply 一致 — 不写 content (基线), 只翻 flag。
        // 每个 cfg 只翻一次, 不在 user 循环内重复(行只一份)。
        // mark_touched 找不到行时静默跳过(官方 provider 不依赖 DB 行)。
        if let Err(e) = mark_touched(db, agent_id, &cfg.role) {
            tracing::warn!(
                agent_id,
                role = %cfg.role,
                error = %e,
                "mark_touched failed in multi_user_apply"
            );
        }
    }

    // UPSERT binding —— 与单用户 apply 行为一致, 一份 (agent, provider,
    // default_model) 写入. 没有 apply 用户数层面的语义: provider/model 是
    // "对哪些角色启用哪套凭据" 的全局决定, 与分发到几个 home 是正交的.
    //
    // 官方 provider 由 `seed_official_providers` 在启动期 upsert 到
    // ap_providers, FK 已满足, 这里无需再写占位行.
    // 持久化「按角色映射」, 与单用户 apply 一致 (映射是 per-agent, 与分发到
    // 几个 home 正交, 写一份即可)。
    replace_mappings(
        db,
        agent_id,
        role_models_to_new_mappings(&req.role_mappings),
    )?;

    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_agent_provider_bindings (agent_id, provider_id, default_model_id, default_model_1m, updated_at) \
         values (?1, ?2, ?3, ?4, ?5) \
         on conflict(agent_id) do update set provider_id = excluded.provider_id, \
         default_model_id = excluded.default_model_id, default_model_1m = excluded.default_model_1m, \
         updated_at = excluded.updated_at",
        rusqlite::params![
            agent_id,
            req.provider_id,
            req.default_model_id,
            req.default_model_1m as i64,
            now
        ],
    )?;

    let op_status = if per_target
        .iter()
        .any(|r| matches!(r.status, ApplyTargetStatus::Err))
    {
        "partial"
    } else {
        "success"
    };
    crate::agent_provider::backups::finish_operation(db, &operation_id, op_status, None)?;
    Ok(MultiApplyResult {
        binding: Binding {
            agent_id: agent_id.into(),
            provider_id: req.provider_id,
            default_model_id: req.default_model_id,
            default_model_1m: req.default_model_1m,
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
