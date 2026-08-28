# agent_provider 模块

## 概述

本地智能体（Claude Code / Aione CLI 等）的**扫描、安装、配置管理**，加上
**LLM Provider 抽象 + 一键切换 + 自动备份**。所有变更通过 HTTP API 触发，
SQLite 是 Source of Truth，文件系统（`~/.claude/settings.json` 等）是
Derived。后端纯 Rust（`src/agent_provider/`），前端 React + TypeScript
（`web/src/features/agent-provider/`）。

模块入口：`src/agent_provider/mod.rs`。HTTP 路由集合：
`src/agent_provider/api.rs::router()`。

## 端点

命名空间：`/api/agent-provider/*`，挂在现有 protected 子路由组（带 auth middleware）。

### Agents

| 方法 | 路径 | 说明 |
|---|---|---|
| GET    | `/api/agent-provider/agents` | 列出所有 builtin + custom agents |
| POST   | `/api/agent-provider/agents` | 新增 custom agent |
| DELETE | `/api/agent-provider/agents/:id` | 删除 custom agent |
| POST   | `/api/agent-provider/agents/:id/refresh` | 重新扫描 builtin registry |
| GET    | `/api/agent-provider/agents/:id/configs` | 列出某 agent 的全部配置文件 |
| PUT    | `/api/agent-provider/agents/:id/configs/:role` | 上传/替换某配置文件内容 |
| POST   | `/api/agent-provider/agents/:id/install` | 安装 agent |
| POST   | `/api/agent-provider/agents/:id/upgrade` | 升级 agent |
| GET    | `/api/agent-provider/agents/:id/binding` | 查当前 binding |
| PUT    | `/api/agent-provider/agents/:id/binding` | 设置 binding（一键切换） |
| GET    | `/api/agent-provider/agents/:id/mappings` | 列出模型映射 |
| PUT    | `/api/agent-provider/agents/:id/mappings` | 整体替换模型映射列表 |

### Providers

| 方法 | 路径 | 说明 |
|---|---|---|
| GET    | `/api/agent-provider/providers` | 列出所有 LLM Provider |
| POST   | `/api/agent-provider/providers` | 新建 Provider |
| GET    | `/api/agent-provider/providers/:id` | 查单个 Provider |
| PUT    | `/api/agent-provider/providers/:id` | 更新 Provider |
| DELETE | `/api/agent-provider/providers/:id` | 删除 Provider |
| POST   | `/api/agent-provider/providers/:id/fetch-models` | 远端拉取模型列表 |
| GET    | `/api/agent-provider/providers/:id/models` | 列已缓存的模型 |
| PUT    | `/api/agent-provider/providers/:id/models/:model_id` | 启用/停用某模型 |
| POST   | `/api/agent-provider/providers/:id/test` | 测试连通性（list + chat 双检） |

### Backups

| 方法 | 路径 | 说明 |
|---|---|---|
| GET  | `/api/agent-provider/backups` | 列备份历史（按 agent/role desc by created_at） |
| POST | `/api/agent-provider/backups/:id/restore` | 恢复指定版本 |

## 数据模型

8 张 `ap_*` 表，追加在 `src/db.rs::MIGRATION_SQL` 末尾。
SQLite 是 Source of Truth；文件系统是 Derived（每次 apply 时由 db 内容渲染落盘）。

| 表 | 作用 |
|---|---|
| `ap_agents` | builtin + custom agent 元数据（id / name / binary / version_arg） |
| `ap_agent_configs` | 每个 agent 的多份配置文件（role + format + content） |
| `ap_providers` | LLM Provider 列表（name / protocol: openai/anthropic / base_url / api_key） |
| `ap_provider_models` | Provider 下模型清单（model_id / display_name / enabled） |
| `ap_agent_provider_bindings` | 每 agent 当前绑定的 provider + default_model_id |
| `ap_agent_model_mappings` | agent 内部模型名 → Provider 模型名映射（+ extra_params） |
| `ap_config_backups` | 配置历史快照（content + content_hash + reason: switch/scheduled） |
| `ap_installations` | agent 安装/升级历史（关联 runs.id） |

