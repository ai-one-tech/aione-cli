//! 一键切换的端到端集成测试。
//!
//! 覆盖路径：
//! - get_binding 在未 apply 时返回 None
//! - apply_binding 走 official provider 的 Write / Delete / 备份 reason

use crate::agent_provider::agents::sync_registry_to_db;
use crate::agent_provider::backups::list_backups;
use crate::agent_provider::bindings::{apply_binding, get_binding, ApplyBindingRequest};
use crate::agent_provider::configs::{get_config, upsert_config, UpsertConfig};
use crate::agent_provider::providers::{create_provider, get_provider, update_provider, NewProvider, UpdateProvider};
use crate::db::Database;
use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

#[test]
fn get_binding_returns_none_when_no_binding_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("test.sqlite")).unwrap();
    sync_registry_to_db(&db).unwrap();

    let b = get_binding(&db, "claude-code").unwrap();
    assert!(b.is_none(), "未 apply 时 binding 应为 None");
}

// --- official provider apply ---

/// `apply_binding` 通过 `target_path_for` → `dirs::home_dir()` 解析落盘路径，
/// unix 上即读进程级的 `$HOME`。`set_var` 是进程全局的，而 cargo 默认并发跑
/// 测试，所以每个依赖「重定向 home」的用例必须整段持有这把锁
/// （与 `shell.rs::tests::ENV_LOCK` 同款做法）。
static HOME_LOCK: Mutex<()> = Mutex::new(());

/// 持锁 + 改 `$HOME` 到一个临时目录，`Drop` 时还原原值并释放锁。
/// `TempDir` 一并持有，保证目录活到用例结束。
struct HomeGuard {
    _lock: MutexGuard<'static, ()>,
    previous: Option<OsString>,
    dir: tempfile::TempDir,
}

