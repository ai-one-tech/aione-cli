//! Dry-run preview of a binding apply.
//
//! `preview()` (and the underlying pure `render_configs()` helper) compute
//! the rendered content + target path that a `bindings::apply_binding` call
//! would produce, **without** writing to disk, creating backups, or mutating
//! `ap_agent_provider_bindings`. The front-end's installation-dialog uses
//! this endpoint to show live JSON/TOML previews as the operator picks a
//! different provider or model.
//
//! Splitting the pure rendering core (`render_configs`) from the DB-aware
//! wrapper (`preview`) lets us unit-test the substitution / filtering logic
//! without touching SQLite.
//!
//! Path resolution mirrors `bindings::apply_binding` — we use
//! `target_path_for_user(agent_id, role, &current_username())` for a
//! representative "preview user" so the path shown matches what apply would
//! write for the operator's own account. If username lookup fails, we
//! fall back to `dirs::home_dir()` so the UI always shows a useful path
//! (the multi-user flow uses `os_users::resolve_home_dir` per-username on
//! the apply side anyway).

use crate::agent_provider::bindings::RenderedFile;
use crate::agent_provider::configs::{hash_content, list_configs, render, AgentConfig, ConfigFormat};
use crate::agent_provider::merge;
use crate::agent_provider::os_users;
use crate::agent_provider::providers::get_provider;
use crate::db::Database;
use serde::Deserialize;

/// Body for `POST /api/agent-provider/agents/:id/binding/preview`.
///
/// `agent_id` is taken from the URL path by the handler (the path wins over
/// any value the body might carry); the body only carries the operator's
/// selection.
#[derive(Debug, Clone, Deserialize)]
pub struct PreviewRequest {
    /// URL 路径里的 agent_id 是单一真理源. body 携带 (老调用点) 时
    /// 仍然尊重 — 用 Option + handler 兜底注入.
    #[serde(default)]
    pub agent_id: Option<String>,
    pub provider_id: String,
    /// 官方 provider 不需要 model; body 里允许缺省 (handler 用空字符串兜底).
    #[serde(default)]
    pub default_model_id: Option<String>,
    /// Restrict the preview to a subset of roles. `None` or an empty list
    /// means "all roles for this agent".
    pub roles: Option<Vec<String>>,
    /// 按角色的模型映射 (sonnet/opus/fable/haiku/subagent → 实际模型 + 是否 1M)。
    /// 仅 anthropic 系 (claude-code) 消费;空 → 全部继承默认模型。
    #[serde(default)]
    pub role_mappings: Vec<merge::RoleModel>,
    /// 默认模型是否启用 1M 上下文。
    #[serde(default)]
    pub default_model_1m: bool,
}

/// Resolve a representative preview username — current OS user when known,
/// falling back to whatever `dirs::home_dir()` reports so we can always
/// produce a path-shaped string for the UI.
fn preview_username() -> String {
    if let Some(u) = os_users::current_username() {
        if !u.is_empty() {
            return u;
        }
    }
    dirs::home_dir()
        .and_then(|p| p.file_name().and_then(|s| s.to_str().map(|s| s.to_string())))
        .unwrap_or_default()
}

