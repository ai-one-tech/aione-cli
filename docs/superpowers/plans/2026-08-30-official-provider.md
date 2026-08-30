# Official Provider Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 agent-provider 体系中加入"官方提供商"概念，让管理员在 UI 上为某个 agent 一键恢复到该 CLI 工具的出厂默认配置；官方预设只读、不入库、不参与模型管理。

**Architecture:**
- **后端**：`ap_providers` 表加 `kind` 列；新增 `src/agent_provider/official.rs` 静态注册表 + 渲染策略；`list_providers` / `get_provider` 在内存里合并官方条目；`apply_binding` / `multi_user_apply` / `preview` 走 official 分支时直接落"最小化配置"（保留文件 + 清空 env / 空 TOML / 空 auth 模板）或 `fs::remove_file`（Gemini）；`provider_models` 写路径在 official 时返回 400。
- **前端**：`Provider` 类型加 `kind`；`ProvidersPanel` 过滤掉 official；服务商下拉按"官方优先 + custom 后排"；编辑/删除弹窗对 official 拒开；应用按钮文案随 kind 切换。

**Tech Stack:**
- 后端：Rust + axum 0.7 + rusqlite（沿用）
- 前端：React 18 + `@tanstack/react-query 5`（沿用）

**Spec:** `docs/superpowers/specs/2026-08-30-official-provider-design.md`

---

## File Structure

### New files
- `src/agent_provider/official.rs` —— `OFFICIAL_PROVIDER_REGISTRY` + `OfficialRender` + `render_official_config`
- `src/agent_provider/tests/official_test.rs` —— `render_official_config` 单元测试（也加几个跨模块集成测试）
- `docs/superpowers/plans/2026-08-30-official-provider.md` —— 本计划文件

### Modified files
- `src/db.rs` —— 加 `ensure_ap_providers_kind_column`
- `src/agent_provider/providers.rs` —— `ProviderKind` + `Provider.kind` + `map_provider` + `list_providers` 合并官方 + `get_provider` 官方分支 + 写路径守卫
- `src/agent_provider/bindings.rs` —— apply 分支：official 渲染策略 + Delete 处理
- `src/agent_provider/multi_user_apply.rs` —— apply 分支同上 + per_target 增加 status=skipped
- `src/agent_provider/preview.rs` —— preview 分支
- `src/agent_provider/provider_models.rs` —— fetch/test/add/toggle 守 official
- `src/agent_provider/api.rs` —— model 相关 handler 在 official 时返 400（无需新增 endpoint）
- `src/agent_provider/mod.rs` —— `pub mod official;`
- `web/src/features/agent-provider/types.ts` —— `ProviderKind`
- `web/src/features/agent-provider/ProvidersPanel.tsx` —— 过滤 official
- `web/src/features/agent-provider/ProviderFormDialog.tsx` —— official 拒开
- `web/src/features/agent-provider/DeleteProviderDialog.tsx` —— official 拒开
- `web/src/features/agent-provider/AgentSettingsDialog.tsx`（或"设置 Claude Code" 弹窗所在文件）—— 下拉排序 + 应用按钮文案
- `web/src/i18n/locales/zh-CN/agent-provider.json` —— 翻译 key

---

## Task 1: DB 加 `kind` 列迁移

**Files:**
- Modify: `src/db.rs`（在 `ensure_ap_providers_supported_protocols_column` 之后追加 `ensure_ap_providers_kind_column`）
- Modify: 同一文件 `migrate()` 调用序列里追加新函数
- Test: 现有 DB 自动建表测试套件（不需要新写，老库升级路径自动覆盖）

- [ ] **Step 1: 写失败测试**

在 `src/agent_provider/providers.rs` 的 `mod tests` 末尾追加：

