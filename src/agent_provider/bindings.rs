//! Agent ↔ Provider 绑定 + 应用到文件系统。
//!
//! 一键切换（`apply_binding`）的核心路径：
//! 1. 读 binding 请求 (provider_id, default_model_id)
//! 2. 读 agent 所有 configs + 当前 provider
//! 3. 对每个 config：先备份原内容（reason='switch'）→ 渲染占位符 →
//!    落盘到 builtin 路径 → 更新 db content（同步状态）
//! 4. UPSERT `ap_agent_provider_bindings`
//!
//! `current_binding_renders` 给 `backups.rs` 的每日定时循环复用：
//! 重新计算所有 binding 当前应渲染的内容，存档 reason='scheduled'。
//!
//! builtin agent 的目标路径写在 [`builtin_target_paths`]，与 cc-switch /
//! aione-cli 习惯一致；`target_path_for` 是为未来"自定义路径"留的钩子。
//!
//! 路径解析的形态有三种，**按调用场景选**：
//! - [`builtin_target_paths`] — 写**当前用户**的 home（`dirs::home_dir()`）。
//!   单用户流（API 落盘、daily backup）用这个。
//! - [`builtin_target_paths_unix`] / [`builtin_target_paths_windows`] —
//!   接受一个 `&Path` 作为 home 根，PR1 引入，给 per-user 流复用。
//! - [`target_path_for_user`] — 直接传用户名，内部走
//!   [`crate::agent_provider::os_users::resolve_home_dir`]，
//!   给出多用户 apply 的入口。

use crate::agent_provider::backups::{record_backup, NewBackup};
use crate::agent_provider::configs::{
    hash_content, list_configs, render, AgentConfig, ConfigFormat,
};
use crate::agent_provider::mappings::{
    mappings_to_lookup, replace_mappings, role_models_to_new_mappings,
};
use crate::agent_provider::merge;
use crate::agent_provider::official::{self, OfficialRender};
use crate::agent_provider::providers::{get_provider, Provider, ProviderKind};
use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Binding {
    pub agent_id: String,
    pub provider_id: String,
    pub default_model_id: String,
    /// 默认模型是否声明支持 1M 上下文。随 binding 走, 空角色继承该值。
    /// 老库 (无 default_model_1m 列) 读出为 false; wire 层 `#[serde(default)]`
    /// 兜底旧客户端。
    #[serde(default)]
    pub default_model_1m: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
// Wired in Task 11: HTTP API layer (apply binding request body).
#[allow(dead_code)]
pub struct ApplyBindingRequest {
    pub provider_id: String,
    pub default_model_id: String,
    /// anthropic 角色模型映射 (sonnet/opus/fable/haiku/subagent)。
    /// 空 = 无映射, 各角色继承默认模型 (旧行为的超集)。旧客户端不带 → 空。
    #[serde(default)]
    pub role_mappings: Vec<merge::RoleModel>,
    /// 默认模型是否 1M。旧客户端不带 → false。
    #[serde(default)]
    pub default_model_1m: bool,
}

#[derive(Debug, Clone, Serialize)]
// Wired in Task 11: HTTP API layer (apply binding response body).
#[allow(dead_code)]
pub struct ApplyBindingResult {
    pub binding: Binding,
    pub rendered_files: Vec<RenderedFile>,
}

#[derive(Debug, Clone, Serialize)]
// Wired in Task 11: HTTP API layer (rendered file preview in apply response).
// `content` is populated by `apply_binding` (for the response payload) and by
// `preview::render_configs` (for the dry-run preview endpoint); both paths
// guarantee the field is set so serde consumers can rely on it being present.
#[allow(dead_code)]
pub struct RenderedFile {
    pub role: String,
    pub path: String,
    /// Rendered file content (after `{{KEY}}` substitution). Included so the
    /// front-end can show an inline preview without a second request. The
    /// apply path stores this in `ap_agent_configs.content`; the preview path
    /// computes it without touching disk.
    pub content: String,
    pub content_hash: String,
}

// Wired in Task 11: HTTP API layer (single binding lookup).
#[allow(dead_code)]
pub fn get_binding(db: &Database, agent_id: &str) -> anyhow::Result<Option<Binding>> {
    let conn = db.conn()?;
    let res = conn
        .query_row(
            "select agent_id, provider_id, default_model_id, default_model_1m, updated_at \
             from ap_agent_provider_bindings where agent_id = ?1",
            [agent_id],
            |r| {
                Ok(Binding {
                    agent_id: r.get(0)?,
                    provider_id: r.get(1)?,
                    default_model_id: r.get(2)?,
                    // default_model_1m 存 INTEGER 0/1, 读成 bool。
                    default_model_1m: r.get::<_, i64>(3)? != 0,
                    updated_at: r.get(4)?,
                })
            },
        )
        .ok();
    Ok(res)
}

/// 计算"当前每个 binding 对应 (agent, role) 应渲染出来的内容"。
/// 给 `backups::run_scheduled_backup` 复用：定时备份就是把这里的结果写表。
///
/// JOIN 路径：`ap_agent_provider_bindings` × `ap_agent_configs` × `ap_providers`，
/// 对每个 (agent, role) 构造 ctx（BASE_URL / API_KEY / MODEL = default_model_id）
/// 并 `render`。
// Wired in Task 8: backups scheduled loop (already called).
#[allow(dead_code)]
pub fn current_binding_renders(
    db: &Database,
) -> anyhow::Result<Vec<(String, String, ConfigFormat, String)>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select b.agent_id, c.role, c.format, c.content, p.base_url, p.api_key, b.default_model_id \
         from ap_agent_provider_bindings b \
         join ap_agent_configs c on c.agent_id = b.agent_id \
         join ap_providers p on p.id = b.provider_id",
    )?;
    let rows = stmt.query_map([], |r| {
        let format: String = r.get(2)?;
        let parsed = ConfigFormat::parse(&format).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(
                format!("invalid format in ap_agent_configs row: {e}").into(),
            )
        })?;
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            parsed,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (agent_id, role, format, content, base_url, api_key, default_model) = row?;
        let mut ctx = std::collections::HashMap::new();
        ctx.insert("BASE_URL", base_url.as_str());
        ctx.insert("API_KEY", api_key.as_str());
        ctx.insert("MODEL", default_model.as_str());
        let rendered = render(&content, &ctx);
        out.push((agent_id, role, format, rendered));
    }
    Ok(out)
}

