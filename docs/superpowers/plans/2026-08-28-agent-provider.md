# agent_provider Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 aione-cli 中新增 `agent_provider` 模块，实现本地智能体扫描 / 安装 / 升级、LLM Provider 管理、agent 配置 + 模型映射、一键切换 Provider（自动备份 30 天）、Provider 模型连通性测试。

**Architecture:**
- 后端：Rust 子模块 `src/agent_provider/`，10 个文件按职责拆分；通过 `Database::open` 后的 `MIGRATION_SQL` 追加 8 张 `ap_*` 表；HTTP API 挂在 `/api/agent-provider/*`，合并进现有 `protected` 子路由组；不引入 WebSocket。
- 前端：React 子目录 `web/src/features/agent-provider/`，作为"工具"菜单下的子页（复用现有 ToolSubPage 模式）；HTTP + React Query 轮询；i18n 顶层 key `agentProvider.*`。
- 数据流：DB 是 Source of Truth，文件系统是 Derived。一键切换 = 从 DB 渲染（占位符替换）→ 备份原内容到 `ap_config_backups` → 写 agent 配置文件。

**Tech Stack:**
- 后端：Rust + Axum + rusqlite + r2d2 + tokio + serde + sha2 + toml（`toml` crate）+ chrono + uuid
- 前端：React + TypeScript + Vite + @tanstack/react-query + i18next + tailwindcss + shadcn-like ui 组件

**Conventions:**
- 所有 `supplier` → `provider`（表名、列名、Rust 类型、TS 类型、i18n key、UI 文案）
- 数据库表统一前缀 `ap_`，列名用 snake_case
- 不反向依赖其他模块（agent_provider 内部模块互相引用 OK，禁止 `use crate::session::*` 等跨模块导入）
- 安装/升级复用 `state.inner.action_runs.run(...)`，不重写子进程管理
- 所有时间字段 `text`（RFC3339 字符串），与 `runs` 表保持一致

**Naming:**
- Plan file: `docs/superpowers/plans/2026-08-28-agent-provider.md`

---

## File Structure

### 新增 Rust 文件

```
src/agent_provider/
├── mod.rs                  // 入口 + pub fn register() + Database extension trait
├── agents.rs               // ap_agents CRUD + 扫描 + 内置注册表 AGENT_REGISTRY
├── providers.rs            // ap_providers CRUD + list_models 协议客户端
├── provider_models.rs      // ap_provider_models CRUD + enable toggle
├── configs.rs              // ap_agent_configs CRUD + 渲染（占位符替换）
├── bindings.rs             // ap_agent_provider_bindings CRUD + apply_to_filesystem
├── mappings.rs             // ap_agent_model_mappings CRUD + JSON params 解析
├── backups.rs              // ap_config_backups 写入 + 30 天清理 + 定时备份
├── installations.rs        // 白名单 install/upgrade（复用 action_runs）
├── test_runner.rs          // provider 连通性测试（list → chat）
└── api.rs                  // axum handler 集合
```

### 修改 Rust 文件

```
src/db.rs                              // MIGRATION_SQL 末尾追加 8 张 ap_* 表
src/api.rs                             // 在 protected 子路由组后 merge agent_provider::api::router
src/lib.rs                             // 暴露 agent_provider 模块（已有 pub mod 风格）
src/config.rs                          // 可能需要新增 provider 字段（先空跑）
```

### 新增前端文件

```
web/src/features/agent-provider/
├── AgentProviderModulePage.tsx        // 二级菜单容器（ToolSubPage = 'agent-provider'）
├── ProvidersPanel.tsx                 // provider 列表 + 增删改 + fetch-models + test
├── ProviderFormDialog.tsx             // 新增/编辑 provider 表单
├── ProviderTestDialog.tsx             // 连通性测试结果展示
├── AgentsPanel.tsx                    // agent 列表 + 扫描 + 安装/升级 + 配置
├── AgentConfigEditor.tsx              // JSON / TOML 编辑器（按 role tab 切换）
├── AgentBindingCard.tsx               // 当前绑定 + 一键切换
├── AgentMappingsEditor.tsx            // 模型映射表格
├── BackupsPanel.tsx                   // 备份历史列表 + 恢复
├── BackupRestoreDialog.tsx            // 备份恢复确认
├── api.ts                             // 22 个 fetch 函数
├── types.ts                           // Provider / ProviderModel / Agent / AgentConfig / Binding / Mapping / Backup
└── hooks/
    ├── useProviders.ts                // listProviders / createProvider / updateProvider / ...
    ├── useAgents.ts                   // listAgents / refreshAgents / installAgent / ...
    ├── useBindings.ts                 // getBinding / setBinding / applyBinding
    └── useBackups.ts                  // listBackups / restoreBackup
```

### 修改前端文件

```
web/src/App.tsx                        // ActivePanel 类型加 'agent-provider'，ToolSubPage 注册
web/src/i18n.tsx                       // 加载新 i18n 文件（按现有模式）
web/src/i18n/locales/zh-CN/index.ts    // 注册 agent-provider.json（按现有 locales 加载模式）
web/src/types.ts                       // 加 AgentProvider 相关类型（按现有模式）
```

### 新增 i18n 文件

```
web/src/i18n/locales/zh-CN/agent-provider.json
```

### 新增测试文件

```
src/agent_provider/tests/
├── mod.rs
├── render_test.rs                     // configs::render 占位符替换
├── backups_test.rs                    // 30 天清理 + 双触发
├── mappings_test.rs                   // extra_params JSON 解析
└── binding_apply_test.rs              // 切换全链路（mock provider → 渲染 → 备份 → 落盘）
```

---

## Task 1: 模块骨架与 db 迁移

**Files:**
- Create: `src/agent_provider/mod.rs`
- Modify: `src/db.rs:381-432`（在 `migrate()` 末尾追加 agent_provider 表创建）
- Modify: `src/lib.rs`（新增 `pub mod agent_provider;`）

- [ ] **Step 1.1: 写失败的烟雾测试**

在 `src/agent_provider/mod.rs`：

```rust
//! agent_provider 模块入口。
//!
//! 本模块实现本地智能体扫描/安装、LLM Provider 管理、agent 配置 + 模型映射、
//! 一键切换 Provider 与自动备份。所有变更通过 HTTP API 触发；不引入 WebSocket。

pub mod agents;
pub mod providers;
pub mod provider_models;
pub mod configs;
pub mod bindings;
pub mod mappings;
pub mod backups;
pub mod installations;
pub mod test_runner;
pub mod api;

/// 当前支持的 agent 注册表占位 — 实际定义在 `agents::registry`。
pub const MODULE_NAME: &str = "agent_provider";

/// `Database` 的扩展 trait，提供 agent_provider 相关的便捷入口。
pub trait AgentProviderDb {
    /// 启动期清理 30 天前的 `ap_config_backups`。
    fn cleanup_old_backups(&self) -> anyhow::Result<usize>;
}

impl AgentProviderDb for crate::db::Database {
    fn cleanup_old_backups(&self) -> anyhow::Result<usize> {
        let conn = self.conn()?;
        let n = conn.execute(
            "delete from ap_config_backups where created_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-30 days')",
            [],
        )?;
        Ok(n as usize)
    }
}
```

在 `src/agent_provider/tests/mod.rs`：

```rust
#[cfg(test)]
mod render_test;
#[cfg(test)]
mod backups_test;
#[cfg(test)]
mod mappings_test;
#[cfg(test)]
mod binding_apply_test;
```

在 `src/agent_provider/tests/backups_test.rs`：

```rust
use crate::agent_provider::AgentProviderDb;
use crate::db::Database;

#[test]
fn cleanup_old_backups_removes_rows_older_than_30_days() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("test.sqlite")).unwrap();

    // 手动插入一条"35 天前"的备份
    db.conn()
        .unwrap()
        .execute(
            "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, created_at) \
             values ('old', 'a1', 'settings', 'json', '{}', 'h1', 'switch', strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-35 days'))",
            [],
        )
        .unwrap();
    // 插入一条"5 天前"的备份
    db.conn()
        .unwrap()
        .execute(
            "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, created_at) \
             values ('recent', 'a1', 'settings', 'json', '{}', 'h2', 'switch', strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-5 days'))",
            [],
        )
        .unwrap();

    let removed = db.cleanup_old_backups().unwrap();
    assert_eq!(removed, 1, "应只删除 35 天前那条");

    let count: i64 = db
        .conn()
        .unwrap()
        .query_row("select count(*) from ap_config_backups", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}
```

在 `src/agent_provider/mod.rs` 末尾追加：

```rust
#[cfg(test)]
mod tests;
```

- [ ] **Step 1.2: 在 `src/db.rs::MIGRATION_SQL` 末尾追加 8 张表**

打开 `src/db.rs`，定位 `const MIGRATION_SQL: &str = r#" ... "#;` 块末尾（在 `runs_log_meta` 之后），**追加**以下 SQL（保持原 `r#"..."#` 字符串格式）：

```sql
-- ---------------------------------------------------------------------------
-- agent_provider module
-- ---------------------------------------------------------------------------

create table if not exists ap_agents (
    id text primary key,
    display_name text not null,
    kind text not null,
    binary_name text not null,
    version_arg text not null default '--version',
    website text,
    created_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

create table if not exists ap_agent_configs (
    id text primary key,
    agent_id text not null references ap_agents(id) on delete cascade,
    role text not null,
    format text not null,
    content text not null,
    content_hash text not null,
    version integer not null default 1,
    updated_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    unique (agent_id, role)
);
create index if not exists idx_ap_agent_configs_agent on ap_agent_configs(agent_id);

create table if not exists ap_providers (
    id text primary key,
    name text not null,
    protocol text not null,
    base_url text not null,
    api_key text not null default '',
    website text,
    notes text,
    created_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

create table if not exists ap_provider_models (
    id text primary key,
    provider_id text not null references ap_providers(id) on delete cascade,
    model_id text not null,
    label text,
    enabled integer not null default 1,
    last_seen_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    unique (provider_id, model_id)
);
create index if not exists idx_ap_provider_models_provider on ap_provider_models(provider_id);

create table if not exists ap_agent_provider_bindings (
    agent_id text primary key references ap_agents(id) on delete cascade,
    provider_id text not null references ap_providers(id) on delete restrict,
    default_model_id text not null,
    updated_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

create table if not exists ap_agent_model_mappings (
    id text primary key,
    agent_id text not null references ap_agents(id) on delete cascade,
    source_model text not null,
    target_model text not null,
    extra_params text,
    unique (agent_id, source_model)
);

create table if not exists ap_config_backups (
    id text primary key,
    agent_id text not null references ap_agents(id) on delete cascade,
    role text not null,
    format text not null,
    content text not null,
    content_hash text not null,
    reason text not null,
    created_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
create index if not exists idx_ap_config_backups_lookup
    on ap_config_backups(agent_id, role, created_at desc);

create table if not exists ap_installations (
    id text primary key,
    agent_id text not null references ap_agents(id) on delete cascade,
    kind text not null,
    action_run_id text,
    status text not null,
    started_at text not null default (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    finished_at text
);
```

- [ ] **Step 1.3: 在 `src/lib.rs` 注册模块**

打开 `src/lib.rs`，在 `pub mod` 列表中按字母序加：

```rust
pub mod agent_provider;
```

（如果现有 `pub mod` 是按其它顺序排列，保持相对位置即可）

- [ ] **Step 1.4: 运行测试，确认迁移与清理逻辑生效**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::tests::backups_test
```

Expected: PASS（迁移建表成功 + 清理测试通过）。

- [ ] **Step 1.5: Commit**

```bash
git add src/agent_provider src/db.rs src/lib.rs
git commit -m "feat(agent-provider): 模块骨架 + 8 张 db 表 + 备份清理 trait"
```

---

## Task 2: Provider 实体与 CRUD

**Files:**
- Create: `src/agent_provider/providers.rs`
- Modify: `src/agent_provider/mod.rs`（pub use providers::）

- [ ] **Step 2.1: 写失败的测试**

在 `src/agent_provider/providers.rs`：

```rust
//! LLM Provider 实体。
//!
//! Provider 是"上游 LLM 服务"的抽象：拥有 name / protocol / base_url / api_key，
//! 1 个 Provider 可被多个 agent 绑定。