```rust
    #[test]
fn kind_column_defaults_to_custom_for_legacy_rows() {
    let (_d, db) = test_db();
    // 模拟老库：手工插一行没有 kind 列的旧 schema
    let conn = db.conn().unwrap();
    conn.execute(
        "insert into ap_providers (id, name, protocol, supported_protocols, base_url, api_key, website, notes, created_at, updated_at) \
         values ('legacy', 'L', 'openai', '[\"openai\"]', 'https://x', '', NULL, NULL, '2024-01-01', '2024-01-01')",
        [],
    ).unwrap();
    // 通过 ensure_ap_providers_kind_column 升级后, 老行 kind 应为 custom
    db.ensure_ap_providers_kind_column(&conn).unwrap();
    let kind: String = conn.query_row("select kind from ap_providers where id = 'legacy'", [], |r| r.get(0)).unwrap();
    assert_eq!(kind, "custom");
}
```

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::providers::tests::kind_column_defaults_to_custom_for_legacy_rows 2>&1 | tail -20`
Expected: compile error 或断言失败（缺 `ensure_ap_providers_kind_column` 方法）

- [ ] **Step 3: 实现迁移函数**

在 `src/db.rs` 末尾追加：

```rust
fn ensure_ap_providers_kind_column(&self, conn: &Connection) -> anyhow::Result<()> {
    let mut stmt = conn.prepare("pragma table_info(ap_providers)")?;
    let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for column in columns {
        if column? == "kind" {
            return Ok(());
        }
    }
    if let Err(err) = conn.execute(
        "alter table ap_providers add column kind text not null default 'custom'",
        [],
    ) {
        tracing::warn!(
            error = %err,
            "ALTER TABLE ap_providers ADD COLUMN kind failed; \
             official provider support will be unavailable"
        );
    }
    Ok(())
}
```

然后在 `migrate()` 调用列表（紧跟现有 `ensure_ap_providers_supported_protocols_column` 之后）追加 `self.ensure_ap_providers_kind_column(conn)?;`。

注意：`ensure_*_column` 现有签名带 `&self`，调用处 `self.method(...)` 在 `Database` 上调用；如果迁移是 `Database::open` 内的 free function，需要改成 `db.method(conn)?` 形式。先看 `db.rs::open` 的现有结构再对齐。

- [ ] **Step 4: 运行测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider::providers::tests::kind_column_defaults_to_custom_for_legacy_rows 2>&1 | tail -10`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add src/db.rs src/agent_provider/providers.rs
git commit -m "feat(agent-provider): db migration for ap_providers.kind column"
```

---

## Task 2: 静态注册表 + `render_official_config`

**Files:**
- Create: `src/agent_provider/official.rs`
- Modify: `src/agent_provider/mod.rs`（`pub mod official;`）
- Test: `src/agent_provider/official.rs` 内置 `#[cfg(test)] mod tests`

- [ ] **Step 1: 写失败测试**

在 `src/agent_provider/official.rs` 末尾的 tests 模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::configs::ConfigFormat;

    #[test]
    fn render_claude_settings_clears_env() {
        let r = render_official_config("claude-code", "settings");
        match r {
            OfficialRender::Write(content, ConfigFormat::Json) => {
                assert_eq!(content, r#"{"env":{}}"#);
            }
            _ => panic!("expected Write Json"),
        }
    }

    #[test]
    fn render_codex_config_is_empty_string() {
        let r = render_official_config("codex", "config");
        match r {
            OfficialRender::Write(content, ConfigFormat::Toml) => {
                assert_eq!(content, "");
            }
            _ => panic!("expected Write empty Toml"),
        }
    }

    #[test]
    fn render_codex_auth_writes_empty_template() {
        let r = render_official_config("codex", "auth");
        match r {
            OfficialRender::Write(content, ConfigFormat::Json) => {
                let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
                assert_eq!(parsed["OPENAI_API_KEY"], "");
                assert_eq!(parsed["auth_mode"], "apikey");
            }
            _ => panic!("expected Write Json"),
        }
    }

    #[test]
    fn render_gemini_settings_is_delete() {
        let r = render_official_config("gemini-cli", "settings");
        assert!(matches!(r, OfficialRender::Delete));
    }

    #[test]
    fn render_hermes_config_writes_empty_json() {
        let r = render_official_config("hermes", "config");
        match r {
            OfficialRender::Write(content, ConfigFormat::Json) => assert_eq!(content, "{}"),
            _ => panic!("expected Write Json"),
        }
    }

    #[test]
    fn render_unknown_combination_is_unsupported() {
        assert!(matches!(render_official_config("claude-code", "auth"), OfficialRender::Unsupported));
        assert!(matches!(render_official_config("unknown", "settings"), OfficialRender::Unsupported));
    }

    #[test]
    fn registry_has_four_official_providers() {
        assert_eq!(OFFICIAL_PROVIDER_REGISTRY.len(), 4);
        let ids: Vec<&str> = OFFICIAL_PROVIDER_REGISTRY.iter().map(|s| s.id).collect();
        assert!(ids.contains(&"official:claude-code"));
        assert!(ids.contains(&"official:codex"));
        assert!(ids.contains(&"official:gemini-cli"));
        assert!(ids.contains(&"official:hermes"));
    }
}
```

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::official::tests 2>&1 | tail -20`
Expected: error[E0425]: cannot find module `official`

- [ ] **Step 3: 实现**