/// 落盘时对目标文件的处置方式。
///
/// custom provider 永远是 `Write`；official provider 由
/// [`official::render_official_config`] 决定（gemini-cli 是 `Delete`，
/// 其余内置组合都是 `Write`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathAction {
    Write,
    Delete,
}

/// 一个 config 在 apply 时应当产生的结果。`None` 表示这一条要整个跳过
/// （official 下未覆盖的 (agent, role) 组合），调用方不落盘也不记入
/// `rendered_files`。
pub struct RenderedForApply {
    pub content: String,
    pub action: PathAction,
}

/// 按 provider 种类决定单个 config 的落盘内容与动作。
///
/// **字段级 merge**（Step 2 核心）: custom provider 路径下若
/// `merge::provider_field_paths` 命中 (agent, role), 走
/// `merge::merge_into_baseline_json` —— 在基线 JSON 上按 JSON Pointer
/// 写入 `BASE_URL` / `API_KEY` / `MODEL` 三个 provider 字段, 其它键
/// (`mcpServers` / `permissions` / `theme` / 自定义键) **原样保留**。
/// 这是「基线永不丢」的根: DB 里的 content 是基线, apply 时只换 3 个字段。
///
/// 未命中 paths 的 (agent, role)（如 `codex/config` TOML / `gemini-cli/settings`
/// / `hermes/config`）fallback 到旧 `render()` 行为 —— 保持字符串占位符替换,
/// 避免回归未涉及的 agent。后续 Step 接入 `toml_edit` 后这些 role 也走 merge。
///
/// - [`ProviderKind::Custom`]: 基线 = `cfg.content` (来自 DB), merge 写入 provider 字段。
/// - [`ProviderKind::Official`]: 基线优先用 `cfg.content`, 否则用官方字面量作为
///   基线起点。merge 写入的是 provider 行的 base_url/api_key (官方行这两个
///   字段为 "", 即"清空",与"恢复官方 = 出厂默认"语义一致)。
/// - `OfficialRender::Delete` (gemini-cli/settings) 走删除动作, 不调用 merge。
/// - `OfficialRender::Unsupported` 返回 `None` 让调用方跳过。
pub fn render_for_apply(
    provider: &Provider,
    cfg: &AgentConfig,
    res: &merge::ModelResolution,
) -> Option<RenderedForApply> {
    match provider.kind {
        ProviderKind::Custom => {
            // custom 永远有 cfg.content(从 DB 读)。按 (agent, role) 选 merge 路径:
            // JSON 角色走 merge_into_baseline_json, TOML 角色走
            // merge_into_baseline_toml, 两者都基于 baseline 写入 provider 字段
            // 并保留非 provider 键。format 与 paths 变体不匹配 (例: (claude-code,
            // settings) 但 cfg.format=Toml) → 退回老 render() 字符串占位符。
            if let Some(paths) = merge::provider_field_paths(&cfg.agent_id, &cfg.role) {
                let merged: Option<String> = match (&paths, &cfg.format) {
                    (merge::FieldPaths::Json(jp), ConfigFormat::Json) => {
                        // claude-code/settings: 用 ModelResolution 展开角色 env
                        // (ANTHROPIC_MODEL + SONNET/OPUS/FABLE/HAIKU 的
                        // _MODEL/_MODEL_NAME + 可选 SUBAGENT)。其它 JSON 角色
                        // extra_env 保持空。顶层 model 传 res.default_model
                        // (claude-code paths.model=None, 不会写顶层)。
                        let jp =
                            merge::json_paths_with_model_env(jp, &cfg.agent_id, &cfg.role, res);
                        merge::merge_into_baseline_json(
                            &cfg.content,
                            &jp,
                            &provider.base_url,
                            &provider.api_key,
                            &res.default_model,
                        )
                        .ok()
                    }
                    (merge::FieldPaths::Toml(tp), ConfigFormat::Toml) => {
                        merge::merge_into_baseline_toml(
                            &cfg.content,
                            tp,
                            &provider.name,
                            &provider.base_url,
                            &provider.api_key,
                            &res.default_model,
                        )
                        .ok()
                    }
                    // paths 变体与 cfg.format 不匹配 (例: (claude-code, settings)
                    // 但 cfg.format=Toml) → 退回老 render() 字符串占位符分支。
                    _ => None,
                };
                if let Some(content) = merged {
                    return Some(RenderedForApply {
                        content,
                        action: PathAction::Write,
                    });
                }
            }
            let mut ctx = std::collections::HashMap::new();
            ctx.insert("BASE_URL", provider.base_url.as_str());
            ctx.insert("API_KEY", provider.api_key.as_str());
            ctx.insert("MODEL", res.default_model.as_str());
            Some(RenderedForApply {
                content: render(&cfg.content, &ctx),
                action: PathAction::Write,
            })
        }
        ProviderKind::Official => {
            match official::render_official_config(&cfg.agent_id, &cfg.role) {
                OfficialRender::Write(default_content, format) => {
                    // 选取基线: cfg.content 非空 → 用 cfg.content;否则用官方字面量作为起点。
                    let baseline = if !cfg.content.trim().is_empty() {
                        cfg.content.clone()
                    } else {
                        default_content.clone()
                    };
                    // 官方路径同样按 paths 变体 + format 匹配:
                    // - JSON + Json → merge_into_baseline_json (model="", official 不写 model)
                    // - TOML + Toml → merge_into_baseline_toml (model="", 同上)
                    // 不匹配时退回「用官方字面量」的旧行为。
                    if let Some(paths) = merge::provider_field_paths(&cfg.agent_id, &cfg.role) {
                        let merged: Option<String> = match (&paths, &format) {
                            (merge::FieldPaths::Json(jp), ConfigFormat::Json) => {
                                merge::merge_into_baseline_json(
                                    &baseline,
                                    jp,
                                    &provider.base_url,
                                    &provider.api_key,
                                    "",
                                )
                                .ok()
                            }
                            (merge::FieldPaths::Toml(tp), ConfigFormat::Toml) => {
                                merge::merge_into_baseline_toml(
                                    &baseline,
                                    tp,
                                    &provider.name,
                                    &provider.base_url,
                                    &provider.api_key,
                                    "",
                                )
                                .ok()
                            }
                            // paths 变体与 cfg.format 不匹配 → 退回「直接用官方字面量」。
                            _ => None,
                        };
                        if let Some(content) = merged {
                            return Some(RenderedForApply {
                                content,
                                action: PathAction::Write,
                            });
                        }
                    }
                    // merge 路径未覆盖 → 直接用官方字面量 (旧行为)。
                    Some(RenderedForApply {
                        content: default_content,
                        action: PathAction::Write,
                    })
                }
                OfficialRender::Delete => Some(RenderedForApply {
                    content: String::new(),
                    action: PathAction::Delete,
                }),
                OfficialRender::Unsupported => None,
            }
        }
    }
}