/// Pure rendering core. No DB, no FS — every input is passed in. `path_for`
/// is the indirection that lets tests substitute a deterministic path
/// resolver; the production `preview()` plugs in
/// `target_path_for_user(agent_id, role, &current_username())` so the
/// preview path matches what apply would write for the operator.
///
/// `provider_name` is fed into TOML merge (codex/config's
/// `[model_providers.custom].name` field). preview and apply pull the
/// same provider row, so passing `&provider.name` from `preview::preview`
/// guarantees byte-level parity between the preview textarea and the
/// on-disk file. JSON roles ignore this argument — pass an empty string.
#[allow(clippy::too_many_arguments)]
pub fn render_configs(
    provider_name: &str,
    provider_base_url: &str,
    provider_api_key: &str,
    res: &merge::ModelResolution,
    configs: &[AgentConfig],
    role_filter: Option<&[String]>,
    path_for: impl Fn(&str, &str) -> Option<String>,
) -> Vec<RenderedFile> {
    // 顶层 model 用默认模型;角色映射 (含 1M) 由 ModelResolution 在
    // claude-code/settings 的 env 家族里展开, 见 json_paths_with_model_env。
    let resolved_model = res.default_model.clone();

    let mut out = Vec::new();
    for cfg in configs {
        if !role_passes(&cfg.role, role_filter) {
            continue;
        }

        // 字段级 merge (与 bindings::render_for_apply 对齐):
        // 命中 provider_field_paths 的 (agent, role) 按 paths 变体 + cfg.format
        // 匹配 merge 函数 —— JSON 走 merge_into_baseline_json, TOML 走
        // merge_into_baseline_toml, 两者都在基线上写 provider 字段并保留
        // 非 provider 键; 未命中 / format 不匹配 fallback 到旧 `render()`
        // 字符串占位符替换。
        let rendered = if let Some(paths) = merge::provider_field_paths(&cfg.agent_id, &cfg.role) {
            match (&paths, &cfg.format) {
                (
                    merge::FieldPaths::Json(jp),
                    ConfigFormat::Json,
                ) => {
                    // claude-code/settings: 用 ModelResolution 展开角色 env;
                    // 其它 JSON 角色 extra_env 保持空 (与 apply 路径一致)。
                    let jp = merge::json_paths_with_model_env(
                        jp, &cfg.agent_id, &cfg.role, res,
                    );
                    merge::merge_into_baseline_json(
                        &cfg.content,
                        &jp,
                        provider_base_url,
                        provider_api_key,
                        &resolved_model,
                    )
                    .unwrap_or_else(|_| {
                        // merge 失败时 (baseline 非 JSON) fallback 到 render,
                        // 不让 preview 整体挂掉 —— preview 路径容忍单 role 失败。
                        let mut ctx = std::collections::HashMap::new();
                        ctx.insert("BASE_URL", provider_base_url);
                        ctx.insert("API_KEY", provider_api_key);
                        ctx.insert("MODEL", resolved_model.as_str());
                        render(&cfg.content, &ctx)
                    })
                }
                (
                    merge::FieldPaths::Toml(tp),
                    ConfigFormat::Toml,
                ) => merge::merge_into_baseline_toml(
                    &cfg.content,
                    tp,
                    provider_name,
                    provider_base_url,
                    provider_api_key,
                    &resolved_model,
                )
                .unwrap_or_else(|_| {
                    let mut ctx = std::collections::HashMap::new();
                    ctx.insert("BASE_URL", provider_base_url);
                    ctx.insert("API_KEY", provider_api_key);
                    ctx.insert("MODEL", resolved_model.as_str());
                    render(&cfg.content, &ctx)
                }),
                _ => {
                    // paths 与 cfg.format 不匹配 (例如 (claude-code, settings)
                    // 但 cfg.format=Toml) → 走老 render 字符串占位符。
                    let mut ctx = std::collections::HashMap::new();
                    ctx.insert("BASE_URL", provider_base_url);
                    ctx.insert("API_KEY", provider_api_key);
                    ctx.insert("MODEL", resolved_model.as_str());
                    render(&cfg.content, &ctx)
                }
            }
        } else {
            // 未覆盖的 (agent, role) → fallback 到 render。
            let mut ctx = std::collections::HashMap::new();
            ctx.insert("BASE_URL", provider_base_url);
            ctx.insert("API_KEY", provider_api_key);
            ctx.insert("MODEL", resolved_model.as_str());
            render(&cfg.content, &ctx)
        };
        let content_hash = hash_content(&rendered);

        // Fallback when the resolver returns None: surface a placeholder so
        // the UI can still show role + content + hash without a missing path.
        let path = path_for(&cfg.agent_id, &cfg.role)
            .unwrap_or_else(|| format!("(no path for {} / {})", cfg.agent_id, cfg.role));

        out.push(RenderedFile {
            role: cfg.role.clone(),
            path,
            content: rendered,
            content_hash,
        });
    }
    out
}