```rust
//! 官方提供商：让 agent 恢复到该 CLI 工具的出厂默认配置。
//!
//! 注册表是 `&'static` 常量，不入 DB；`apply_binding` / `multi_user_apply` /
//! `preview` 在 provider.kind == Official 时调用 [`render_official_config`]
//! 得到落盘内容（最小化配置 / 删除文件 / 不支持）。
//!
//! 各 agent "官方"策略（与 cc-switch 的 `isOfficial: true` 预设同款行为）：
//!
//! - `claude-code/settings` → `Write("{\"env\":{}}", Json)`：保留文件、清空 env
//! - `codex/config`         → `Write("", Toml)`：空 TOML（codex CLI 用 OAuth/自家登录）
//! - `codex/auth`           → `Write("{\"OPENAI_API_KEY\":\"\",\"auth_mode\":\"apikey\"}", Json)`
//! - `gemini-cli/settings`  → `Delete`：FAQ 明确"恢复官方 = 删除 settings.json"
//! - `hermes/config`        → `Write("{}", Json)`
//! - 其它                  → `Unsupported`（apply 时跳过 + per_target.status="skipped"）

use crate::agent_provider::configs::ConfigFormat;
use crate::agent_provider::providers::Protocol;

pub struct OfficialProviderSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub agent_id: &'static str,
    pub protocol: Protocol,
    pub website: &'static str,
}

pub const OFFICIAL_PROVIDER_REGISTRY: &[OfficialProviderSpec] = &[
    OfficialProviderSpec {
        id: "official:claude-code",
        display_name: "Claude Code Official",
        agent_id: "claude-code",
        protocol: Protocol::Anthropic,
        website: "https://www.anthropic.com/claude-code",
    },
    OfficialProviderSpec {
        id: "official:codex",
        display_name: "Codex Official",
        agent_id: "codex",
        protocol: Protocol::Openai,
        website: "https://chatgpt.com/codex",
    },
    OfficialProviderSpec {
        id: "official:gemini-cli",
        display_name: "Gemini CLI Official",
        agent_id: "gemini-cli",
        protocol: Protocol::Gemini,
        website: "https://github.com/google-gemini/gemini-cli",
    },
    OfficialProviderSpec {
        id: "official:hermes",
        display_name: "Hermes Official",
        agent_id: "hermes",
        protocol: Protocol::Custom,
        website: "",
    },
];

pub enum OfficialRender {
    /// 落盘最小化内容（覆盖现有文件）
    Write(String, ConfigFormat),
    /// 删除目标文件
    Delete,
    /// (agent, role) 组合无官方策略 → apply 时跳过
    Unsupported,
}

pub fn render_official_config(agent_id: &str, role: &str) -> OfficialRender {
    match (agent_id, role) {
        ("claude-code", "settings") => OfficialRender::Write(
            r#"{"env":{}}"#.to_string(),
            ConfigFormat::Json,
        ),
        ("codex", "config") => OfficialRender::Write(String::new(), ConfigFormat::Toml),
        ("codex", "auth") => OfficialRender::Write(
            r#"{"OPENAI_API_KEY":"","auth_mode":"apikey"}"#.to_string(),
            ConfigFormat::Json,
        ),
        ("gemini-cli", "settings") => OfficialRender::Delete,
        ("hermes", "config") => OfficialRender::Write("{}".to_string(), ConfigFormat::Json),
        _ => OfficialRender::Unsupported,
    }
}

/// `id` 是否为官方 provider（用于写路径守卫）。
pub fn is_official_id(id: &str) -> bool {
    OFFICIAL_PROVIDER_REGISTRY.iter().any(|s| s.id == id)
}

/// 按 `id` 查官方 spec。
pub fn spec_for(id: &str) -> Option<&'static OfficialProviderSpec> {
    OFFICIAL_PROVIDER_REGISTRY.iter().find(|s| s.id == id)
}
```

然后 `src/agent_provider/mod.rs` 追加 `pub mod official;`（如果 mod.rs 不存在则在 `src/agent_provider.rs` 加）。

- [ ] **Step 4: 运行测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider::official::tests 2>&1 | tail -10`
Expected: PASS（7 个测试全过）

- [ ] **Step 5: 提交**

```bash
git add src/agent_provider/official.rs src/agent_provider/mod.rs
git commit -m "feat(agent-provider): official provider registry and render strategy"
```

---

## Task 3: `Provider.kind` + `list_providers` 合并官方

**Files:**
- Modify: `src/agent_provider/providers.rs`
- Test: 同文件 `mod tests`

- [ ] **Step 1: 写失败测试**

在 `providers.rs::tests` 末尾追加：

