//! 从磁盘读 agent 配置文件, 按白名单过滤后写回 DB 作为新基线。
//!
//! ## 设计
//! - 「基线」= DB 里 `ap_agent_configs.content` 字段, 是用户在 UI 上次编辑保存的版本。
//! - 当用户在终端里手改了磁盘文件(如 `~/.claude/settings.json` 加了新 MCP server),
//!   aione 不会自动感知; 这个模块提供「按按钮从磁盘刷新基线」的入口。
//! - **白名单策略**: 每个 (agent_id, role) 硬编码一组「公共顶层 JSON key」, 其它字段
//!   全丢。Provider 路径上的字段(`BASE_URL` / `API_KEY` / `MODEL` 对应的 JSON
//!   Pointer 路径)更不保留 —— 即使磁盘文件里写了, 也按白名单裁剪。
//! - **失败宽容**: 单个 role 的读盘/parse/写库失败不阻塞其它 role, 在 per_role
//!   结果里标 `Failed` + 错误字符串。
//!
//! ## 当前覆盖范围
//! JSON (claude-code/settings, codex/auth, gemini-cli/settings, hermes/config 的部分)。
//! TOML (codex/config) 暂不支持, 标 `Failed`。

use crate::agent_provider::bindings::target_path_for;
use crate::agent_provider::configs::{upsert_config, ConfigFormat, UpsertConfig};
use crate::db::Database;
use anyhow::Context;
use serde::Serialize;
use serde_json::Value;
use std::io::ErrorKind;

/// (agent_id, role) → 必须清空值(不删键)的顶层 JSON key 黑名单。
///
/// **反向黑名单策略**: 之前用白名单 (`allowed_top_level_keys`) 列举"保留的
/// 顶层键", 这导致磁盘上大量公共字段(`enabledPlugins` / `hooks` /
/// `extraKnownMarketplaces` / `permissions` / `theme` / `mcpServers` /
/// `autoUpdatesChannel` 等)被误删, 用户体验差。
///
/// 第一版改成黑名单**删除**字段 (delete key) —— 用户反馈"我的字段去哪儿了"。
/// 现在改成**保留键 + 清空值** (clear value to placeholder) —— 字段结构与
/// 磁盘一致, 但 provider 字段的值被清空 (简单值→""、嵌套→{}、数组→[])。
/// 这样排查"为什么我填的值不见了"很容易 —— 字段名还在, 只是值是空占位。
///
/// 返回 `Some(&[...])` 表示该 (agent, role) 走黑名单刷新;
/// 返回 `None` 表示该 (agent, role) 暂未实现 (如 `codex/config` TOML)。
///
/// 黑名单只列顶层键 —— 嵌套字段的 provider 路径(如 `env.ANTHROPIC_BASE_URL`)
/// 由 `provider_field_paths` 管, **不** 进黑名单, 因为"清空整个 env 子树"
/// 也会清掉 env 里其它用户自填的非 provider 字段。当前假设: env 是纯粹的
/// provider 路径容器。
pub fn denied_top_level_keys(
    agent_id: &str,
    role: &str,
) -> Option<&'static [&'static str]> {
    match (agent_id, role) {
        // Claude Code: env 是 provider 路径容器, 清空整个 env 树。
        ("claude-code", "settings") => Some(&["env"]),
        // codex/auth.json 实际包含:
// - OPENAI_API_KEY: 用户在终端手设的鉴权凭证, 不随 provider 切换变化 —— 保留作为基线。
// - OPENAI_BASE_URL: provider 切换时变的 base_url —— 清空。
// - auth_mode: codex 默认 "apikey" / "chatgpt", 用户极少改, 保留作为基线。
// merge::provider_field_paths("codex","auth") 只写 OPENAI_BASE_URL, 不动 api_key ——
// 让基线里的 api_key 不被覆盖。
("codex", "auth") => Some(&["OPENAI_BASE_URL"]),
        // codex/config.toml 顶层字段: model_provider / model 是 provider 配置;
        // model_providers 是自定义 provider 表 (merge 阶段注入 base_url / key),
        // 整个表都属 provider 范畴。其它顶层字段 (disable_response_storage / web_search)
        // 和 [projects.*] 子表都是用户基线, 保留。
        ("codex", "config") => Some(&["model_provider", "model", "model_providers"]),
        // gemini-cli: 由 OfficialRender::Delete 处理, 此路径基本不进。
        ("gemini-cli", "settings") => Some(&[]),
        ("hermes", "config") => Some(&[]),
        _ => None,
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RefreshStatus {
    /// 磁盘文件已读 + 白名单过滤 + upsert_config 成功。
    Updated,
    /// 没找到 builtin 路径(custom agent / 未注册 role)。
    Skipped,
    /// 磁盘文件不存在 —— 用户没装过 agent, 或路径写错。
    NotFound,
    /// 读盘 / JSON parse / upsert_config 失败 —— 错误在 `error` 字段。
    Failed,
}

#[derive(Debug, Serialize)]
pub struct RefreshBaselineResult {
    pub agent_id: String,
    pub role: String,
    pub path: String,
    pub status: RefreshStatus,
    pub error: Option<String>,
}

/// 读 agent 的所有 builtin 配置文件, 按白名单过滤, 写回 DB 作为新基线。
///
/// 返回每个 role 的处理结果(per_role), 不整体中断 —— 单 role 失败不影响其它。
///
/// 路径走 `target_path_for` (用 `dirs::home_dir()` 解析当前操作员 home),
/// 与 UI 编辑保存路径、apply 落盘路径保持一致。多用户流 (multi_user_apply)
/// 走另一条路径, 这里不覆盖。
pub fn refresh_baseline_for_agent(
    db: &Database,
    agent_id: &str,
) -> anyhow::Result<Vec<RefreshBaselineResult>> {
    let roles = crate::agent_provider::bindings::builtin_roles_for_agent(agent_id);
    let mut out = Vec::with_capacity(roles.len());

    for (role, format) in roles {
        out.push(refresh_one_role(db, agent_id, &role, format));
    }
    Ok(out)
}

fn refresh_one_role(
    db: &Database,
    agent_id: &str,
    role: &str,
    format: ConfigFormat,
) -> RefreshBaselineResult {
    let Some(path) = target_path_for(agent_id, role) else {
        return RefreshBaselineResult {
            agent_id: agent_id.into(),
            role: role.into(),
            path: String::new(),
            status: RefreshStatus::Skipped,
            error: Some("no filesystem path configured".into()),
        };
    };

    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return RefreshBaselineResult {
                agent_id: agent_id.into(),
                role: role.into(),
                path: path.clone(),
                status: RefreshStatus::NotFound,
                error: Some(format!("file not found: {path}")),
            };
        }
        Err(e) => {
            return RefreshBaselineResult {
                agent_id: agent_id.into(),
                role: role.into(),
                path: path.clone(),
                status: RefreshStatus::Failed,
                error: Some(e.to_string()),
            };
        }
    };

    let write_result = match format {
        ConfigFormat::Json => refresh_json_role(db, agent_id, role, &raw),
        ConfigFormat::Toml => refresh_toml_role(db, agent_id, role, &raw),
    };

    match write_result {
        Ok(()) => RefreshBaselineResult {
            agent_id: agent_id.into(),
            role: role.into(),
            path,
            status: RefreshStatus::Updated,
            error: None,
        },
        Err(e) => RefreshBaselineResult {
            agent_id: agent_id.into(),
            role: role.into(),
            path,
            status: RefreshStatus::Failed,
            error: Some(e.to_string()),
        },
    }
}