/// `None` or empty → include everything; otherwise only roles in the list.
fn role_passes(role: &str, filter: Option<&[String]>) -> bool {
    match filter {
        None | Some([]) => true,
        Some(list) => list.iter().any(|r| r == role),
    }
}

/// DB-aware wrapper. Pulls provider + configs + mappings, then delegates
/// the actual rendering to the pure [`render_configs`] helper.
///
/// `ProviderKind::Official` 时改走 [`bindings::render_for_apply`]:
/// - `Write` → 用官方最小化内容; `Delete` → content 留空, 让 UI 据此识别"将删除"
/// - `Unsupported` → 跳过, 不返回 rendered_file
pub fn preview(db: &Database, req: &PreviewRequest) -> anyhow::Result<Vec<RenderedFile>> {
    use crate::agent_provider::providers::ProviderKind;

    // 兜底: agent_id / default_model_id 都是 Option — URL 路径注入 agent_id
    // 后仍可能为空 (历史 caller), 这种情况下 bail 早返回. default_model_id
    // 官方 provider 不需要, fallback 到空串即可.
    let agent_id = req.agent_id.clone().ok_or_else(|| {
        anyhow::anyhow!("preview_request missing agent_id (path or body)")
    })?;
    let default_model_id = req.default_model_id.clone().unwrap_or_default();

    let provider = get_provider(db, &req.provider_id)?;
    let username = preview_username();
    let role_filter = req.roles.as_deref();

    // 按角色映射的解析上下文, 与 apply 路径一致。预览用请求里的 role_mappings
    // (未落库的实时选择), 不读 DB —— 这样操作员边改边看即时生效。
    let res = merge::ModelResolution {
        default_model: default_model_id.clone(),
        default_1m: req.default_model_1m,
        roles: req.role_mappings.clone(),
    };

    if provider.kind == ProviderKind::Official {
        // 官方路径不依赖 DB `ap_agent_configs` 行, 直接从 builtin roles 构造内存
        // cfg —— 用户即使从没在「配置文件」区手动添加, 也能预览.
        let builtin = crate::agent_provider::bindings::builtin_roles_for_agent(&agent_id)
            .into_iter()
            .map(|(role, format)| crate::agent_provider::configs::AgentConfig {
                id: format!("builtin:{role}"),
                agent_id: agent_id.clone(),
                role,
                format,
                content: String::new(),
                content_hash: String::new(),
                version: 0,
                updated_at: String::new(),
                // 内存占位行, 不代表用户基线; merge/render fallback 用。
                is_user_baseline: false,
            })
            .collect::<Vec<_>>();

        let mut out = Vec::new();
        for cfg in &builtin {
            if !role_passes(&cfg.role, role_filter) {
                continue;
            }
            let Some(rendered) = crate::agent_provider::bindings::render_for_apply(
                &provider,
                cfg,
                &res,
            ) else {
                continue;
            };
            let path = crate::agent_provider::bindings::target_path_for_user(
                &agent_id,
                &cfg.role,
                &username,
            )
            .unwrap_or_else(|| format!("(no path for {} / {})", cfg.agent_id, cfg.role));
            out.push(RenderedFile {
                role: cfg.role.clone(),
                path,
                // Delete 路径下 content 为空串, 由 UI (RenderedPreview) 据此
                // 显示 "将删除此文件" 而非实际内容. 这是不破坏现有
                // RenderedFile 契约的最小改动 —— 加新字段会让 web/hooks
                // 全部跟着改, 而 "空 content = 删除" 是单调语义.
                content_hash: hash_content(&rendered.content),
                content: rendered.content,
            });
        }
        return Ok(out);
    }

    let configs = list_configs(db, &agent_id)?;
    Ok(render_configs(
        &provider.name,
        &provider.base_url,
        &provider.api_key,
        &res,
        &configs,
        role_filter,
        |a, role| {
            crate::agent_provider::bindings::target_path_for_user(a, role, &username)
        },
    ))
}