```rust
#[test]
fn list_providers_includes_official_entries() {
    let (_d, db) = test_db();
    // 用户先建一个 custom provider
    let p = create_provider(&db, NewProvider {
        name: "Custom".into(),
        supported_protocols: vec!["openai".into()],
        base_url: "https://x".into(),
        api_key: None,
        website: None,
        notes: None,
    }).unwrap();
    let list = list_providers(&db).unwrap();
    assert_eq!(list.len(), 5); // 1 custom + 4 official
    let official: Vec<&Provider> = list.iter().filter(|x| x.kind == ProviderKind::Official).collect();
    assert_eq!(official.len(), 4);
    assert!(official.iter().any(|x| x.id == "official:claude-code"));
    let custom: Vec<&Provider> = list.iter().filter(|x| x.kind == ProviderKind::Custom).collect();
    assert_eq!(custom.len(), 1);
    assert_eq!(custom[0].id, p.id);
}

#[test]
fn get_provider_returns_official_by_id() {
    let (_d, db) = test_db();
    let p = get_provider(&db, "official:claude-code").unwrap();
    assert_eq!(p.kind, ProviderKind::Official);
    assert_eq!(p.name, "Claude Code Official");
    assert_eq!(p.supported_protocols, vec![Protocol::Anthropic]);
    assert_eq!(p.base_url, "");
}

#[test]
fn update_provider_rejects_official_id() {
    let (_d, db) = test_db();
    let err = update_provider(&db, "official:codex", UpdateProvider {
        name: Some("Hacked".into()),
        ..Default::default()
    }).unwrap_err();
    assert!(err.to_string().contains("official"));
}

#[test]
fn delete_provider_rejects_official_id() {
    let (_d, db) = test_db();
    let err = delete_provider(&db, "official:hermes").unwrap_err();
    assert!(err.to_string().contains("official"));
}
```

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::providers::tests::list_providers_includes_official_entries 2>&1 | tail -20`
Expected: error（`ProviderKind` 未定义）

- [ ] **Step 3: 改 `providers.rs`**

A. 在 `Protocol` 实现后追加 `ProviderKind` 枚举（`#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]`、`#[serde(rename_all = "lowercase")]`、`as_str` / `parse`），`Default` 派生 `Custom`。

B. `Provider` 结构加 `pub kind: ProviderKind` 字段。

C. `map_provider` 在 SELECT 列上读 `kind: String`，用 `ProviderKind::parse` 解码（错误转 `ToSqlConversionFailure`，与现有 `protocol` 解析错误风格一致）。同时 SELECT 语句需加 `kind` 列：`"select id, name, kind, protocol, supported_protocols, base_url, api_key, website, notes, created_at, updated_at from ap_providers ..."`。`get_provider` 和 `list_providers` 都改。

D. `list_providers` 在 DB 查完后 `out.extend(official::OFFICIAL_PROVIDER_REGISTRY.iter().map(to_provider))`。

E. 新增 `fn official_to_provider(spec: &OfficialProviderSpec) -> Provider`（构造 `kind=Official`、空 `base_url/api_key`、单元素 `supported_protocols`、`created_at/updated_at` 用 `chrono::Utc::now().to_rfc3339()`）。

F. `get_provider(id)`：先 `official::is_official_id(id)` 判断，命中走官方构造路径；否则走原 SELECT 路径。

G. `create_provider`：防御性检查 `new.name` 不撞官方 id（用 `official::OFFICIAL_PROVIDER_REGISTRY.iter().any(|s| s.id == new.name || s.display_name == new.name)`）。

H. `update_provider` / `delete_provider`：先 `official::is_official_id(id)`，命中返回 `anyhow::bail!("official provider cannot be {verb}")`。

