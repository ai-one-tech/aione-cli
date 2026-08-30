## Purpose

让用户在「设置」面板（`AgentConfigEditor`）中对 builtin agent 配置文件的编辑**同时**写入 `ap_agent_configs`（DB）与磁盘配置文件（如 `~/.claude/settings.json`），使设置面板成为该 agent 的「全局配置」管理界面；并在切换 LLM 提供商（`apply_binding` / `multi_user_apply` / `preview`）时只重写 `{{BASE_URL}} / {{API_KEY}} / {{MODEL}}` 三类占位符对应的字段，保留用户在设置面板里编辑过的非模型字段。

## ADDED Requirements

### Requirement: PUT configs/:role writes DB and disk for builtin agents

调用 `PUT /api/agent-provider/agents/:id/configs/:role` 时，系统 MUST 先按既有逻辑调用 `configs::upsert_config` 写入 DB（保持 `expected_version` 校验、`version + 1` 行为），并在 DB 写入成功后：若 `(agent_id, role)` 在 `bindings::builtin_target_paths` 中命中（builtin 路径），系统 MUST 将 `req.content` 写到对应磁盘路径（含 `mkdir -p` 父目录），并返回 200 + 更新后的 `AgentConfig`。若 (agent_id, role) 未命中 builtin 路径表（custom agent / 未注册 role），系统 MUST 只写 DB，跳过落盘。

#### Scenario: Editing builtin agent's claude settings writes ~/.claude/settings.json

- **WHEN** 用户对 `claude-code / settings` 调用 `PUT /api/agent-provider/agents/claude-code/configs/settings`，请求体 `content = '{"env":{"ANTHROPIC_BASE_URL":"https://proxy.example"}}'`
- **THEN** 系统 MUST 写入 `ap_agent_configs`（agent_id=claude-code, role=settings, content=<新内容>, version=N+1）
- **AND** 系统 MUST 将同一份 `content` 写入 `~/.claude/settings.json`（含父目录 `~/.claude` 不存在时自动创建）
- **AND** 系统 MUST 返回 200 + 更新后的 `AgentConfig`

#### Scenario: Editing custom agent config does not touch disk

- **WHEN** 用户对 custom agent（kind=custom）的任意 role 调用 `PUT /api/agent-provider/agents/<custom-id>/configs/<role>`
- **THEN** 系统 MUST 仅写 `ap_agent_configs`（含 version + 1）
- **AND** 系统 MUST NOT 写入任何磁盘路径
- **AND** 系统 MUST 返回 200 + 更新后的 `AgentConfig`

#### Scenario: Disk write failure does not lose DB state

- **WHEN** DB 写入成功但磁盘写入失败（如权限不足、磁盘满）
- **THEN** 系统 MUST 回滚 DB 写入（让 version 保持在原值，不让 DB 出现「已 bumped 但磁盘未更新」的不一致）
- **AND** 系统 MUST 返回 5xx，且错误信息 MUST 包含 `disk write failed` 字样，便于前端 toast 区分

#### Scenario: Conflict (409) response is unchanged

- **WHEN** `expected_version` 与 DB 当前 `version` 不一致
- **THEN** 系统 MUST 返回 409，且 MUST NOT 写磁盘

### Requirement: apply_binding preserves non-provider fields

调用 `POST /api/agent-provider/agents/:id/binding/preview` 或 `POST /api/agent-provider/agents/:id/binding/apply-multi` 时，系统 MUST 对每个 (agent_id, role) 读取 `ap_agent_configs` 里**当前**的 `content`（即用户在设置面板里编辑后的「基线」），把它当作模板，替换 `{{BASE_URL}} / {{API_KEY}} / {{MODEL}}` 三类占位符为新 provider / model 的取值，得到最终内容。模板里非占位符字段（如 `mcp_servers`、`custom-headers`、`extra_env` 等用户自定义内容）MUST 保持原样。

#### Scenario: Switching provider only rewrites the three placeholders

- **WHEN** `claude-code / settings` 的当前基线是 `{"env":{"ANTHROPIC_BASE_URL":"{{BASE_URL}}","MY_TOOL_TOKEN":"abc","mcp_servers":{"x":{"url":"https://x"}}}}` 且用户切换到新 provider `base_url=https://new`, `api_key=sk-new`, `model_id=claude-3-5-sonnet`
- **THEN** 落盘内容 MUST 为 `{"env":{"ANTHROPIC_BASE_URL":"https://new","MY_TOOL_TOKEN":"abc","mcp_servers":{"x":{"url":"https://x"}}}}`（即 `{{BASE_URL}}` 被 `https://new` 替换，`MY_TOOL_TOKEN` / `mcp_servers` 原样保留）
- **AND** 系统 MUST 同时把渲染后的内容写回 `ap_agent_configs.content`（让 DB 与磁盘一致；这是既有 `apply_binding` 行为，本要求只是强调「不回退到 seed 默认」）

#### Scenario: Switching provider via official path still resets to official default

- **WHEN** 用户选 `official:claude-code` 并 apply（不管基线里是否有用户编辑）
- **THEN** 系统 MUST 走官方渲染策略：`Write("{\"env\":{}}", Json)` 覆盖 `~/.claude/settings.json`
- **AND** `ap_agent_configs.content` MUST 更新为 `{"env":{}}`（官方默认）；用户在设置面板里编辑过的非模型字段 MUST 被官方策略覆盖

#### Scenario: preview returns rendered content (not template)

- **WHEN** 前端调用 preview 接口
- **THEN** 响应 `rendered_files[].content` MUST 是已替换占位符的最终内容（与 apply 落盘内容一致），不是模板原文
- **AND** preview 路径 MUST NOT 写磁盘

### Requirement: Backup records are taken before each apply write

#### Scenario: Backup captures disk content (not template) before apply

- **WHEN** 系统对 builtin agent 执行 apply（custom 或 official 任一）
- **THEN** 系统 MUST 在写盘前调用 `backups::record_backup`，备份内容 MUST 为「切换前磁盘文件实际内容」（custom 路径走 `target_path_for` 读盘；官方路径同样读盘）
- **AND** reason MUST 为 `switch`（custom）或 `switch-to-official`（official）