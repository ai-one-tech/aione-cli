//! 字段级 merge：基线 JSON + provider 字段 → 磁盘内容。
//!
//! 这是「基线永不丢」的核心。`bindings::apply_binding` 不再走
//! `render(&cfg.content, &ctx)`（只对 `{{KEY}}` 占位符做字符串替换，会丢基线
//! 里的非 provider 字段）；改走这里的 `merge_into_baseline_json` —— 在基线
//! JSON 上按 JSON Pointer 写入 `base_url` / `api_key` / `model` 三个 provider
//! 字段，其它键（包括 `mcpServers` / `permissions` / `theme` / 自定义键）原样保留。
//!
//! ## 当前覆盖范围
//! 仅 `claude-code/settings` 与 `codex/auth` 两个 (agent, role) 的 JSON 配置。
//! 其它 (agent, role)（如 `codex/config` 的 TOML、`gemini-cli/settings`、
//! `hermes/config`）的协议字段路径尚未接入；调用方遇到 `provider_field_paths`
//! 返回 `None` 时应 fallback 到旧的 `render()` 行为，避免回归未涉及的 agent。
//!
//! TOML 适配（`codex/config`）未来用 `toml_edit` crate —— 它能保留注释和字段顺序。

use anyhow::{Context, Result};
use serde_json::{Map, Value};

/// 单个 (agent_id, role) 的 provider 字段写入路径。
///
/// `base_url` 必填 —— 任何 (agent, role) 都需要这个。
/// `api_key` 是 Option —— None 表示**跳过 api_key 字段**(不写,保留基线)。
///   例: codex/auth 的 OPENAI_API_KEY 是用户在终端手设的鉴权凭证,属于基线,
///   切 provider 时不该被覆盖 —— paths.api_key = None。
/// `model` 是 Option —— Claude Code 从 env.ANTHROPIC_MODEL 推断, 不写 model;
///   codex/auth 也不存 model; 未来接入时按需加分支。
#[derive(Debug, Clone)]
pub struct ProviderFieldPaths {
    /// JSON Pointer, 形如 "/env/ANTHROPIC_BASE_URL"。
    pub base_url: String,
    /// JSON Pointer, 形如 "/env/ANTHROPIC_AUTH_TOKEN"。None 表示跳过。
    pub api_key: Option<String>,
    /// JSON Pointer, 形如 "/model"。None 表示该 (agent, role) 不写 model 字段。
    pub model: Option<String>,
}

/// 解析 (agent_id, role) → provider 字段路径表。
/// 未覆盖的 (agent, role) 返回 None —— 调用方 fallback 到旧 `render()` 行为。
pub fn provider_field_paths(agent_id: &str, role: &str) -> Option<ProviderFieldPaths> {
    match (agent_id, role) {
        ("claude-code", "settings") => Some(ProviderFieldPaths {
            base_url: "/env/ANTHROPIC_BASE_URL".into(),
            api_key: Some("/env/ANTHROPIC_AUTH_TOKEN".into()),
            // Claude Code 从 env.ANTHROPIC_MODEL 推断, 不存顶层 model。
            model: None,
        }),
        ("codex", "auth") => Some(ProviderFieldPaths {
            base_url: "/OPENAI_BASE_URL".into(),
            // api_key 跳过 —— 用户在终端手设的鉴权凭证是基线的一部分,
            // 切 provider 时不该被覆盖。切 provider 时 api_key 由用户在
            // 服务商面板主动更新, 不走 apply 路径。
            api_key: None,
            model: None,
        }),
        _ => None,
    }
}

