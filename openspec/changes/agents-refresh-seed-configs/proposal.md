## Why

`POST /api/agent-provider/agents/refresh` 目前只把内置 agent 注册表 (`AGENT_REGISTRY`) 同步进 `ap_agents` 表，再 probe 一遍本地 binary 版本 —— 它**没有**为 builtin agent 在 `ap_agent_configs` 里 seed 默认配置文件。结果是：用户首次打开「设置 Claude Code」时，`ap_agent_configs` 是空的、`AgentConfigEditor` 渲染「暂无内容」，而 `apply_binding` / `multi_user_apply` 走的是「读 DB → 模板渲染 → 落盘」链路——没有 seed 行就没有模板内容，**首次切换 provider 时占位符没法替换**，且用户在设置面板里改的「全局配置」只能写到 DB、无法落到磁盘配置文件，与 `apply_binding` 已有的「写 DB + 落盘」双写语义不一致。

我们要把 `refresh` 升级成「**让 builtin agent 真正可用**」的一键操作：把每个 agent 的官方默认配置 seed 到 `ap_agent_configs`（作为该 agent 的全局配置基线），把设置面板里的修改落到「DB + 磁盘配置文件」，并保证「切换 LLM 提供商」**只重写 base_url / api_key / model_id 等模型相关项**——其他非模型配置（自定义代理地址、MCP server 列表、自定义 headers 等用户自定义内容）保持原样。

## What Changes

- **扩展 `POST /api/agent-provider/agents/refresh` 的语义**：在 `sync_registry_to_db` 之后，对每个 builtin agent 按 `builtin_roles_for_agent` 的 `(role, format)` 组合 seed 一条 `ap_agent_configs` 行。**只 seed 不存在的行**（`SELECT 1 FROM ap_agent_configs WHERE agent_id = ? AND role = ?` 命中则跳过）—— 用户的修改是 source of truth，绝不覆盖。seed 内容的来源是「该 agent 的官方默认配置字符串」，例如 `claude-code/settings` → `{"env":{}}`、`codex/auth` → `{"OPENAI_API_KEY":"","auth_mode":"apikey"}`、`codex/config` → 空 TOML、`gemini-cli/settings` → `{}`、`hermes/config` → `{}`。custom agent 保持原行为（不 seed）。
- **新增 `PUT /api/agent-provider/agents/:id/configs/:role` 的双写语义**：在 `upsert_config` 写 DB 之后，调用 `target_path_for(agent_id, role)` 解析 builtin 配置文件路径（`~/.claude/settings.json` / `~/.codex/auth.json` / `~/.codex/config.toml` / `~/.gemini/settings.json` / `~/.hermes/config.json`），**将编辑后的内容写到对应磁盘文件**（含 `mkdir -p` 父目录）。若该 `(agent_id, role)` 在 builtin 路径表中未命中（custom agent），跳过落盘，只写 DB；这与 refresh 时只 seed builtin agent 的策略对齐。配置版本号与「settings 中 saved draft 是否一致」仍由 `expected_version` 字段控制，不在本变更范围。
- **改造 `apply_binding` / `preview` 路径**：写入磁盘时仍使用模板替换（`{{BASE_URL}} / {{API_KEY}} / {{MODEL}}`），但**只替换占位符、不覆盖用户在设置面板中编辑过的非模型字段**。具体做法：对每个 `(agent_id, role)`，读 DB 里 `ap_agent_configs.content`（这是用户在设置面板里编辑后的「全局配置基线」，refresh 时 seed 的官方默认也是它），把它当作模板，过滤掉 `{{BASE_URL}} / {{API_KEY}} / {{MODEL}}` 之外的字段差异，然后 `render` 出最终内容落盘 —— 「切 provider」只动 base_url/api_key/model_id 三类占位符的取值。
- **前端 `AgentConfigEditor` 保存后让 toast 显示「已写入 DB + 配置文件」**（提示文案更新）；不改变既有交互。

### 不变更

- 不改 `ap_agent_configs` 表结构（schema 不动）。
- 不改 `AGENT_REGISTRY`、`OFFICIAL_PROVIDER_REGISTRY`、`builtin_target_paths` 等已有静态表。
- 不引入新端点；`refresh_agents` 与 `update_agent_config` 是已有端点，本变更改的是它们的**语义**。
- 不改官方 provider 切换（`apply_binding` 的 official 分支沿用既有行为）。

## Capabilities

### New Capabilities

- `agent-provider/builtin-config-seed`: builtin agent 在 refresh 时按官方默认配置 seed `ap_agent_configs` 行；只 seed 不存在行；用户的修改保留为 source of truth。
- `agent-provider/config-edit-persistence`: `PUT /configs/:role` 写 DB 同时落磁盘配置文件（builtin 路径表中命中的 agent）；custom agent 跳过落盘。`apply_binding` 切换 provider 时只替换 `{{BASE_URL}}/{{API_KEY}}/{{MODEL}}` 占位符，不覆盖非模型字段。

### Modified Capabilities

无（`openspec/specs/` 当前为空；本次新增能力均通过 New Capabilities 引入；既有 `ap_agents` 注册行为不变）。

## Impact

**后端（Rust）**
- `src/agent_provider/agents.rs`：`sync_registry_to_db` 末尾追加「seed `ap_agent_configs` 不存在行」逻辑；引入 `seed_builtin_configs(db) -> anyhow::Result<usize>` 函数。
- `src/agent_provider/configs.rs`：现有 `upsert_config` 末尾追加「若 builtin 路径命中则 `std::fs::write` 落盘」；保持既有 `expected_version` 语义不变。
- `src/agent_provider/bindings.rs` / `src/agent_provider/multi_user_apply.rs` / `src/agent_provider/preview.rs`：`render_for_apply` 输出路径不变（仍 `render(content, ctx)`），但 `ctx` 现在覆盖 DB 里**当前基线内容**的占位符替换（用户编辑后的非占位符字段保持原样）。
- `src/agent_provider/api.rs`：`refresh_agents` 不改签名；`update_agent_config` 不改签名（语义扩展）。

**前端（React + TanStack Query）**
- `web/src/features/agent-provider/AgentConfigEditor.tsx`：保存后 toast 文案反映「已写入 DB + 配置文件」。
- `web/src/i18n/locales/zh-CN/agent-provider.json`：新增 `settings.configEdit.savedWithDisk` 等翻译键。

**测试**
- `src/agent_provider/agents.rs::tests`：新增 `refresh_seeds_builtin_configs_only_when_missing`、`refresh_does_not_overwrite_user_edited_configs`。
- `src/agent_provider/configs.rs::tests`：新增 `upsert_writes_disk_file_for_builtin_agent`、`upsert_skips_disk_for_custom_agent`。
- `src/agent_provider/bindings.rs::tests`：新增 `apply_replaces_only_provider_placeholders_keeps_other_fields`。

**Schema**
- DB schema 无变化（仍 `ap_agents` + `ap_agent_configs`）。