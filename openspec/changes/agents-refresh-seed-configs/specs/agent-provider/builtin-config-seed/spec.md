## Purpose

让 builtin agent 在 `POST /api/agent-provider/agents/refresh` 时被 seed 进 `ap_agent_configs`，作为该 agent 在系统中的全局配置基线；用户后续的修改保留为 source of truth，绝不被 refresh 覆盖。

## ADDED Requirements

### Requirement: Refresh seeds builtin agents into ap_agent_configs

调用 `POST /api/agent-provider/agents/refresh` 时，系统 MUST 在完成 `ap_agents` 注册表同步后，对每个 builtin agent（`kind == 'builtin'`）按其官方 (role, format) 组合 seed `ap_agent_configs` 行。custom agent MUST NOT 被 seed（仍由用户通过 `POST /api/agent-provider/agents` 创建）。

#### Scenario: First refresh seeds all builtin configs

- **WHEN** 数据库为空且调用 `POST /api/agent-provider/agents/refresh`
- **THEN** 系统 MUST 同时写入 `ap_agents`（4 条 builtin）与 `ap_agent_configs`（按 `builtin_roles_for_agent` 的全部 (role, format) 组合；含 claude-code/settings、codex/auth、codex/config、gemini-cli/settings、hermes/config，共 5 行）
- **AND** 每条 seed 行的 `content` MUST 等于该 (agent_id, role) 的官方默认内容字符串（见下表）
- **AND** seed 行的 `format`、`version`、`content_hash` MUST 按 `ap_agent_configs` 列定义正确写入

#### Scenario: Refresh skips configs that already exist

- **WHEN** `ap_agent_configs` 已存在 (agent_id, role) 行（包括用户编辑过的内容）且再次调用 refresh
- **THEN** 系统 MUST NOT 修改该行的 `content`、`format`、`content_hash`、`version`
- **AND** 系统 MUST NOT 删除或重置该行

#### Scenario: Seed only runs for builtin kind

- **WHEN** 数据库中已存在一个 custom agent 且调用 refresh
- **THEN** 系统 MUST NOT 为该 custom agent 创建任何 `ap_agent_configs` 行
- **AND** 系统 MUST 继续按既有行为同步 `ap_agents` 行（display_name / binary_name / website / updated_at）

#### Scenario: Official default content table

- **WHEN** 系统为下列 (agent_id, role) seed 行
- **THEN** `content` MUST 为下表的官方默认字符串（与 `official::render_official_config` 的官方策略保持一致，但本要求适用于 refresh seed，官方策略适用于「恢复官方」切换，二者共享同一份字面量）

| agent_id | role | format | content |
|---|---|---|---|
| claude-code | settings | json | `{"env":{}}` |
| codex | auth | json | `{"OPENAI_API_KEY":"","auth_mode":"apikey"}` |
| codex | config | toml | (空字符串) |
| gemini-cli | settings | json | `{}` |
| hermes | config | json | `{}` |

### Requirement: Seed failures do not abort refresh

#### Scenario: Seed error logged but partial success returned

- **WHEN** refresh 期间某一行的 INSERT 失败（例如 unique constraint 冲突、磁盘临时不可写）
- **THEN** 系统 MUST 记录 `tracing::warn` 级别的日志（含 agent_id / role / 错误信息）
- **AND** 系统 MUST 继续 seed 后续行
- **AND** 系统 MUST 仍然返回 200 + 完整的 agent 列表给前端（不因部分 seed 失败而 500）