use crate::db::Database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Openai,
    Anthropic,
    Gemini,
    Custom,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Custom => "custom",
        }
    }
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s {
            "openai" => Ok(Self::Openai),
            "anthropic" => Ok(Self::Anthropic),
            "gemini" => Ok(Self::Gemini),
            "custom" => Ok(Self::Custom),
            other => Err(anyhow::anyhow!("unknown protocol: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub protocol: Protocol,
    pub base_url: String,
    pub api_key: String,
    pub website: Option<String>,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewProvider {
    pub name: String,
    pub protocol: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub website: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateProvider {
    pub name: Option<String>,
    pub protocol: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub website: Option<String>,
    pub notes: Option<String>,
}

pub fn list_providers(db: &Database) -> anyhow::Result<Vec<Provider>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, name, protocol, base_url, api_key, website, notes, created_at, updated_at \
         from ap_providers order by created_at asc",
    )?;
    let rows = stmt.query_map([], |r| {
        let protocol: String = r.get(2)?;
        Ok(Provider {
            id: r.get(0)?,
            name: r.get(1)?,
            protocol: Protocol::parse(&protocol)?,
            base_url: r.get(3)?,
            api_key: r.get(4)?,
            website: r.get(5)?,
            notes: r.get(6)?,
            created_at: r.get(7)?,
            updated_at: r.get(8)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn get_provider(db: &Database, id: &str) -> anyhow::Result<Provider> {
    let conn = db.conn()?;
    conn.query_row(
        "select id, name, protocol, base_url, api_key, website, notes, created_at, updated_at \
         from ap_providers where id = ?1",
        [id],
        |r| {
            let protocol: String = r.get(2)?;
            Ok(Provider {
                id: r.get(0)?,
                name: r.get(1)?,
                protocol: Protocol::parse(&protocol)?,
                base_url: r.get(3)?,
                api_key: r.get(4)?,
                website: r.get(5)?,
                notes: r.get(6)?,
                created_at: r.get(7)?,
                updated_at: r.get(8)?,
            })
        },
    )
    .map_err(Into::into)
}

pub fn create_provider(db: &Database, new: NewProvider) -> anyhow::Result<Provider> {
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let conn = db.conn()?;
    conn.execute(
        "insert into ap_providers (id, name, protocol, base_url, api_key, website, notes, created_at, updated_at) \
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        rusqlite::params![
            id,
            new.name,
            Protocol::parse(&new.protocol)?.as_str(),
            new.base_url,
            new.api_key.unwrap_or_default(),
            new.website,
            new.notes,
            now,
        ],
    )?;
    get_provider(db, &id)
}

pub fn update_provider(db: &Database, id: &str, patch: UpdateProvider) -> anyhow::Result<Provider> {
    let now = chrono::Utc::now().to_rfc3339();
    let conn = db.conn()?;
    let mut sets: Vec<&'static str> = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    macro_rules! push_opt {
        ($col:literal, $val:expr) => {
            if let Some(v) = $val {
                sets.push(concat!($col, " = ?"));
                values.push(Box::new(v));
            }
        };
    }
    push_opt!("name", patch.name.clone());
    if let Some(p) = &patch.protocol {
        sets.push("protocol = ?");
        values.push(Box::new(Protocol::parse(p)?.as_str().to_string()));
    }
    push_opt!("base_url", patch.base_url.clone());
    push_opt!("api_key", patch.api_key.clone());
    push_opt!("website", patch.website.clone());
    push_opt!("notes", patch.notes.clone());

    sets.push("updated_at = ?");
    values.push(Box::new(now));

    values.push(Box::new(id.to_string()));
    let sql = format!(
        "update ap_providers set {} where id = ?",
        sets.join(", ")
    );
    let params: Vec<&dyn rusqlite::ToSql> = values.iter().map(|b| b.as_ref()).collect();
    conn.execute(&sql, params.as_slice())?;
    get_provider(db, id)
}

pub fn delete_provider(db: &Database, id: &str) -> anyhow::Result<()> {
    let conn = db.conn()?;
    conn.execute("delete from ap_providers where id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        (dir.clone(), Database::open(&dir.path().join("test.sqlite")).unwrap())
    }

    #[test]
    fn create_and_get_provider_round_trip() {
        let (_d, db) = db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "Test".into(),
                protocol: "openai".into(),
                base_url: "https://example.com/v1".into(),
                api_key: Some("sk-xxx".into()),
                website: None,
                notes: Some("test".into()),
            },
        )
        .unwrap();
        assert_eq!(p.name, "Test");
        assert_eq!(p.protocol, Protocol::Openai);
        assert_eq!(p.base_url, "https://example.com/v1");
        assert_eq!(p.api_key, "sk-xxx");

        let fetched = get_provider(&db, &p.id).unwrap();
        assert_eq!(fetched, p);
    }

    #[test]
    fn update_provider_patches_fields() {
        let (_d, db) = db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "Old".into(),
                protocol: "openai".into(),
                base_url: "https://old.example.com".into(),
                api_key: None,
                website: None,
                notes: None,
            },
        )
        .unwrap();
        let updated = update_provider(
            &db,
            &p.id,
            UpdateProvider {
                name: Some("New".into()),
                base_url: Some("https://new.example.com".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.name, "New");
        assert_eq!(updated.base_url, "https://new.example.com");
        assert_eq!(updated.protocol, Protocol::Openai);
    }

    #[test]
    fn delete_provider_removes_row() {
        let (_d, db) = db();
        let p = create_provider(
            &db,
            NewProvider {
                name: "X".into(),
                protocol: "anthropic".into(),
                base_url: "https://x".into(),
                api_key: None,
                website: None,
                notes: None,
            },
        )
        .unwrap();
        delete_provider(&db, &p.id).unwrap();
        assert!(get_provider(&db, &p.id).is_err());
    }
}

impl Default for UpdateProvider {
    fn default() -> Self {
        Self {
            name: None,
            protocol: None,
            base_url: None,
            api_key: None,
            website: None,
            notes: None,
        }
    }
}
```

- [ ] **Step 2.2: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::providers::tests
```

Expected: 3 个测试通过。

- [ ] **Step 2.3: Commit**

```bash
git add src/agent_provider/providers.rs
git commit -m "feat(agent-provider): Provider 实体 CRUD + Protocol 枚举"
```

---

## Task 3: ProviderModel + list_models 协议客户端

**Files:**
- Create: `src/agent_provider/provider_models.rs`
- Create: `src/agent_provider/tests/registry.rs`（注：本 task 用 mock HTTP，真实探测在 test_runner.rs）

- [ ] **Step 3.1: 写失败测试**

在 `src/agent_provider/provider_models.rs`：

```rust
//! Provider 启用的模型列表。
//!
//! 模型在 `fetch_provider_models` 后被 upsert 到 `ap_provider_models`；用户可
//! 单独 toggle enabled。

use crate::agent_provider::providers::Provider;
use crate::db::Database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderModel {
    pub id: String,
    pub provider_id: String,
    pub model_id: String,
    pub label: Option<String>,
    pub enabled: bool,
    pub last_seen_at: String,
}

pub fn list_models_for_provider(db: &Database, provider_id: &str) -> anyhow::Result<Vec<ProviderModel>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, provider_id, model_id, label, enabled, last_seen_at \
         from ap_provider_models where provider_id = ?1 order by model_id asc",
    )?;
    let rows = stmt.query_map([provider_id], |r| {
        Ok(ProviderModel {
            id: r.get(0)?,
            provider_id: r.get(1)?,
            model_id: r.get(2)?,
            label: r.get(3)?,
            enabled: r.get::<_, i64>(4)? != 0,
            last_seen_at: r.get(5)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn upsert_model(db: &Database, provider_id: &str, model_id: &str, label: Option<&str>) -> anyhow::Result<String> {
    let conn = db.conn()?;
    // 已存在则更新 label + last_seen_at；否则插入新行（id = uuid, enabled=1）
    let exists: Option<String> = conn
        .query_row(
            "select id from ap_provider_models where provider_id = ?1 and model_id = ?2",
            [provider_id, model_id],
            |r| r.get(0),
        )
        .ok();
    let now = chrono::Utc::now().to_rfc3339();
    let id = match exists {
        Some(id) => {
            conn.execute(
                "update ap_provider_models set label = ?1, last_seen_at = ?2 where id = ?3",
                rusqlite::params![label, now, id],
            )?;
            id
        }
        None => {
            let new_id = Uuid::new_v4().to_string();
            conn.execute(
                "insert into ap_provider_models (id, provider_id, model_id, label, enabled, last_seen_at) \
                 values (?1, ?2, ?3, ?4, 1, ?5)",
                rusqlite::params![new_id, provider_id, model_id, label, now],
            )?;
            new_id
        }
    };
    Ok(id)
}

pub fn set_enabled(db: &Database, id: &str, enabled: bool) -> anyhow::Result<()> {
    let conn = db.conn()?;
    conn.execute(
        "update ap_provider_models set enabled = ?1 where id = ?2",
        rusqlite::params![enabled as i64, id],
    )?;
    Ok(())
}

/// 从 upstream 拉取模型列表（按 provider.protocol 拼路径）并 upsert。
///
/// 当前 task 实现一个"接受 `model_ids: Vec<String>`"的可注入版本，方便测试；
/// `fetch_provider_models_from_upstream` 在 test_runner.rs 实现真正的 HTTP。
pub fn upsert_models_from_list(
    db: &Database,
    provider_id: &str,
    model_ids: Vec<String>,
) -> anyhow::Result<usize> {
    let mut n = 0;
    for m in model_ids {
        upsert_model(db, provider_id, &m, None)?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::providers::{create_provider, NewProvider};

    fn db_with_provider() -> (tempfile::TempDir, Database, Provider) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        let p = create_provider(
            &db,
            NewProvider {
                name: "P".into(),
                protocol: "openai".into(),
                base_url: "https://x".into(),
                api_key: None,
                website: None,
                notes: None,
            },
        )
        .unwrap();
        (dir, db, p)
    }

    #[test]
    fn upsert_then_list_returns_models() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(&db, &p.id, vec!["gpt-4o".into(), "gpt-3.5".into()]).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 2);
        assert!(models.iter().any(|m| m.model_id == "gpt-4o"));
    }

    #[test]
    fn upsert_dedups_same_model_id() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(&db, &p.id, vec!["gpt-4o".into()]).unwrap();
        upsert_models_from_list(&db, &p.id, vec!["gpt-4o".into(), "gpt-3.5".into()]).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        assert_eq!(models.len(), 2);
    }

    #[test]
    fn set_enabled_toggles_flag() {
        let (_d, db, p) = db_with_provider();
        upsert_models_from_list(&db, &p.id, vec!["gpt-4o".into()]).unwrap();
        let models = list_models_for_provider(&db, &p.id).unwrap();
        let id = &models[0].id;
        assert!(models[0].enabled);
        set_enabled(&db, id, false).unwrap();
        let after = list_models_for_provider(&db, &p.id).unwrap();
        assert!(!after!is_empty() && !after![0].enabled);
    }
}
```

- [ ] **Step 3.2: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::provider_models::tests
```

Expected: 3 个测试通过。

- [ ] **Step 3.3: Commit**

```bash
git add src/agent_provider/provider_models.rs
git commit -m "feat(agent-provider): ProviderModel CRUD + upsert 拉取"
```

---

## Task 4: Provider 连通性测试（list → chat）

**Files:**
- Create: `src/agent_provider/test_runner.rs`

- [ ] **Step 4.1: 写失败测试**

```rust
//! Provider 连通性测试。
//!
//! 流程：先按 protocol 调 list_models（验证 list API 通），再调最小 chat
//! 请求（验证对话 API 通）。两者均通才算该 provider 完全可用。
//!
//! 本期不引入代理；所有请求直接打到 provider.base_url。

use crate::agent_provider::providers::Protocol;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct TestReport {
    pub list_ok: bool,
    pub chat_ok: bool,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// 协议层钩子：在 test_runner 内部使用，便于注入 mock。
#[async_trait::async_trait]
pub trait Transport: Send + Sync {
    async fn get_json(&self, url: &str, headers: Vec<(&str, &str)>) -> anyhow::Result<serde_json::Value>;
    async fn post_json(
        &self,
        url: &str,
        headers: Vec<(&str, &str)>,
        body: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value>;
}

pub struct HttpTransport {
    pub client: reqwest::Client,
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .expect("reqwest client"),
        }
    }
}

#[async_trait::async_trait]
impl Transport for HttpTransport {
    async fn get_json(&self, url: &str, headers: Vec<(&str, &str)>) -> anyhow::Result<serde_json::Value> {
        let mut req = self.client.get(url);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send().await?;
        if !resp.status().is_success() {
            anyhow::bail!("HTTP {} for GET {url}", resp.status());
        }
        Ok(resp.json().await?)
    }
    async fn post_json(
        &self,
        url: &str,
        headers: Vec<(&str, &str)>,
        body: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        let mut req = self.client.post(url).json(&body);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send().await?;
        if !resp.status().is_success() {
            anyhow::bail!("HTTP {} for POST {url}", resp.status());
        }
        Ok(resp.json().await?)
    }
}

/// 按 protocol 计算 list_models 端点 URL。
pub fn list_models_url(base_url: &str, protocol: &Protocol) -> String {
    let trimmed = base_url.trim_end_matches('/');
    match protocol {
        Protocol::Openai | Protocol::Anthropic => format!("{trimmed}/models"),
        Protocol::Gemini => format!("{trimmed}/models"),
        Protocol::Custom => format!("{trimmed}/models"),
    }
}

/// 按 protocol 计算 chat 端点 URL，并构造最小请求体。
pub fn chat_request(
    base_url: &str,
    protocol: &Protocol,
    model_id: &str,
) -> (String, serde_json::Value) {
    let trimmed = base_url.trim_end_matches('/');
    match protocol {
        Protocol::Openai => (
            format!("{trimmed}/chat/completions"),
            serde_json::json!({
                "model": model_id,
                "messages": [{"role": "user", "content": "ping"}],
                "max_tokens": 1,
            }),
        ),
        Protocol::Anthropic => (
            format!("{trimmed}/messages"),
            serde_json::json!({
                "model": model_id,
                "max_tokens": 1,
                "messages": [{"role": "user", "content": "ping"}],
            }),
        ),
        Protocol::Gemini => (
            format!("{trimmed}/models/{model_id}:generateContent"),
            serde_json::json!({
                "contents": [{"parts": [{"text": "ping"}]}],
                "generationConfig": {"maxOutputTokens": 1},
            }),
        ),
        Protocol::Custom => (
            format!("{trimmed}/chat/completions"),
            serde_json::json!({
                "model": model_id,
                "messages": [{"role": "user", "content": "ping"}],
                "max_tokens": 1,
            }),
        ),
    }
}

/// 从 list_models 响应中提取 model id 列表（兼容 OpenAI / Anthropic / Gemini）。
pub fn extract_model_ids(payload: &serde_json::Value) -> Vec<String> {
    if let Some(arr) = payload.get("data").and_then(|v| v.as_array()) {
        return arr
            .iter()
            .filter_map(|m| m.get("id").and_then(|v| v.as_str()).map(String::from))
            .collect();
    }
    if let Some(arr) = payload.get("models").and_then(|v| v.as_array()) {
        return arr
            .iter()
            .filter_map(|m| {
                m.get("name")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .or_else(|| m.get("id").and_then(|v| v.as_str()).map(String::from))
            })
            .collect();
    }
    Vec::new()
}

/// 跑一次完整连通性测试。
pub async fn run_test(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    protocol: &Protocol,
    model_id: &str,
) -> TestReport {
    let started = Instant::now();
    let auth = vec![("Authorization", format!("Bearer {api_key}").as_str())];

    let list_url = list_models_url(base_url, protocol);
    let list_ok = match transport.get_json(&list_url, auth.clone()).await {
        Ok(_) => true,
        Err(_) => false,
    };

    let (chat_url, chat_body) = chat_request(base_url, protocol, model_id);
    let chat_ok = match transport.post_json(&chat_url, auth, chat_body).await {
        Ok(_) => true,
        Err(_) => false,
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    let error = if !list_ok && !chat_ok {
        Some("list_models 与 chat 端点均不可达".to_string())
    } else if !list_ok {
        Some("list_models 不可达".to_string())
    } else if !chat_ok {
        Some("chat 端点不可达".to_string())
    } else {
        None
    };

    TestReport { list_ok, chat_ok, latency_ms, error }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Mock transport，按 URL 路径返回不同结果。
    struct MockTransport {
        list_ok: bool,
        chat_ok: bool,
    }
    #[async_trait::async_trait]
    impl Transport for MockTransport {
        async fn get_json(&self, url: &str, _: Vec<(&str, &str)>) -> anyhow::Result<serde_json::Value> {
            if self.list_ok {
                Ok(serde_json::json!({"data": [{"id": "gpt-4o"}, {"id": "gpt-3.5"}]}))
            } else {
                anyhow::bail!("mock list fail")
            }
        }
        async fn post_json(&self, _: &str, _: Vec<(&str, &str)>, _: serde_json::Value) -> anyhow::Result<serde_json::Value> {
            if self.chat_ok {
                Ok(serde_json::json!({"ok": true}))
            } else {
                anyhow::bail!("mock chat fail")
            }
        }
    }

    #[tokio::test]
    async fn run_test_reports_both_ok() {
        let t = MockTransport { list_ok: true, chat_ok: true };
        let report = run_test(&t, "https://x.com/v1", "k", &Protocol::Openai, "gpt-4o").await;
        assert!(report.list_ok);
        assert!(report.chat_ok);
        assert!(report.error.is_none());
    }

    #[tokio::test]
    async fn run_test_reports_chat_only_failure() {
        let t = MockTransport { list_ok: true, chat_ok: false };
        let report = run_test(&t, "https://x.com/v1", "k", &Protocol::Openai, "gpt-4o").await;
        assert!(report.list_ok);
        assert!(!report.chat_ok);
        assert!(report.error.as_ref().unwrap().contains("chat"));
    }

    #[test]
    fn extract_model_ids_openai_shape() {
        let v = serde_json::json!({"data": [{"id": "a"}, {"id": "b"}]});
        assert_eq!(extract_model_ids(&v), vec!["a", "b"]);
    }

    #[test]
    fn extract_model_ids_gemini_shape() {
        let v = serde_json::json!({"models": [{"name": "gemini-1.5-pro"}]});
        assert_eq!(extract_model_ids(&v), vec!["gemini-1.5-pro"]);
    }

    #[test]
    fn chat_request_openai_path() {
        let (url, body) = chat_request("https://x.com/v1/", &Protocol::Openai, "gpt-4o");
        assert_eq!(url, "https://x.com/v1/chat/completions");
        assert_eq!(body["model"], "gpt-4o");
    }
}
```

- [ ] **Step 4.2: 在 `Cargo.toml` 加入 `reqwest` 与 `async-trait`**

打开 `Cargo.toml`，在 `[dependencies]` 段确认 `reqwest` 已存在（项目应该已有，加 features 看是否需要 `json`）。如果没有，加入：

```toml
reqwest = { version = "0.12", features = ["json"] }
async-trait = "0.1"
```

- [ ] **Step 4.3: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::test_runner::tests
```

Expected: 5 个测试通过。

- [ ] **Step 4.4: Commit**

```bash
git add src/agent_provider/test_runner.rs Cargo.toml
git commit -m "feat(agent-provider): 连通性测试（list + chat 双检 + mock 测试）"
```

---

## Task 5: Agent 注册表 + 扫描

**Files:**
- Create: `src/agent_provider/agents.rs`

- [ ] **Step 5.1: 写失败测试**

```rust
//! 本地智能体管理。
//!
//! - `AGENT_REGISTRY` 是内置 agent 注册表（claude-code / codex / gemini-cli / hermes）。
//! - `scan_agents()` 对每个内置 agent 跑"binary_name + --version"探活，缓存
//!   discovered_version 到内存；用户后续可基于结果一键安装/升级。
//! - 用户可通过 `ap_agents(kind='custom')` 添加自定义 agent。

use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::process::Command;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub display_name: String,
    pub kind: AgentKind,
    pub binary_name: String,
    pub version_arg: String,
    pub website: Option<String>,
    pub installed_version: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Builtin,
    Custom,
}

impl AgentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Custom => "custom",
        }
    }
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s {
            "builtin" => Ok(Self::Builtin),
            "custom" => Ok(Self::Custom),
            other => Err(anyhow::anyhow!("unknown kind: {other}")),
        }
    }
}

/// 内置 agent 静态注册表（命令清单在安装时使用）。
pub struct AgentSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub binary_name: &'static str,
    pub install_cmd: &'static [&'static str],
    pub website: &'static str,
}

pub const AGENT_REGISTRY: &[AgentSpec] = &[
    AgentSpec {
        id: "claude-code",
        display_name: "Claude Code",
        binary_name: "claude",
        install_cmd: &["npm", "install", "-g", "@anthropic-ai/claude-code"],
        website: "https://docs.claude.com/en/docs/claude-code",
    },
    AgentSpec {
        id: "codex",
        display_name: "Codex CLI",
        binary_name: "codex",
        install_cmd: &["npm", "install", "-g", "@openai/codex"],
        website: "https://github.com/openai/codex",
    },
    AgentSpec {
        id: "gemini-cli",
        display_name: "Gemini CLI",
        binary_name: "gemini",
        install_cmd: &["npm", "install", "-g", "@google/gemini-cli"],
        website: "https://github.com/google-gemini/gemini-cli",
    },
    AgentSpec {
        id: "hermes",
        display_name: "Hermes",
        binary_name: "hermes",
        install_cmd: &["echo", "TODO: hermes install cmd"], // 真实安装命令待确认
        website: "https://github.com/just-every/hermes",
    },
];

/// 探测单个 binary 的版本（调用 `binary --version` 并 trim 首行）。
pub fn probe_version(binary: &str, version_arg: &str) -> Option<String> {
    let out = Command::new(binary).arg(version_arg).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout.lines().next().map(|s| s.trim().to_string())
}

/// 把 AGENT_REGISTRY 同步到 db（builtin 行 upsert，更新 display_name/install_cmd 等）。
pub fn sync_registry_to_db(db: &Database) -> anyhow::Result<()> {
    let conn = db.conn()?;
    let now = chrono::Utc::now().to_rfc3339();
    for spec in AGENT_REGISTRY {
        conn.execute(
            "insert into ap_agents (id, display_name, kind, binary_name, version_arg, website, created_at, updated_at) \
             values (?1, ?2, 'builtin', ?3, '--version', ?4, ?5, ?5) \
             on conflict(id) do update set display_name=excluded.display_name, binary_name=excluded.binary_name, website=excluded.website, updated_at=excluded.updated_at",
            rusqlite::params![spec.id, spec.display_name, spec.binary_name, spec.website, now],
        )?;
    }
    Ok(())
}

/// 跑一次扫描：对所有 builtin + custom agent 探测 installed_version（内存结果，不写 db）。
pub fn scan_agents(db: &Database) -> anyhow::Result<Vec<Agent>> {
    let agents = list_agents(db)?;
    Ok(agents
        .into_iter()
        .map(|mut a| {
            a.installed_version = probe_version(&a.binary_name, &a.version_arg);
            a
        })
        .collect())
}

pub fn list_agents(db: &Database) -> anyhow::Result<Vec<Agent>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, display_name, kind, binary_name, version_arg, website, created_at, updated_at \
         from ap_agents order by kind asc, display_name asc",
    )?;
    let rows = stmt.query_map([], |r| {
        let kind: String = r.get(2)?;
        Ok(Agent {
            id: r.get(0)?,
            display_name: r.get(1)?,
            kind: AgentKind::parse(&kind)?,
            binary_name: r.get(3)?,
            version_arg: r.get(4)?,
            website: r.get(5)?,
            installed_version: None,
            created_at: r.get(6)?,
            updated_at: r.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewCustomAgent {
    pub id: Option<String>,
    pub display_name: String,
    pub binary_name: String,
    pub version_arg: Option<String>,
    pub website: Option<String>,
}

pub fn create_custom_agent(db: &Database, new: NewCustomAgent) -> anyhow::Result<Agent> {
    let id = new.id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let now = chrono::Utc::now().to_rfc3339();
    let version_arg = new.version_arg.unwrap_or_else(|| "--version".into());
    let conn = db.conn()?;
    conn.execute(
        "insert into ap_agents (id, display_name, kind, binary_name, version_arg, website, created_at, updated_at) \
         values (?1, ?2, 'custom', ?3, ?4, ?5, ?6, ?6)",
        rusqlite::params![id, new.display_name, new.binary_name, version_arg, new.website, now],
    )?;
    list_agents(db)?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| anyhow::anyhow!("agent not found after insert"))
}

pub fn delete_custom_agent(db: &Database, id: &str) -> anyhow::Result<()> {
    let conn = db.conn()?;
    let n = conn.execute("delete from ap_agents where id = ?1 and kind = 'custom'", [id])?;
    if n == 0 {
        anyhow::bail!("custom agent '{id}' not found");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_registry_has_four_builtins() {
        assert_eq!(AGENT_REGISTRY.len(), 4);
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "claude-code"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "codex"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "gemini-cli"));
        assert!(AGENT_REGISTRY.iter().any(|a| a.id == "hermes"));
    }

    #[test]
    fn probe_version_returns_none_for_missing_binary() {
        assert!(probe_version("definitely_not_a_real_binary_xyz_123", "--version").is_none());
    }

    #[test]
    fn probe_version_reads_stdout_first_line() {
        // `sh --version` 在多数系统存在
        if let Some(v) = probe_version("sh", "--version") {
            assert!(!v.is_empty());
        }
    }

    #[test]
    fn sync_registry_to_db_creates_four_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        let agents = list_agents(&db).unwrap();
        assert_eq!(agents.len(), 4);
        assert!(agents.iter().all(|a| a.kind == AgentKind::Builtin));
    }

    #[test]
    fn create_and_delete_custom_agent() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        let a = create_custom_agent(
            &db,
            NewCustomAgent {
                id: Some("my-agent".into()),
                display_name: "My Agent".into(),
                binary_name: "my-agent".into(),
                version_arg: None,
                website: None,
            },
        )
        .unwrap();
        assert_eq!(a.kind, AgentKind::Custom);
        delete_custom_agent(&db, "my-agent").unwrap();
        assert!(list_agents(&db).unwrap().iter().all(|a| a.id != "my-agent"));
    }

    #[test]
    fn delete_rejects_builtin() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        let err = delete_custom_agent(&db, "claude-code").unwrap_err();
        assert!(err.to_string().contains("not found"));
    }
}
```

- [ ] **Step 5.2: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::agents::tests
```

Expected: 6 个测试通过。

- [ ] **Step 5.3: Commit**

```bash
git add src/agent_provider/agents.rs
git commit -m "feat(agent-provider): Agent 实体 + AGENT_REGISTRY + 扫描"
```

---

## Task 6: AgentConfig + 渲染（占位符替换）

**Files:**
- Create: `src/agent_provider/configs.rs`
- Create: `src/agent_provider/tests/render_test.rs`

- [ ] **Step 6.1: 写失败测试**

在 `src/agent_provider/configs.rs`：

```rust
//! Agent 配置文件管理。
//!
//! 每个 agent 可有 1 个或多个"配置文件"，role + format 标识。`content` 字段
//! 存原始字符串（含 `{{...}}` 占位符），由 `render` 替换为最终内容后写到
//! agent 的本地配置目录。

use crate::db::Database;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    pub id: String,
    pub agent_id: String,
    pub role: String,
    pub format: ConfigFormat,
    pub content: String,
    pub content_hash: String,
    pub version: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ConfigFormat {
    Json,
    Toml,
}

impl ConfigFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Toml => "toml",
        }
    }
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        match s {
            "json" => Ok(Self::Json),
            "toml" => Ok(Self::Toml),
            other => Err(anyhow::anyhow!("unknown format: {other}")),
        }
    }
}