/// 在基线 JSON 上写入 provider 字段, 返回合并后的 JSON 字符串。
///
/// 中间缺失的 object 节点**自动创建** —— 例如基线是 `{}`, merge 后会得到
/// `{"env":{"ANTHROPIC_BASE_URL":"...","ANTHROPIC_AUTH_TOKEN":"..."}}`。
/// 只创建 path 经过的中间节点, 不会污染无关键。
///
/// `resolved_model` 为空字符串时**跳过** model 字段写入 —— 官方 provider 的
/// apply 路径里 model 没意义, 不应写空串污染基线。
pub fn merge_into_baseline_json(
    baseline: &str,
    paths: &ProviderFieldPaths,
    provider_base_url: &str,
    provider_api_key: &str,
    resolved_model: &str,
) -> Result<String> {
    let mut base: Value = serde_json::from_str(baseline)
        .with_context(|| format!("baseline is not valid JSON: {baseline:?}"))?;
    let Some(obj) = base.as_object_mut() else {
        anyhow::bail!(
            "baseline must be a JSON object, got: {}",
            type_of(&base)
        );
    };

    set_json_pointer(obj, &paths.base_url, Value::String(provider_base_url.to_string()))?;
    // api_key 路径为 None 时跳过 —— 例: codex/auth 的 OPENAI_API_KEY 是
    // 用户在终端手设的鉴权凭证, 属于基线的一部分, 切 provider 时不该被覆盖。
    if let Some(api_key_path) = &paths.api_key {
        set_json_pointer(obj, api_key_path, Value::String(provider_api_key.to_string()))?;
    }
    if let Some(model_path) = &paths.model {
        if !resolved_model.is_empty() {
            set_json_pointer(
                obj,
                model_path,
                Value::String(resolved_model.to_string()),
            )?;
        }
    }

    serde_json::to_string_pretty(&base).context("re-serializing merged JSON")
}