fn refresh_json_role(
    db: &Database,
    agent_id: &str,
    role: &str,
    raw: &str,
) -> anyhow::Result<()> {
    let Some(deny) = denied_top_level_keys(agent_id, role) else {
        anyhow::bail!("no baseline filter for {agent_id}/{role}");
    };
    // 0 字节或全空白 = "磁盘上文件存在但用户还没填" (codex 安装后未 login
    // 会先 `touch` 一个空的 auth.json 占位)。视作"未配置",走空 JSON object
    // 路径,而不是 Failed —— 否则新装用户的 baseline 永远起不来。
    let mut parsed: Value = if raw.trim().is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(raw)
            .with_context(|| format!("parsing disk file as JSON for {agent_id}/{role}"))?
    };
    let Some(obj) = parsed.as_object_mut() else {
        anyhow::bail!("disk file for {agent_id}/{role} is not a JSON object");
    };

    // 反向黑名单策略 (新): **不删键**, 把 deny 列表字段的值清空。
    // - 简单值 (string / number / bool) → 空字符串 ""
    // - 嵌套对象 → 递归清空 deny 子字段 (或整个对象置 {})
    // - 数组 → 空数组 []
    // 这样基线字段结构与磁盘一致, 用户看到基线里的字段名, 但值是空串,
    // 排查时容易识别"这是 provider 字段, 切 provider 时被清空"。
    for key in deny {
        if let Some(value) = obj.get_mut(*key) {
            *value = blank_value_for(value);
        }
        // 字段不存在 → 啥也不做 (用户磁盘里没这个字段, 我们也不补)。
    }

    let content = serde_json::to_string_pretty(&parsed)
        .context("re-serializing filtered JSON")?;

    // upsert_config(..., write_to_disk=false): 磁盘文件本身就是源, 无需回写;
    // 同时翻 is_user_baseline = 1 (upsert_config 的 INSERT/UPDATE 路径都翻),
    // 让 UI 知道这是用户基线。
    upsert_config(
        db,
        agent_id,
        UpsertConfig {
            role: role.into(),
            format: "json".into(),
            content,
            expected_version: None,
        },
        false,
    )?;
    Ok(())
}