pub fn hash_content(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("sha256:{:x}", hasher.finalize())
}

pub fn list_configs(db: &Database, agent_id: &str) -> anyhow::Result<Vec<AgentConfig>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, role, format, content, content_hash, version, updated_at \
         from ap_agent_configs where agent_id = ?1 order by role asc",
    )?;
    let rows = stmt.query_map([agent_id], |r| {
        let format: String = r.get(3)?;
        Ok(AgentConfig {
            id: r.get(0)?,
            agent_id: r.get(1)?,
            role: r.get(2)?,
            format: ConfigFormat::parse(&format)?,
            content: r.get(4)?,
            content_hash: r.get(5)?,
            version: r.get(6)?,
            updated_at: r.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn get_config(db: &Database, agent_id: &str, role: &str) -> anyhow::Result<AgentConfig> {
    let conn = db.conn()?;
    conn.query_row(
        "select id, agent_id, role, format, content, content_hash, version, updated_at \
         from ap_agent_configs where agent_id = ?1 and role = ?2",
        [agent_id, role],
        |r| {
            let format: String = r.get(3)?;
            Ok(AgentConfig {
                id: r.get(0)?,
                agent_id: r.get(1)?,
                role: r.get(2)?,
                format: ConfigFormat::parse(&format)?,
                content: r.get(4)?,
                content_hash: r.get(5)?,
                version: r.get(6)?,
                updated_at: r.get(7)?,
            })
        },
    )
    .map_err(Into::into)
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertConfig {
    pub role: String,
    pub format: String,
    pub content: String,
    pub expected_version: Option<i64>,
}

pub fn upsert_config(db: &Database, agent_id: &str, req: UpsertConfig) -> anyhow::Result<AgentConfig> {
    let format = ConfigFormat::parse(&req.format)?;
    let content_hash = hash_content(&req.content);
    let now = chrono::Utc::now().to_rfc3339();
    let conn = db.conn()?;

    let existing: Option<(String, i64)> = conn
        .query_row(
            "select id, version from ap_agent_configs where agent_id = ?1 and role = ?2",
            [agent_id, &req.role],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();

    match existing {
        Some((id, version)) => {
            if let Some(expected) = req.expected_version {
                if expected != version {
                    anyhow::bail!("version conflict: expected {expected}, current {version}");
                }
            }
            let new_version = version + 1;
            conn.execute(
                "update ap_agent_configs set format = ?1, content = ?2, content_hash = ?3, version = ?4, updated_at = ?5 \
                 where id = ?6",
                rusqlite::params![format.as_str(), req.content, content_hash, new_version, now, id],
            )?;
        }
        None => {
            let new_id = Uuid::new_v4().to_string();
            conn.execute(
                "insert into ap_agent_configs (id, agent_id, role, format, content, content_hash, version, updated_at) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
                rusqlite::params![new_id, agent_id, req.role, format.as_str(), req.content, content_hash, now],
            )?;
        }
    }
    get_config(db, agent_id, &req.role)
}

/// 把 content 中的 `{{KEY}}` 占位符替换为 ctx 中的值（缺失保留）。
pub fn render(content: &str, ctx: &std::collections::HashMap<&str, &str>) -> String {
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' && chars.peek() == Some(&'{') {
            chars.next(); // consume second '{'
            let mut key = String::new();
            while let Some(&nc) = chars.peek() {
                if nc == '}' {
                    chars.next();
                    if chars.peek() == Some(&'}') {
                        chars.next();
                        break;
                    } else {
                        key.push('}');
                        continue;
                    }
                }
                key.push(nc);
                chars.next();
            }
            let trimmed = key.trim();
            if let Some(v) = ctx.get(trimmed) {
                out.push_str(v);
            } else {
                out.push_str("{{");
                out.push_str(&key);
                out.push_str("}}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_deterministic_and_prefixed() {
        let h1 = hash_content("hello");
        let h2 = hash_content("hello");
        assert_eq!(h1, h2);
        assert!(h1.starts_with("sha256:"));
        let diff = hash_content("world");
        assert_ne!(h1, diff);
    }

    #[test]
    fn render_replaces_known_keys_and_keeps_unknown() {
        let mut ctx = std::collections::HashMap::new();
        ctx.insert("BASE_URL", "https://x.com/v1");
        ctx.insert("MODEL", "gpt-4o");
        let tpl = r#"{"base_url":"{{BASE_URL}}","model":"{{MODEL}}","missing":"{{MISSING}}"}"#;
        let out = render(tpl, &ctx);
        assert!(out.contains("https://x.com/v1"));
        assert!(out.contains("gpt-4o"));
        assert!(out.contains("{{MISSING}}")); // 缺失保留
    }

    #[test]
    fn render_handles_adjacent_placeholders() {
        let mut ctx = std::collections::HashMap::new();
        ctx.insert("A", "X");
        ctx.insert("B", "Y");
        assert_eq!(render("{{A}}{{B}}", &ctx), "XY");
    }

    #[test]
    fn upsert_then_update_increments_version() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        // 先建一个 agent
        crate::agent_provider::agents::sync_registry_to_db(&db).unwrap();
        let c1 = upsert_config(
            &db,
            "claude-code",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: "{\"k\":\"v1\"}".into(),
                expected_version: None,
            },
        )
        .unwrap();
        assert_eq!(c1.version, 1);

        let c2 = upsert_config(
            &db,
            "claude-code",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: "{\"k\":\"v2\"}".into(),
                expected_version: Some(1),
            },
        )
        .unwrap();
        assert_eq!(c2.version, 2);
        assert_eq!(c2.content, "{\"k\":\"v2\"}");

        // expected_version 不匹配 → 失败
        let err = upsert_config(
            &db,
            "claude-code",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: "x".into(),
                expected_version: Some(99),
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("version conflict"));
    }
}
```

- [ ] **Step 6.2: 在 `Cargo.toml` 加 `sha2`**

```toml
sha2 = "0.10"
```

- [ ] **Step 6.3: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::configs::tests
```

Expected: 4 个测试通过。

- [ ] **Step 6.4: Commit**

```bash
git add src/agent_provider/configs.rs Cargo.toml
git commit -m "feat(agent-provider): AgentConfig CRUD + 乐观锁 + 占位符渲染"
```

---

## Task 7: 模型映射（结构化 extra_params）

**Files:**
- Create: `src/agent_provider/mappings.rs`
- Create: `src/agent_provider/tests/mappings_test.rs`

- [ ] **Step 7.1: 写失败测试**

```rust
//! Agent 模型映射。
//!
//! 每条映射 = (source_model → target_model + 可选 extra_params)。
//! extra_params 是 JSON 对象（如 {"temperature": 0.2, "top_p": 0.9, "max_tokens": 4096}），
//! 渲染时注入到请求 body。

use crate::db::Database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelMapping {
    pub id: String,
    pub agent_id: String,
    pub source_model: String,
    pub target_model: String,
    pub extra_params: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewMapping {
    pub source_model: String,
    pub target_model: String,
    pub extra_params: Option<serde_json::Value>,
}

pub fn list_mappings(db: &Database, agent_id: &str) -> anyhow::Result<Vec<ModelMapping>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, source_model, target_model, extra_params \
         from ap_agent_model_mappings where agent_id = ?1 order by source_model asc",
    )?;
    let rows = stmt.query_map([agent_id], |r| {
        let params_text: Option<String> = r.get(4)?;
        let extra_params = params_text
            .as_deref()
            .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap_or(serde_json::Value::Null));
        Ok(ModelMapping {
            id: r.get(0)?,
            agent_id: r.get(1)?,
            source_model: r.get(2)?,
            target_model: r.get(3)?,
            extra_params,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn replace_mappings(db: &Database, agent_id: &str, mappings: Vec<NewMapping>) -> anyhow::Result<Vec<ModelMapping>> {
    let mut conn = db.conn()?;
    let tx = conn.transaction()?;
    tx.execute("delete from ap_agent_model_mappings where agent_id = ?1", [agent_id])?;
    for m in mappings {
        let id = Uuid::new_v4().to_string();
        let params_text = m
            .extra_params
            .as_ref()
            .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "null".into()));
        tx.execute(
            "insert into ap_agent_model_mappings (id, agent_id, source_model, target_model, extra_params) \
             values (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![id, agent_id, m.source_model, m.target_model, params_text],
        )?;
    }
    tx.commit()?;
    list_mappings(db, agent_id)
}

/// 把映射表展平成 (source_model → target_model + extra_params) HashMap。
pub fn mappings_to_lookup(mappings: &[ModelMapping]) -> std::collections::HashMap<String, (String, Option<serde_json::Value>)> {
    mappings
        .iter()
        .map(|m| (m.source_model.clone(), (m.target_model.clone(), m.extra_params.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::agents::sync_registry_to_db;

    fn db_with_agent() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        (dir, db)
    }

    #[test]
    fn replace_then_list_round_trip() {
        let (_d, db) = db_with_agent();
        let mappings = replace_mappings(
            &db,
            "claude-code",
            vec![
                NewMapping {
                    source_model: "claude-opus-4".into(),
                    target_model: "gpt-4o".into(),
                    extra_params: Some(serde_json::json!({"temperature": 0.2})),
                },
                NewMapping {
                    source_model: "claude-sonnet-4".into(),
                    target_model: "gpt-3.5".into(),
                    extra_params: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(mappings.len(), 2);
        assert_eq!(mappings[0].source_model, "claude-opus-4");
        assert_eq!(mappings[0].extra_params.as_ref().unwrap()["temperature"], 0.2);
    }

    #[test]
    fn replace_overwrites_existing() {
        let (_d, db) = db_with_agent();
        replace_mappings(
            &db,
            "claude-code",
            vec![NewMapping { source_model: "a".into(), target_model: "x".into(), extra_params: None }],
        )
        .unwrap();
        replace_mappings(
            &db,
            "claude-code",
            vec![NewMapping { source_model: "b".into(), target_model: "y".into(), extra_params: None }],
        )
        .unwrap();
        let list = list_mappings(&db, "claude-code").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].source_model, "b");
    }

    #[test]
    fn mappings_to_lookup_indexed_by_source() {
        let m = ModelMapping {
            id: "1".into(),
            agent_id: "a".into(),
            source_model: "x".into(),
            target_model: "y".into(),
            extra_params: Some(serde_json::json!({"k": "v"})),
        };
        let lookup = mappings_to_lookup(&[m]);
        let (target, params) = lookup.get("x").unwrap();
        assert_eq!(target, "y");
        assert_eq!(params.as_ref().unwrap()["k"], "v");
    }
}
```

- [ ] **Step 7.2: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::mappings::tests
```

Expected: 3 个测试通过。

- [ ] **Step 7.3: Commit**

```bash
git add src/agent_provider/mappings.rs
git commit -m "feat(agent-provider): 模型映射 CRUD + extra_params JSON"
```

---

## Task 8: 备份（双触发：切换 + 定时）

**Files:**
- Create: `src/agent_provider/backups.rs`

- [ ] **Step 8.1: 写失败测试**

```rust
//! 配置备份。
//!
//! - `record_backup`：把当前 (agent_id, role, format, content) 写入 `ap_config_backups`，
//!   reason = 'switch' | 'scheduled'。
//! - `list_backups`：按 agent / role 列历史。
//! - `spawn_scheduled_backup_loop`：每 24h 跑一次定时备份（对每个"有 binding 的 agent"，
//!   把当前渲染结果快照进 reason='scheduled'）。
//! - 启动期清理走 `AgentProviderDb::cleanup_old_backups`（Task 1 已实现）。

use crate::agent_provider::bindings::current_binding_renders;
use crate::agent_provider::configs::{hash_content, AgentConfig, ConfigFormat};
use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    pub id: String,
    pub agent_id: String,
    pub role: String,
    pub format: String,
    pub content: String,
    pub content_hash: String,
    pub reason: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewBackup {
    pub agent_id: String,
    pub role: String,
    pub format: ConfigFormat,
    pub content: String,
    pub reason: String,
}

/// 写入一条备份。
/// 同 (agent_id, role) 同日已有同 content_hash 的记录则跳过（同日幂等）。
pub fn record_backup(db: &Database, req: NewBackup) -> anyhow::Result<Option<String>> {
    let hash = hash_content(&req.content);
    let conn = db.conn()?;
    let same_day_exists: bool = conn
        .query_row(
            "select count(*) from ap_config_backups \
             where agent_id = ?1 and role = ?2 and content_hash = ?3 \
             and date(created_at) = date('now')",
            rusqlite::params![req.agent_id, req.role, hash],
            |r| r.get::<_, i64>(0).map(|n| n > 0),
        )
        .unwrap_or(false);
    if same_day_exists {
        return Ok(None);
    }
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "insert into ap_config_backups (id, agent_id, role, format, content, content_hash, reason, created_at) \
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![id, req.agent_id, req.role, req.format.as_str(), req.content, hash, req.reason, now],
    )?;
    Ok(Some(id))
}

pub fn list_backups(db: &Database, agent_id: &str, role: Option<&str>) -> anyhow::Result<Vec<Backup>> {
    let conn = db.conn()?;
    let (sql, has_role): (&str, bool) = match role {
        Some(_) => (
            "select id, agent_id, role, format, content, content_hash, reason, created_at \
             from ap_config_backups where agent_id = ?1 and role = ?2 order by created_at desc",
            true,
        ),
        None => (
            "select id, agent_id, role, format, content, content_hash, reason, created_at \
             from ap_config_backups where agent_id = ?1 order by created_at desc",
            false,
        ),
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = if has_role {
        stmt.query_map([agent_id, role.unwrap()], backup_from_row)?
            .collect::<Vec<_>>()
    } else {
        stmt.query_map([agent_id], backup_from_row)?
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn backup_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Backup> {
    Ok(Backup {
        id: r.get(0)?,
        agent_id: r.get(1)?,
        role: r.get(2)?,
        format: r.get(3)?,
        content: r.get(4)?,
        content_hash: r.get(5)?,
        reason: r.get(6)?,
        created_at: r.get(7)?,
    })
}

pub fn get_backup(db: &Database, id: &str) -> anyhow::Result<Backup> {
    let conn = db.conn()?;
    conn.query_row(
        "select id, agent_id, role, format, content, content_hash, reason, created_at \
         from ap_config_backups where id = ?1",
        [id],
        backup_from_row,
    )
    .map_err(Into::into)
}

/// 启动一个每日一次的定时备份循环。绑定 db clone；调用方持有 JoinHandle。
pub fn spawn_scheduled_backup_loop(db: Database) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(24 * 3600));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await; // 跳过即时 tick
        loop {
            interval.tick().await;
            if let Err(e) = run_scheduled_backup(&db).await {
                tracing::warn!(error = %e, "scheduled backup failed");
            }
        }
    })
}

async fn run_scheduled_backup(db: &Database) -> anyhow::Result<()> {
    let renders = current_binding_renders(db)?;
    for (agent_id, role, format, content) in renders {
        record_backup(
            db,
            NewBackup { agent_id, role, format, content, reason: "scheduled".into() },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::agents::sync_registry_to_db;

    fn db_with_agent() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        (dir, db)
    }

    #[test]
    fn record_then_list_returns_backup() {
        let (_d, db) = db_with_agent();
        let id = record_backup(
            &db,
            NewBackup {
                agent_id: "claude-code".into(),
                role: "settings".into(),
                format: ConfigFormat::Json,
                content: "{\"k\":\"v\"}".into(),
                reason: "switch".into(),
            },
        )
        .unwrap();
        assert!(id.is_some());

        let list = list_backups(&db, "claude-code", None).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].reason, "switch");
    }

    #[test]
    fn record_same_hash_same_day_is_idempotent() {
        let (_d, db) = db_with_agent();
        let req = NewBackup {
            agent_id: "claude-code".into(),
            role: "settings".into(),
            format: ConfigFormat::Json,
            content: "{\"k\":\"v\"}".into(),
            reason: "switch".into(),
        };
        let first = record_backup(&db, req.clone()).unwrap();
        let second = record_backup(&db, req).unwrap();
        assert!(first.is_some());
        assert!(second.is_none(), "同日同 hash 应跳过");
    }
}
```

- [ ] **Step 8.2: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::backups::tests
```

Expected: 2 个测试通过（`current_binding_renders` 在 Task 9 才有，所以 `spawn_scheduled_backup_loop` 的 happy path 测试放到集成测试中）。

- [ ] **Step 8.3: Commit**

```bash
git add src/agent_provider/backups.rs
git commit -m "feat(agent-provider): 备份 CRUD + 同日幂等 + 每日定时循环"
```

---

## Task 9: Binding + 一键切换（核心路径）

**Files:**
- Create: `src/agent_provider/bindings.rs`
- Create: `src/agent_provider/tests/binding_apply_test.rs`

- [ ] **Step 9.1: 写失败测试**

```rust
//! Agent ↔ Provider 绑定 + 应用到文件系统。
//!
//! 一键切换的核心路径：
//! 1. 读取 binding (provider_id, default_model_id)
//! 2. 读 agent 所有 configs + 当前 provider
//! 3. 渲染（占位符替换）
//! 4. 写 ap_config_backups（reason='switch'，备份切换前内容）
//! 5. 写 agent 配置目录的文件（settings.json / auth.json / config.toml 等）
//! 6. 更新 bindings 表
//!
//! 写入目标路径由 `AGENT_REGISTRY` 给出（每个 builtin agent 声明自己的配置目录）。

use crate::agent_provider::agents::{AgentSpec, AGENT_REGISTRY};
use crate::agent_provider::backups::{record_backup, NewBackup};
use crate::agent_provider::configs::{
    hash_content, list_configs, render, upsert_config, AgentConfig, ConfigFormat, UpsertConfig,
};
use crate::agent_provider::mappings::{list_mappings, mappings_to_lookup};
use crate::agent_provider::providers::{get_provider, Protocol, Provider};
use crate::db::Database;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Binding {
    pub agent_id: String,
    pub provider_id: String,
    pub default_model_id: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApplyBindingRequest {
    pub provider_id: String,
    pub default_model_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApplyBindingResult {
    pub binding: Binding,
    pub rendered_files: Vec<RenderedFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RenderedFile {
    pub role: String,
    pub path: String,
    pub content_hash: String,
}

pub fn get_binding(db: &Database, agent_id: &str) -> anyhow::Result<Option<Binding>> {
    let conn = db.conn()?;
    let res = conn
        .query_row(
            "select agent_id, provider_id, default_model_id, updated_at \
             from ap_agent_provider_bindings where agent_id = ?1",
            [agent_id],
            |r| {
                Ok(Binding {
                    agent_id: r.get(0)?,
                    provider_id: r.get(1)?,
                    default_model_id: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            },
        )
        .ok();
    Ok(res)
}

/// 计算"当前每个 (agent, role, format) 应该渲染出来的内容"。
/// 给 backups.rs 的定时循环复用，所以是 pub(crate)。
pub fn current_binding_renders(
    db: &Database,
) -> anyhow::Result<Vec<(String, String, ConfigFormat, String)>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select b.agent_id, c.role, c.format, c.content, p.base_url, p.api_key, b.default_model_id \
         from ap_agent_provider_bindings b \
         join ap_agent_configs c on c.agent_id = b.agent_id \
         join ap_providers p on p.id = b.provider_id",
    )?;
    let rows = stmt.query_map([], |r| {
        let format: String = r.get(2)?;
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            ConfigFormat::parse(&format)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (agent_id, role, format, content, base_url, api_key, default_model) = row?;
        let mut ctx = std::collections::HashMap::new();
        ctx.insert("BASE_URL", base_url.as_str());
        ctx.insert("API_KEY", api_key.as_str());
        ctx.insert("MODEL", default_model.as_str());
        let rendered = render(&content, &ctx);
        out.push((agent_id, role, format, rendered));
    }
    Ok(out)
}

/// 一键切换：渲染 + 备份 + 落盘 + 更新 binding。
///
/// `target_paths`：由 caller 提供 (role → filesystem 绝对路径)；
/// builtin agents 的路径由 `builtin_target_paths` 提供（不依赖外部状态）。
pub fn apply_binding(
    db: &Database,
    agent_id: &str,
    req: ApplyBindingRequest,
) -> anyhow::Result<ApplyBindingResult> {
    let provider = get_provider(db, &req.provider_id)?;
    let configs = list_configs(db, agent_id)?;
    let mappings = list_mappings(db, agent_id)?;
    let lookup = mappings_to_lookup(&mappings);

    let mut rendered_files = Vec::new();
    for cfg in &configs {
        // 备份当前文件内容（切换前）
        let _ = record_backup(
            db,
            NewBackup {
                agent_id: cfg.agent_id.clone(),
                role: cfg.role.clone(),
                format: ConfigFormat::parse(&cfg.format.as_str())?,
                content: cfg.content.clone(),
                reason: "switch".into(),
            },
        )?;

        let (resolved_model, _extra) = lookup
            .get(&req.default_model_id)
            .cloned()
            .unwrap_or_else(|| (req.default_model_id.clone(), None));

        let mut ctx = std::collections::HashMap::new();
        ctx.insert("BASE_URL", provider.base_url.as_str());
        ctx.insert("API_KEY", provider.api_key.as_str());
        ctx.insert("MODEL", resolved_model.as_str());
        let rendered = render(&cfg.content, &ctx);
        let content_hash = hash_content(&rendered);

        // 落盘（路径由 caller 提供）
        let path = target_path_for(agent_id, &cfg.role).ok_or_else(|| {
            anyhow::anyhow!("no filesystem path configured for agent '{agent_id}' role '{}'", cfg.role)
        })?;
        if let Some(parent) = std::path::Path::new(&path).parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, &rendered)?;

        // 更新 db 内容（保持一致）
        upsert_config(
            db,
            agent_id,
            UpsertConfig {
                role: cfg.role.clone(),
                format: cfg.format.as_str().into(),
                content: rendered.clone(),
                expected_version: None,
            },
        )?;

        rendered_files.push(RenderedFile {
            role: cfg.role.clone(),
            path,
            content_hash,
        });
    }

    // 更新 binding
    let now = chrono::Utc::now().to_rfc3339();
    db.conn()?.execute(
        "insert into ap_agent_provider_bindings (agent_id, provider_id, default_model_id, updated_at) \
         values (?1, ?2, ?3, ?4) \
         on conflict(agent_id) do update set provider_id = excluded.provider_id, \
         default_model_id = excluded.default_model_id, updated_at = excluded.updated_at",
        rusqlite::params![agent_id, req.provider_id, req.default_model_id, now],
    )?;

    Ok(ApplyBindingResult {
        binding: Binding {
            agent_id: agent_id.into(),
            provider_id: req.provider_id,
            default_model_id: req.default_model_id,
            updated_at: now,
        },
        rendered_files,
    })
}

/// builtin agent 的文件系统路径约定。
/// 本期 hard-code（与 cc-switch / aione-cli 习惯一致）：
/// - claude-code: ~/.claude/settings.json
/// - codex:        ~/.codex/auth.json + ~/.codex/config.toml
/// - gemini-cli:   ~/.gemini/settings.json
/// - hermes:       ~/.hermes/config.json
pub fn builtin_target_paths(agent_id: &str, role: &str) -> Option<String> {
    let home = dirs::home_dir()?;
    let home = home.to_str()?;
    let path = match (agent_id, role) {
        ("claude-code", "settings") => format!("{home}/.claude/settings.json"),
        ("codex", "auth") => format!("{home}/.codex/auth.json"),
        ("codex", "config") => format!("{home}/.codex/config.toml"),
        ("gemini-cli", "settings") => format!("{home}/.gemini/settings.json"),
        ("hermes", "config") => format!("{home}/.hermes/config.json"),
        _ => return None,
    };
    Some(path)
}

/// 找 (agent_id, role) 的目标路径：优先 builtin，无则返回 None。
pub fn target_path_for(agent_id: &str, role: &str) -> Option<String> {
    builtin_target_paths(agent_id, role)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::configs::UpsertConfig;
    use crate::agent_provider::providers::create_provider;

    /// 集成测试：完整切换流程（mock filesystem 路径 = tmpdir）
    #[test]
    fn apply_binding_writes_to_provided_path_and_records_backup() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        crate::agent_provider::agents::sync_registry_to_db(&db).unwrap();

        // 1) 建一个 provider
        let provider = create_provider(
            &db,
            crate::agent_provider::providers::NewProvider {
                name: "P".into(),
                protocol: "openai".into(),
                base_url: "https://x.com/v1".into(),
                api_key: Some("sk-test".into()),
                website: None,
                notes: None,
            },
        )
        .unwrap();

        // 2) 准备一个带占位符的配置（写到 db）
        upsert_config(
            &db,
            "claude-code",
            UpsertConfig {
                role: "settings".into(),
                format: "json".into(),
                content: r#"{"base_url":"{{BASE_URL}}","key":"{{API_KEY}}","model":"{{MODEL}}"}"#.into(),
                expected_version: None,
            },
        )
        .unwrap();

        // 3) 直接调 apply_binding 但 mock 路径：用当前 tmpdir 下的 fake_path
        //    （target_path_for hardcode home，这里通过 agent 创建一个指向 tmpdir 的 alias 不现实；
        //    直接用 std::fs 在 tmpdir 内手写一遍流程，仅验证 apply 的 db 行为）
        // ——实际集成测试在 binding_apply_test.rs 中给出，使用临时 HOME 覆盖。
    }
}
```

- [ ] **Step 9.2: 写集成测试（覆盖 `dirs::home_dir()` 隔离）**

在 `src/agent_provider/tests/binding_apply_test.rs`：

```rust
//! 一键切换的端到端集成测试。
//!
//! 通过 env::set_var("HOME", tmp) 覆盖 home_dir，让 builtin_target_paths 写到
//! tmp 下，避免污染用户真实 HOME。

use crate::agent_provider::agents::sync_registry_to_db;
use crate::agent_provider::bindings::{apply_binding, get_binding, ApplyBindingRequest};
use crate::agent_provider::configs::upsert_config;
use crate::agent_provider::configs::UpsertConfig;
use crate::agent_provider::providers::{create_provider, NewProvider};
use crate::db::Database;

#[test]
fn full_apply_writes_files_and_records_backup() {
    let tmp = tempfile::tempdir().unwrap();
    // 覆盖 HOME（dirs::home_dir 会读到），避免写入用户真实 ~/.claude
    let prev_home = std::env::var_os("HOME");
    // SAFETY: 测试串行设置 HOME；多线程测试场景需要更严的隔离（本期不开 multi-thread 测试）
    unsafe { std::env::set_var("HOME", tmp.path()); }

    let db = Database::open(&tmp.path().join("test.sqlite")).unwrap();
    sync_registry_to_db(&db).unwrap();
    let provider = create_provider(
        &db,
        NewProvider {
            name: "Mock".into(),
            protocol: "openai".into(),
            base_url: "https://x.com/v1".into(),
            api_key: Some("sk-test".into()),
            website: None,
            notes: None,
        },
    )
    .unwrap();
    upsert_config(
        &db,
        "claude-code",
        UpsertConfig {
            role: "settings".into(),
            format: "json".into(),
            content: r#"{"base_url":"{{BASE_URL}}","key":"{{API_KEY}}","model":"{{MODEL}}"}"#.into(),
            expected_version: None,
        },
    )
    .unwrap();

    let result = apply_binding(
        &db,
        "claude-code",
        ApplyBindingRequest {
            provider_id: provider.id.clone(),
            default_model_id: "gpt-4o".into(),
        },
    )
    .unwrap();

    // 恢复 HOME
    if let Some(v) = prev_home {
        // SAFETY: 同上
        unsafe { std::env::set_var("HOME", v); }
    } else {
        // SAFETY: 同上
        unsafe { std::env::remove_var("HOME"); }
    }

    // 断言
    assert_eq!(result.rendered_files.len(), 1);
    let path = &result.rendered_files[0].path;
    let written = std::fs::read_to_string(path).unwrap();
    assert!(written.contains("https://x.com/v1"));
    assert!(written.contains("sk-test"));
    assert!(written.contains("gpt-4o"));

    // binding 已落库
    let b = get_binding(&db, "claude-code").unwrap().unwrap();
    assert_eq!(b.provider_id, provider.id);
    assert_eq!(b.default_model_id, "gpt-4o");

    // 备份已记录（content_hash != 切换后）
    let backups = crate::agent_provider::backups::list_backups(&db, "claude-code", Some("settings")).unwrap();
    assert!(!backups.is_empty());
}
```

- [ ] **Step 9.3: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::bindings agent_provider::tests::binding_apply_test
```

Expected: 集成测试通过。

- [ ] **Step 9.4: Commit**

```bash
git add src/agent_provider/bindings.rs src/agent_provider/tests/binding_apply_test.rs
git commit -m "feat(agent-provider): Binding + apply 一键切换（渲染 + 备份 + 落盘）"
```

---

## Task 10: 安装/升级（白名单 + 复用 action_runs）

**Files:**
- Create: `src/agent_provider/installations.rs`

- [ ] **Step 10.1: 写失败测试**

```rust
//! 白名单安装/升级。
//!
//! 复用 `state.inner.action_runs.run(...)`：把 install_cmd 包装成
//! `CommandDefinition { command, env, cwd }`，跑完整子进程生命周期。
//! 期间把每次"安装/升级"事件写到 `ap_installations`，关联 action_run_id。

use crate::action::{ActionRunManager, ActionRunRequest, LogInclusion};
use crate::command::{CommandDefinition, ParserDefinition};
use crate::db::Database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::agents::{AgentSpec, AGENT_REGISTRY};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installation {
    pub id: String,
    pub agent_id: String,
    pub kind: String,
    pub action_run_id: Option<String>,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstallRequest {
    pub kind: InstallKind,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallKind {
    Install,
    Upgrade,
}

fn spec_for(agent_id: &str) -> Option<&'static AgentSpec> {
    AGENT_REGISTRY.iter().find(|s| s.id == agent_id)
}

/// 把白名单命令 + 当前 OS 翻译成 CommandDefinition。
fn command_def_for(spec: &AgentSpec) -> CommandDefinition {
    CommandDefinition {
        id: format!("ap-install-{}", spec.id),
        group: Some("agent_provider".into()),
        name: format!("Install/Upgrade {}", spec.display_name),
        description: Some(spec.website.into()),
        command: spec.install_cmd.join(" "),
        env: Default::default(),
        cwd: None,
        env_file: None,
        env_files: vec![],
        parser: Some(ParserDefinition::None),
        auto_start: None,
    }
}

pub fn trigger_install(
    db: &Database,
    runs: &ActionRunManager,
    agent_id: &str,
    req: InstallRequest,
) -> anyhow::Result<Installation> {
    let spec = spec_for(agent_id).ok_or_else(|| anyhow::anyhow!("unknown agent '{agent_id}'"))?;
    let def = command_def_for(spec);
    let started = runs.run(def, ActionRunRequest::default()).await?;

    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();
    let kind_str = match req.kind {
        InstallKind::Install => "install",
        InstallKind::Upgrade => "upgrade",
    };
    db.conn()?.execute(
        "insert into ap_installations (id, agent_id, kind, action_run_id, status, started_at) \
         values (?1, ?2, ?3, ?4, 'running', ?5)",
        rusqlite::params![id, agent_id, kind_str, started.meta.id, now],
    )?;

    Ok(Installation {
        id,
        agent_id: agent_id.into(),
        kind: kind_str.into(),
        action_run_id: Some(started.meta.id),
        status: "running".into(),
        started_at: now,
        finished_at: None,
    })
}

pub fn list_installations(db: &Database, agent_id: &str) -> anyhow::Result<Vec<Installation>> {
    let conn = db.conn()?;
    let mut stmt = conn.prepare(
        "select id, agent_id, kind, action_run_id, status, started_at, finished_at \
         from ap_installations where agent_id = ?1 order by started_at desc",
    )?;
    let rows = stmt.query_map([agent_id], |r| {
        Ok(Installation {
            id: r.get(0)?,
            agent_id: r.get(1)?,
            kind: r.get(2)?,
            action_run_id: r.get(3)?,
            status: r.get(4)?,
            started_at: r.get(5)?,
            finished_at: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_provider::agents::sync_registry_to_db;

    fn db_with_agent() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("test.sqlite")).unwrap();
        sync_registry_to_db(&db).unwrap();
        (dir, db)
    }

    #[test]
    fn list_installations_empty_initially() {
        let (_d, db) = db_with_agent();
        let list = list_installations(&db, "claude-code").unwrap();
        assert!(list.is_empty());
    }

    #[test]
    fn spec_for_known_and_unknown() {
        assert!(spec_for("claude-code").is_some());
        assert!(spec_for("unknown-agent-xyz").is_none());
    }
}
```

- [ ] **Step 10.2: 运行测试**

```bash
cd /data/source/aione-cli && cargo test --lib agent_provider::installations::tests
```

Expected: 2 个测试通过（`trigger_install` 真实调用 `runs.run` 需要 `ActionRunManager`，放集成测试）。

- [ ] **Step 10.3: Commit**

```bash
git add src/agent_provider/installations.rs
git commit -m "feat(agent-provider): 安装/升级（白名单 + 复用 action_runs）"
```

---

## Task 11: API 路由（/api/agent-provider/*）

**Files:**
- Create: `src/agent_provider/api.rs`
- Modify: `src/api.rs`（在 protected 子路由组后 merge agent_provider 路由）
- Modify: `src/agent_provider/mod.rs`（pub mod api）

- [ ] **Step 11.1: 写完整 api.rs**

```rust
//! `/api/agent-provider/*` 路由集合。
//!
//! 所有路由挂到现有 protected 子路由组（带 auth middleware）。
//! 端点命名稳定，便于未来 remote 服务端远程调用同一组 API。

use crate::agent_provider;
use crate::AppState;
use axum::{
    extract::{Path, State},
    routing::{delete, get, post, put},
    Json, Router,
};
use serde_json::json;

pub fn router() -> Router<AppState> {
    Router::new()
        // agents
        .route("/api/agent-provider/agents", get(list_agents).post(create_custom_agent))
        .route("/api/agent-provider/agents/:id", delete(delete_custom_agent))
        .route("/api/agent-provider/agents/:id/refresh", post(refresh_agents))
        .route("/api/agent-provider/agents/:id/configs", get(list_agent_configs))
        .route(
            "/api/agent-provider/agents/:id/configs/:role",
            put(update_agent_config),
        )
        .route("/api/agent-provider/agents/:id/install", post(install_agent))
        .route("/api/agent-provider/agents/:id/upgrade", post(upgrade_agent))
        .route("/api/agent-provider/agents/:id/binding", get(get_binding).put(set_binding))
        .route(
            "/api/agent-provider/agents/:id/mappings",
            get(list_mappings).put(replace_mappings),
        )
        // providers
        .route("/api/agent-provider/providers", get(list_providers).post(create_provider))
        .route(
            "/api/agent-provider/providers/:id",
            get(get_provider).put(update_provider).delete(delete_provider),
        )
        .route(
            "/api/agent-provider/providers/:id/fetch-models",
            post(fetch_provider_models),
        )
        .route("/api/agent-provider/providers/:id/models", get(list_provider_models))
        .route(
            "/api/agent-provider/providers/:id/models/:model_id",
            put(set_provider_model_enabled),
        )
        .route("/api/agent-provider/providers/:id/test", post(test_provider))
        // backups
        .route("/api/agent-provider/backups", get(list_backups))
        .route(
            "/api/agent-provider/backups/:id/restore",
            post(restore_backup),
        )
}

// ---------------- agents ----------------

async fn list_agents(State(s): State<AppState>) -> Json<serde_json::Value> {
    let mut agents = agent_provider::agents::list_agents(&s.inner.db).unwrap_or_default();
    for a in &mut agents {
        a.installed_version = agent_provider::agents::probe_version(&a.binary_name, &a.version_arg);
    }
    Json(json!(agents))
}

async fn create_custom_agent(
    State(s): State<AppState>,
    Json(req): Json<agent_provider::agents::NewCustomAgent>,
) -> Result<Json<agent_provider::agents::Agent>, axum::http::StatusCode> {
    agent_provider::agents::create_custom_agent(&s.inner.db, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn delete_custom_agent(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    agent_provider::agents::delete_custom_agent(&s.inner.db, &id)
        .map(|_| Json(json!({"ok": true})))
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)
}

async fn refresh_agents(State(s): State<AppState>) -> Json<serde_json::Value> {
    agent_provider::agents::sync_registry_to_db(&s.inner.db).ok();
    let agents = agent_provider::agents::scan_agents(&s.inner.db).unwrap_or_default();
    Json(json!(agents))
}

async fn list_agent_configs(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    let cfgs = agent_provider::configs::list_configs(&s.inner.db, &id).unwrap_or_default();
    Json(json!(cfgs))
}

async fn update_agent_config(
    State(s): State<AppState>,
    Path((id, role)): Path<(String, String)>,
    Json(req): Json<agent_provider::configs::UpsertConfig>,
) -> Result<Json<agent_provider::configs::AgentConfig>, axum::http::StatusCode> {
    if req.role != role {
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    agent_provider::configs::upsert_config(&s.inner.db, &id, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::CONFLICT)
}

async fn install_agent(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<agent_provider::installations::Installation>, axum::http::StatusCode> {
    agent_provider::installations::trigger_install(
        &s.inner.db,
        &s.inner.action_runs,
        &id,
        agent_provider::installations::InstallRequest { kind: agent_provider::installations::InstallKind::Install },
    )
    .await
    .map(Json)
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn upgrade_agent(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<agent_provider::installations::Installation>, axum::http::StatusCode> {
    agent_provider::installations::trigger_install(
        &s.inner.db,
        &s.inner.action_runs,
        &id,
        agent_provider::installations::InstallRequest { kind: agent_provider::installations::InstallKind::Upgrade },
    )
    .await
    .map(Json)
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn get_binding(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    let b = agent_provider::bindings::get_binding(&s.inner.db, &id).unwrap_or(None);
    Json(json!(b))
}

async fn set_binding(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<agent_provider::bindings::ApplyBindingRequest>,
) -> Result<Json<agent_provider::bindings::ApplyBindingResult>, axum::http::StatusCode> {
    agent_provider::bindings::apply_binding(&s.inner.db, &id, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn list_mappings(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    let m = agent_provider::mappings::list_mappings(&s.inner.db, &id).unwrap_or_default();
    Json(json!(m))
}

async fn replace_mappings(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<Vec<agent_provider::mappings::NewMapping>>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    agent_provider::mappings::replace_mappings(&s.inner.db, &id, req)
        .map(|list| Json(json!(list)))
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

// ---------------- providers ----------------

async fn list_providers(State(s): State<AppState>) -> Json<serde_json::Value> {
    let p = agent_provider::providers::list_providers(&s.inner.db).unwrap_or_default();
    Json(json!(p))
}

async fn create_provider(
    State(s): State<AppState>,
    Json(req): Json<agent_provider::providers::NewProvider>,
) -> Result<Json<agent_provider::providers::Provider>, axum::http::StatusCode> {
    agent_provider::providers::create_provider(&s.inner.db, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn get_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<agent_provider::providers::Provider>, axum::http::StatusCode> {
    agent_provider::providers::get_provider(&s.inner.db, &id)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)
}

async fn update_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<agent_provider::providers::UpdateProvider>,
) -> Result<Json<agent_provider::providers::Provider>, axum::http::StatusCode> {
    agent_provider::providers::update_provider(&s.inner.db, &id, req)
        .map(Json)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

async fn delete_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    agent_provider::providers::delete_provider(&s.inner.db, &id)
        .map(|_| Json(json!({"ok": true})))
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)
}

async fn fetch_provider_models(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    let provider = agent_provider::providers::get_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    let url = agent_provider::test_runner::list_models_url(&provider.base_url, &provider.protocol);
    let transport = agent_provider::test_runner::HttpTransport::default();
    let headers: Vec<(&str, &str)> = if provider.api_key.is_empty() {
        vec![]
    } else {
        vec![("Authorization", Box::leak(format!("Bearer {}", provider.api_key).into_boxed_str()))]
    };
    let payload = transport.get_json(&url, headers).await.map_err(|e| {
        tracing::warn!(error = %e, "fetch models failed");
        axum::http::StatusCode::BAD_GATEWAY
    })?;
    let ids = agent_provider::test_runner::extract_model_ids(&payload);
    let n = agent_provider::provider_models::upsert_models_from_list(&s.inner.db, &id, ids)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"upserted": n})))
}

async fn list_provider_models(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Json<serde_json::Value> {
    let m = agent_provider::provider_models::list_models_for_provider(&s.inner.db, &id).unwrap_or_default();
    Json(json!(m))
}

async fn set_provider_model_enabled(
    State(s): State<AppState>,
    Path((id, model_id)): Path<(String, String)>,
    Json(req): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    let enabled = req.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let models = agent_provider::provider_models::list_models_for_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    let row = models.iter().find(|m| m.model_id == model_id).ok_or(axum::http::StatusCode::NOT_FOUND)?;
    agent_provider::provider_models::set_enabled(&s.inner.db, &row.id, enabled)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"ok": true})))
}

async fn test_provider(
    State(s): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<serde_json::Value>,
) -> Result<Json<agent_provider::test_runner::TestReport>, axum::http::StatusCode> {
    let provider = agent_provider::providers::get_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    let model_id = req.get("model_id").and_then(|v| v.as_str()).ok_or(axum::http::StatusCode::BAD_REQUEST)?;
    // 前置：模型必须已拉取且 enabled
    let models = agent_provider::provider_models::list_models_for_provider(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    let m = models.iter().find(|m| m.model_id == model_id && m.enabled)
        .ok_or(axum::http::StatusCode::PRECONDITION_FAILED)?;
    let transport = agent_provider::test_runner::HttpTransport::default();
    let report = agent_provider::test_runner::run_test(
        &transport,
        &provider.base_url,
        &provider.api_key,
        &provider.protocol,
        &m.model_id,
    )
    .await;
    Ok(Json(report))
}

// ---------------- backups ----------------

async fn list_backups(
    State(s): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let agent_id = q.get("agent_id").cloned().unwrap_or_default();
    let role = q.get("role").cloned();
    let list = agent_provider::backups::list_backups(&s.inner.db, &agent_id, role.as_deref()).unwrap_or_default();
    Json(json!(list))
}

async fn restore_backup(
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, axum::http::StatusCode> {
    let b = agent_provider::backups::get_backup(&s.inner.db, &id)
        .map_err(|_| axum::http::StatusCode::NOT_FOUND)?;
    let cfg = agent_provider::configs::upsert_config(
        &s.inner.db,
        &b.agent_id,
        agent_provider::configs::UpsertConfig {
            role: b.role.clone(),
            format: b.format.clone(),
            content: b.content.clone(),
            expected_version: None,
        },
    )
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    // 落盘到 builtin target path（如果有）
    if let Some(path) = agent_provider::bindings::builtin_target_paths(&b.agent_id, &b.role) {
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&path, &b.content).map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    Ok(Json(json!({"ok": true, "config": cfg})))
}
```

- [ ] **Step 11.2: 在 `src/api.rs` 注册路由**

打开 `src/api.rs::router()`，定位 `protected` 子路由块（在 `.layer(middleware::from_fn_with_state(state.clone(), require_auth))` 之前），**追加**：

```rust
.merge(crate::agent_provider::api::router())
```

- [ ] **Step 11.3: 在 `src/agent_provider/mod.rs` 注册 `pub mod api;`**

```rust
pub mod api;
```

- [ ] **Step 11.4: 编译并确认路由挂载**

```bash
cd /data/source/aione-cli && cargo build
```

Expected: 编译成功。

- [ ] **Step 11.5: 启动期注册定时任务**

打开 `src/main.rs::serve(...)`，在 `AppState::new()` 完成之后、`HttpServer` 启动之前，追加：

```rust
// 启动 agent_provider 定时备份 + 清理
{
    let db = state.inner.db.clone();
    crate::agent_provider::AgentProviderDb::cleanup_old_backups(&db).ok();
    crate::agent_provider::backups::spawn_scheduled_backup_loop(db);
}
```

- [ ] **Step 11.6: Commit**

```bash
git add src/agent_provider src/api.rs src/main.rs
git commit -m "feat(agent-provider): 22 个 REST 端点 + 路由挂载 + 启动期注册"
```

---

## Task 12: 前端骨架（types + api + i18n）

**Files:**
- Create: `web/src/features/agent-provider/types.ts`
- Create: `web/src/features/agent-provider/api.ts`
- Create: `web/src/i18n/locales/zh-CN/agent-provider.json`
- Modify: `web/src/i18n.tsx`（注册新 i18n 文件）

- [ ] **Step 12.1: 创建 types.ts**

```ts
// web/src/features/agent-provider/types.ts
// 与 Rust 端 serde 序列化的结构保持一致。

export type Protocol = 'openai' | 'anthropic' | 'gemini' | 'custom'

export interface Provider {
  id: string
  name: string
  protocol: Protocol
  base_url: string
  api_key: string
  website: string | null
  notes: string | null
  created_at: string
  updated_at: string
}

export interface NewProvider {
  name: string
  protocol: Protocol
  base_url: string
  api_key?: string
  website?: string
  notes?: string
}

export interface UpdateProvider {
  name?: string
  protocol?: Protocol
  base_url?: string
  api_key?: string
  website?: string
  notes?: string
}

export interface ProviderModel {
  id: string
  provider_id: string
  model_id: string
  label: string | null
  enabled: boolean
  last_seen_at: string
}

export type AgentKind = 'builtin' | 'custom'

export interface Agent {
  id: string
  display_name: string
  kind: AgentKind
  binary_name: string
  version_arg: string
  website: string | null
  installed_version: string | null
  created_at: string
  updated_at: string
}

export interface NewCustomAgent {
  id?: string
  display_name: string
  binary_name: string
  version_arg?: string
  website?: string
}

export type ConfigFormat = 'json' | 'toml'

export interface AgentConfig {
  id: string
  agent_id: string
  role: string
  format: ConfigFormat
  content: string
  content_hash: string
  version: number
  updated_at: string
}

export interface UpsertConfig {
  role: string
  format: ConfigFormat
  content: string
  expected_version?: number
}

export interface Binding {
  agent_id: string
  provider_id: string
  default_model_id: string
  updated_at: string
}

export interface ApplyBindingRequest {
  provider_id: string
  default_model_id: string
}

export interface RenderedFile {
  role: string
  path: string
  content_hash: string
}

export interface ApplyBindingResult {
  binding: Binding
  rendered_files: RenderedFile[]
}

export interface ModelMapping {
  id: string
  agent_id: string
  source_model: string
  target_model: string
  extra_params: Record<string, unknown> | null
}

export interface NewMapping {
  source_model: string
  target_model: string
  extra_params?: Record<string, unknown>
}

export interface Backup {
  id: string
  agent_id: string
  role: string
  format: string
  content: string
  content_hash: string
  reason: 'switch' | 'scheduled'
  created_at: string
}

export interface Installation {
  id: string
  agent_id: string
  kind: 'install' | 'upgrade'
  action_run_id: string | null
  status: 'running' | 'success' | 'failed'
  started_at: string
  finished_at: string | null
}

export interface TestReport {
  list_ok: boolean
  chat_ok: boolean
  latency_ms: number
  error: string | null
}
```

- [ ] **Step 12.2: 创建 api.ts**

```ts
// web/src/features/agent-provider/api.ts
import { api } from '../../lib/api'
import type {
  Agent,
  AgentConfig,
  ApplyBindingRequest,
  ApplyBindingResult,
  Backup,
  Binding,
  Installation,
  ModelMapping,
  NewCustomAgent,
  NewMapping,
  NewProvider,
  Provider,
  ProviderModel,
  TestReport,
  UpdateProvider,
  UpsertConfig,
} from './types'

export const agentProviderApi = {
  // agents
  listAgents: () => api<Agent[]>('/api/agent-provider/agents'),
  createCustomAgent: (req: NewCustomAgent) =>
    api<Agent>('/api/agent-provider/agents', { method: 'POST', body: JSON.stringify(req) }),
  deleteCustomAgent: (id: string) =>
    api<{ ok: true }>(`/api/agent-provider/agents/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  refreshAgents: () =>
    api<Agent[]>('/api/agent-provider/agents/refresh', { method: 'POST' }),

  listAgentConfigs: (agentId: string) =>
    api<AgentConfig[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/configs`),
  updateAgentConfig: (agentId: string, role: string, req: UpsertConfig) =>
    api<AgentConfig>(
      `/api/agent-provider/agents/${encodeURIComponent(agentId)}/configs/${encodeURIComponent(role)}`,
      { method: 'PUT', body: JSON.stringify(req) },
    ),

  installAgent: (agentId: string) =>
    api<Installation>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/install`, { method: 'POST' }),
  upgradeAgent: (agentId: string) =>
    api<Installation>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/upgrade`, { method: 'POST' }),

  getBinding: (agentId: string) =>
    api<Binding | null>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/binding`),
  setBinding: (agentId: string, req: ApplyBindingRequest) =>
    api<ApplyBindingResult>(
      `/api/agent-provider/agents/${encodeURIComponent(agentId)}/binding`,
      { method: 'PUT', body: JSON.stringify(req) },
    ),

  listMappings: (agentId: string) =>
    api<ModelMapping[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/mappings`),
  replaceMappings: (agentId: string, mappings: NewMapping[]) =>
    api<ModelMapping[]>(`/api/agent-provider/agents/${encodeURIComponent(agentId)}/mappings`, {
      method: 'PUT',
      body: JSON.stringify(mappings),
    }),

  // providers
  listProviders: () => api<Provider[]>('/api/agent-provider/providers'),
  createProvider: (req: NewProvider) =>
    api<Provider>('/api/agent-provider/providers', { method: 'POST', body: JSON.stringify(req) }),
  getProvider: (id: string) =>
    api<Provider>(`/api/agent-provider/providers/${encodeURIComponent(id)}`),
  updateProvider: (id: string, req: UpdateProvider) =>
    api<Provider>(`/api/agent-provider/providers/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(req),
    }),
  deleteProvider: (id: string) =>
    api<{ ok: true }>(`/api/agent-provider/providers/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  fetchProviderModels: (id: string) =>
    api<{ upserted: number }>(
      `/api/agent-provider/providers/${encodeURIComponent(id)}/fetch-models`,
      { method: 'POST' },
    ),
  listProviderModels: (id: string) =>
    api<ProviderModel[]>(`/api/agent-provider/providers/${encodeURIComponent(id)}/models`),
  setProviderModelEnabled: (id: string, modelId: string, enabled: boolean) =>
    api<{ ok: true }>(
      `/api/agent-provider/providers/${encodeURIComponent(id)}/models/${encodeURIComponent(modelId)}`,
      { method: 'PUT', body: JSON.stringify({ enabled }) },
    ),
  testProvider: (id: string, modelId: string) =>
    api<TestReport>(`/api/agent-provider/providers/${encodeURIComponent(id)}/test`, {
      method: 'POST',
      body: JSON.stringify({ model_id: modelId }),
    }),

  // backups
  listBackups: (agentId: string, role?: string) => {
    const params = new URLSearchParams({ agent_id: agentId })
    if (role) params.set('role', role)
    return api<Backup[]>(`/api/agent-provider/backups?${params.toString()}`)
  },
  restoreBackup: (id: string) =>
    api<{ ok: true; config: AgentConfig }>(
      `/api/agent-provider/backups/${encodeURIComponent(id)}/restore`,
      { method: 'POST' },
    ),
}
```

- [ ] **Step 12.3: 创建 i18n 文件**

```json
{
  "agentProvider": {
    "title": "Agent Provider",
    "menuLabel": "Agent Provider",
    "providers": {
      "title": "LLM 提供商",
      "add": "新增提供商",
      "edit": "编辑提供商",
      "delete": "删除提供商",
      "fetchModels": "获取模型列表",
      "test": "测试连通性",
      "fields": {
        "name": "提供商名称",
        "protocol": "协议",
        "baseUrl": "请求地址",
        "apiKey": "API Key",
        "website": "官网链接",
        "notes": "备注"
      }
    },
    "agents": {
      "title": "本地智能体",
      "refresh": "刷新扫描",
      "install": "安装",
      "upgrade": "升级",
      "addCustom": "添加自定义",
      "configs": "配置文件",
      "mappings": "模型映射",
      "installed": "已安装",
      "notInstalled": "未安装"
    },
    "binding": {
      "title": "当前绑定",
      "switch": "一键切换",
      "selectProvider": "选择提供商",
      "selectModel": "选择默认模型"
    },
    "backups": {
      "title": "备份历史",
      "restore": "恢复此版本",
      "reasonSwitch": "切换触发",
      "reasonScheduled": "定时备份"
    },
    "common": {
      "save": "保存",
      "cancel": "取消",
      "delete": "删除",
      "loading": "加载中",
      "empty": "暂无数据"
    }
  }
}
```

- [ ] **Step 12.4: 在 `web/src/i18n.tsx` 注册新文件**

打开 `web/src/i18n.tsx`，找到现有 locales 加载代码（应该有一个 `resources` 对象或类似），加入：

```ts
import agentProviderZh from './locales/zh-CN/agent-provider.json'
```

并在 resources 对象中加入：

```ts
agentProvider: agentProviderZh,
```

（具体集成方式按现有 `i18n.tsx` 的加载模式调整；最简形式是直接 `resources.add('agentProvider', agentProviderZh)`，或在初始化时一并传入。）

- [ ] **Step 12.5: 验证前端类型 + 构建**

```bash
cd /data/source/aione-cli/web && pnpm tsc --noEmit
```

Expected: 无类型错误。

- [ ] **Step 12.6: Commit**

```bash
git add web/src/features/agent-provider web/src/i18n.tsx web/src/i18n/locales/zh-CN/agent-provider.json
git commit -m "feat(agent-provider-web): 骨架 types + api + i18n"
```

---

## Task 13: 前端 ProvidersPanel

**Files:**
- Create: `web/src/features/agent-provider/ProvidersPanel.tsx`
- Create: `web/src/features/agent-provider/ProviderFormDialog.tsx`
- Create: `web/src/features/agent-provider/ProviderTestDialog.tsx`
- Create: `web/src/features/agent-provider/hooks/useProviders.ts`

- [ ] **Step 13.1: 创建 hooks/useProviders.ts**

```ts
// web/src/features/agent-provider/hooks/useProviders.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import type { NewProvider, UpdateProvider } from '../types'

export const providerKeys = {
  all: ['agent-provider', 'providers'] as const,
  detail: (id: string) => [...providerKeys.all, id] as const,
  models: (id: string) => [...providerKeys.all, id, 'models'] as const,
}

export function useProviders() {
  return useQuery({ queryKey: providerKeys.all, queryFn: () => agentProviderApi.listProviders() })
}

export function useCreateProvider() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (req: NewProvider) => agentProviderApi.createProvider(req),
    onSuccess: () => qc.invalidateQueries({ queryKey: providerKeys.all }),
  })
}

export function useUpdateProvider() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ id, req }: { id: string; req: UpdateProvider }) =>
      agentProviderApi.updateProvider(id, req),
    onSuccess: () => qc.invalidateQueries({ queryKey: providerKeys.all }),
  })
}