impl HomeGuard {
    fn new() -> Self {
        // 上一个用例 panic 会毒化锁；这里取回内层 guard 继续用，
        // 避免一个失败用例把同文件其它用例全带成 panic。
        let lock = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let previous = std::env::var_os("HOME");
        std::env::set_var("HOME", dir.path());
        Self {
            _lock: lock,
            previous,
            dir,
        }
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

/// 建一个「home 被重定向到 tmpdir」的库，并 seed 四个内置 agent。
/// 返回的 guard 必须绑定到具名变量（`let (home, db) = ...`），
/// 否则锁与 `$HOME` 会在语句结束时立刻释放。
fn db_with_home() -> (HomeGuard, Database) {
    let home = HomeGuard::new();
    let db = Database::open(&home.path().join("test.sqlite")).unwrap();
    sync_registry_to_db(&db).unwrap();
    (home, db)
}

fn seed_config(db: &Database, agent_id: &str, role: &str, format: &str, content: &str) {
    upsert_config(
        db,
        agent_id,
        UpsertConfig {
            role: role.into(),
            format: format.into(),
            content: content.into(),
            expected_version: None,
        },
        // 集成测试用 fake HOME 时不希望 upsert_config 同时落盘：
        // 落盘路径已经在测试夹具里手写 (见各 apply_official_* 测试)。
        false,
    )
    .unwrap();
}

/// claude-code 官方策略：保留 settings.json，但把 env 清空。
#[test]
fn apply_official_writes_minimal_claude_settings() {
    let (home, db) = db_with_home();
    // 基线是 seed 默认 `{"env":{}}` —— 用户未编辑。
    // 官方 provider 的 base_url/api_key 在 ap_providers 行里为 ""(空串),
    // merge 路径把空串注入到 env.ANTHROPIC_BASE_URL / env.ANTHROPIC_AUTH_TOKEN,
    // 效果上与「恢复官方 = 清空 env」等价, 但 env 容器本身保留。
    // 旧行为下磁盘 = OFFICIAL_DEFAULT_CLAUDE_SETTINGS 字面量 `{"env":{}}`;
    // 新行为下磁盘 = merge 后的 `{"env":{"ANTHROPIC_AUTH_TOKEN":"","ANTHROPIC_BASE_URL":""}}`。
    seed_config(&db, "claude-code", "settings", "json", r#"{"env":{}}"#);

    let provider = get_provider(&db, "official:claude-code").unwrap();
    apply_binding(
        &db,
        "claude-code",
        ApplyBindingRequest {
            provider_id: provider.id,
            default_model_id: "claude-3-5-sonnet".into(),
        },
    )
    .unwrap();

    let path = home.path().join(".claude/settings.json");
    let written = std::fs::read_to_string(&path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "");
    assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "");
    // 不在 merge paths 上的字段不应被注入。
    assert!(parsed["env"].as_object().unwrap().len() == 2);
}

/// codex 官方策略：config.toml 清空（codex CLI 回落到自家登录）。
#[test]
fn apply_official_merges_into_codex_config_baseline() {
    // 与 JSON 角色对齐 —— 官方 Codex provider 走 `merge::merge_into_baseline_toml`,
    // 保留用户 baseline (顶层 model / [model_providers.x] 段等) + 注入官方 provider
    // 行 (name="Codex Official", base_url="", api_key="") 到 [model_providers.custom] 段。
    // 之前 fallback 到 "清空整个文件" 是因为 TOML merge 没实现 —— 现在 merge 有了,
    // 行为与 JSON 路径 (`apply_official_writes_minimal_claude_settings` 同款) 对齐。
    let (home, db) = db_with_home();
    let baseline = r#"model = "custom"

[model_providers.x]
base_url="https://y"

[projects."/data/source/aione-cli"]
trust_level = "trusted"
"#;
    seed_config(&db, "codex", "config", "toml", baseline);

    let provider = get_provider(&db, "official:codex").unwrap();
    apply_binding(
        &db,
        "codex",
        ApplyBindingRequest {
            provider_id: provider.id,
            default_model_id: "gpt-5-codex".into(),
        },
    )
    .unwrap();

    let path = home.path().join(".codex/config.toml");
    let written = std::fs::read_to_string(&path).unwrap();
    let doc: toml_edit::DocumentMut = written.parse().unwrap();

    // 官方不写 model 字段 (resolved_model 在 official 路径下传 "")。
    assert!(doc.get("model").is_none(), "official 路径不应写顶层 model 字段");

    // 顶层 model_provider = "custom"
    assert_eq!(doc["model_provider"].as_str(), Some("custom"));

    // [model_providers.custom] 段被注入, 官方 provider 的 name / base_url / api_key
    // 都来自 seed_official_providers 的 DB 行 (name="Codex Official", base_url/api_key="").
    assert_eq!(
        doc["model_providers"]["custom"]["name"].as_str(),
        Some("Codex Official")
    );
    assert_eq!(
        doc["model_providers"]["custom"]["base_url"].as_str(),
        Some("")
    );
    assert_eq!(
        doc["model_providers"]["custom"]["api_key"].as_str(),
        Some("")
    );

    // 用户基线段保留 —— [model_providers.x] 是 baseline 里的 (非 merge 目标),
    // [projects.*] 是 user-owned 数据。
    assert_eq!(
        doc["model_providers"]["x"]["base_url"].as_str(),
        Some("https://y")
    );
    assert_eq!(
        doc["projects"]["/data/source/aione-cli"]["trust_level"].as_str(),
        Some("trusted")
    );
}

/// codex 官方策略：auth.json 落一份空模板（key 清空，auth_mode 保持 apikey）。
#[test]
fn apply_official_writes_empty_codex_auth_template() {
    let (home, db) = db_with_home();
    seed_config(&db, "codex", "auth", "json", r#"{"OPENAI_API_KEY":"sk-old"}"#);

    let provider = get_provider(&db, "official:codex").unwrap();
    apply_binding(
        &db,
        "codex",
        ApplyBindingRequest {
            provider_id: provider.id,
            default_model_id: "gpt-5-codex".into(),
        },
    )
    .unwrap();

    let path = home.path().join(".codex/auth.json");
    let written = std::fs::read_to_string(&path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["OPENAI_API_KEY"], "");
    assert_eq!(parsed["auth_mode"], "apikey");
}

/// gemini-cli 官方策略：直接删掉 settings.json（官方 FAQ 的做法）。
#[test]
fn apply_official_deletes_gemini_settings() {
    let (home, db) = db_with_home();
    let path = home.path().join(".gemini/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"theme":"x"}"#).unwrap();

    seed_config(&db, "gemini-cli", "settings", "json", r#"{"theme":"dark"}"#);

    let provider = get_provider(&db, "official:gemini-cli").unwrap();
    apply_binding(
        &db,
        "gemini-cli",
        ApplyBindingRequest {
            provider_id: provider.id,
            default_model_id: "gemini-1.5-pro".into(),
        },
    )
    .unwrap();

    assert!(!path.exists(), "expected ~/.gemini/settings.json to be deleted");
}

/// 切官方前必须先留备份，且 reason 用 `switch-to-official` 与普通切换区分。
///
/// 官方 apply 路径**不依赖 DB 中的 `ap_agent_configs` 行**: 备份源是
/// "切换前盘上的内容", 即 builtin target path 上当时读到的字节. 所以
/// 这个测试要预先在盘上落一份文件, 模拟"用户已经在用 custom 配置,
/// 现在想恢复官方"的状态.
#[test]
fn apply_official_records_backup_before_change() {
    let (home, db) = db_with_home();
    let pre = r#"{"env":{"ANTHROPIC_BASE_URL":"https://old"}}"#;
    let path = home.path().join(".claude/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, pre).unwrap();

    let provider = get_provider(&db, "official:claude-code").unwrap();
    apply_binding(
        &db,
        "claude-code",
        ApplyBindingRequest {
            provider_id: provider.id,
            default_model_id: "claude-3-5-sonnet".into(),
        },
    )
    .unwrap();

    let backups = list_backups(&db, "claude-code", None).unwrap();
    let official_backups: Vec<_> = backups
        .iter()
        .filter(|b| b.reason == "switch-to-official")
        .collect();
    assert_eq!(official_backups.len(), 1);
    assert_eq!(official_backups[0].content, pre);
}

/// 官方 provider 的 DB 行 base_url 缺省是空串 (`seed_official_providers` 写入)。
/// 用户可以在 UI 里编辑这个 base_url —— 但 apply 路径**仍然**走
/// 官方 provider: merge 路径会读 provider 行的 base_url/api_key (不论是否被
/// 用户编辑过) 并注入 env。新行为下"编辑过的官方行 base_url"是有意落到磁盘的——
/// 这与 `render_official_config` 字面量语义不同; 旧的"输出 OFFICIAL_DEFAULT_*
/// 字面量"契约被字段级 merge 取代, 因为我们不再整体覆写磁盘, 而是按 JSON
/// Pointer 改写 3 个 provider 字段。
///
/// 这里用未编辑的基线 `{"env":{}}` 验证: merge 后磁盘 = `{"env":{"ANTHROPIC_AUTH_TOKEN":"sk-edited","ANTHROPIC_BASE_URL":"https://edited.example.com"}}`,
/// DB 里的 cfg.content 由 mark_touched 保持 `{"env":{}}` (apply 不写 content)。
#[test]
fn apply_official_injects_provider_row_base_url_and_api_key_into_env() {
    let (home, db) = db_with_home();
    let path = home.path().join(".claude/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();

    // 把官方行的 base_url / api_key 改成"假"值, 模拟用户在面板里编辑过。
    update_provider(
        &db,
        "official:claude-code",
        UpdateProvider {
            base_url: Some("https://edited.example.com".into()),
            api_key: Some("sk-edited".into()),
            ..Default::default()
        },
    )
    .unwrap();
    // 基线是 seed 默认 `{"env":{}}` —— 用户未编辑基线, 但编辑过官方行。
    seed_config(&db, "claude-code", "settings", "json", r#"{"env":{}}"#);

    apply_binding(
        &db,
        "claude-code",
        ApplyBindingRequest {
            provider_id: "official:claude-code".into(),
            default_model_id: "claude-3-5-sonnet".into(),
        },
    )
    .unwrap();

    let written = std::fs::read_to_string(&path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "https://edited.example.com");
    assert_eq!(parsed["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-edited");
    // 关键断言: DB 里的 cfg.content 保持 seed 默认 `{"env":{}}`, apply 不写 content。
    let db_cfg = get_config(&db, "claude-code", "settings").unwrap();
    assert_eq!(db_cfg.content, r#"{"env":{}}"#);
    assert!(db_cfg.is_user_baseline, "apply 后 is_user_baseline 应翻 true");
}

// --- custom provider apply：保留用户在设置面板里编辑过的非模型字段 ---
//
// spec: agents-refresh-seed-configs/config-edit-persistence §
//   Switching provider only rewrites the three placeholders

/// 切 custom provider 时只替换 `{{BASE_URL}} / {{API_KEY}} / {{MODEL}}` 三个
/// 占位符；用户在 settings.json 里编辑过的 `MY_TOOL_TOKEN` / `mcp_servers`
/// 等非模型字段 MUST 原样保留。
///
/// 基线 content 由 `seed_config` 模拟"用户在设置面板里编辑过后的内容"；
/// 然后调 `apply_binding` 走完整渲染路径；最后断言落盘文件里非占位符
/// 字段保持原样、占位符被新 provider 的取值替换。
#[test]
fn apply_preserves_non_provider_fields_for_custom_provider() {
    let (home, db) = db_with_home();
    // 用户在设置面板里编辑后的「基线」：
    // - env.ANTHROPIC_BASE_URL 用 {{BASE_URL}} 占位符
    // - MY_TOOL_TOKEN 是用户自定义字段，不能被切 provider 冲掉
    // - mcp_servers 是嵌套对象，同样不能被冲掉
    let baseline = r#"{"env":{"ANTHROPIC_BASE_URL":"{{BASE_URL}}","MY_TOOL_TOKEN":"abc"},"mcpServers":{"x":{"url":"https://x.example"}}}"#;
    seed_config(&db, "claude-code", "settings", "json", baseline);

    let provider = create_provider(
        &db,
        NewProvider {
            name: "test-custom".into(),
            supported_protocols: vec!["anthropic".into()],
            base_url: "https://new.example".into(),
            api_key: Some("sk-new".into()),
            website: None,
            notes: None,
        },
    )
    .unwrap();

    apply_binding(
        &db,
        "claude-code",
        ApplyBindingRequest {
            provider_id: provider.id.clone(),
            default_model_id: "claude-3-5-sonnet".into(),
        },
    )
    .unwrap();

    let path = home.path().join(".claude/settings.json");
    let written = std::fs::read_to_string(&path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();

    // 占位符被替换
    assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "https://new.example");
    // 非占位符字段原样保留
    assert_eq!(parsed["env"]["MY_TOOL_TOKEN"], "abc");
    assert_eq!(parsed["mcpServers"]["x"]["url"], "https://x.example");
}

// --- TOML merge 端到端 (codex/config) ---

/// 切 custom provider 写到 codex/config.toml: 顶层 model_provider/model 注入,
/// `[model_providers.custom]` 段 base_url/api_key/name 注入, 其它顶层字段
/// (disable_response_storage / web_search) 和 `[projects.*]` 子表原样保留。
/// 这是 `merge::merge_into_baseline_toml` 在 apply 路径上的端到端覆盖 —— 与
/// preview 路径走同一份 merge 函数, 保证两者字节级一致。
#[test]
fn apply_custom_writes_provider_into_codex_config_toml() {
    let (home, db) = db_with_home();

    // 模拟用户在设置面板里编辑过的 codex/config baseline: 顶层字段空,
    // 已有 disable_response_storage / web_search, 一个 [projects.*] 段。
    // [model_providers.custom] 段已经有用户手设的 wire_api / requires_openai_auth,
    // merge 后这些 user-set 字段必须保留。
    let baseline = r#"model_provider = ""
model = ""
disable_response_storage = true
web_search = "disabled"

[model_providers.custom]
name = "old-display"
base_url = "https://old"
api_key = "sk-old"
wire_api = "responses"
requires_openai_auth = true

[projects."/data/source/aione-studio"]
trust_level = "trusted"
"#;
    seed_config(&db, "codex", "config", "toml", baseline);

    let provider = create_provider(
        &db,
        NewProvider {
            name: "minimaxi-openai".into(),
            supported_protocols: vec!["openai".into()],
            base_url: "https://api.minimaxi.com/v1".into(),
            api_key: Some("sk-new".into()),
            website: None,
            notes: None,
        },
    )
    .unwrap();

    apply_binding(
        &db,
        "codex",
        ApplyBindingRequest {
            provider_id: provider.id.clone(),
            default_model_id: "MiniMax-M3".into(),
        },
    )
    .unwrap();

    let path = home.path().join(".codex/config.toml");
    let written = std::fs::read_to_string(&path).unwrap();
    let doc: toml_edit::DocumentMut = written.parse().unwrap();

    // 顶层 provider 字段被覆盖
    assert_eq!(doc["model_provider"].as_str(), Some("custom"));
    assert_eq!(doc["model"].as_str(), Some("MiniMax-M3"));

    // [model_providers.custom] 段: provider 3 字段被覆盖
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
        Some("sk-new")
    );

    // user-set 的 wire_api / requires_openai_auth 必须保留
    assert_eq!(
        doc["model_providers"]["custom"]["wire_api"].as_str(),
        Some("responses")
    );
    assert!(doc["model_providers"]["custom"]["requires_openai_auth"]
        .as_bool()
        .unwrap_or(false));

    // 用户基线字段保留
    assert!(doc["disable_response_storage"].as_bool().unwrap_or(false));
    assert_eq!(doc["web_search"].as_str(), Some("disabled"));
    assert_eq!(
        doc["projects"]["/data/source/aione-studio"]["trust_level"].as_str(),
        Some("trusted")
    );
}