/// 一键切换：渲染 + 备份 + 落盘 + 更新 binding。
///
/// 流程：
/// 1. 读 provider（kind / base_url / api_key）
/// 2. 读 agent 所有 configs + 所有 mappings
/// 3. 对每个 config：
///    - 备份原内容（custom 用 reason='switch'，official 用
///      reason='switch-to-official'，同日幂等）——**必须在改盘之前**，
///      这是唯一的还原凭据
///    - 解析 default_model_id：若 mappings 里有 (source_model == default_model_id)，
///      使用映射的 target_model；否则直接用 default_model_id
///    - 走 [`render_for_apply`] 得到 (content, format, action)；official 下
///      未覆盖的 (agent, role) 返回 None → 整条跳过，不落盘也不进
///      `rendered_files`
///    - 通过 `target_path_for` 找 builtin 路径 → 创建父目录 →
///      `Write` 写文件 / `Delete` 删文件（文件不存在时静默跳过）
///    - `upsert_config` 同步 db content
///    - 追加一条 RenderedFile
/// 4. UPSERT binding 表
///
/// 若 agent 没有 builtin 路径（`target_path_for` 返回 None），当前 cfg 报错
/// 短路返回；调用方负责先配好 AGENT_REGISTRY。
// Wired in Task 11: HTTP API layer (POST apply binding endpoint).
#[allow(dead_code)]
pub fn apply_binding(
    db: &Database,
    agent_id: &str,
    req: ApplyBindingRequest,
) -> anyhow::Result<ApplyBindingResult> {
    let provider = get_provider(db, &req.provider_id)?;
    let operation_id =
        crate::agent_provider::backups::begin_operation(db, "switch", Some(agent_id))?;
    // 旧的 source→target 映射查表(mappings_to_lookup)已不再消费:模型映射语义
    // 改为「按角色映射」(sonnet/opus/… → 实际模型 + 是否 1M), 在渲染时经
    // ModelResolution 展开到 settings.json 的 env 家族。保留 import 以维持
    // module surface。
    let _ = mappings_to_lookup;

    // 按角色映射的解析上下文:默认模型 + 默认 1M + 各角色覆盖。仅
    // anthropic 系 (claude-code) 会消费 roles;其它 agent 的 render_for_apply
    // 只取 res.default_model。
    let res = merge::ModelResolution {
        default_model: req.default_model_id.clone(),
        default_1m: req.default_model_1m,
        roles: req.role_mappings.clone(),
    };

    // 官方 provider 不依赖 DB `ap_agent_configs` —— 用户即使从没在
    // 「配置文件」区手动添加, 也能"恢复官方". 直接从 builtin roles 构造
    // 内存行. custom 路径仍走 list_configs.
    let configs: Vec<AgentConfig> = if provider.kind == ProviderKind::Official {
        builtin_roles_for_agent(agent_id)
            .into_iter()
            .map(|(role, format)| AgentConfig {
                id: format!("builtin:{role}"),
                agent_id: agent_id.to_string(),
                role,
                format,
                content: String::new(),
                content_hash: String::new(),
                version: 0,
                updated_at: String::new(),
                // 内存占位行, 不代表用户基线; render_for_apply 看到 cfg.id
                // 形如 "builtin:..." 会走 fallback, flag 不影响行为。
                is_user_baseline: false,
            })
            .collect()
    } else {
        list_configs(db, agent_id)?
    };

    let mut rendered_files = Vec::new();

    // official 切换单独用一个 reason，让备份面板能把「恢复官方」与普通
    // 换服务商区分开（Task 10 冒烟就是按这个字段核对的）。
    let backup_reason = match provider.kind {
        ProviderKind::Custom => "switch",
        ProviderKind::Official => "switch-to-official",
    };

    for cfg in &configs {
        // 备份切换前的内容（record_backup 内同日幂等）。放在渲染之前，
        // 保证任何写/删之前盘上内容都已存档。
        let _ = record_backup(
            db,
            NewBackup {
                agent_id: cfg.agent_id.clone(),
                role: cfg.role.clone(),
                format: cfg.format.clone(),
                // 官方路径下 `cfg.content` 是占位空串 (我们从 builtin roles
                // 构造内存行时填的). 备份应该录"切换前盘上文件的内容",
                // 这样用户在「备份历史」点恢复能拿到原本的内容.
                content: backup_source_content(agent_id, &cfg.role, &cfg.content),
                reason: backup_reason.into(),
                target_user: None,
                target_path: target_path_for(agent_id, &cfg.role),
                file_state: if target_path_for(agent_id, &cfg.role)
                    .as_deref()
                    .map(std::path::Path::new)
                    .map(|p| p.exists())
                    .unwrap_or(false)
                {
                    "present".into()
                } else {
                    "absent".into()
                },
                source: "disk".into(),
                operation_id: Some(operation_id.clone()),
            },
        )?;

        // official 下未覆盖的 (agent, role) → 整条跳过。
        let Some(rendered) = render_for_apply(&provider, cfg, &res) else {
            continue;
        };
        let content_hash = hash_content(&rendered.content);

        // 落盘（builtin 路径由 `target_path_for` 解析）
        let path = target_path_for(agent_id, &cfg.role).ok_or_else(|| {
            anyhow::anyhow!(
                "no filesystem path configured for agent '{agent_id}' role '{}'",
                cfg.role
            )
        })?;
        match rendered.action {
            PathAction::Write => {
                if let Some(parent) = std::path::Path::new(&path).parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let payload = crate::agent_provider::configs::sanitize_content_for_disk(
                    &cfg.format,
                    &rendered.content,
                );
                std::fs::write(&path, payload)?;
            }
            // 已经不存在就当作已达成目标——重复「恢复官方」不该报错。
            PathAction::Delete => {
                let p = std::path::Path::new(&path);
                if p.exists() {
                    std::fs::remove_file(p)?;
                }
            }
        }

        // DB 同步: **不**写 content —— content 是基线, apply 只换 3 个
        // provider 字段, 基线本身永不被 apply 覆盖。这里只翻 flag + 刷
        // updated_at, 让 `is_user_baseline` 反映「这条 row 被触碰过」。
        // 磁盘文件已由上方 PathAction::Write/Delete 写好, 与 DB 解耦。
        mark_touched(db, agent_id, &cfg.role)?;

        rendered_files.push(RenderedFile {
            role: cfg.role.clone(),
            path,
            content: rendered.content,
            content_hash,
        });
    }

    // 持久化「按角色映射」: 复用 ap_agent_model_mappings, source_model=角色键。
    // actual_model 为空的角色不落库 (继承默认)。GET binding 时前端据此回填
    // 映射编辑器。空列表 → 整表清空, 与旧映射语义解耦。
    replace_mappings(
        db,
        agent_id,
        role_models_to_new_mappings(&req.role_mappings),
    )?;

    // UPSERT binding. 官方 provider 由 `seed_official_providers` 在启动期
    // upsert 到 ap_providers, FK 已满足, 这里无需再写占位行.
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

    crate::agent_provider::backups::finish_operation(db, &operation_id, "success", None)?;
    Ok(ApplyBindingResult {
        binding: Binding {
            agent_id: agent_id.into(),
            provider_id: req.provider_id,
            default_model_id: req.default_model_id,
            default_model_1m: req.default_model_1m,
            updated_at: now,
        },
        rendered_files,
    })
}