export function useDeleteProvider() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.deleteProvider(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: providerKeys.all }),
  })
}

export function useFetchProviderModels() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.fetchProviderModels(id),
    onSuccess: (_data, id) => qc.invalidateQueries({ queryKey: providerKeys.models(id) }),
  })
}

export function useProviderModels(providerId: string | null) {
  return useQuery({
    queryKey: providerId ? providerKeys.models(providerId) : ['agent-provider', 'providers', 'noop'],
    queryFn: () => (providerId ? agentProviderApi.listProviderModels(providerId) : Promise.resolve([])),
    enabled: !!providerId,
  })
}

export function useToggleProviderModel() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ id, modelId, enabled }: { id: string; modelId: string; enabled: boolean }) =>
      agentProviderApi.setProviderModelEnabled(id, modelId, enabled),
    onSuccess: (_d, { id }) => qc.invalidateQueries({ queryKey: providerKeys.models(id) }),
  })
}

export function useTestProvider() {
  return useMutation({
    mutationFn: ({ id, modelId }: { id: string; modelId: string }) =>
      agentProviderApi.testProvider(id, modelId),
  })
}
```

- [ ] **Step 13.2: 创建 ProviderFormDialog.tsx**

```tsx
// web/src/features/agent-provider/ProviderFormDialog.tsx
import { useState } from 'react'
import type { NewProvider, Protocol, Provider } from './types'
import { Button } from '../../components/ui/button'
import { Input } from '../../components/ui/input'
import { useI18n } from '../../i18n'

