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
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 单角色的模型解析结果。同时复用为 Preview / Apply 请求体里
/// `role_mappings` 数组的元素类型（字段名与前端 `RoleMappingInput` 对齐）。
///
/// - `role`：角色键 `sonnet|opus|fable|haiku|subagent`（大小写不敏感匹配）。
/// - `actual_model`：实际请求模型（**不含** `[1m]`）。空串 = 该角色继承默认模型。
/// - `display_name`：写入 `_MODEL_NAME` 的显示名称。空则回退到 `actual_model`。
/// - `supports_1m`：勾选后给该角色的 `_MODEL` 值追加小写 `[1m]` 后缀。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoleModel {
    pub role: String,
    #[serde(default)]
    pub actual_model: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub supports_1m: bool,
}

/// 一次 apply/preview 的完整模型解析：默认模型 + 其 1M 标记 + 各角色映射。
///
/// 贯穿 `bindings::render_for_apply` / `multi_user_apply` / `preview::render_configs`，
/// 取代此前贯穿这些路径的 `resolved_model: &str`。非 claude-code 路径只消费
/// `default_model`（顶层 `model` 字段）。
#[derive(Debug, Clone, Default)]
pub struct ModelResolution {
    pub default_model: String,
    pub default_1m: bool,
    pub roles: Vec<RoleModel>,
}

impl ModelResolution {
    /// 用单个默认模型构造（无角色映射）—— 官方 provider / 非 claude-code
    /// 路径的最小构造入口，等价于旧的 `resolved_model` 语义。
    // 保留作为最小构造入口 (测试 / 未来非 claude-code 路径); 生产路径当前都
    // 用结构体字面量直接带 roles 构造。
    #[allow(dead_code)]
    pub fn from_default(default_model: impl Into<String>, default_1m: bool) -> Self {
        Self {
            default_model: default_model.into(),
            default_1m,
            roles: Vec::new(),
        }
    }

    fn role(&self, key: &str) -> Option<&RoleModel> {
        self.roles.iter().find(|r| r.role.eq_ignore_ascii_case(key))
    }
}

/// 给 `_MODEL` 值按需追加小写 `[1m]`（Claude Code 会剥掉 `[1m]` 并自动加
/// `anthropic-beta: context-1m-2025-08-07` 头，故统一小写）。
fn with_1m(model: &str, one_m: bool) -> String {
    if one_m {
        format!("{model}[1m]")
    } else {
        model.to_string()
    }
}

/// 按 §3 渲染表 + §3.1 规则，把 `ModelResolution` 展开成 claude-code
/// `settings.json` 的 `env` 家族 `(JSON Pointer, value)` 列表：
///
/// - 4 个命名角色（sonnet/opus/fable/haiku）各写 `_MODEL`（可带 `[1m]`）+
///   `_MODEL_NAME`（纯显示名）。`actual_model` 为空 → 整角色继承「默认模型 +
///   默认 1M」，`_MODEL_NAME` 取默认模型名。
/// - Subagent：与命名角色同构 —— 写 `CLAUDE_CODE_SUBAGENT_MODEL`（可带 `[1m]`），
///   `actual_model` 为空则继承「默认模型 + 默认 1M」；无 `_NAME`。
/// - 默认兜底：`ANTHROPIC_MODEL` = 默认模型（+`[1m]` 若默认 1M），无 `_NAME`。
///
/// 默认模型为空（理论上 custom provider 不会）时，无法继承的命名角色与
/// `ANTHROPIC_MODEL` 一并跳过，避免写空串污染基线。
pub fn claude_code_model_env(res: &ModelResolution) -> Vec<(String, String)> {
    // (角色键, _MODEL 指针, _MODEL_NAME 指针)
    const NAMED: [(&str, &str, &str); 4] = [
        (
            "sonnet",
            "/env/ANTHROPIC_DEFAULT_SONNET_MODEL",
            "/env/ANTHROPIC_DEFAULT_SONNET_MODEL_NAME",
        ),
        (
            "opus",
            "/env/ANTHROPIC_DEFAULT_OPUS_MODEL",
            "/env/ANTHROPIC_DEFAULT_OPUS_MODEL_NAME",
        ),
        (
            "fable",
            "/env/ANTHROPIC_DEFAULT_FABLE_MODEL",
            "/env/ANTHROPIC_DEFAULT_FABLE_MODEL_NAME",
        ),
        (
            "haiku",
            "/env/ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "/env/ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME",
        ),
    ];

    let default_model = res.default_model.trim();
    let mut out: Vec<(String, String)> = Vec::new();

    // 默认兜底 ANTHROPIC_MODEL（放最前，与 spec 示例一致；顺序不影响语义）。
    if !default_model.is_empty() {
        out.push((
            "/env/ANTHROPIC_MODEL".to_string(),
            with_1m(default_model, res.default_1m),
        ));
    }

    for (key, model_ptr, name_ptr) in NAMED {
        let rm = res.role(key);
        let explicit = rm
            .map(|r| !r.actual_model.trim().is_empty())
            .unwrap_or(false);
        let (base_model, is_1m, display) = if explicit {
            let r = rm.expect("explicit implies Some");
            let base = r.actual_model.trim().to_string();
            let disp = if r.display_name.trim().is_empty() {
                base.clone()
            } else {
                r.display_name.trim().to_string()
            };
            (base, r.supports_1m, disp)
        } else {
            // 继承默认模型 + 默认 1M；显示名取默认模型名。
            (default_model.to_string(), res.default_1m, default_model.to_string())
        };
        if base_model.is_empty() {
            continue;
        }
        out.push((model_ptr.to_string(), with_1m(&base_model, is_1m)));
        out.push((name_ptr.to_string(), display));
    }

    // Subagent：与命名角色同构 —— 映射了模型就用它 + 各自 1M；留空则继承
    // 默认模型 + 默认 1M。默认模型也为空时跳过（不写空串污染基线）。
    // 注意 subagent 只有 `_MODEL`（无 `_MODEL_NAME`），故单独处理不并入 NAMED。
    let subagent = res.role("subagent");
    let sub_explicit = subagent
        .map(|r| !r.actual_model.trim().is_empty())
        .unwrap_or(false);
    let (sub_model, sub_1m) = if sub_explicit {
        let r = subagent.expect("explicit implies Some");
        (r.actual_model.trim().to_string(), r.supports_1m)
    } else {
        (default_model.to_string(), res.default_1m)
    };
    if !sub_model.is_empty() {
        out.push((
            "/env/CLAUDE_CODE_SUBAGENT_MODEL".to_string(),
            with_1m(&sub_model, sub_1m),
        ));
    }

    out
}