外键策略：configs / mappings / backups / installations 都 `on delete cascade` 到
`ap_agents`；bindings → providers 用 `on delete restrict`（删除 provider 前
必须先解绑，避免悬空引用）。

索引：`idx_ap_config_backups_lookup (agent_id, role, created_at desc)` 支持
"列历史"查询；`idx_ap_installations_agent` 支持"按 agent 查安装历史"。

## 流程

### 一键切换

1. 前端 `useSetBinding()` 发 PUT `/api/agent-provider/agents/:id/binding`，
   body = `{ provider_id, default_model_id }`。
2. 后端 `bindings::apply_binding`：
   - 读 binding 请求 + 该 agent 所有 configs + 当前 provider
   - 对每个 config：
     - `record_backup(reason='switch')` 备份原内容（同日同 hash 跳过）
     - `render()`：用 binding + mappings 替换占位符
       `{{BASE_URL}}` / `{{API_KEY}}` / `{{MODEL}}`
     - 落盘到 builtin 路径（`~/.claude/settings.json` 等）
     - `upsert_config()` 把渲染后的 content 写回 db（保持 Source of Truth 同步）
   - UPSERT `ap_agent_provider_bindings`
3. 返回 `{ binding, rendered_files: [{ role, path, content_hash }] }`。
4. 前端 React Query `invalidateQueries` 刷新 agents / binding / configs / backups。

### 备份双触发

- **切换时**：`apply_binding` 每次 apply 前 `record_backup(reason='switch')`，
  同 (agent_id, role) 同日已有同 `content_hash` 的记录则跳过（同日幂等，
  避免反复切换把表填爆）。
- **定时**：`spawn_scheduled_backup_loop` 进程启动时 spawn 一个 tokio 任务，
  每 24h 跑一次：
  - `current_binding_renders(db)`：重算所有 binding 当前应渲染的内容
  - 对每个 (agent_id, role, format, content) 调
    `record_backup(reason='scheduled')`，同样走同日幂等。
- **清理**：启动期 `agent_provider::backups::cleanup_old_backups()` 删除
  `created_at < now - 30 days` 的记录。SQL 用 Rust 端 `to_rfc3339()` 算好
  截止时间传入，与生产代码写入的时间戳格式一致，避免跨格式比较陷阱。

### 测试连通性（list + chat 双检）

`POST /api/agent-provider/providers/:id/test` body 形如
`{ "model_id": "..." }`，`test_runner` 串两次 HTTP：

1. GET `{base_url}/v1/models`（list_models）→ 校验 `model_id` 在返回列表里
2. POST `{base_url}/v1/chat/completions`（chat）→ 期望 `200 + choices[0]`

返回 `{ list_ok, chat_ok, list_error?, chat_error?, latency_ms }`。两条都
通过才算连通性可用；UI 用红/绿双色展示。

## 不在本期

- WebSocket 推送 / RPC（前端轮询 React Query invalidate）
- 本地代理 + 协议转换（远端 base_url 直连）
- 文件系统备份（已改为 db 备份，content 直接存 `ap_config_backups.content`）
- sudo 安装（安装走用户态，依赖系统包管理器不强制 root）
- 多实例并发（单进程 + 单 SQLite WAL）
- OpenAPI 草案（路由集合以代码为准，未输出 yaml）
- 前端 e2e（仅 Rust 集成测试覆盖 binding_apply / render / backups / mappings）

## 相关文件

- 后端：`src/agent_provider/`（agents / providers / provider_models /
  configs / mappings / bindings / backups / installations / test_runner / api）
- 后端测试：`src/agent_provider/tests/`（backups_test / binding_apply_test /
  mappings_test / render_test）
- 前端：`web/src/features/agent-provider/`（ProvidersPanel / AgentsPanel /
  AgentConfigEditor / AgentMappingsEditor / AgentBindingCard / BackupsPanel /
  AgentProviderModulePage / hooks / api / types）
- 数据库：`src/db.rs` `MIGRATION_SQL` 末尾的 8 张 `ap_*` 建表 SQL
