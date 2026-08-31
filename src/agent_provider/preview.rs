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
use crate::agent_provider::mappings::{list_mappings, mappings_to_lookup, ModelMapping};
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
    default_model_id: &str,
    mappings: &[ModelMapping],
    configs: &[AgentConfig],
    role_filter: Option<&[String]>,
    path_for: impl Fn(&str, &str) -> Option<String>,
) -> Vec<RenderedFile> {
    let _lookup = mappings_to_lookup(mappings);

    // 模型解析：用户选的 default_model_id 直接当作最终 model —— 不再走
    // mappings 的 source → target 改写 (UI 已隐藏)。`mappings` 入参 /
    // `mappings_to_lookup` 都保留以维持调用方接口稳定, 后续恢复映射语义
    // 时只需把这一行换回 lookup 查询即可。
    let resolved_model = default_model_id.to_string();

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
                ) => merge::merge_into_baseline_json(
                    &cfg.content,
                    jp,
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
                }),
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
    let mappings = list_mappings(db, &agent_id)?;
    let username = preview_username();
    let role_filter = req.roles.as_deref();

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

        let _lookup = mappings_to_lookup(&mappings);
        // 与 render_configs / apply_binding 保持一致: 用户选的模型直接
        // 落到磁盘, 不再走映射改写。
        let resolved_model = default_model_id.clone();

        let mut out = Vec::new();
        for cfg in &builtin {
            if !role_passes(&cfg.role, role_filter) {
                continue;
            }
            let Some(rendered) = crate::agent_provider::bindings::render_for_apply(
                &provider,
                cfg,
                &resolved_model,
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
        &default_model_id,
        &mappings,
        &configs,
        role_filter,
        |a, role| {
            crate::agent_provider::bindings::target_path_for_user(a, role, &username)
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::configs::ConfigFormat;

    fn fixture_config(agent_id: &str, role: &str, content: &str) -> AgentConfig {
        AgentConfig {
            id: format!("cfg-{role}"),
            agent_id: agent_id.into(),
            role: role.into(),
            format: ConfigFormat::Json,
            content: content.into(),
            content_hash: hash_content(content),
            version: 1,
            updated_at: "2026-08-29T00:00:00Z".into(),
            // 单测 fixture: flag 取任意值, 不影响被测路径 (render_configs 还没消费 flag)。
            is_user_baseline: false,
        }
    }

    fn fixture_mapping(source: &str, target: &str) -> ModelMapping {
        ModelMapping {
            id: format!("map-{source}"),
            agent_id: "claude-code".into(),
            source_model: source.into(),
            target_model: target.into(),
            extra_params: None,
        }
    }

    /// Stable path resolver for tests — we don't care about real OS user
    /// resolution here, just that `path_for` is called with the right args.
    fn test_path_for(agent_id: &str, role: &str) -> Option<String> {
        Some(format!("/home/alice/agent/{agent_id}/{role}.json"))
    }

    #[test]
    fn render_configs_substitutes_base_url_api_key_and_resolved_model() {
        // 字段级 merge (Step 2 行为): 基线 JSON 上按 JSON Pointer 注入 base_url
        // / api_key / (可选) model, 其它键原样保留。claude-code/settings 的
        // paths.model = None, 改走 extra_env 把用户选的 default_model_id 同时
        // 写入 ANTHROPIC_MODEL + ANTHROPIC_DEFAULT_HAIKU/SONNET/OPUS_MODEL。
        // 模型映射 UI 已隐藏 —— 这里 fixture 的 mapping (claude-opus-4 → gpt-4o)
        // 不再被消费, 磁盘上必须是 default_model_id (`claude-opus-4`), 不是 target。
        let configs = vec![
            fixture_config(
                "claude-code",
                "settings",
                r#"{"env":{"OLD_KEY":"old"},"theme":"dark"}"#,
            ),
        ];
        let mappings = vec![fixture_mapping("claude-opus-4", "gpt-4o")];

        let out = render_configs(
            "example",
            "https://api.example.com/v1",
            "sk-test-abc",
            "claude-opus-4",
            &mappings,
            &configs,
            None,
            test_path_for,
        );

        assert_eq!(out.len(), 1);
        let rf = &out[0];
        assert_eq!(rf.role, "settings");
        assert_eq!(rf.path, "/home/alice/agent/claude-code/settings.json");
        // Provider 字段按 JSON Pointer 注入 env 子树。
        assert!(rf.content.contains("https://api.example.com/v1"));
        assert!(rf.content.contains("sk-test-abc"));
        // 基线非 provider 字段原样保留。
        assert!(rf.content.contains("OLD_KEY"));
        assert!(rf.content.contains("dark"));
        // 用户选定的 default_model_id 直接落到 4 个 ANTHROPIC_MODEL env,
        // 不再走 mappings 的 source→target 改写 —— `gpt-4o` 不应出现。
        assert!(rf.content.contains("ANTHROPIC_MODEL"));
        assert!(rf.content.contains("ANTHROPIC_DEFAULT_HAIKU_MODEL"));
        assert!(rf.content.contains("ANTHROPIC_DEFAULT_SONNET_MODEL"));
        assert!(rf.content.contains("ANTHROPIC_DEFAULT_OPUS_MODEL"));
        assert!(!rf.content.contains("gpt-4o"));
        assert!(!rf.content.contains("{{"));
        // Hash should match the rendered content.
        assert_eq!(rf.content_hash, hash_content(&rf.content));
    }

    #[test]
    fn render_configs_keeps_default_model_when_no_mapping_hit() {
        // claude-code/settings 的 merge 路径不写 model 字段 —— 这里验证
        // 即使用户传入 default_model_id, 也不会被注入基线 JSON 的 model 键;
        // 基线里原有的 model 值原样保留。
        let configs = vec![fixture_config(
            "claude-code",
            "settings",
            r#"{"model":"original"}"#,
        )];

        let out = render_configs(
            "example",
            "https://x",
            "k",
            "unmapped-model",
            &[],
            &configs,
            None,
            test_path_for,
        );

        assert_eq!(out.len(), 1);
        let parsed: serde_json::Value = serde_json::from_str(&out[0].content).unwrap();
        // merge 不动 model 字段; 基线原值 "original" 保留; unmapped-model
        // 没被注入(因为 paths.model = None)。
        assert_eq!(parsed["model"], "original");
    }

    #[test]
    fn render_configs_filters_by_role_list() {
        let configs = vec![
            fixture_config("claude-code", "settings", r#"{"a":1}"#),
            fixture_config("claude-code", "auth", r#"{"b":2}"#),
            fixture_config("claude-code", "config", r#"{"c":3}"#),
        ];

        // None → all three
        let all = render_configs("p", "u", "k", "m", &[], &configs, None, test_path_for);
        assert_eq!(all.len(), 3);

        // Empty list → all three (None and empty are equivalent)
        let empty_filter = render_configs("p", "u", "k", "m", &[], &configs, Some(&[]), test_path_for);
        assert_eq!(empty_filter.len(), 3);

        // Single role → just that one
        let just_settings = render_configs(
            "p",
            "u",
            "k",
            "m",
            &[],
            &configs,
            Some(&["settings".into()]),
            test_path_for,
        );
        assert_eq!(just_settings.len(), 1);
        assert_eq!(just_settings[0].role, "settings");

        // Multiple roles
        let two = render_configs(
            "p",
            "u",
            "k",
            "m",
            &[],
            &configs,
            Some(&["settings".into(), "auth".into()]),
            test_path_for,
        );
        let mut got: Vec<&str> = two.iter().map(|r| r.role.as_str()).collect();
        got.sort();
        assert_eq!(got, vec!["auth", "settings"]);

        // Unknown role filter → empty (no panic)
        let none = render_configs(
            "p",
            "u",
            "k",
            "m",
            &[],
            &configs,
            Some(&["nope".into()]),
            test_path_for,
        );
        assert!(none.is_empty());
    }

    #[test]
    fn role_passes_treats_none_and_empty_as_allow_all() {
        assert!(role_passes("settings", None));
        assert!(role_passes("settings", Some(&[])));
        assert!(role_passes("settings", Some(&["settings".into()])));
        assert!(!role_passes("settings", Some(&["other".into()])));
    }

    #[test]
    fn render_configs_uses_placeholder_when_path_resolver_returns_none() {
        let configs = vec![fixture_config("claude-code", "settings", "{}")];

        let out = render_configs(
            "p",
            "u",
            "k",
            "m",
            &[],
            &configs,
            None,
            |_a, _r| None,
        );

        assert_eq!(out.len(), 1);
        assert!(out[0].path.contains("no path for"));
        // Content + hash still computed even when path is a placeholder.
        // 新行为走 merge 路径 (claude-code/settings 命中 provider_field_paths),
        // baseline `{}` 经过 merge 后 = `{"env":{"ANTHROPIC_AUTH_TOKEN":"k","ANTHROPIC_BASE_URL":"u"}}`。
        let parsed: serde_json::Value = serde_json::from_str(&out[0].content).unwrap();
        assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "k");
        assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "u");
        assert_eq!(out[0].content_hash, hash_content(&out[0].content));
    }

    #[test]
    fn render_configs_substitutes_into_toml_baseline_for_codex_config() {
        // 真实 codex/config.toml 样例(对齐 baseline_refresh.rs 的 disk_toml
        // fixture),验证 preview 路径与 apply 走同一份 merge_into_baseline_toml:
        // 顶层 model_provider/model 注入、[model_providers.custom] 段
        // base_url/api_key/name 注入、disable_response_storage/web_search /
        // [projects.*] 原样保留。
        let disk_toml = r#"disable_response_storage = true
web_search = "disabled"

[projects."/root"]
trust_level = "trusted"

[projects."/data/source/aione-cli"]
trust_level = "trusted"
"#;
        let configs = vec![fixture_config("codex", "config", disk_toml)];
        let mappings = vec![];

        let out = render_configs(
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-test",
            "MiniMax-M3",
            &mappings,
            &configs,
            None,
            test_path_for,
        );

        assert_eq!(out.len(), 1);
        let doc: toml_edit::DocumentMut = out[0].content.parse().unwrap();
        assert_eq!(doc["model_provider"].as_str(), Some("custom"));
        assert_eq!(doc["model"].as_str(), Some("MiniMax-M3"));
        assert_eq!(
            doc["model_providers"]["custom"]["name"].as_str(),
            Some("minimaxi-openai")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["base_url"].as_str(),
            Some("https://api.minimaxi.com/v1")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["api_key"].as_str(),
            Some("sk-test")
        );
        // 用户基线保留
        assert!(doc["disable_response_storage"].as_bool().unwrap_or(false));
        assert_eq!(doc["web_search"].as_str(), Some("disabled"));
        assert_eq!(
            doc["projects"]["/root"]["trust_level"].as_str(),
            Some("trusted")
        );
        assert_eq!(
            doc["projects"]["/data/source/aione-cli"]["trust_level"].as_str(),
            Some("trusted")
        );
    }
}