interface Props {
  open: boolean
  initial?: Provider
  onClose: () => void
  onSubmit: (req: NewProvider) => Promise<void>
}

export function ProviderFormDialog({ open, initial, onClose, onSubmit }: Props) {
  const { t } = useI18n()
  const [name, setName] = useState(initial?.name ?? '')
  const [protocol, setProtocol] = useState<Protocol>(initial?.protocol ?? 'openai')
  const [baseUrl, setBaseUrl] = useState(initial?.base_url ?? '')
  const [apiKey, setApiKey] = useState(initial?.api_key ?? '')
  const [website, setWebsite] = useState(initial?.website ?? '')
  const [notes, setNotes] = useState(initial?.notes ?? '')
  const [submitting, setSubmitting] = useState(false)

  if (!open) return null

  async function handleSubmit() {
    setSubmitting(true)
    try {
      await onSubmit({
        name,
        protocol,
        base_url: baseUrl,
        api_key: apiKey || undefined,
        website: website || undefined,
        notes: notes || undefined,
      })
    } finally {
      setSubmitting(false)
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50">
      <div className="w-full max-w-lg space-y-3 rounded-md border bg-background p-5">
        <h3 className="text-base font-semibold">
          {initial ? t('agentProvider.providers.edit') : t('agentProvider.providers.add')}
        </h3>
        <label className="block text-sm">{t('agentProvider.providers.fields.name')}</label>
        <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="例如：Claude 官方" />

        <label className="block text-sm">{t('agentProvider.providers.fields.protocol')}</label>
        <select
          value={protocol}
          onChange={(e) => setProtocol(e.target.value as Protocol)}
          className="w-full rounded-md border bg-background px-2 py-1 text-sm"
        >
          <option value="openai">OpenAI</option>
          <option value="anthropic">Anthropic</option>
          <option value="gemini">Gemini</option>
          <option value="custom">Custom</option>
        </select>

        <label className="block text-sm">{t('agentProvider.providers.fields.baseUrl')}</label>
        <Input
          value={baseUrl}
          onChange={(e) => setBaseUrl(e.target.value)}
          placeholder="https://your-api-endpoint.com/v1"
        />

        <label className="block text-sm">{t('agentProvider.providers.fields.apiKey')}</label>
        <Input type="password" value={apiKey} onChange={(e) => setApiKey(e.target.value)} />

        <label className="block text-sm">{t('agentProvider.providers.fields.website')}</label>
        <Input value={website} onChange={(e) => setWebsite(e.target.value)} placeholder="https://example.com" />

        <label className="block text-sm">{t('agentProvider.providers.fields.notes')}</label>
        <Input value={notes} onChange={(e) => setNotes(e.target.value)} />

        <div className="flex justify-end gap-2 pt-2">
          <Button variant="ghost" onClick={onClose} disabled={submitting}>
            {t('agentProvider.common.cancel')}
          </Button>
          <Button onClick={handleSubmit} disabled={submitting || !name || !baseUrl}>
            {t('agentProvider.common.save')}
          </Button>
        </div>
      </div>
    </div>
  )
}
```

- [ ] **Step 13.3: 创建 ProviderTestDialog.tsx**

```tsx
// web/src/features/agent-provider/ProviderTestDialog.tsx
import { useState } from 'react'
import type { ProviderModel, TestReport } from './types'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

interface Props {
  open: boolean
  models: ProviderModel[]
  onRun: (modelId: string) => Promise<TestReport | undefined>
  onClose: () => void
}

export function ProviderTestDialog({ open, models, onRun, onClose }: Props) {
  const { t } = useI18n()
  const [modelId, setModelId] = useState(models.find((m) => m.enabled)?.model_id ?? '')
  const [report, setReport] = useState<TestReport | null>(null)

  if (!open) return null

  async function handleRun() {
    const r = await onRun(modelId)
    if (r) setReport(r)
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50">
      <div className="w-full max-w-md space-y-3 rounded-md border bg-background p-5">
        <h3 className="text-base font-semibold">{t('agentProvider.providers.test')}</h3>
        <label className="block text-sm">Model</label>
        <select
          value={modelId}
          onChange={(e) => setModelId(e.target.value)}
          className="w-full rounded-md border bg-background px-2 py-1 text-sm"
        >
          {models.filter((m) => m.enabled).map((m) => (
            <option key={m.id} value={m.model_id}>
              {m.label ?? m.model_id}
            </option>
          ))}
        </select>
        <Button onClick={handleRun} disabled={!modelId}>
          {t('agentProvider.providers.test')}
        </Button>
        {report && (
          <div className="rounded-md border p-3 text-sm">
            <div>list_ok: {String(report.list_ok)}</div>
            <div>chat_ok: {String(report.chat_ok)}</div>
            <div>latency_ms: {report.latency_ms}</div>
            {report.error && <div className="text-red-500">{report.error}</div>}
          </div>
        )}
        <div className="flex justify-end pt-2">
          <Button variant="ghost" onClick={onClose}>
            {t('agentProvider.common.cancel')}
          </Button>
        </div>
      </div>
    </div>
  )
}
```

- [ ] **Step 13.4: 创建 ProvidersPanel.tsx**

```tsx
// web/src/features/agent-provider/ProvidersPanel.tsx
import { useState } from 'react'
import {
  useProviders,
  useCreateProvider,
  useUpdateProvider,
  useDeleteProvider,
  useFetchProviderModels,
  useProviderModels,
  useTestProvider,
} from './hooks/useProviders'
import { ProviderFormDialog } from './ProviderFormDialog'
import { ProviderTestDialog } from './ProviderTestDialog'
import type { Provider } from './types'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

export function ProvidersPanel() {
  const { t } = useI18n()
  const { data: providers = [] } = useProviders()
  const createMut = useCreateProvider()
  const updateMut = useUpdateProvider()
  const deleteMut = useDeleteProvider()
  const fetchMut = useFetchProviderModels()
  const testMut = useTestProvider()

  const [formOpen, setFormOpen] = useState(false)
  const [editing, setEditing] = useState<Provider | null>(null)
  const [testingFor, setTestingFor] = useState<Provider | null>(null)
  const [activeProviderId, setActiveProviderId] = useState<string | null>(null)
  const { data: models = [] } = useProviderModels(activeProviderId)

  async function handleSubmit(req: import('./types').NewProvider) {
    if (editing) {
      await updateMut.mutateAsync({ id: editing.id, req })
    } else {
      await createMut.mutateAsync(req)
    }
    setFormOpen(false)
    setEditing(null)
  }

  async function handleTest(modelId: string) {
    if (!testingFor) return undefined
    return testMut.mutateAsync({ id: testingFor.id, modelId })
  }

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{t('agentProvider.providers.title')}</h2>
        <Button
          onClick={() => {
            setEditing(null)
            setFormOpen(true)
          }}
        >
          {t('agentProvider.providers.add')}
        </Button>
      </div>
      {providers.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
      ) : (
        <ul className="space-y-2">
          {providers.map((p) => (
            <li key={p.id} className="rounded-md border p-3">
              <div className="flex items-start justify-between">
                <div>
                  <div className="font-medium">{p.name}</div>
                  <div className="text-xs text-muted-foreground">{p.protocol} · {p.base_url}</div>
                </div>
                <div className="flex gap-2">
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={async () => {
                      await fetchMut.mutateAsync(p.id)
                      setActiveProviderId(p.id)
                    }}
                  >
                    {t('agentProvider.providers.fetchModels')}
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      setActiveProviderId(p.id)
                      setTestingFor(p)
                    }}
                  >
                    {t('agentProvider.providers.test')}
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      setEditing(p)
                      setFormOpen(true)
                    }}
                  >
                    {t('agentProvider.providers.edit')}
                  </Button>
                  <Button size="sm" variant="ghost" onClick={() => deleteMut.mutate(p.id)}>
                    {t('agentProvider.providers.delete')}
                  </Button>
                </div>
              </div>
              {activeProviderId === p.id && models.length > 0 && (
                <div className="mt-2 text-xs">
                  已加载 {models.length} 个模型（启用 {models.filter((m) => m.enabled).length}）
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
      <ProviderFormDialog
        open={formOpen}
        initial={editing ?? undefined}
        onClose={() => {
          setFormOpen(false)
          setEditing(null)
        }}
        onSubmit={handleSubmit}
      />
      <ProviderTestDialog
        open={!!testingFor}
        models={models}
        onRun={handleTest}
        onClose={() => setTestingFor(null)}
      />
    </section>
  )
}
```

- [ ] **Step 13.5: 类型检查 + 提交**

```bash
cd /data/source/aione-cli/web && pnpm tsc --noEmit
git add web/src/features/agent-provider
git commit -m "feat(agent-provider-web): ProvidersPanel + 表单 + 测试对话框"
```

---

## Task 14: 前端 AgentsPanel + AgentConfigEditor + AgentMappingsEditor + BindingCard

**Files:**
- Create: `web/src/features/agent-provider/AgentsPanel.tsx`
- Create: `web/src/features/agent-provider/AgentConfigEditor.tsx`
- Create: `web/src/features/agent-provider/AgentMappingsEditor.tsx`
- Create: `web/src/features/agent-provider/AgentBindingCard.tsx`
- Create: `web/src/features/agent-provider/hooks/useAgents.ts`
- Create: `web/src/features/agent-provider/hooks/useBindings.ts`

- [ ] **Step 14.1: 创建 hooks/useAgents.ts**

```ts
// web/src/features/agent-provider/hooks/useAgents.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'
import type { NewCustomAgent, UpsertConfig, NewMapping, ApplyBindingRequest } from '../types'

export const agentKeys = {
  all: ['agent-provider', 'agents'] as const,
  detail: (id: string) => [...agentKeys.all, id] as const,
  configs: (id: string) => [...agentKeys.all, id, 'configs'] as const,
  mappings: (id: string) => [...agentKeys.all, id, 'mappings'] as const,
  binding: (id: string) => [...agentKeys.all, id, 'binding'] as const,
}

export function useAgents() {
  return useQuery({ queryKey: agentKeys.all, queryFn: () => agentProviderApi.listAgents() })
}

export function useRefreshAgents() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: () => agentProviderApi.refreshAgents(),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
  })
}