- [ ] **Step 4: 运行测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider::providers::tests 2>&1 | tail -10`
Expected: 全部 PASS

- [ ] **Step 5: 提交**

```bash
git add src/agent_provider/providers.rs
git commit -m "feat(agent-provider): merge official entries into list/get provider"
```

---

## Task 4: `bindings::apply_binding` 走 official 渲染

**Files:**
- Modify: `src/agent_provider/bindings.rs`（`apply_binding` 函数体）
- Modify: 同一文件 `target_path_for` 旁落盘路径
- Test: 集成测试 `src/agent_provider/tests/binding_apply_test.rs`（追加官方相关用例；先看是否已存在）

- [ ] **Step 1: 写失败测试**

在 `src/agent_provider/tests/binding_apply_test.rs` 末尾追加（若文件不存在则在 `src/agent_provider/bindings.rs` 的 `tests` 模块加）：

```rust
#[test]
fn apply_official_writes_minimal_claude_settings() {
    let (dir, db) = db_with_agent("claude-code");
    // 预插一个 custom config 模拟已有配置
    upsert_config(&db, "claude-code", UpsertConfig {
        role: "settings".into(),
        format: "json".into(),
        content: r#"{"env":{"ANTHROPIC_BASE_URL":"https://x"}}"#.into(),
        expected_version: None,
    }).unwrap();
    let provider = get_provider(&db, "official:claude-code").unwrap();
    let req = ApplyBindingRequest {
        provider_id: provider.id.clone(),
        default_model_id: "claude-3-5-sonnet".into(),
    };
    apply_binding(&db, "claude-code", req).unwrap();
    let path = dir.path().join(".claude/settings.json");
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(written, r#"{"env":{}}"#);
}

#[test]
fn apply_official_writes_empty_codex_config() {
    let (dir, db) = db_with_agent("codex");
    upsert_config(&db, "codex", UpsertConfig {
        role: "config".into(),
        format: "toml".into(),
        content: "model = \"custom\"\n[model_providers.x]\nbase_url=\"https://y\"".into(),
        expected_version: None,
    }).unwrap();
    let provider = get_provider(&db, "official:codex").unwrap();
    apply_binding(&db, "codex", ApplyBindingRequest {
        provider_id: provider.id,
        default_model_id: "gpt-5-codex".into(),
    }).unwrap();
    let path = dir.path().join(".codex/config.toml");
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(written, "");
}

#[test]
fn apply_official_writes_empty_codex_auth_template() {
    let (dir, db) = db_with_agent("codex");
    upsert_config(&db, "codex", UpsertConfig {
        role: "auth".into(),
        format: "json".into(),
        content: r#"{"OPENAI_API_KEY":"sk-old"}"#.into(),
        expected_version: None,
    }).unwrap();
    let provider = get_provider(&db, "official:codex").unwrap();
    apply_binding(&db, "codex", ApplyBindingRequest {
        provider_id: provider.id,
        default_model_id: "gpt-5-codex".into(),
    }).unwrap();
    let path = dir.path().join(".codex/auth.json");
    let written = std::fs::read_to_string(&path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["OPENAI_API_KEY"], "");
    assert_eq!(parsed["auth_mode"], "apikey");
}

#[test]
fn apply_official_deletes_gemini_settings() {
    let (dir, db) = db_with_agent("gemini-cli");
    let path = dir.path().join(".gemini/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"theme":"x"}"#).unwrap();
    upsert_config(&db, "gemini-cli", UpsertConfig {
        role: "settings".into(),
        format: "json".into(),
        content: r#"{"theme":"dark"}"#.into(),
        expected_version: None,
    }).unwrap();
    let provider = get_provider(&db, "official:gemini-cli").unwrap();
    apply_binding(&db, "gemini-cli", ApplyBindingRequest {
        provider_id: provider.id,
        default_model_id: "gemini-1.5-pro".into(),
    }).unwrap();
    assert!(!path.exists(), "expected ~/.gemini/settings.json to be deleted");
}

#[test]
fn apply_official_records_backup_before_change() {
    let (_dir, db) = db_with_agent("claude-code");
    let pre = r#"{"env":{"ANTHROPIC_BASE_URL":"https://old"}}"#;
    upsert_config(&db, "claude-code", UpsertConfig {
        role: "settings".into(),
        format: "json".into(),
        content: pre.into(),
        expected_version: None,
    }).unwrap();
    let provider = get_provider(&db, "official:claude-code").unwrap();
    apply_binding(&db, "claude-code", ApplyBindingRequest {
        provider_id: provider.id,
        default_model_id: "claude-3-5-sonnet".into(),
    }).unwrap();
    let backups = agent_provider::backups::list_backups(&db, "claude-code").unwrap();
    let official_backups: Vec<_> = backups.iter().filter(|b| b.reason == "switch-to-official").collect();
    assert_eq!(official_backups.len(), 1);
    assert_eq!(official_backups[0].content, pre);
}
```

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::tests::binding_apply_test::apply_official 2>&1 | tail -20`
Expected: 测试编译错（`apply_binding` 当前直接用 provider 字段替换占位符）

- [ ] **Step 3: 改 `bindings::apply_binding`**

把现有的"render + 落盘"循环改为：

```rust
for cfg in &configs {
    let _ = record_backup(db, NewBackup {
        agent_id: cfg.agent_id.clone(),
        role: cfg.role.clone(),
        format: cfg.format.clone(),
        content: cfg.content.clone(),
        reason: if provider.kind == ProviderKind::Official { "switch-to-official".into() } else { "switch".into() },
        target_user: None,
    })?;

    let (rendered_content, rendered_format, rendered_path_action) = match provider.kind {
        ProviderKind::Custom => {
            let (resolved_model, _) = lookup.get(&req.default_model_id)
                .cloned().unwrap_or_else(|| (req.default_model_id.clone(), None));
            let mut ctx = HashMap::new();
            ctx.insert("BASE_URL", provider.base_url.as_str());
            ctx.insert("API_KEY", provider.api_key.as_str());
            ctx.insert("MODEL", resolved_model.as_str());
            let s = render(&cfg.content, &ctx);
            (s, cfg.format.clone(), PathAction::Write)
        }
        ProviderKind::Official => match official::render_official_config(&cfg.agent_id, &cfg.role) {
            OfficialRender::Write(s, fmt) => (s, fmt, PathAction::Write),
            OfficialRender::Delete => (String::new(), cfg.format.clone(), PathAction::Delete),
            OfficialRender::Unsupported => continue, // 跳过 + 不进 rendered_files
        },
    };

    let path = target_path_for(agent_id, &cfg.role).ok_or_else(|| anyhow::anyhow!("…"))?;
    match rendered_path_action {
        PathAction::Write => { std::fs::write(&path, &rendered_content)?; }
        PathAction::Delete => { if path.exists() { std::fs::remove_file(&path)?; } }
    }
    rendered_files.push(RenderedFile { role: cfg.role.clone(), path, content: rendered_content, content_hash: hash_content(&rendered_content) });
}
```

`PathAction` 是 `apply_binding` 文件内的小 enum（或 `bindings` 模块顶部声明）。

- [ ] **Step 4: 运行测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider::bindings::tests agent_provider::tests::binding_apply_test 2>&1 | tail -10`
Expected: 全部 PASS

- [ ] **Step 5: 提交**

```bash
git add src/agent_provider/bindings.rs src/agent_provider/tests/binding_apply_test.rs
git commit -m "feat(agent-provider): apply_binding handles official providers (write/delete/unsupported)"
```

---

## Task 5: `multi_user_apply` 走 official 分支

**Files:**
- Modify: `src/agent_provider/multi_user_apply.rs`
- Modify: `src/agent_provider/multi_user_apply.rs` 内部 `PerTargetResult` 结构（加 `status: "applied" | "deleted" | "skipped"` 字段或保留并增加 `action_kind`）
- Test: 集成测试 `src/agent_provider/tests/multi_user_apply_test.rs`（若不存在则新建）

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn multi_user_apply_official_writes_minimal_for_each_user() {
    // 用一个临时 home_dir resolver 让 target_user 落到 dir/u1 / dir/u2
    // 校验每家 ~/.claude/settings.json 都是 {"env":{}}
}

#[test]
fn multi_user_apply_official_deletes_gemini_for_each_user() {
    // 类似上面，但 gemini-cli + Delete
}

#[test]
fn multi_user_apply_official_skips_unsupported_role() {
    // 假设给 hermes 一个未支持的 role, 期望 per_target.status="skipped"
}
```

具体怎么注入 home_dir resolver：参考 `multi_user_apply.rs::apply_for_users` 当前签名（已有 `target_user → home_dir` 解析），按其风格做集成测试；若 home 是 `dir/u1` 即可，验证写盘内容。

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::multi_user_apply::tests::multi_user_apply_official 2>&1 | tail -20`

- [ ] **Step 3: 实现**

与 Task 4 apply_binding 同款分支。`PerTargetResult` 加一个 `action: &str`（"write" / "delete" / "skipped"），序列化时一并出。`status` 字段保留作为兼容字段，值为 `"applied"` 当 write 或 delete 成功。

- [ ] **Step 4: 运行测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider::multi_user_apply::tests 2>&1 | tail -10`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add src/agent_provider/multi_user_apply.rs src/agent_provider/tests/multi_user_apply_test.rs
git commit -m "feat(agent-provider): multi_user_apply handles official provider path"
```

---

## Task 6: `preview::render_configs` 走 official 分支

**Files:**
- Modify: `src/agent_provider/preview.rs`
- Test: 现有 `preview::tests` 模块追加

- [ ] **Step 1: 写失败测试**

```rust
#[test]
fn render_configs_official_claude_emits_minimal_content() {
    let configs = vec![fixture_config("claude-code", "settings", r#"{"env":{"A":"B"}}"#)];
    let out = render_configs_official("claude-code", "settings", &configs);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].content, r#"{"env":{}}"#);
}

#[test]
fn render_configs_official_gemini_emits_delete_marker() {
    let configs = vec![fixture_config("gemini-cli", "settings", "{}")];
    let out = render_configs_official("gemini-cli", "settings", &configs);
    assert_eq!(out.len(), 1);
    // 删文件语义: content="" + UI 用 path_action 字段区分
    assert!(out[0].path_action.starts_with("delete") || out[0].content.is_empty());
}
```

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::preview::tests::render_configs_official 2>&1 | tail -20`

- [ ] **Step 3: 实现**

`RenderedFile` 加 `path_action: &str`（"write" / "delete"）字段。`preview::render_configs` 在调用方传入 `provider_kind`，按 kind 分支：

- Custom → 原逻辑
- Official → 对每个 cfg 走 `official::render_official_config(agent_id, role)`；`Write` 同原路径但 content 用官方字符串；`Delete` 把 path_action 设为 "delete"、content 为空；`Unsupported` 跳过

让 `RenderedFile` 用 `#[serde(default)]` 兼容老调用点。

- [ ] **Step 4: 运行测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider::preview::tests 2>&1 | tail -10`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add src/agent_provider/preview.rs
git commit -m "feat(agent-provider): preview supports official provider rendering"
```

---

## Task 7: `provider_models` 写路径守 official

**Files:**
- Modify: `src/agent_provider/provider_models.rs`（各 handler 入口）
- Modify: `src/agent_provider/api.rs`（对应 axum handlers：`fetch_provider_models` / `test_provider` / `add_provider_model` / `set_provider_model_enabled` / `list_provider_models`）

- [ ] **Step 1: 写失败测试**

在 `src/agent_provider/api.rs` 的 `mod tests`（如果存在）或新增 `src/agent_provider/tests/provider_models_official_test.rs`：

```rust
#[tokio::test]
async fn fetch_models_rejects_official_provider() {
    // 用 axum::Router + 测试 AppState
    // POST /api/agent-provider/providers/official:claude-code/fetch-models
    // 期望 400 + error body 含 "official"
}
```

（具体 axum 测试入口参考 `src/agent_provider/api.rs` 现有测试结构。）

- [ ] **Step 2: 运行测试，验证失败**

Run: `cargo test --bin aione-cli agent_provider::api::tests::fetch_models_rejects_official 2>&1 | tail -20`

- [ ] **Step 3: 实现**

每个 handler 入口加守卫：

```rust
let provider = providers::get_provider(&s.inner.db, &id).map_err(|_| StatusCode::NOT_FOUND)?;
if provider.kind == ProviderKind::Official {
    return Err(StatusCode::BAD_REQUEST);
}
```

注意：`list_provider_models` 对 official 也直接返空数组（因为官方无模型列表）——而不是 400，避免 UI 拉数据崩。

- [ ] **Step 4: 运行测试，验证通过**

Run: `cargo test --bin aione-cli agent_provider 2>&1 | tail -10`
Expected: PASS

- [ ] **Step 5: 提交**

```bash
git add src/agent_provider/provider_models.rs src/agent_provider/api.rs
git commit -m "feat(agent-provider): reject model ops against official providers"
```

---

## Task 8: 前端类型 + UI 过滤/拒开

**Files:**
- Modify: `web/src/features/agent-provider/types.ts`
- Modify: `web/src/features/agent-provider/ProvidersPanel.tsx`
- Modify: `web/src/features/agent-provider/ProviderFormDialog.tsx`
- Modify: `web/src/features/agent-provider/DeleteProviderDialog.tsx`
- Modify: `web/src/i18n/locales/zh-CN/agent-provider.json`

- [ ] **Step 1: 改 `types.ts`**

```ts
export type ProviderKind = 'custom' | 'official'

export interface Provider {
  …
  kind: ProviderKind
}
```

- [ ] **Step 2: 改 `ProvidersPanel.tsx`**

列表渲染前 `const customProviders = providers.filter(p => p.kind === 'custom')`，渲染 `customProviders`。在面板头部加一段说明：

```tsx
<p className="text-xs text-muted-foreground">
  {t('agentProvider.providers.officialHint')}
</p>
```

- [ ] **Step 3: 改 `ProviderFormDialog.tsx`**

`Props.editing` 在 dialog 入口加 `if (initial?.kind === 'official') return null`（或抛 `throw new Error` 后由上层 `useEffect` 拦截）。

- [ ] **Step 4: 改 `DeleteProviderDialog.tsx`**

`Props.provider` 在 dialog 入口加同样守卫。

- [ ] **Step 5: i18n**

`web/src/i18n/locales/zh-CN/agent-provider.json` 加：

```json
"providers": {
  "officialHint": "官方提供商（如 Claude Code Official、Codex Official 等）在服务商下拉中可见，此处不展示。",
  "kind": { "official": "官方" },
  "apply": { "official": "恢复 {{name}} 官方配置" },
  "official": { "badgeHint": "官方预设，不可编辑" }
}
```

- [ ] **Step 6: 验证**

```bash
cd web && pnpm typecheck 2>&1 | tail -10
```

Expected: 无 TS 错误。

- [ ] **Step 7: 提交**

```bash
git add web/src/features/agent-provider/types.ts web/src/features/agent-provider/ProvidersPanel.tsx web/src/features/agent-provider/ProviderFormDialog.tsx web/src/features/agent-provider/DeleteProviderDialog.tsx web/src/i18n/locales/zh-CN/agent-provider.json
git commit -m "feat(web): hide official providers from management UI"
```

---

## Task 9: 服务商下拉（"设置 Claude Code" 弹窗）

**Files:**
- Modify: `web/src/features/agent-provider/AgentSettingsDialog.tsx`（或当前弹窗所在文件；若不同则用真实路径）

- [ ] **Step 1: 排序下拉项**

在弹窗内构造 providers 数组：

```ts
const sorted = useMemo(() => {
  const officials = providers.filter(p => p.kind === 'official')
  const customs = providers.filter(p => p.kind === 'custom')
  return [...officials, ...customs]
}, [providers])
```

- [ ] **Step 2: 应用按钮文案**

```tsx
const selected = sorted.find(p => p.id === selectedProviderId)
const applyLabel = selected?.kind === 'official'
  ? t('agentProvider.providers.apply.official', { name: selected.name })
  : t('agentProvider.apply')
```

- [ ] **Step 3: 模型下拉禁用**

`selected.kind === 'official'` 时模型下拉 disabled + placeholder "官方默认模型"。

- [ ] **Step 4: 验证**

```bash
cd web && pnpm typecheck 2>&1 | tail -10
```

- [ ] **Step 5: 提交**

```bash
git add web/src/features/agent-provider/AgentSettingsDialog.tsx
git commit -m "feat(web): settings dialog prioritizes official providers with recovery action"
```

---

## Task 10: 集成冒烟（手动 / curl）

不在 unit 范围内的端到端校验：

- [ ] **Step 1: 启动后端**

```bash
cd /data/source/aione-cli
cargo run --bin aione-cli
```

打开 "设置 Claude Code" 弹窗，验证：

- 服务商下拉出现 `Claude Code Official`（带"官方" badge）+ 已有 custom
- 选 official → 模型下拉禁用 + 应用按钮文案"恢复 Claude Code 官方配置"
- 点应用 → 后端写 `~/.claude/settings.json = {"env":{}}`，前端 toast 显示成功
- 备份面板出现一条 `reason="switch-to-official"` 记录

- [ ] **Step 2: Codex 流程**

切到 `Codex Official` → 应用 → 验证：

- `~/.codex/config.toml` 为空字符串（0 字节文件）
- `~/.codex/auth.json` 为 `{"OPENAI_API_KEY":"","auth_mode":"apikey"}`
- 两份 backup 行

- [ ] **Step 3: Gemini 流程**

切到 `Gemini CLI Official` → 应用 → 验证：

- `~/.gemini/settings.json` 已不存在
- 一份 backup 行（reason=switch-to-official）

- [ ] **Step 4: 提 PR 描述**

用 `git log --oneline | head -10` 整理本次改动清单；写一段描述说明 cc-switch 对齐思路 + 用户确认的 4 项策略（Gemini 删除 / Claude 保留文件清 env / Codex auth 模板 / 走 multi_user_apply）。

---

## Self-Review

**1. Spec 覆盖：**
- 数据模型 → Task 1+3
- 静态注册表 → Task 2
- 后端改动 5.1-5.6 → Task 3+4+5+6+7
- 前端改动 6.1-6.4 → Task 8+9
- 备份与多用户 → Task 4+5
- 测试 → Task 1+2+3+4+5+6+7+10
- YAGNI → 全文注释已说明

**2. Placeholder scan：** 无 "TBD" / "TODO" / "适当处理"。

**3. 类型一致性：**
- `Provider.kind: ProviderKind` 在 Rust 与 TS 都有同名对应
- `OfficialRender` 在 official.rs 公开
- `RenderedFile.path_action` 在 preview 改造处加
- `ApplyBindingResult.rendered_files` 类型沿用 RenderedFile，前端 hooks 暂不动（如有需要留 PR 末尾处理）

**4. 缺口检查：**
- 前端 `useProviderModels` 对 official provider 拉会返空数组（task 7 后端返空）+ UI 已禁用模型下拉（task 9），无需改 hook
- `ApplyBindingResult` / `MultiApplyResult.per_target[].path_action` 是否要前端消费？暂仅显示 status 字段；如需 path_action 提示可在 PR review 时加，但 Task 9 不强制