/// Apply 路径专用: 把 `ap_agent_configs` 行的 `is_user_baseline` 翻成 1 并刷新
/// `updated_at`,**不**改 content(content 是基线, apply 不覆盖)。
/// `apply_binding` / `apply_for_users` 在磁盘写完后调用, 让 flag 反映
/// 「这条 row 被触碰过」; seed_builtin_configs 仍负责插入时的 flag = 0。
///
/// 找不到对应行时静默跳过 (apply 路径里"行不存在"是合法状态——官方 provider
/// 不依赖 DB 行)。upsert_config 路径依然负责用户编辑保存的完整 INSERT/UPDATE。
pub(crate) fn mark_touched(db: &Database, agent_id: &str, role: &str) -> anyhow::Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "update ap_agent_configs \
         set is_user_baseline = 1, updated_at = ?1 \
         where agent_id = ?2 and role = ?3",
        rusqlite::params![now, agent_id, role],
    )?;
    Ok(())
}

/// 给官方 apply 路径用的备份源读取: 先尝试盘上 builtin target path, 读不到
/// 则 fallback 到 cfg.content (custom 路径的"模板占位符"内容). 官方切换
/// 的备份语义是"切换前的真实盘上文件", 这才是用户在「备份历史」里点恢复
/// 想拿回的东西.
fn backup_source_content(agent_id: &str, role: &str, cfg_content: &str) -> String {
    match target_path_for(agent_id, role) {
        Some(path) if std::path::Path::new(&path).exists() => {
            std::fs::read_to_string(&path).unwrap_or_else(|_| cfg_content.to_string())
        }
        _ => cfg_content.to_string(),
    }
}

