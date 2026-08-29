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
use crate::agent_provider::configs::{hash_content, list_configs, render, AgentConfig};
use crate::agent_provider::mappings::{list_mappings, mappings_to_lookup, ModelMapping};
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
    pub agent_id: String,
    pub provider_id: String,
    pub default_model_id: String,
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
#[allow(clippy::too_many_arguments)]
pub fn render_configs(
    provider_base_url: &str,
    provider_api_key: &str,
    default_model_id: &str,
    mappings: &[ModelMapping],
    configs: &[AgentConfig],
    role_filter: Option<&[String]>,
    path_for: impl Fn(&str, &str) -> Option<String>,
) -> Vec<RenderedFile> {
    let lookup = mappings_to_lookup(mappings);

    // Mirror the model-resolution rule from bindings::apply_binding (line 172):
    // mapping source hits → use the target; otherwise the source itself.
    let (resolved_model, _extra) = lookup
        .get(default_model_id)
        .cloned()
        .unwrap_or_else(|| (default_model_id.to_string(), None));

    let mut out = Vec::new();
    for cfg in configs {
        if !role_passes(&cfg.role, role_filter) {
            continue;
        }

        let mut ctx = std::collections::HashMap::new();
        ctx.insert("BASE_URL", provider_base_url);
        ctx.insert("API_KEY", provider_api_key);
        ctx.insert("MODEL", resolved_model.as_str());
        let rendered = render(&cfg.content, &ctx);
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
pub fn preview(db: &Database, req: &PreviewRequest) -> anyhow::Result<Vec<RenderedFile>> {
    let provider = get_provider(db, &req.provider_id)?;
    let configs = list_configs(db, &req.agent_id)?;
    let mappings = list_mappings(db, &req.agent_id)?;

    let username = preview_username();
    let role_filter = req.roles.as_deref();

    Ok(render_configs(
        &provider.base_url,
        &provider.api_key,
        &req.default_model_id,
        &mappings,
        &configs,
        role_filter,
        |agent_id, role| {
            crate::agent_provider::bindings::target_path_for_user(agent_id, role, &username)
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
        let configs = vec![
            fixture_config(
                "claude-code",
                "settings",
                r#"{"base_url":"{{BASE_URL}}","model":"{{MODEL}}","key":"{{API_KEY}}"}"#,
            ),
        ];
        let mappings = vec![fixture_mapping("claude-opus-4", "gpt-4o")];

        let out = render_configs(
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
        // Resolved model goes through the mapping table.
        assert!(rf.content.contains("https://api.example.com/v1"));
        assert!(rf.content.contains("gpt-4o"));
        assert!(rf.content.contains("sk-test-abc"));
        assert!(!rf.content.contains("{{"));
        // Hash should match the rendered content.
        assert_eq!(rf.content_hash, hash_content(&rf.content));
    }

    #[test]
    fn render_configs_keeps_default_model_when_no_mapping_hit() {
        // No mapping for this default_model_id → use it verbatim.
        let configs = vec![fixture_config(
            "claude-code",
            "settings",
            r#"{"model":"{{MODEL}}"}"#,
        )];

        let out = render_configs(
            "https://x",
            "k",
            "unmapped-model",
            &[],
            &configs,
            None,
            test_path_for,
        );

        assert_eq!(out.len(), 1);
        assert!(out[0].content.contains("unmapped-model"));
    }

    #[test]
    fn render_configs_filters_by_role_list() {
        let configs = vec![
            fixture_config("claude-code", "settings", r#"{"a":1}"#),
            fixture_config("claude-code", "auth", r#"{"b":2}"#),
            fixture_config("claude-code", "config", r#"{"c":3}"#),
        ];

        // None → all three
        let all = render_configs("u", "k", "m", &[], &configs, None, test_path_for);
        assert_eq!(all.len(), 3);

        // Empty list → all three (None and empty are equivalent)
        let empty_filter = render_configs("u", "k", "m", &[], &configs, Some(&[]), test_path_for);
        assert_eq!(empty_filter.len(), 3);

        // Single role → just that one
        let just_settings = render_configs(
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
        assert_eq!(out[0].content, "{}");
        assert_eq!(out[0].content_hash, hash_content("{}"));
    }
}