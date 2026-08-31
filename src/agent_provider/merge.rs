//! 字段级 merge：基线 JSON + provider 字段 → 磁盘内容。
//!
//! 这是「基线永不丢」的核心。`bindings::apply_binding` 不再走
//! `render(&cfg.content, &ctx)`（只对 `{{KEY}}` 占位符做字符串替换，会丢基线
//! 里的非 provider 字段）；改走这里的 `merge_into_baseline_json` /
//! `merge_into_baseline_toml` —— 在基线配置上写入 provider 字段（base_url /
//! experimental_bearer_token / model），其它键（包括 mcpServers / permissions /
//! theme / 自定义键 / `[projects.*]` 子表 / `wire_api` / `requires_openai_auth`
//! 等 codex 特有配置）原样保留。
//!
//! ## 当前覆盖范围
//! - JSON: `claude-code/settings`、`codex/auth`
//! - TOML: `codex/config`（使用 `toml_edit` 保留注释和字段顺序）
//!
//! 其它 (agent, role)（如 `gemini-cli/settings`、`hermes/config`）的协议字段
//! 路径尚未接入；调用方遇到 `provider_field_paths` 返回 `None` 时应 fallback
//! 到旧的 `render()` 字符串占位符行为, 避免回归未涉及的 agent。

use anyhow::{Context, Result};
use serde_json::{Map, Value};

/// JSON 角色的 provider 字段写入路径。
///
/// `base_url` 必填 —— 任何 (agent, role) 都需要这个。
/// `api_key` 是 Option —— None 表示**跳过 api_key 字段**(不写,保留基线)。
///   例: codex/auth 的 OPENAI_API_KEY 是用户在终端手设的鉴权凭证,属于基线,
///   切 provider 时不该被覆盖 —— paths.api_key = None。
/// `model` 是 Option —— 形如 "/model" 的 JSON Pointer。Claude Code 顶层没有
///   model 字段, 当前 `claude-code/settings` 的 paths.model = None, 改走
///   `extra_env` 写 ANTHROPIC_MODEL 家族。
/// `extra_env` 是要**额外写入**的 `(JSON Pointer, value)` 列表 —— 主要给
///   Claude Code 用: 一个用户选定的「默认模型」会同时落到 ANTHROPIC_MODEL +
///   ANTHROPIC_DEFAULT_HAIKU_MODEL + ANTHROPIC_DEFAULT_SONNET_MODEL +
///   ANTHROPIC_DEFAULT_OPUS_MODEL 四个 env key, 不管 `/model` 别名怎么
///   切换都生效。
#[derive(Debug, Clone)]
pub struct ProviderFieldPaths {
    /// JSON Pointer, 形如 "/env/ANTHROPIC_BASE_URL"。
    pub base_url: String,
    /// JSON Pointer, 形如 "/env/ANTHROPIC_AUTH_TOKEN"。None 表示跳过。
    pub api_key: Option<String>,
    /// JSON Pointer, 形如 "/model"。None 表示该 (agent, role) 不写 model 字段。
    pub model: Option<String>,
    /// 额外要写入 env 的 (JSON Pointer, value) 对。value 在写入时再算,
    /// 所以这里只持有"键 + 值如何由 caller 提供"的描述 —— 但当前所有 caller
    /// 都用同一个 `resolved_model` 当 value, 因此直接持有 `Vec<String>` 的
    /// pointer 列表 + 调用方按同序提供 value, 实现上保持简单。
    pub extra_env: Vec<String>,
}

/// TOML 角色的 provider 字段写入路径。
///
/// `codex/config` 的特殊结构: provider 信息写在一个嵌套子表里, 而不是直接
/// 覆盖顶层字段 —— codex CLI 用顶层 `model_provider = "<alias>"` 引用
/// `[model_providers.<alias>]` 段; 切 provider 时 alias 固定 (目前固定为
/// `"custom"`), 段内 `base_url` / `experimental_bearer_token` / `name` /
/// `wire_api` (默认 `"responses"`) / `requires_openai_auth` (默认 `false`)
/// 被覆盖或补齐, 其它键原样保留。
#[derive(Debug, Clone)]
pub struct TomlFieldPaths {
    /// 顶层 `model_provider` 字段的值 —— 引用 `[model_providers.<alias>]` 段
    /// 的别名。固定为 `"custom"` 是当前的设计 (用户已确认): 同一份 TOML 里
    /// 只维护一个 provider 行, 切 provider 时整段覆盖。
    pub model_provider_alias: &'static str,
}