/// builtin agent 的文件系统路径约定。
/// 本期 hard-code（与 cc-switch / aione-cli 习惯一致）：
/// - claude-code: ~/.claude/settings.json
/// - codex:        ~/.codex/auth.json + ~/.codex/config.toml
/// - gemini-cli:   ~/.gemini/settings.json
/// - hermes:       ~/.hermes/config.json
///
/// 使用 `dirs::home_dir()` 解析 `~`，尊重 `$HOME`（测试可通过 `set_var("HOME", tmp)`
/// 隔离落盘路径）。
///
/// 平台分支是**实现细节**：返回值与 OS 约定一致（`/` on unix，`\` on
/// windows）；调用方永远拿字符串。
// Wired in Task 11: HTTP API layer (path preview for UI).
#[allow(dead_code)]
pub fn builtin_target_paths(agent_id: &str, role: &str) -> Option<String> {
    let home = dirs::home_dir()?;
    builtin_target_paths_for(agent_id, role, &home)
}

/// 列出 `agent_id` 在 builtin 路径表里覆盖的所有 (role, format) 组合.
/// `multi_user_apply` 的官方路径用它当"工作表": 用户即使没在 DB 里
/// seed 过 `ap_agent_configs` 行, 也能恢复官方. format 由 builtin
/// 路径的扩展名反推 (.json → Json, .toml → Toml); 不会与现有 builtin
/// 表冲突, 改 [`builtin_target_relpath`] 时必须同步这里.
pub fn builtin_roles_for_agent(
    agent_id: &str,
) -> Vec<(String, crate::agent_provider::configs::ConfigFormat)> {
    use crate::agent_provider::configs::ConfigFormat;
    let roles: Vec<String> = match agent_id {
        "claude-code" => vec!["settings".into()],
        "codex" => vec!["auth".into(), "config".into()],
        "gemini-cli" => vec!["settings".into()],
        "hermes" => vec!["config".into()],
        _ => Vec::new(),
    };
    roles
        .into_iter()
        .map(|role| {
            let fmt = match builtin_target_relpath(agent_id, &role) {
                Some(s) if s.ends_with(".toml") => ConfigFormat::Toml,
                _ => ConfigFormat::Json,
            };
            (role, fmt)
        })
        .collect()
}