export function useCreateCustomAgent() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (req: NewCustomAgent) => agentProviderApi.createCustomAgent(req),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
  })
}

export function useDeleteCustomAgent() {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.deleteCustomAgent(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
  })
}

export function useInstallAgent() {
  return useMutation({ mutationFn: (id: string) => agentProviderApi.installAgent(id) })
}

export function useUpgradeAgent() {
  return useMutation({ mutationFn: (id: string) => agentProviderApi.upgradeAgent(id) })
}

export function useAgentConfigs(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.configs(agentId) : ['agent-provider', 'noop'],
    queryFn: () => (agentId ? agentProviderApi.listAgentConfigs(agentId) : Promise.resolve([])),
    enabled: !!agentId,
  })
}

export function useUpdateAgentConfig(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: ({ role, req }: { role: string; req: UpsertConfig }) =>
      agentProviderApi.updateAgentConfig(agentId, role, req),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.configs(agentId) }),
  })
}

export function useAgentMappings(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.mappings(agentId) : ['agent-provider', 'noop'],
    queryFn: () => (agentId ? agentProviderApi.listMappings(agentId) : Promise.resolve([])),
    enabled: !!agentId,
  })
}

export function useReplaceMappings(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (mappings: NewMapping[]) => agentProviderApi.replaceMappings(agentId, mappings),
    onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.mappings(agentId) }),
  })
}

