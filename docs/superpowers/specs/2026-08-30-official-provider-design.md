# Official Provider Design Spec

> 在 agent-provider 体系中加入"官方提供商"机制，使管理员在 UI 上为某个 agent 一键恢复到该 CLI 工具的出厂默认配置（无 base_url、无第三方 key），同时让该 CLI 自己接管原生 OAuth 登录。

## 1. 背景与动机

现有 `agent-provider` 体系下，用户把一个 agent（如 `claude-code`）绑定到某个 provider（如 `nadoutong`）后，相应 agent 的 live config 文件（`~/.claude/settings.json` 等）会被渲染并写入。如果用户想"回到官方"，目前必须：

1. 手动备份并清空 `settings.json` / `config.toml` / `auth.json`
3. 重新跑该 CLI 自己的 `login` 流

我们想把这套"恢复官方"做成 UI 一键操作，参照 cc-switch 的 `isOfficial: true` 模式（参考 cc-switch `src/config/<app>ProviderPresets.ts`）。

## 2. 用户故事

- 管理员在「设置 Claude Code」弹窗的服务商下拉中看到 `Claude Code Official`，选择并应用 → 该用户（以及勾选的目标用户）的 `~/.claude/settings.json` 被清空 env 字段，claude-code 重启后走官方 OAuth
- 官方 provider **不出现在**「LLM 提供商管理」列表里，避免和用户自建 provider 混在一起

## 3. 数据模型

### 3.1 `ap_providers` 加 `kind` 列

```sql
ALTER TABLE ap_providers ADD COLUMN kind TEXT NOT NULL DEFAULT 'custom';
```

迁移复用 `db.rs::ensure_*_column` 套路（`pragma_table_info` 缺失再 ALTER）。

### 3.2 Rust 枚举

```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Custom,
    Official,
}

impl Default for ProviderKind { fn default() -> Self { Self::Custom } }

pub struct Provider {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind, // NEW
    pub supported_protocols: Vec<Protocol>,
    pub base_url: String,
    pub api_key: String,
    pub website: Option<String>,
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}
```

## 4. 静态注册表

新增 `src/agent_provider/official.rs`：

```rust
pub const OFFICIAL_PROVIDER_REGISTRY: &[OfficialProviderSpec] = &[
    OfficialProviderSpec { id: "official:claude-code", display_name: "Claude Code Official", agent_id: "claude-code", protocol: Protocol::Anthropic, website: "https://www.anthropic.com/claude-code" },
    OfficialProviderSpec { id: "official:codex",       display_name: "Codex Official",       agent_id: "codex",       protocol: Protocol::Openai,    website: "https://chatgpt.com/codex" },
    OfficialProviderSpec { id: "official:gemini-cli",  display_name: "Gemini CLI Official",  agent_id: "gemini-cli",  protocol: Protocol::Gemini,    website: "https://github.com/google-gemini/gemini-cli" },
    OfficialProviderSpec { id: "official:hermes",      display_name: "Hermes Official",      agent_id: "hermes",      protocol: Protocol::Custom,    website: "" },
];

pub enum OfficialRender {
    Write(String, ConfigFormat),
    Delete,
    Unsupported,
}

pub fn render_official_config(agent_id: &str, role: &str) -> OfficialRender { … }
```

渲染策略（用户已审批的策略）：

| Agent | Role | 行为 |
|---|---|---|
| `claude-code` | `settings` | `Write("{\"env":{}}", Json)` —— 保留文件、清空 env |
| `codex` | `config` | `Write("", Toml)` —— 空 TOML |
| `codex` | `auth` | `Write("{\"OPENAI_API_KEY\":\"\",\"auth_mode\":\"apikey\"}", Json)` |
| `gemini-cli` | `settings` | `Delete` —— 删除文件 |
| `hermes` | `config` | `Write("{}", Json)` |
| 其它 | 其它 | `Unsupported` |

## 5. 后端改动

### 5.1 `providers::list_providers`

DB 查 custom 行 + 在内存里 `OFFICIAL_PROVIDER_REGISTRY` 追加 `kind=Official` 的 Provider 行。

### 5.2 `providers::get_provider`

`id` 是 `"official:..."` 前缀时，直接从注册表构造返回（不入库查询）；其它走原 SELECT 路径。`map_provider` 同步加 `kind` 字段读取。

### 5.3 写路径守卫

- `create_provider`：若 `new.name` 命中官方 id（防御）→ Err
- `update_provider` / `delete_provider`：若 id 命中官方 id → Err