/// Resolve `(agent_id, role)` against a caller-provided home directory.
/// Unix builds use `/` separators; Windows builds use `\`. The
/// `(agent_id, role) → relative-suffix` table is the same on both
/// platforms — only the join separator changes.
#[allow(dead_code)] // consumed by PR2's multi-user apply path.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn builtin_target_paths_unix(agent_id: &str, role: &str, user_home: &Path) -> Option<String> {
    let rel = builtin_target_relpath(agent_id, role)?;
    let home = user_home.to_str()?;
    Some(format!("{home}/{rel}"))
}

#[allow(dead_code)] // consumed by PR2's multi-user apply path.
#[cfg(target_os = "windows")]
pub fn builtin_target_paths_windows(
    agent_id: &str,
    role: &str,
    user_home: &Path,
) -> Option<String> {
    let rel = builtin_target_relpath(agent_id, role)?;
    let home = user_home.to_str()?;
    Some(format!("{home}\\{rel}"))
}

/// `(agent_id, role) → relative-path-suffix` mapping. Single source
/// of truth used by every variant of `builtin_target_paths*`. The
/// platform-specific variants append either `/` (POSIX) or `\`
/// (Win32) when joining the home directory and this suffix.
fn builtin_target_relpath(agent_id: &str, role: &str) -> Option<&'static str> {
    match (agent_id, role) {
        ("claude-code", "settings") => Some(".claude/settings.json"),
        ("codex", "auth") => Some(".codex/auth.json"),
        ("codex", "config") => Some(".codex/config.toml"),
        ("gemini-cli", "settings") => Some(".gemini/settings.json"),
        ("hermes", "config") => Some(".hermes/config.json"),
        _ => None,
    }
}