/// 给一个 Value 生成对应的"空值占位":
/// - 简单值 → `Value::String("")` (统一空串, 排查时容易识别)
/// - 嵌套对象 → 空对象 `{}`
/// - 数组 → 空数组 `[]`
///
/// **不**递归清空对象子键 —— 黑名单只列顶层键, 嵌套对象本身整体清空。
/// 想要精细清空 (例如 claude-code 的 env 子树里只清 provider 字段、保留其它)
/// 可通过 `denied_top_level_keys` 路径策略扩展, 当前用整对象置空。
fn blank_value_for(value: &Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            Value::String(String::new())
        }
        Value::Array(_) => Value::Array(Vec::new()),
        Value::Object(_) => Value::Object(serde_json::Map::new()),
    }
}

fn refresh_toml_role(
    db: &Database,
    agent_id: &str,
    role: &str,
    raw: &str,
) -> anyhow::Result<()> {
    // TOML 字段级刷新: 用 toml_edit 保留注释和字段顺序, 反向黑名单**清空**
    // provider 字段 (model_provider / model / model_providers.* 等), 不删键。
    // 其它顶层字段 (disable_response_storage / web_search 等) 和 [projects.*]
    // 子表原样保留。简单字段值清为 "" (便于排查"为什么我填的值不见了"),
    // 嵌套表清为 {}。
    let Some(deny) = denied_top_level_keys(agent_id, role) else {
        anyhow::bail!("no baseline filter for {agent_id}/{role}");
    };
    // 0 字节或全空白 → 空 DocumentMut (codex 装好后用户可能 `touch` 一个
    // 空的 config.toml 占位), 序列化后就是空字符串 —— 与 codex config
    // 的官方默认形态一致 (`render_codex_config_is_empty_string` 测试覆盖)。
    let mut doc: toml_edit::DocumentMut = if raw.trim().is_empty() {
        toml_edit::DocumentMut::new()
    } else {
        raw.parse()
            .with_context(|| format!("parsing disk file as TOML for {agent_id}/{role}"))?
    };

    let table = doc.as_table_mut();
    for key in deny {
        // Some(Item::Value) → 清空为空白 Item; 嵌套表 → 清为 Item::Table({}).
        // 字段不存在 → 啥也不做 (用户磁盘里没这个字段)。
        if let Some(item) = table.get_mut(key) {
            blank_toml_item(item);
        }
    }

    let content = doc.to_string();

    // upsert_config(..., write_to_disk=false): 磁盘文件本身就是源, 无需回写;
    // 同时翻 is_user_baseline = 1 (upsert_config 的 INSERT/UPDATE 路径都翻)。
    upsert_config(
        db,
        agent_id,
        UpsertConfig {
            role: role.into(),
            format: "toml".into(),
            content,
            expected_version: None,
        },
        false,
    )?;
    Ok(())
}

/// TOML 版的"清空": 把 `Item` 的值置空占位。
/// - 简单值 (String / Integer / Float / Boolean / Datetime) → 空字符串
/// - 嵌套表 (Table / ArrayOfTables) → 空 Table / 空 ArrayOfTables
/// - 数组 / InlineTable → 空数组 / 空 inline 表 (用 Value 包装)
/// - None → 啥也不做
fn blank_toml_item(item: &mut toml_edit::Item) {
    use toml_edit::{Array, ArrayOfTables, Formatted, Item, Table, Value};
    let new_value = match item {
        // 简单值 → 空字符串 Formatted
        Item::Value(Value::String(_))
        | Item::Value(Value::Integer(_))
        | Item::Value(Value::Float(_))
        | Item::Value(Value::Boolean(_))
        | Item::Value(Value::Datetime(_)) => Value::String(Formatted::new(String::new())),
        // InlineTable → 空 inline 表
        Item::Value(Value::InlineTable(_)) => Value::InlineTable(Default::default()),
        // 数组 → 空数组
        Item::Value(Value::Array(_)) => Value::Array(Array::new()),
        // 嵌套表 → 空 Table
        Item::Table(_) => {
            *item = Item::Table(Table::new());
            return;
        }
        // 表数组 ([[name]] 形式) → 空表数组
        Item::ArrayOfTables(_) => {
            *item = Item::ArrayOfTables(ArrayOfTables::new());
            return;
        }
        Item::None => return,
    };
    *item = Item::Value(new_value);
}