### 5.4 `provider_models`

- `fetch_models` / `test_provider` / `add_model` / `set_model_enabled` 在 `get_provider` 后若 `kind == Official` → 返回400 `official provider has no models`## 5.5 `bindings::apply_binding` & `multi_user_apply::apply_for_users`

抽出 `render_for_apply(provider, cfg, mapping)`：

```rust
match provider.kind {
    ProviderKind::Custom => { /* 原 render(BASE_URL/API_KEY/MODEL) */ }
    ProviderKind::Official => match official::render_official_config(&cfg.agent_id, &cfg.role) {
        OfficialRender::Write(content, format) => (content, format),
        OfficialRender::Delete => /* 跳过占位渲染，落到 target 时 fs::remove_file */
        OfficialRender::Unsupported => /* skip + 写入 per_target.skipped */,
    },
}
```

落盘路径对 `Delete` 走 `fs::remove_file`；删除前照旧 `record_backup(reason="switch-to-official", target_user=...)`。

### 5.6 `preview::render_configs`

preview 路径同样走 `render_for_apply`，`RenderedFile.content` 显示"将写入的最小化内容"或"将删除文件"。

## 6. 前端改动

### 6.1 类型

```ts
export type ProviderKind = 'custom' | 'official'
export interface Provider { …; kind: ProviderKind }
```

### 6.2 `ProvidersPanel`

- 渲染列表时 `providers.filter(p => p.kind === 'custom')`
- 服务商下拉（"设置 Claude Code" 弹窗）按"官方优先 + custom 后排"排序
- 选 official → 模型下拉禁用 + 应用按钮文案"恢复 X 官方配置"

### 6.3 `ProviderFormDialog` / `DeleteProviderDialog`

打开前 `editing.kind === 'official'` 直接 return，不渲染。

### 6.4 i18n

`agent-provider.json` 新增：
- `providers.kind.official`：「官方」
- `providers.apply.official`：「恢复 X 官方配置」
- `providers.official.badgeHint`：「官方预设，不可编辑」

## 7. 备份与多用户

`record_backup(reason="switch-to-official", target_user=...)` —— 沿用现有 `backups::record_backup` API；`multi_user_apply` 复用 per-(user, role) 隔离 + 同日幂等。

## 8. 测试

| 模块 | 用例 |
|---|---|
| `official::render_official_config` | 每对 (agent, role) 返回正确分支；未知组合 `Unsupported` |
| `providers::list_providers` | 同时返回 custom + official；`update_provider`/`delete_provider` 对 official id 返 Err |
| `bindings::apply_binding` | official 路径：claude 写 `{"env":{}}`；codex config 写空；codex auth 写空模板；gemini 删除文件 + 产生 backup 行 |
| `preview::render_configs` | official 路径返回的 `RenderedFile.content` 与 `render_official_config` 一致 |
| 前端 hooks | `useProviders()` 返回值按 `kind` 过滤 |

## 9. YAGNI（不做）

- ❌ 不给 official 加 fetch-models / test-provider
- ❌ 不给 official 做 model mapping
- ❌ 不引入 `is_official` boolean；用 `kind` 枚举
- ❌ 不改 builtin_target_paths

## 10. 文件清单

**后端**
- 新增 `src/agent_provider/official.rs`
- 改 `src/agent_provider/providers.rs`（`Provider` + `kind`、`map_provider`、`list_providers`、`get_provider`、写路径守卫）
- 改 `src/agent_provider/bindings.rs`（apply 路径分支 + Delete 处理）
- 改 `src/agent_provider/multi_user_apply.rs`（同上）
- 改 `src/agent_provider/preview.rs`（preview 路径分支）
- 改 `src/agent_provider/provider_models.rs`（fetch/test/add/toggle 守 official）
- 改 `src/db.rs`（`ensure_ap_providers_kind_column`）

**前端**
- 改 `web/src/features/agent-provider/types.ts`
- 改 `web/src/features/agent-provider/ProvidersPanel.tsx`
- 改 `web/src/features/agent-provider/ProviderFormDialog.tsx`
- 改 `web/src/features/agent-provider/DeleteProviderDialog.tsx`
- 改 `web/src/features/agent-provider/AgentSettingsDialog.tsx`
- 改 `web/src/components/ui/badge.tsx`（official variant）
- 改 `web/src/i18n/locales/zh-CN/agent-provider.json`