/// Single dispatch point for `builtin_target_paths` and the per-OS
/// per-home helpers. Keeps the cfg-branching in one place so adding a
/// new OS later is a one-liner.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn builtin_target_paths_for(agent_id: &str, role: &str, home: &Path) -> Option<String> {
    builtin_target_paths_unix(agent_id, role, home)
}

#[cfg(target_os = "windows")]
fn builtin_target_paths_for(agent_id: &str, role: &str, home: &Path) -> Option<String> {
    builtin_target_paths_windows(agent_id, role, home)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn builtin_target_paths_for(_agent_id: &str, _role: &str, _home: &Path) -> Option<String> {
    None
}

/// 找 (agent_id, role) 的目标路径：优先 builtin，无则返回 None。
/// 未来若加"自定义路径"，在这里合并（先查 ap_agent_config_targets 表，
/// 再 fallthrough 到 builtin）。
// Wired in Task 11: HTTP API layer (path preview for UI).
#[allow(dead_code)]
pub fn target_path_for(agent_id: &str, role: &str) -> Option<String> {
    builtin_target_paths(agent_id, role)
}

/// 找 `(agent_id, role)` 对**指定 OS 用户**的 builtin 目标路径。
///
/// 这条路径给多用户 apply 流用：操作员在前端选了 N 个 username，
/// 每个 username 都用这个函数独立解析 → 写盘。`resolve_home_dir`
/// 的错误（用户不存在 / 没权限 / 平台不支持）被合并成 `None`，由
/// 调用方决定是跳过、报错还是隐藏 UI。
///
/// 路径分隔符跟随平台（`/` on unix，`\` on windows）。
#[allow(dead_code)] // consumed by PR2's multi-user apply path.
pub fn target_path_for_user(agent_id: &str, role: &str, username: &str) -> Option<String> {
    let home = crate::agent_provider::os_users::resolve_home_dir(username).ok()?;
    builtin_target_paths_for(agent_id, role, &home)
}