/// 基于 `provider_field_paths` 返回的结构化 paths，注入 claude-code 的角色 env。
///
/// 只有 `(claude-code, settings)` 会把 `extra_env` 填成 [`claude_code_model_env`]
/// 的展开结果；其它 (agent, role) 的 `extra_env` 保持为空（codex/auth 等本就
/// 不写 env 家族）。官方 provider 路径不调用本函数 —— 官方渲染清空/接管 env，
/// 不写模型。
pub fn json_paths_with_model_env(
    base: &ProviderFieldPaths,
    agent_id: &str,
    role: &str,
    res: &ModelResolution,
) -> ProviderFieldPaths {
    let mut p = base.clone();
    if (agent_id, role) == ("claude-code", "settings") {
        p.extra_env = claude_code_model_env(res);
    }
    p
}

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
    /// 额外要写入 env 的 `(JSON Pointer, value)` 对。value 已由调用方算好
    /// （含 `[1m]` 后缀 / 继承 / `_MODEL_NAME`）—— claude-code/settings 由
    /// [`json_paths_with_model_env`] 用 [`claude_code_model_env`] 展开填充;
    /// 其它 (agent, role) 保持为空。`merge_into_baseline_json` 直接逐对写入,
    /// 不再从单个 `resolved_model` 扇出。
    pub extra_env: Vec<(String, String)>,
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
            // ANTHROPIC_MODEL 系列覆盖「默认模型 / 各角色映射」。
            model: None,
            // extra_env 的实际 (pointer, value) 由 `json_paths_with_model_env`
            // 在渲染时用 `claude_code_model_env(&ModelResolution)` 填充:
            // 按角色展开 ANTHROPIC_MODEL + 各 SONNET/OPUS/FABLE/HAIKU 的
            // _MODEL / _MODEL_NAME (含继承 / [1m] 后缀) + 可选 CLAUDE_CODE_
            // SUBAGENT_MODEL。此处静态表留空。
            extra_env: vec![],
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
    // 顶层 model 字段 (path = Some 且 resolved_model 非空时才写)。
    // Claude Code paths.model = None, 主模型走下面的 extra_env; 空 model
    // (官方 provider) 时跳过, 不写空串污染基线。
    if !resolved_model.is_empty() {
        if let Some(model_path) = &paths.model {
            set_json_pointer(
                obj,
                model_path,
                Value::String(resolved_model.to_string()),
            )?;
        }
    }
    // extra_env: 逐对写入 (pointer, value) —— value 已由调用方 (claude-code
    // 用 claude_code_model_env) 算好, 含 [1m] / 继承 / _MODEL_NAME。
    // 非 claude-code (codex/auth 等) extra_env 为空, 这里自然 no-op;
    // 官方 provider 路径不注入 extra_env, 同样不写模型 env。
    for (pointer, value) in &paths.extra_env {
        set_json_pointer(obj, pointer, Value::String(value.clone()))?;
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