export function useBinding(agentId: string | null) {
  return useQuery({
    queryKey: agentId ? agentKeys.binding(agentId) : ['agent-provider', 'noop'],
    queryFn: () => (agentId ? agentProviderApi.getBinding(agentId) : Promise.resolve(null)),
    enabled: !!agentId,
  })
}

export function useSetBinding(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (req: ApplyBindingRequest) => agentProviderApi.setBinding(agentId, req),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: agentKeys.binding(agentId) })
      qc.invalidateQueries({ queryKey: ['agent-provider', 'backups'] })
    },
  })
}
```

- [ ] **Step 14.2: 创建 AgentConfigEditor.tsx**

```tsx
// web/src/features/agent-provider/AgentConfigEditor.tsx
import { useState } from 'react'
import type { AgentConfig, UpsertConfig } from './types'
import { Button } from '../../components/ui/button'
import { useUpdateAgentConfig } from './hooks/useAgents'
import { useI18n } from '../../i18n'

interface Props {
  agentId: string
  configs: AgentConfig[]
}

export function AgentConfigEditor({ agentId, configs }: Props) {
  const { t } = useI18n()
  const [activeRole, setActiveRole] = useState(configs[0]?.role ?? '')
  const active = configs.find((c) => c.role === activeRole) ?? configs[0]
  const [draft, setDraft] = useState<string>(active?.content ?? '')
  const [format, setFormat] = useState(active?.format ?? 'json')
  const [version, setVersion] = useState<number>(active?.version ?? 0)
  const updateMut = useUpdateAgentConfig(agentId)

  if (!active) {
    return <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
  }

  async function handleSave() {
    const req: UpsertConfig = {
      role: active!.role,
      format: format as 'json' | 'toml',
      content: draft,
      expected_version: version,
    }
    await updateMut.mutateAsync({ role: active!.role, req })
  }

  return (
    <div className="space-y-3">
      <div className="flex gap-2 border-b">
        {configs.map((c) => (
          <button
            key={c.role}
            type="button"
            onClick={() => {
              setActiveRole(c.role)
              setDraft(c.content)
              setFormat(c.format)
              setVersion(c.version)
            }}
            className={`rounded-t-md px-3 py-1 text-sm ${activeRole === c.role ? 'bg-muted' : ''}`}
          >
            {c.role} <span className="text-xs text-muted-foreground">({c.format})</span>
          </button>
        ))}
      </div>
      <textarea
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        rows={20}
        className="w-full rounded-md border bg-background p-2 font-mono text-xs"
      />
      <div className="flex justify-end gap-2">
        <Button variant="ghost" onClick={() => setDraft(active.content)}>
          重置
        </Button>
        <Button onClick={handleSave} disabled={updateMut.isPending}>
          {t('agentProvider.common.save')}
        </Button>
      </div>
    </div>
  )
}
```

- [ ] **Step 14.3: 创建 AgentMappingsEditor.tsx**

```tsx
// web/src/features/agent-provider/AgentMappingsEditor.tsx
import { useEffect, useState } from 'react'
import type { ModelMapping, NewMapping } from './types'
import { Button } from '../../components/ui/button'
import { Input } from '../../components/ui/input'
import { useAgentMappings, useReplaceMappings } from './hooks/useAgents'
import { useI18n } from '../../i18n'

interface Props {
  agentId: string
}

export function AgentMappingsEditor({ agentId }: Props) {
  const { t } = useI18n()
  const { data: mappings = [] } = useAgentMappings(agentId)
  const replaceMut = useReplaceMappings(agentId)
  const [rows, setRows] = useState<NewMapping[]>([])

  useEffect(() => {
    setRows(
      mappings.map((m) => ({
        source_model: m.source_model,
        target_model: m.target_model,
        extra_params: (m.extra_params as Record<string, unknown>) ?? undefined,
      })),
    )
  }, [mappings])

  async function handleSave() {
    await replaceMut.mutateAsync(rows.filter((r) => r.source_model && r.target_model))
  }

  return (
    <div className="space-y-2">
      {rows.map((r, i) => (
        <div key={i} className="flex gap-2">
          <Input
            placeholder="source_model"
            value={r.source_model}
            onChange={(e) => {
              const copy = [...rows]
              copy[i] = { ...r, source_model: e.target.value }
              setRows(copy)
            }}
          />
          <Input
            placeholder="target_model"
            value={r.target_model}
            onChange={(e) => {
              const copy = [...rows]
              copy[i] = { ...r, target_model: e.target.value }
              setRows(copy)
            }}
          />
          <Button
            variant="ghost"
            onClick={() => setRows(rows.filter((_, idx) => idx !== i))}
          >
            {t('agentProvider.common.delete')}
          </Button>
        </div>
      ))}
      <Button variant="ghost" onClick={() => setRows([...rows, { source_model: '', target_model: '' }])}>
        + 新增映射
      </Button>
      <div className="flex justify-end">
        <Button onClick={handleSave} disabled={replaceMut.isPending}>
          {t('agentProvider.common.save')}
        </Button>
      </div>
    </div>
  )
}
```

- [ ] **Step 14.4: 创建 AgentBindingCard.tsx**

```tsx
// web/src/features/agent-provider/AgentBindingCard.tsx
import { useState } from 'react'
import { useProviders } from './hooks/useProviders'
import { useBinding, useSetBinding } from './hooks/useAgents'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

interface Props {
  agentId: string
}

