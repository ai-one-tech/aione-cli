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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::agents::sync_registry_to_db;
    use std::ffi::OsString;
    use std::sync::{Mutex, MutexGuard};

    // 复用 binding_apply_test 的 HOME_LOCK 模式 —— set_var("HOME", tmpdir)
    // 与其它可能并发跑、且同样改 HOME 的测试互斥,避免 dirs::home_dir()
    // 在测试 A 设了 tmpdir1 时,测试 B 跑时拿到 tmpdir1 下的路径。
    static HOME_LOCK: Mutex<()> = Mutex::new(());

    struct HomeGuard {
        _lock: MutexGuard<'static, ()>,
        previous: Option<OsString>,
        dir: tempfile::TempDir,
    }

    impl HomeGuard {
        fn new() -> Self {
            let lock = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir = tempfile::tempdir().unwrap();
            let previous = std::env::var_os("HOME");
            std::env::set_var("HOME", dir.path());
            Self { _lock: lock, previous, dir }
        }
        fn path(&self) -> &std::path::Path {
            self.dir.path()
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
        }
    }

    #[test]
    fn denied_top_level_keys_claude_settings_clears_env_only() {
        let keys = denied_top_level_keys("claude-code", "settings").unwrap();
        assert!(keys.contains(&"env"), "env 是 provider 字段容器, 必须被清空");
        // 反向黑名单: 只列要清空的; 不应出现其它公共字段
        assert!(!keys.contains(&"enabledPlugins"));
        assert!(!keys.contains(&"hooks"));
        assert!(!keys.contains(&"permissions"));
        assert!(!keys.contains(&"mcpServers"));
        assert!(!keys.contains(&"theme"));
    }

    #[test]
    fn denied_top_level_keys_codex_auth_drops_only_base_url() {
        let keys = denied_top_level_keys("codex", "auth").unwrap();
        // 黑名单只剔 OPENAI_BASE_URL (切 provider 时变的字段)。
        // OPENAI_API_KEY 是用户在终端 / UI 手设的鉴权凭证, 保留作为基线。
        // auth_mode 用户极少改, 保留。
        assert!(keys.contains(&"OPENAI_BASE_URL"));
        assert!(!keys.contains(&"OPENAI_API_KEY"));
        assert!(!keys.contains(&"auth_mode"));
    }

    #[test]
    fn refresh_preserves_all_non_provider_top_level_keys_and_clears_denied() {
        // 反向黑名单策略 (新): 磁盘上大量公共字段 (enabledPlugins / hooks /
        // theme / permissions / autoUpdatesChannel 等) 应全部保留; deny
        // 列表里 "env" 字段**保留键**, 值清空为 {} (便于排查 provider 字段
        // 被 reset, 不丢失字段结构)。
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        let disk_path = home.path().join(".claude/settings.json");
        std::fs::create_dir_all(disk_path.parent().unwrap()).unwrap();
        let disk_content = serde_json::json!({
            "env": {"ANTHROPIC_BASE_URL": "https://polluted", "ANTHROPIC_AUTH_TOKEN": "sk-polluted"},
            "enabledPlugins": {"everything-claude-code@everything-claude-code": true},
            "hooks": {"PermissionRequest": []},
            "autoUpdatesChannel": "stable",
            "hasCompletedOnboarding": true,
            "mcpServers": {"aione-cli": {"url": "http://x"}},
            "theme": "dark",
            "permissions": {"allow": ["Bash"]},
            "extraRandomKey": {"should": "be preserved"}
        })
        .to_string();
        std::fs::write(&disk_path, &disk_content).unwrap();

        let results = refresh_baseline_for_agent(&db, "claude-code").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status, RefreshStatus::Updated);

        let cfg = crate::agent_provider::configs::get_config(&db, "claude-code", "settings").unwrap();
        let parsed: Value = serde_json::from_str(&cfg.content).unwrap();
        // env 键**保留**, 值清空为 {} —— 便于排查 "我的 provider 字段去哪儿了"。
        assert!(
            parsed.get("env").is_some(),
            "env 键应保留 (清空值, 不删除字段结构)"
        );
        assert_eq!(
            parsed["env"].as_object().map(|o| o.len()),
            Some(0),
            "env 应被清空为 {{}}"
        );
        // 其它 8 个顶层键原样保留, 值不被修改。
        assert_eq!(parsed["enabledPlugins"]["everything-claude-code@everything-claude-code"], true);
        assert!(parsed["hooks"].is_object());
        assert_eq!(parsed["autoUpdatesChannel"], "stable");
        assert_eq!(parsed["hasCompletedOnboarding"], true);
        assert_eq!(parsed["mcpServers"]["aione-cli"]["url"], "http://x");
        assert_eq!(parsed["theme"], "dark");
        assert_eq!(parsed["permissions"]["allow"][0], "Bash");
        assert!(parsed.get("extraRandomKey").is_some());
        assert!(cfg.is_user_baseline, "refresh 后 is_user_baseline 应为 true");
    }

    #[test]
    fn refresh_clears_denied_value_but_keeps_key() {
        // 字段值被清空 (env -> {}), 但 env 键还在 —— 与"删键"的关键区别。
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        let disk_path = home.path().join(".claude/settings.json");
        std::fs::create_dir_all(disk_path.parent().unwrap()).unwrap();
        std::fs::write(
            &disk_path,
            r#"{"env":{"ANTHROPIC_BASE_URL":"https://secret","ANTHROPIC_AUTH_TOKEN":"sk-edited"},"theme":"dark"}"#,
        )
        .unwrap();

        let results = refresh_baseline_for_agent(&db, "claude-code").unwrap();
        assert_eq!(results[0].status, RefreshStatus::Updated);

        let cfg = crate::agent_provider::configs::get_config(&db, "claude-code", "settings").unwrap();
        let parsed: Value = serde_json::from_str(&cfg.content).unwrap();
        assert!(parsed.get("env").is_some(), "env 键应保留");
        assert_eq!(parsed["env"].as_object().map(|o| o.len()), Some(0));
        assert_eq!(parsed["theme"], "dark", "非 provider 字段原样保留");
    }

    #[test]
    fn refresh_missing_disk_file_returns_not_found() {
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        // 磁盘上没有写 ~/.claude/settings.json。

        let results = refresh_baseline_for_agent(&db, "claude-code").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status, RefreshStatus::NotFound);
        assert!(results[0].error.as_ref().unwrap().contains("not found"));
    }

    #[test]
    fn refresh_invalid_json_returns_failed() {
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        let disk_path = home.path().join(".claude/settings.json");
        std::fs::create_dir_all(disk_path.parent().unwrap()).unwrap();
        std::fs::write(&disk_path, "not json at all").unwrap();

        let results = refresh_baseline_for_agent(&db, "claude-code").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status, RefreshStatus::Failed);
        assert!(results[0]
            .error
            .as_ref()
            .unwrap()
            .contains("parsing disk file"));
    }

    /// 0 字节空文件 (例如 codex 安装后未 login,auth.json 被 `touch` 占位)
    /// 视作"未配置" —— 落空 JSON object 进 DB,is_user_baseline=true。
    /// 与 "文件不存在" (NotFound) 的差别: 文件存在但用户还未填,这种状态
    /// refresh 后必须有基线行,后续 apply 才能用上;否则 UI 上看不到这个 role。
    #[test]
    fn refresh_empty_json_file_treated_as_empty_object() {
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        // 模拟 codex 装好但用户未 login 的状态:auth.json 存在但是 0 字节。
        let auth_path = home.path().join(".codex/auth.json");
        std::fs::create_dir_all(auth_path.parent().unwrap()).unwrap();
        std::fs::write(&auth_path, "").unwrap();

        let results = refresh_baseline_for_agent(&db, "codex").unwrap();
        let auth = results.iter().find(|r| r.role == "auth").unwrap();
        assert_eq!(auth.status, RefreshStatus::Updated);
        assert!(auth.error.is_none(), "空文件不应报错: {:?}", auth.error);

        // DB 里落的是空 JSON object,deny 列表里没字段就保持空。
        let cfg = crate::agent_provider::configs::get_config(&db, "codex", "auth").unwrap();
        let parsed: Value = serde_json::from_str(&cfg.content).unwrap();
        assert_eq!(parsed, Value::Object(Default::default()));
        assert!(cfg.is_user_baseline, "refresh 后 is_user_baseline 应为 true");
    }

    /// 全空白字符 (空格 / 换行) 也视作"未配置" —— 容错友好,
    /// 不让用户因编辑器多敲一个空行就被报错。
    #[test]
    fn refresh_whitespace_only_json_file_treated_as_empty_object() {
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        let disk_path = home.path().join(".claude/settings.json");
        std::fs::create_dir_all(disk_path.parent().unwrap()).unwrap();
        std::fs::write(&disk_path, "  \n\t\n  ").unwrap();

        let results = refresh_baseline_for_agent(&db, "claude-code").unwrap();
        assert_eq!(results[0].status, RefreshStatus::Updated);

        let cfg =
            crate::agent_provider::configs::get_config(&db, "claude-code", "settings").unwrap();
        let parsed: Value = serde_json::from_str(&cfg.content).unwrap();
        // 反向黑名单: env 键应保留 (即使值为空, 字段结构与磁盘一致)
        assert!(parsed.get("env").is_some(), "env 键应保留 (清空值)");
        assert_eq!(parsed["env"].as_object().map(|o| o.len()), Some(0));
    }

    /// TOML 路径同样要处理 0 字节空文件 —— codex 装好但 config.toml 被
    /// 用户先 `touch` 占位时,refresh 不应走 Failed。
    #[test]
    fn refresh_empty_toml_file_treated_as_empty_document() {
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        let config_path = home.path().join(".codex/config.toml");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(&config_path, "").unwrap();

        let results = refresh_baseline_for_agent(&db, "codex").unwrap();
        let config = results.iter().find(|r| r.role == "config").unwrap();
        assert_eq!(config.status, RefreshStatus::Updated);
        assert!(config.error.is_none(), "TOML 空文件不应报错: {:?}", config.error);

        let cfg = crate::agent_provider::configs::get_config(&db, "codex", "config").unwrap();
        // 空 DocumentMut 序列化为空字符串,与 codex config 的官方默认形态一致。
        assert_eq!(cfg.content, "");
    }

    #[test]
    fn refresh_writes_db_via_upsert_config_with_flag_true() {
        // 单独断言: refresh 后 DB 行 is_user_baseline = 1。
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        // seed 出 baseline=false 的 settings 行。
        crate::agent_provider::agents::seed_builtin_configs(&db).unwrap();
        let before =
            crate::agent_provider::configs::get_config(&db, "claude-code", "settings").unwrap();
        assert!(!before.is_user_baseline);

        let disk_path = home.path().join(".claude/settings.json");
        std::fs::create_dir_all(disk_path.parent().unwrap()).unwrap();
        std::fs::write(&disk_path, r#"{"theme":"dark"}"#).unwrap();

        let results = refresh_baseline_for_agent(&db, "claude-code").unwrap();
        assert_eq!(results[0].status, RefreshStatus::Updated);

        let after =
            crate::agent_provider::configs::get_config(&db, "claude-code", "settings").unwrap();
        assert!(
            after.is_user_baseline,
            "refresh 后 is_user_baseline 应被翻成 true (upsert_config 路径)"
        );
        assert!(after.content.contains("dark"));
    }

    #[test]
    fn refresh_handles_multiple_roles_per_agent() {
        // codex 有两个 role (auth + config), 应都出现在结果里 —— 即使 TOML 走 Failed。
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        // codex/auth.json 存在并有效 JSON, codex/config.toml 不存在。
        let auth_path = home.path().join(".codex/auth.json");
        std::fs::create_dir_all(auth_path.parent().unwrap()).unwrap();
        std::fs::write(&auth_path, r#"{"OPENAI_API_KEY":""}"#).unwrap();
        // 不写 config.toml。

        let results = refresh_baseline_for_agent(&db, "codex").unwrap();
        assert_eq!(results.len(), 2);
        let auth = results.iter().find(|r| r.role == "auth").unwrap();
        let config = results.iter().find(|r| r.role == "config").unwrap();
        // auth: 白名单是空数组, 所以写一个空 JSON object 进 DB。
        assert_eq!(auth.status, RefreshStatus::Updated);
        // config: 磁盘文件不存在 → NotFound (TOML 未实现是另一个失败路径,
        // 但本测试关心多 role per_agent 的语义, NotFound 也是合理结果)。
        assert_eq!(config.status, RefreshStatus::NotFound);
    }

    #[test]
    fn refresh_toml_role_clears_provider_fields_but_keeps_keys() {
        // codex/config.toml 字段级刷新 (新方案): 反向黑名单**清空** model_provider /
        // model / model_providers 表的值, 但**保留字段名** —— 便于排查 "为什么
        // 我填的值不见了"。其它顶层字段 (disable_response_storage / web_search)
        // 和 [projects.*] 子表原样保留。
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        let config_path = home.path().join(".codex/config.toml");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let disk_toml = r#"model_provider = "custom"
model = "MiniMax-M3"
disable_response_storage = true
web_search = "disabled"

[model_providers.custom]
name = "minimax"
base_url = "https://api.minimaxi.com/v1"
wire_api = "responses"
requires_openai_auth = true

[projects."/root"]
trust_level = "trusted"

[projects."/data/source/aione-cli"]
trust_level = "trusted"
"#;
        std::fs::write(&config_path, disk_toml).unwrap();

        let results = refresh_baseline_for_agent(&db, "codex").unwrap();
        let config = results.iter().find(|r| r.role == "config").unwrap();
        assert_eq!(config.status, RefreshStatus::Updated);

        let cfg =
            crate::agent_provider::configs::get_config(&db, "codex", "config").unwrap();
        // 黑名单字段键保留, 值清空:
        // - model_provider / model 是简单字段, 值清为 "" (空字符串)
        // - model_providers 是嵌套表, 清为 {}
        assert!(
            cfg.content.contains("model_provider"),
            "model_provider 键应保留 (清空值)"
        );
        assert!(
            cfg.content.contains("model"),
            "model 键应保留 (清空值)"
        );
        assert!(
            cfg.content.contains("model_providers"),
            "model_providers 表键应保留 (清空值)"
        );
        // 公共字段原样保留
        assert!(cfg.content.contains("disable_response_storage"));
        assert!(cfg.content.contains("web_search"));
        // [projects.*] 子表整体保留
        assert!(cfg.content.contains("[projects"));
        assert!(cfg.content.contains("trust_level"));
        assert_eq!(cfg.is_user_baseline, true);
    }

    #[test]
    fn refresh_invalid_toml_returns_failed() {
        let home = HomeGuard::new();
        let db = Database::open(&home.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();

        let config_path = home.path().join(".codex/config.toml");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(&config_path, "this is not toml = = = ").unwrap();

        let results = refresh_baseline_for_agent(&db, "codex").unwrap();
        let config = results.iter().find(|r| r.role == "config").unwrap();
        assert_eq!(config.status, RefreshStatus::Failed);
        assert!(config
            .error
            .as_ref()
            .unwrap()
            .contains("parsing disk file"));
    }
}