/// 按 JSON Pointer (`/env/ANTHROPIC_BASE_URL`) 逐段下钻, 中间缺失的 object 节点
/// 自动创建。set 到叶子节点时覆盖原值。
///
/// 当前不处理数组下标(没有用到 `/foo/0/bar` 这种 path); path 段非空字符串就
/// 视为 object key。**纯 JSON Pointer 工具**, 不做语义校验。
fn set_json_pointer(root: &mut Map<String, Value>, pointer: &str, value: Value) -> Result<()> {
    let segments: Vec<&str> = pointer
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    if segments.is_empty() {
        anyhow::bail!("empty JSON pointer");
    }

    // 沿 path 走到最后一个 segment 的父节点, 中间缺失的 object 自动创建。
    let (last, parents) = segments.split_last().expect("segments non-empty");
    let mut cursor = root;
    for seg in parents {
        let entry = cursor
            .entry((*seg).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            // 现有路径上有非 object 值(字符串/数字/数组等) → 覆盖成空 object,
            // 让 path 后续段能继续下钻。这是 merge 语义, 不是 patch 语义:
            // provider 字段写入优先级高于"保留现有非 object 值"。
            *entry = Value::Object(Map::new());
        }
        cursor = entry
            .as_object_mut()
            .expect("just ensured object above");
    }

    cursor.insert((*last).to_string(), value);
    Ok(())
}

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude_paths() -> ProviderFieldPaths {
        provider_field_paths("claude-code", "settings").unwrap()
    }

    #[test]
    fn merge_writes_base_url_and_api_key_into_nested_env_object() {
        let baseline = r#"{"env":{"OTHER":"x"},"theme":"dark"}"#;
        let out = merge_into_baseline_json(
            baseline,
            &claude_paths(),
            "https://proxy.example",
            "sk-test-abc",
            "",
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "https://proxy.example");
        assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-test-abc");
        // 不在 paths 上的字段原样保留。
        assert_eq!(parsed["env"]["OTHER"], "x");
        assert_eq!(parsed["theme"], "dark");
    }

    #[test]
    fn merge_preserves_unrelated_keys_at_root_and_nested_levels() {
        let baseline = r#"{
            "mcpServers": {"aione-cli": {"url": "http://x"}},
            "permissions": {"allow": ["Bash"]},
            "theme": "dark",
            "env": {"OLD_KEY": "old"}
        }"#;
        let out = merge_into_baseline_json(
            baseline,
            &claude_paths(),
            "https://p",
            "sk-1",
            "",
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        // 非 provider 字段原样保留。
        assert_eq!(parsed["mcpServers"]["aione-cli"]["url"], "http://x");
        assert_eq!(parsed["permissions"]["allow"][0], "Bash");
        assert_eq!(parsed["theme"], "dark");
        assert_eq!(parsed["env"]["OLD_KEY"], "old");
        // provider 字段按 paths 写入。
        assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "https://p");
        assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-1");
    }

    #[test]
    fn merge_creates_missing_intermediate_object() {
        let baseline = r#"{}"#;
        let out = merge_into_baseline_json(
            baseline,
            &claude_paths(),
            "https://p",
            "sk-1",
            "",
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        // `env` 是 paths 中间段, 基线没有 → 自动创建空 object, 再写入叶子。
        assert!(parsed["env"].is_object());
        assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "https://p");
        assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-1");
    }

    #[test]
    fn merge_with_model_path_writes_model_field() {
        let paths = ProviderFieldPaths {
            base_url: "/api/base_url".into(),
            api_key: Some("/api/key".into()),
            model: Some("/model".into()),
        };
        let baseline = r#"{"model":"old"}"#;
        let out = merge_into_baseline_json(
            baseline,
            &paths,
            "https://p",
            "sk-1",
            "claude-opus-4",
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["api"]["base_url"], "https://p");
        assert_eq!(parsed["api"]["key"], "sk-1");
        assert_eq!(parsed["model"], "claude-opus-4");
    }

    #[test]
    fn merge_without_model_path_skips_model() {
        // claude-code/settings 的 paths.model = None → 不写 model 字段。
        let baseline = r#"{"env":{"X":"y"}}"#;
        let out = merge_into_baseline_json(
            baseline,
            &claude_paths(),
            "https://p",
            "sk-1",
            "claude-opus-4", // 传 model, 但 paths.model = None
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert!(
            parsed.get("model").is_none(),
            "paths.model = None 时, 不应在基线里写 model 字段"
        );
        // 顺便验证空 resolved_model 也会被跳过(走 model 路径时)。
        let out2 = merge_into_baseline_json(
            baseline,
            &ProviderFieldPaths {
                base_url: "/a".into(),
                api_key: Some("/b".into()),
                model: Some("/model".into()),
            },
            "u",
            "k",
            "", // 空 model
        )
        .unwrap();
        let p2: Value = serde_json::from_str(&out2).unwrap();
        // 空 model 也跳过 → 基线里没有 model 字段, merge 后也没有。
        assert!(
            p2.get("model").is_none(),
            "空 resolved_model + paths.model = Some 时不应写 model 字段"
        );
    }

    #[test]
    fn merge_invalid_json_baseline_returns_err() {
        let baseline = "not json";
        let err = merge_into_baseline_json(
            baseline,
            &claude_paths(),
            "https://p",
            "sk-1",
            "",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("not valid JSON"),
            "expected JSON parse error, got: {err}"
        );
    }

    #[test]
    fn provider_field_paths_returns_none_for_uncovered_roles() {
        assert!(provider_field_paths("codex", "config").is_none());
        assert!(provider_field_paths("gemini-cli", "settings").is_none());
        assert!(provider_field_paths("hermes", "config").is_none());
        assert!(provider_field_paths("unknown-agent", "settings").is_none());
        // 已覆盖的角色仍返回 Some。
        assert!(provider_field_paths("claude-code", "settings").is_some());
        assert!(provider_field_paths("codex", "auth").is_some());
    }

    #[test]
    fn merge_with_none_api_key_path_preserves_baseline_api_key() {
        // codex/auth 的 paths.api_key = None —— 切 provider 时不覆盖基线里的
        // OPENAI_API_KEY。用户终端 / UI 手设的鉴权凭证属于基线的一部分。
        let paths = ProviderFieldPaths {
            base_url: "/OPENAI_BASE_URL".into(),
            api_key: None,
            model: None,
        };
        let baseline = r#"{"OPENAI_API_KEY":"sk-user-set","auth_mode":"apikey"}"#;
        let out = merge_into_baseline_json(
            baseline,
            &paths,
            "https://new-provider.example",
            "sk-new-provider", // 即使 provider 改 api_key, 也不应写入基线
            "",
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        // base_url 被写入
        assert_eq!(parsed["OPENAI_BASE_URL"], "https://new-provider.example");
        // api_key 保持基线原值, 不被覆盖。
        assert_eq!(parsed["OPENAI_API_KEY"], "sk-user-set");
        assert_eq!(parsed["auth_mode"], "apikey");
    }
}