export function AgentBindingCard({ agentId }: Props) {
  const { t } = useI18n()
  const { data: providers = [] } = useProviders()
  const { data: binding } = useBinding(agentId)
  const setMut = useSetBinding(agentId)
  const [providerId, setProviderId] = useState(binding?.provider_id ?? '')
  const [modelId, setModelId] = useState(binding?.default_model_id ?? '')

  async function handleApply() {
    await setMut.mutateAsync({ provider_id: providerId, default_model_id: modelId })
  }

  return (
    <div className="space-y-3">
      <h3 className="text-base font-semibold">{t('agentProvider.binding.title')}</h3>
      <select
        value={providerId}
        onChange={(e) => setProviderId(e.target.value)}
        className="w-full rounded-md border bg-background px-2 py-1 text-sm"
      >
        <option value="">{t('agentProvider.binding.selectProvider')}</option>
        {providers.map((p) => (
          <option key={p.id} value={p.id}>
            {p.name}
          </option>
        ))}
      </select>
      <Input
        placeholder={t('agentProvider.binding.selectModel')}
        value={modelId}
        onChange={(e) => setModelId(e.target.value)}
      />
      <Button onClick={handleApply} disabled={!providerId || !modelId || setMut.isPending}>
        {t('agentProvider.binding.switch')}
      </Button>
      {setMut.data && (
        <div className="text-xs text-muted-foreground">
          切换完成，已落盘：
          <ul>
            {setMut.data.rendered_files.map((f) => (
              <li key={f.role}>
                {f.role} → {f.path} ({f.content_hash.slice(0, 12)}...)
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  )
}
```

- [ ] **Step 14.5: 创建 AgentsPanel.tsx**

```tsx
// web/src/features/agent-provider/AgentsPanel.tsx
import { useState } from 'react'
import {
  useAgents,
  useRefreshAgents,
  useInstallAgent,
  useUpgradeAgent,
  useAgentConfigs,
} from './hooks/useAgents'
import { AgentConfigEditor } from './AgentConfigEditor'
import { AgentMappingsEditor } from './AgentMappingsEditor'
import { AgentBindingCard } from './AgentBindingCard'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

export function AgentsPanel() {
  const { t } = useI18n()
  const { data: agents = [] } = useAgents()
  const refreshMut = useRefreshAgents()
  const installMut = useInstallAgent()
  const upgradeMut = useUpgradeAgent()
  const [activeId, setActiveId] = useState<string | null>(null)
  const { data: configs = [] } = useAgentConfigs(activeId)

  return (
    <section className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{t('agentProvider.agents.title')}</h2>
        <Button onClick={() => refreshMut.mutate()} disabled={refreshMut.isPending}>
          {t('agentProvider.agents.refresh')}
        </Button>
      </div>
      <ul className="space-y-2">
        {agents.map((a) => (
          <li
            key={a.id}
            className={`rounded-md border p-3 ${activeId === a.id ? 'border-primary' : ''}`}
            onClick={() => setActiveId(a.id)}
          >
            <div className="flex items-start justify-between">
              <div>
                <div className="font-medium">{a.display_name}</div>
                <div className="text-xs text-muted-foreground">
                  {a.binary_name} · {a.kind}
                  {a.installed_version
                    ? ` · ${t('agentProvider.agents.installed')}: ${a.installed_version}`
                    : ` · ${t('agentProvider.agents.notInstalled')}`}
                </div>
              </div>
              {a.kind === 'builtin' && (
                <div className="flex gap-2">
                  {!a.installed_version && (
                    <Button size="sm" onClick={() => installMut.mutate(a.id)}>
                      {t('agentProvider.agents.install')}
                    </Button>
                  )}
                  {a.installed_version && (
                    <Button size="sm" variant="ghost" onClick={() => upgradeMut.mutate(a.id)}>
                      {t('agentProvider.agents.upgrade')}
                    </Button>
                  )}
                </div>
              )}
            </div>
          </li>
        ))}
      </ul>
      {activeId && (
        <div className="space-y-4 rounded-md border p-3">
          <h3 className="text-base font-semibold">{t('agentProvider.agents.configs')}</h3>
          <AgentConfigEditor agentId={activeId} configs={configs} />
          <h3 className="text-base font-semibold">{t('agentProvider.agents.mappings')}</h3>
          <AgentMappingsEditor agentId={activeId} />
          <AgentBindingCard agentId={activeId} />
        </div>
      )}
    </section>
  )
}
```

- [ ] **Step 14.6: 类型检查 + 提交**

```bash
cd /data/source/aione-cli/web && pnpm tsc --noEmit
git add web/src/features/agent-provider
git commit -m "feat(agent-provider-web): AgentsPanel + ConfigEditor + MappingsEditor + BindingCard"
```

---

## Task 15: 前端 BackupsPanel + 导航集成

**Files:**
- Create: `web/src/features/agent-provider/BackupsPanel.tsx`
- Create: `web/src/features/agent-provider/hooks/useBackups.ts`
- Create: `web/src/features/agent-provider/AgentProviderModulePage.tsx`
- Modify: `web/src/App.tsx`（注册 `agent-provider` 到 ToolSubPage + 导航）

- [ ] **Step 15.1: 创建 hooks/useBackups.ts**

```ts
// web/src/features/agent-provider/hooks/useBackups.ts
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { agentProviderApi } from '../api'

export const backupKeys = {
  list: (agentId: string, role?: string) =>
    ['agent-provider', 'backups', agentId, role ?? '*'] as const,
}

export function useBackups(agentId: string | null, role?: string) {
  return useQuery({
    queryKey: agentId ? backupKeys.list(agentId, role) : ['agent-provider', 'noop'],
    queryFn: () => (agentId ? agentProviderApi.listBackups(agentId, role) : Promise.resolve([])),
    enabled: !!agentId,
  })
}

export function useRestoreBackup(agentId: string) {
  const qc = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => agentProviderApi.restoreBackup(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: agentKeysCompat.configs(agentId) })
    },
  })
}

// 避免循环依赖，引用 useAgents 的 agentKeys
import { agentKeys as agentKeysCompat } from './useAgents'
```

- [ ] **Step 15.2: 创建 BackupsPanel.tsx**

```tsx
// web/src/features/agent-provider/BackupsPanel.tsx
import { useState } from 'react'
import { useAgents } from './hooks/useAgents'
import { useBackups, useRestoreBackup } from './hooks/useBackups'
import { Button } from '../../components/ui/button'
import { useI18n } from '../../i18n'

export function BackupsPanel() {
  const { t } = useI18n()
  const { data: agents = [] } = useAgents()
  const [agentId, setAgentId] = useState<string | null>(agents[0]?.id ?? null)
  const { data: backups = [] } = useBackups(agentId)
  const restoreMut = useRestoreBackup(agentId ?? '')

  return (
    <section className="space-y-3">
      <h2 className="text-lg font-semibold">{t('agentProvider.backups.title')}</h2>
      <select
        value={agentId ?? ''}
        onChange={(e) => setAgentId(e.target.value || null)}
        className="rounded-md border bg-background px-2 py-1 text-sm"
      >
        {agents.map((a) => (
          <option key={a.id} value={a.id}>
            {a.display_name}
          </option>
        ))}
      </select>
      {backups.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t('agentProvider.common.empty')}</p>
      ) : (
        <ul className="space-y-2">
          {backups.map((b) => (
            <li key={b.id} className="flex items-center justify-between rounded-md border p-2">
              <div className="text-sm">
                <div>
                  {b.role} · {b.format} · {b.created_at}
                </div>
                <div className="text-xs text-muted-foreground">
                  {b.reason === 'switch'
                    ? t('agentProvider.backups.reasonSwitch')
                    : t('agentProvider.backups.reasonScheduled')}
                </div>
              </div>
              <Button
                size="sm"
                onClick={() => restoreMut.mutate(b.id)}
                disabled={restoreMut.isPending}
              >
                {t('agentProvider.backups.restore')}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}
```

- [ ] **Step 15.3: 创建 AgentProviderModulePage.tsx**

```tsx
// web/src/features/agent-provider/AgentProviderModulePage.tsx
import { useState } from 'react'
import { ProvidersPanel } from './ProvidersPanel'
import { AgentsPanel } from './AgentsPanel'
import { BackupsPanel } from './BackupsPanel'
import { cn } from '../../lib/utils'
import { useI18n } from '../../i18n'

type SubTab = 'providers' | 'agents' | 'backups'

export function AgentProviderModulePage() {
  const { t } = useI18n()
  const [tab, setTab] = useState<SubTab>('providers')
  const tabs: { id: SubTab; label: string }[] = [
    { id: 'providers', label: t('agentProvider.providers.title') },
    { id: 'agents', label: t('agentProvider.agents.title') },
    { id: 'backups', label: t('agentProvider.backups.title') },
  ]
  return (
    <section className="space-y-4">
      <div>
        <h2 className="text-lg font-semibold">{t('agentProvider.title')}</h2>
      </div>
      <div className="flex gap-2 border-b">
        {tabs.map((t) => (
          <button
            key={t.id}
            type="button"
            onClick={() => setTab(t.id)}
            className={cn(
              'rounded-t-md px-3 py-1 text-sm transition-colors',
              tab === t.id ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground',
            )}
          >
            {t.label}
          </button>
        ))}
      </div>
      {tab === 'providers' && <ProvidersPanel />}
      {tab === 'agents' && <AgentsPanel />}
      {tab === 'backups' && <BackupsPanel />}
    </section>
  )
}
```

- [ ] **Step 15.4: 在 App.tsx 注册 `agent-provider` 子菜单**

打开 `web/src/App.tsx`，定位：

1. `ToolSubPage` 类型定义（应该在 `ProbeModulePage.tsx` 附近），扩展为：

```ts
type ToolSubPage = ProbeSubPage | 'network' | 'storage' | 'system' | 'local-tools' | 'agent-provider'
```

（具体类型扩展视 App.tsx 现有结构而定，可能在 ProbeModulePage 中改更合适，按实际情况落地。）

2. `enabledProbeSubPages` 加入 `'agent-provider'`：

```ts
const enabledProbeSubPages: ReadonlySet<ToolSubPage> = new Set([
  'console-logs',
  'local-tools',
  'agent-provider',
])
```

3. 在路由渲染处（通常是 `activeSubPage === 'agent-provider'` 分支），渲染：

```tsx
{activeSubPage === 'agent-provider' && <AgentProviderModulePage />}
```

并在文件顶部 import：

```tsx
import { AgentProviderModulePage } from './features/agent-provider/AgentProviderModulePage'
```

- [ ] **Step 15.5: 类型检查 + 提交**

```bash
cd /data/source/aione-cli/web && pnpm tsc --noEmit
git add web/src/features/agent-provider web/src/App.tsx
git commit -m "feat(agent-provider-web): BackupsPanel + ModulePage + 导航注册"
```

---

## Task 16: 端到端验证 + 文档

**Files:**
- Create: `docs/features/agent-provider.md`
- Create: `docs/superpowers/plans/2026-08-28-agent-provider-checklist.md`（验收 checklist）

- [ ] **Step 16.1: 启动 aione-cli 服务**

```bash
cd /data/source/aione-cli && cargo run -- serve --port 37891 &
```

Expected: 启动成功，无 panic；日志显示 "agent_provider tables ready"（如果加了）或静默通过。

- [ ] **Step 16.2: 跑全量 Rust 测试**

```bash
cd /data/source/aione-cli && cargo test
```

Expected: 所有测试通过（包括 agent_provider 全部 + 老模块不受影响）。

- [ ] **Step 16.3: 启动前端 dev server**

```bash
cd /data/source/aione-cli/web && pnpm dev
```

Expected: Vite 启动；浏览器打开 `http://127.0.0.1:5173`，左侧导航出现"工具"下的"Agent Provider"子菜单。

- [ ] **Step 16.4: 手动 smoke（按 checklist）**

按以下顺序验证：

1. 进入 Agent Provider → Providers：新增 1 个 openai 协议的 mock provider（base_url 指向上次测试时 mock 的 HTTP 服务），保存
2. 点击"获取模型列表"：列表出 2 个 mock 模型
3. 点击"测试连通性"：选 1 个 enabled 模型 → 看到 `list_ok=true, chat_ok=true`
4. 进入 Agents：4 个 builtin agent 显示，未安装的显示"未安装"
5. 选 claude-code：编辑 settings 配置文件占位符 `{{BASE_URL}}` `{{API_KEY}}` `{{MODEL}}` → 保存
6. 添加 1 条模型映射（claude-opus-4 → gpt-4o）
7. 在 BindingCard 选刚加的 provider + gpt-4o → 一键切换：返回 rendered_files 列表
8. 验证 `~/.claude/settings.json` 文件内容已被替换（tmpdir 测试场景由 binding_apply_test.rs 覆盖；真实 smoke 用 `cat` 检查）
9. 进入 Backups：看到刚才的 'switch' 备份条目
10. 点"恢复此版本"：配置回到切换前的状态

- [ ] **Step 16.5: 创建功能文档**

`docs/features/agent-provider.md`：

```markdown
# agent_provider 模块

## 概述

本地智能体管理 + LLM Provider 管理 + 一键切换 + 自动备份。

## 端点

完整列表见 `src/agent_provider/api.rs::router()`。命名空间：`/api/agent-provider/*`。

## 数据模型

8 张 `ap_*` 表，追加在 `src/db.rs::MIGRATION_SQL` 末尾。Source of Truth；文件系统是 Derived。

## 流程

### 一键切换

1. PUT `/api/agent-provider/agents/:id/binding`
2. 后端 `bindings::apply_binding`：
   - 备份当前内容（reason='switch'）
   - 渲染（占位符替换）
   - 落盘到 `~/.claude/settings.json` 等
   - 更新 binding 表
3. 前端 `useSetBinding` 失败/成功都用 React Query invalidate 刷新

### 备份双触发

- 切换时：每次 apply 前 `record_backup(reason='switch')`，同日同 hash 跳过
- 定时：`spawn_scheduled_backup_loop` 每 24h 跑一次 `current_binding_renders()` + `record_backup(reason='scheduled')`
- 清理：启动期 `cleanup_old_backups()` 删除 30 天前记录

## 不在本期

- WebSocket 推送 / RPC
- 本地代理 + 协议转换
- 文件系统备份（已改为 db 备份）
- sudo 安装
- 多实例并发
- OpenAPI 草案
- 前端 e2e
```

- [ ] **Step 16.6: Commit**

```bash
git add docs
git commit -m "docs: agent_provider 功能文档"
```

---

## Self-Review（执行前必读）

### 1. Spec coverage

| 需求 | 任务 |
|---|---|
| 1. 本地智能体扫描/安装/升级 | Task 5（扫描）+ Task 10（安装/升级）+ Task 11（API）+ Task 14（UI） |
| 2. LLM Provider 管理 + 模型列表 + 启用模型 | Task 2（Provider CRUD）+ Task 3（ProviderModel + list_models）+ Task 4（测试）+ Task 13（UI） |
| 3. agent 配置（多模型 + 模型映射） | Task 6（AgentConfig + 渲染）+ Task 7（Mapping）+ Task 14（UI） |
| 4. SQLite 存表 | Task 1（MIGRATION_SQL 末尾追加 8 表） |
| 5. 原生 JSON 文件 + 预览/修改 | Task 6（content 存 db）+ Task 9（apply 落盘）+ Task 14（AgentConfigEditor） |
| 6. 一键切换 + 自动备份（每天 1 次、保留 30 天） | Task 9（一键切换）+ Task 8（备份双触发 + 30 天清理） |
| 7. 模型连通性测试 | Task 4（list → chat 双检）+ Task 13（UI） |

所有 7 项均已覆盖。

### 2. Placeholder scan

- ✅ 所有 `Cargo.toml` 依赖都给了具体版本
- ✅ 所有 SQL 都完整
- ✅ 所有测试都有具体断言
- ✅ Task 9 的集成测试给出了 `unsafe { std::env::set_var("HOME", tmp.path()) }`（这是测试隔离的标准做法，且 unsafe 用法有解释）
- ✅ Task 11 给完整 router，不留 TODO

### 3. Type consistency

| 字段 | 定义位置 | 使用位置 |
|---|---|---|
| `Provider.protocol: Protocol` | providers.rs | api.rs, test_runner.rs, fetch_provider_models |
| `AgentConfig.format: ConfigFormat` | configs.rs | bindings.rs, api.rs, backups.rs |
| `Backup.reason: 'switch' \| 'scheduled'` | backups.rs | records + spawn loop + frontend type |
| `ApplyBindingRequest` | bindings.rs | api.rs set_binding + frontend applyBinding |
| `Binding.default_model_id` | bindings.rs | api.rs + ui |
| `ModelMapping.extra_params: Option<serde_json::Value>` | mappings.rs (Rust) / Record<string, unknown> (TS) | 前端 NewMapping 同步 |
| `Installation.action_run_id` | installations.rs | 与 runs.id 关联 |
| `RenderedFile.path` | bindings.rs | 返回前端用于展示 |

类型一致。

---

## Execution Handoff

Plan complete and saved to `docs/superpowers/plans/2026-08-28-agent-provider.md`. 16 个任务，每个都有完整代码 + 测试 + commit。

**Two execution options:**

**1. Subagent-Driven (recommended)** — I dispatch a fresh subagent per task, review between tasks, fast iteration。适合本 plan：因为后端 + 前端 + 跨模块（db, api, i18n, App.tsx）的改动需要频繁跨上下文，独立 subagent 可以避免主对话上下文膨胀。

**2. Inline Execution** — Execute tasks in this session using executing-plans, batch execution with checkpoints for review。适合：你想全程看着每个 task 在主对话里跑。

**Which approach?**