/// 任意一种 (agent, role) 的字段路径表。调用方按 cfg.format 匹配具体变体:
/// - JSON 角色 → FieldPaths::Json
/// - TOML 角色 → FieldPaths::Toml
#[derive(Debug, Clone)]
pub enum FieldPaths {
    Json(ProviderFieldPaths),
    Toml(TomlFieldPaths),
}

/// 解析 (agent_id, role) → provider 字段路径表。
/// 未覆盖的 (agent, role) 返回 None —— 调用方 fallback 到旧 `render()` 行为。
pub fn provider_field_paths(agent_id: &str, role: &str) -> Option<FieldPaths> {
    match (agent_id, role) {
        ("claude-code", "settings") => Some(FieldPaths::Json(ProviderFieldPaths {
            base_url: "/env/ANTHROPIC_BASE_URL".into(),
            api_key: Some("/env/ANTHROPIC_AUTH_TOKEN".into()),
            // Claude Code 顶层没有 model —— 用 env 子树里的
            // ANTHROPIC_MODEL 系列覆盖「默认模型」, 见 extra_env.
            model: None,
            // 一个「默认模型」= 同时落 4 个 env key:
            // - ANTHROPIC_MODEL: 当前 session 的主模型 (官方文档明确:
            //   "ANTHROPIC_MODEL 覆盖 settings 里的 model")
            // - ANTHROPIC_DEFAULT_HAIKU/SONNET/OPUS_MODEL: 三个 alias
            //   的解析目标, 让 `/model` 别名切换后仍指向用户选定的模型。
            // 顺序: 主模型 → haiku → sonnet → opus。
            extra_env: vec![
                "/env/ANTHROPIC_MODEL".into(),
                "/env/ANTHROPIC_DEFAULT_HAIKU_MODEL".into(),
                "/env/ANTHROPIC_DEFAULT_SONNET_MODEL".into(),
                "/env/ANTHROPIC_DEFAULT_OPUS_MODEL".into(),
            ],
        })),
        ("codex", "auth") => Some(FieldPaths::Json(ProviderFieldPaths {
            base_url: "/OPENAI_BASE_URL".into(),
            // api_key 跳过 —— 用户在终端手设的鉴权凭证是基线的一部分,
            // 切 provider 时不该被覆盖。切 provider 时 api_key 由用户在
            // 服务商面板主动更新, 不走 apply 路径。
            api_key: None,
            model: None,
            extra_env: vec![],
        })),
        ("codex", "config") => Some(FieldPaths::Toml(TomlFieldPaths {
            // alias 固定: 用户已确认。理由是同份 TOML 里只维护一个
            // provider 行,切 provider 时整段覆盖,alias 不漂移;
            // name 字段填 provider.display_name 供 UI / 人类阅读。
            model_provider_alias: "custom",
        })),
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
    if !resolved_model.is_empty() {
        // 顶层 model 字段 (path = Some 时才写)。Claude Code 当前 paths.model
        // = None, 主模型走下面的 extra_env。
        if let Some(model_path) = &paths.model {
            set_json_pointer(
                obj,
                model_path,
                Value::String(resolved_model.to_string()),
            )?;
        }
        // extra_env: 同 resolved_model 写到多个 env key —— 主要给
        // claude-code 用, 一次落 ANTHROPIC_MODEL + 三族 DEFAULT_*_MODEL,
        // 不管 `/model` 别名怎么切都生效。空 model 时整段跳过, 与
        // 「官方 provider 不写 model」语义一致。
        for pointer in &paths.extra_env {
            set_json_pointer(obj, pointer, Value::String(resolved_model.to_string()))?;
        }
    }

    serde_json::to_string_pretty(&base).context("re-serializing merged JSON")
}

/// 在基线 TOML 上写入 provider 字段, 返回合并后的 TOML 字符串。
///
/// 使用 `toml_edit::DocumentMut` —— 保留注释、字段顺序、空行、字面量风格
/// (`"` / `'''` / 多行字符串), 不引入整文件重格式化。
///
/// 写入策略:
/// - 顶层 `model_provider` → `paths.model_provider_alias` (固定 `"custom"`)
/// - 顶层 `model` → `resolved_model` (空字符串时**跳过**, 与 JSON 路径语义一致)
/// - `[model_providers]` 段: 不存在则创建空 Table
/// - `[model_providers.<alias>]` 段: 不存在则创建空 Table
/// - 段内 `name` / `base_url` / `api_key` → 覆盖; 其它键 (`wire_api` /
///   `requires_openai_auth` / 用户手设项) → 原样保留
///
/// `baseline` 是空字符串 → 创建空 DocumentMut 再写入, 与 codex CLI
/// `touch` 一个空 config.toml 占位的实际场景一致 (`baseline_refresh` 测试覆盖)。
pub fn merge_into_baseline_toml(
    baseline: &str,
    paths: &TomlFieldPaths,
    provider_name: &str,
    provider_base_url: &str,
    provider_api_key: &str,
    resolved_model: &str,
) -> Result<String> {
    use toml_edit::{DocumentMut, Item, Table, Value};

    let mut doc: DocumentMut = if baseline.trim().is_empty() {
        DocumentMut::new()
    } else {
        baseline
            .parse::<DocumentMut>()
            .with_context(|| format!("baseline is not valid TOML: {baseline:?}"))?
    };

    let root = doc.as_table_mut();

    // 顶层 model_provider —— 固定 alias。覆盖式写入(切 provider 即换 alias)。
    root.insert(
        "model_provider",
        Item::Value(Value::from(paths.model_provider_alias)),
    );

    // 顶层 model —— resolved_model 为空字符串时跳过, 避免空串污染基线
    // (与 merge_into_baseline_json 的 paths.model=None / 空 model 语义一致)。
    if !resolved_model.is_empty() {
        root.insert("model", Item::Value(Value::from(resolved_model)));
    }

    // [model_providers] 段 —— 不存在则创建空 Table (代码路径与 baseline
    // refresh 一致; toml_edit 的 `[]` 索引会自动创建)。
    let providers_table = root
        .entry("model_providers")
        .or_insert_with(|| Item::Table(Table::new()));
    let providers_table = providers_table
        .as_table_mut()
        .context("model_providers exists but is not a table")?;

    // [model_providers.<alias>] 段 —— 不存在则创建空 Table。
    let alias_table = providers_table
        .entry(paths.model_provider_alias)
        .or_insert_with(|| Item::Table(Table::new()));
    let alias_table = alias_table
        .as_table_mut()
        .with_context(|| format!("model_providers.{} exists but is not a table", paths.model_provider_alias))?;

    // 段内字段: 覆盖 provider 核心字段, 其它键原样保留 (用户手设项不动
    // —— toml_edit 的 `insert` 只替换同名键, 不会动兄弟键)。
    alias_table.insert("name", Item::Value(Value::from(provider_name)));
    alias_table.insert("base_url", Item::Value(Value::from(provider_base_url)));
    // codex CLI 0.x 当前用 `experimental_bearer_token` 字段携带 token
    // (走 `Authorization: Bearer ...`), 而不是历史遗留的 `api_key`。
    alias_table.insert(
        "experimental_bearer_token",
        Item::Value(Value::from(provider_api_key)),
    );
    // wire_api / requires_openai_auth 有 codex 期望的默认值; 仅在基线
    // 缺失时写入 —— 用户手设值保留(切 provider 时不漂移)。
    if !alias_table.contains_key("wire_api") {
        alias_table.insert("wire_api", Item::Value(Value::from("responses")));
    }
    if !alias_table.contains_key("requires_openai_auth") {
        alias_table.insert(
            "requires_openai_auth",
            Item::Value(Value::from(false)),
        );
    }

    Ok(doc.to_string())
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
        match provider_field_paths("claude-code", "settings").unwrap() {
            FieldPaths::Json(jp) => jp,
            other => panic!("expected Json variant, got {other:?}"),
        }
    }

    fn codex_config_paths() -> TomlFieldPaths {
        match provider_field_paths("codex", "config").unwrap() {
            FieldPaths::Toml(tp) => tp,
            other => panic!("expected Toml variant, got {other:?}"),
        }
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
            extra_env: vec![],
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
                extra_env: vec![],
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
        assert!(provider_field_paths("gemini-cli", "settings").is_none());
        assert!(provider_field_paths("hermes", "config").is_none());
        assert!(provider_field_paths("unknown-agent", "settings").is_none());
        // 已覆盖的角色仍返回 Some, 且按格式分变体。
        assert!(matches!(
            provider_field_paths("claude-code", "settings"),
            Some(FieldPaths::Json(_))
        ));
        assert!(matches!(
            provider_field_paths("codex", "auth"),
            Some(FieldPaths::Json(_))
        ));
        // (codex, config) 现在也覆盖, 走 Toml 变体。
        assert!(matches!(
            provider_field_paths("codex", "config"),
            Some(FieldPaths::Toml(_))
        ));
    }

    #[test]
    fn merge_with_none_api_key_path_preserves_baseline_api_key() {
        // codex/auth 的 paths.api_key = None —— 切 provider 时不覆盖基线里的
        // OPENAI_API_KEY。用户终端 / UI 手设的鉴权凭证属于基线的一部分。
        let paths = ProviderFieldPaths {
            base_url: "/OPENAI_BASE_URL".into(),
            api_key: None,
            model: None,
            extra_env: vec![],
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

    #[test]
    fn merge_writes_anthropic_model_family_for_claude_code() {
        // claude-code/settings: 用户选的「默认模型」要同时落到
        // ANTHROPIC_MODEL + ANTHROPIC_DEFAULT_HAIKU/SONNET/OPUS_MODEL,
        // 不管 /model 别名怎么切都生效 (官方 env-vars 文档说明)。
        let baseline = r#"{"env":{"OLD_KEY":"old"},"theme":"dark"}"#;
        let out = merge_into_baseline_json(
            baseline,
            &claude_paths(),
            "https://proxy.example",
            "sk-test-abc",
            "claude-sonnet-4-5",
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        // 4 个 ANTHROPIC_MODEL 系列 env 同时被覆写为同一个值
        assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "https://proxy.example");
        assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-test-abc");
        assert_eq!(parsed["env"]["ANTHROPIC_MODEL"], "claude-sonnet-4-5");
        assert_eq!(
            parsed["env"]["ANTHROPIC_DEFAULT_HAIKU_MODEL"],
            "claude-sonnet-4-5"
        );
        assert_eq!(
            parsed["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"],
            "claude-sonnet-4-5"
        );
        assert_eq!(
            parsed["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"],
            "claude-sonnet-4-5"
        );
        // 基线非 provider 字段原样保留
        assert_eq!(parsed["env"]["OLD_KEY"], "old");
        assert_eq!(parsed["theme"], "dark");
    }

    #[test]
    fn merge_with_empty_model_skips_anthropic_model_family() {
        // 官方 provider apply 路径 resolved_model 是空串 —— 此时 4 个
        // ANTHROPIC_MODEL 系列 env 都不应写入 (与 paths.model 的"空串跳过"
        // 语义保持一致)。基线里如果已经有值, 也不被覆盖。
        let baseline = r#"{"env":{"ANTHROPIC_MODEL":"pinned-by-user"}}"#;
        let out = merge_into_baseline_json(
            baseline,
            &claude_paths(),
            "https://p",
            "sk-1",
            "", // 空 model —— 官方 provider 路径
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        // base_url/api_key 仍然写
        assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "https://p");
        assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-1");
        // ANTHROPIC_MODEL 系列全部跳过, 基线值原样保留
        assert_eq!(parsed["env"]["ANTHROPIC_MODEL"], "pinned-by-user");
        assert!(parsed["env"].get("ANTHROPIC_DEFAULT_HAIKU_MODEL").is_none());
        assert!(parsed["env"].get("ANTHROPIC_DEFAULT_SONNET_MODEL").is_none());
        assert!(parsed["env"].get("ANTHROPIC_DEFAULT_OPUS_MODEL").is_none());
    }

    // ---------------- TOML merge tests ----------------

    #[test]
    fn toml_merge_writes_top_level_fields_and_creates_provider_section_from_blank_baseline() {
        // 完全空 baseline: 模拟 codex CLI 安装后还没写过 config.toml 的场景。
        let out = merge_into_baseline_toml(
            "",
            &codex_config_paths(),
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-test",
            "MiniMax-M3",
        )
        .unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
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
            doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
            Some("sk-test")
        );
        // 空 baseline → 写入 codex 默认值
        assert_eq!(
            doc["model_providers"]["custom"]["wire_api"].as_str(),
            Some("responses")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["requires_openai_auth"].as_bool(),
            Some(false)
        );
    }

    #[test]
    fn toml_merge_preserves_projects_sections_and_user_keys() {
        // baseline 含 [projects.*] / disable_response_storage / web_search,
        // 以及 [model_providers.custom] 段内用户手设的 wire_api /
        // requires_openai_auth —— 这些全部原样保留。
        let baseline = r#"
disable_response_storage = true
web_search = "disabled"

[projects."/root"]
trust_level = "trusted"

[projects."/data/source/aione-studio"]
trust_level = "trusted"

[model_providers.custom]
name = "old-display"
base_url = "https://old"
api_key = "sk-old"
wire_api = "responses"
requires_openai_auth = true
"#;
        let out = merge_into_baseline_toml(
            baseline,
            &codex_config_paths(),
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-new",
            "MiniMax-M3",
        )
        .unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();

        // provider 字段被覆盖 / 补齐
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
            doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
            Some("sk-new")
        );

        // 用户基线字段保留
        assert!(doc["disable_response_storage"].as_bool().unwrap_or(false));
        assert_eq!(doc["web_search"].as_str(), Some("disabled"));
        assert_eq!(
            doc["projects"]["/root"]["trust_level"].as_str(),
            Some("trusted")
        );
        assert_eq!(
            doc["projects"]["/data/source/aione-studio"]["trust_level"].as_str(),
            Some("trusted")
        );
        // [model_providers.custom] 段内 user-set 字段保留:
        // merge 不再向 `api_key` 写入,改为 `experimental_bearer_token`;
        // 基线里若已有老式 api_key 项,toml_edit 的 insert 只动同名键,
        // 老项保留。wire_api / requires_openai_auth 已存在则不覆盖。
        assert_eq!(
            doc["model_providers"]["custom"]["api_key"].as_str(),
            Some("sk-old"),
            "merge 不再写入 api_key 字段;基线里的同名项保持原样"
        );
        assert_eq!(
            doc["model_providers"]["custom"]["wire_api"].as_str(),
            Some("responses")
        );
        // requires_openai_auth = true 是用户手设值 → 保留,不漂移到 false。
        assert!(doc["model_providers"]["custom"]["requires_openai_auth"]
            .as_bool()
            .unwrap_or(false));
    }

    #[test]
    fn toml_merge_overwrites_provider_alias_section_credentials() {
        // baseline 已有 [model_providers.custom] 且 base_url 不同 → merge
        // 后被覆盖; 同时新增 [projects."/foo"] 段保留。
        let baseline = r#"
model_provider = "custom"
model = "old-model"

[model_providers.custom]
base_url = "https://old"
api_key = "sk-old"

[projects."/foo"]
trust_level = "trusted"
"#;
        let out = merge_into_baseline_toml(
            baseline,
            &codex_config_paths(),
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-new",
            "MiniMax-M3",
        )
        .unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
        assert_eq!(doc["model"].as_str(), Some("MiniMax-M3"));
        assert_eq!(
            doc["model_providers"]["custom"]["base_url"].as_str(),
            Some("https://api.minimaxi.com/v1")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
            Some("sk-new")
        );
        // 老式 api_key 仍保留(merge 不动用户手设项)
        assert_eq!(
            doc["model_providers"]["custom"]["api_key"].as_str(),
            Some("sk-old")
        );
        // 默认值被补齐
        assert_eq!(
            doc["model_providers"]["custom"]["wire_api"].as_str(),
            Some("responses")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["requires_openai_auth"].as_bool(),
            Some(false)
        );
        assert_eq!(
            doc["projects"]["/foo"]["trust_level"].as_str(),
            Some("trusted")
        );
    }

    #[test]
    fn toml_merge_creates_model_providers_section_when_missing() {
        // baseline 只有顶层字段, 没有 [model_providers] 段 → merge 自动创建。
        let baseline = r#"disable_response_storage = true
web_search = "disabled"
"#;
        let out = merge_into_baseline_toml(
            baseline,
            &codex_config_paths(),
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-test",
            "MiniMax-M3",
        )
        .unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
        assert!(doc["model_providers"].is_table());
        assert!(doc["model_providers"]["custom"].is_table());
        assert_eq!(
            doc["model_providers"]["custom"]["base_url"].as_str(),
            Some("https://api.minimaxi.com/v1")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
            Some("sk-test")
        );
        // 默认值补齐:即使基线里没 [model_providers] 段,新建时也要带
        // wire_api / requires_openai_auth,这样 codex CLI 启动时不会因为
        // 缺字段而用错协议.
        assert_eq!(
            doc["model_providers"]["custom"]["wire_api"].as_str(),
            Some("responses")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["requires_openai_auth"].as_bool(),
            Some(false)
        );
        assert!(doc["disable_response_storage"].as_bool().unwrap_or(false));
    }

    #[test]
    fn toml_merge_with_empty_model_skips_top_level_model_field() {
        // 官方 provider apply 路径不写 model, 传 "" — 顶层 model 字段
        // 不应被创建 (与 merge_into_baseline_json 的同语义测试对齐)。
        let out = merge_into_baseline_toml(
            "disable_response_storage = true\n",
            &codex_config_paths(),
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-test",
            "",
        )
        .unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
        // 顶层 model 不应出现
        assert!(doc.get("model").is_none(), "空 model 不应写入顶层 model 字段");
        // 但 model_provider / [model_providers.custom] 仍然要写
        assert_eq!(doc["model_provider"].as_str(), Some("custom"));
        assert_eq!(
            doc["model_providers"]["custom"]["base_url"].as_str(),
            Some("https://api.minimaxi.com/v1")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
            Some("sk-test")
        );
        // 默认值在 baseline 不存在的段里也要补
        assert_eq!(
            doc["model_providers"]["custom"]["wire_api"].as_str(),
            Some("responses")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["requires_openai_auth"].as_bool(),
            Some(false)
        );
    }

    #[test]
    fn toml_merge_does_not_overwrite_user_set_wire_api_and_requires_openai_auth() {
        // 用户手设了 wire_api / requires_openai_auth → 切 provider 时 merge
        // 只覆盖 name / base_url / experimental_bearer_token,这两个键不动。
        let baseline = r#"
[model_providers.custom]
name = "old"
base_url = "https://old"
experimental_bearer_token = "sk-old"
wire_api = "chat"
requires_openai_auth = true
"#;
        let out = merge_into_baseline_toml(
            baseline,
            &codex_config_paths(),
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-new",
            "MiniMax-M3",
        )
        .unwrap();
        let doc: toml_edit::DocumentMut = out.parse().unwrap();
        // 用户值原样保留
        assert_eq!(
            doc["model_providers"]["custom"]["wire_api"].as_str(),
            Some("chat"),
            "用户手设 wire_api 必须保留,不能漂移到默认 \"responses\""
        );
        assert_eq!(
            doc["model_providers"]["custom"]["requires_openai_auth"].as_bool(),
            Some(true),
            "用户手设 requires_openai_auth = true 必须保留,不能漂移到 false"
        );
        // 其它字段被覆盖
        assert_eq!(
            doc["model_providers"]["custom"]["name"].as_str(),
            Some("minimaxi-openai")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["base_url"].as_str(),
            Some("https://api.minimaxi.com/v1")
        );
        assert_eq!(
            doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
            Some("sk-new")
        );
    }

    #[test]
    fn toml_merge_invalid_baseline_returns_err() {
        // TOML 解析失败 → anyhow::Error (例如配对的 [[[ 三括号错配)
        let err = merge_into_baseline_toml(
            "this is not = = valid toml [[[",
            &codex_config_paths(),
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-test",
            "MiniMax-M3",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("not valid TOML"),
            "expected TOML parse error, got: {err}"
        );
    }

    #[test]
    fn toml_merge_preserves_comments_in_baseline() {
        // toml_edit 承诺保留注释与字段顺序; 用一个带注释的 baseline 验证。
        let baseline = r#"# 顶部注释
disable_response_storage = true  # 行尾注释
web_search = "disabled"

# 用户项目配置, 应原样保留
[projects."/foo"]
trust_level = "trusted"
"#;
        let out = merge_into_baseline_toml(
            baseline,
            &codex_config_paths(),
            "minimaxi-openai",
            "https://api.minimaxi.com/v1",
            "sk-test",
            "MiniMax-M3",
        )
        .unwrap();
        // 注释必须出现在序列化结果里 —— toml_edit 的核心契约。
        assert!(out.contains("# 顶部注释"), "顶部注释丢失: {out}");
        assert!(out.contains("# 行尾注释"), "行尾注释丢失: {out}");
        assert!(out.contains("# 用户项目配置, 应原样保留"), "section 上方注释丢失: {out}");
    }
}
