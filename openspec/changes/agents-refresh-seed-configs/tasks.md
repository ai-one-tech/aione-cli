## 1. 准备：共享官方默认字符串字面量

- [x] 1.1 在 `src/agent_provider/official.rs` 顶部新增 `pub const OFFICIAL_DEFAULT_CONTENT_CLAUDE_SETTINGS: &str = r#"{"env":{}}"#;` 等 5 个常量（claude-code/settings、codex/auth、codex/config、gemini-cli/settings、hermes/config）
- [x] 1.2 `render_official_config` 改为引用上述常量（保持现有 OfficialRender 行为不变）

## 2. agents 模块：新增 seed 逻辑

- [x] 2.1 在 `src/agent_provider/agents.rs` 新增 `pub fn builtin_default_content(agent_id: &str, role: &str) -> Option<(String, ConfigFormat)>`，返回官方默认 (content, format)；未命中返回 None
- [x] 2.2 同文件新增 `pub fn seed_builtin_configs(db: &Database) -> anyhow::Result<usize>`：遍历 `AGENT_REGISTRY`，对每个 builtin agent 调 `bindings::builtin_roles_for_agent`，逐 (role, format) 检查 `ap_agent_configs` 是否存在 (agent_id, role) 行；不存在则用 `builtin_default_content` 的内容 INSERT（version=1、content_hash 用 `hash_content(content)`），并 `tracing::info!` 记录「seeded」；失败用 `tracing::warn!` 继续
- [x] 2.3 `src/agent_provider/api.rs::refresh_agents` 在 `sync_registry_to_db` 之后调用 `seed_builtin_configs(&s.inner.db)`，调用结果 `.ok()`（不允许阻塞响应）
- [x] 2.4 在 `agents.rs::tests` 加 `refresh_seeds_builtin_configs_only_when_missing` 与 `refresh_does_not_overwrite_user_edited_configs`

## 3. configs 模块：upsert 落盘语义

- [ ] 3.1 在 `src/agent_provider/configs.rs` 的 `upsert_config` 函数签名加参数 `write_to_disk: bool`（默认 `true`）：在 DB 写入成功后，若 `write_to_disk && bindings::target_path_for(agent_id, &req.role).is_some()` 则 `std::fs::create_dir_all(parent) + std::fs::write`
- [ ] 3.2 若磁盘写入失败 → `tracing::warn!` 并 `DELETE FROM ap_agent_configs WHERE id = ?`（让 DB 不留「version 已 bump 但磁盘未更新」的状态），返回 Err
- [ ] 3.3 调用方全量梳理：`api::update_agent_config` 传 `true`；`bindings::apply_binding`、`multi_user_apply`、`preview`、`backups::restore_backup` 等「不该写盘」的路径传 `false`
- [ ] 3.4 在 `configs.rs::tests` 加 `upsert_writes_disk_file_for_builtin_agent` 与 `upsert_skips_disk_for_custom_agent`

## 4. bindings / preview / multi_user_apply：调用方参数适配

- [x] 4.1 `bindings::apply_binding` 中的 `upsert_config(...)` 调用统一传 `write_to_disk: false`（该路径自身的「落盘」由 PathAction::Write 完成；DB 这边只同步渲染后成品，不再二次落盘）
- [x] 4.2 `multi_user_apply` 同 4.1（per_target 的 `target_path_for_user` 走 multi-user 路径，与单用户 `target_path_for` 互不干扰）
- [x] 4.3 `preview` 中的 `upsert_config` 调用（如有）传 `write_to_disk: false`（preview 不直接调 upsert_config；无需改动）
- [x] 4.4 `backups::restore_backup` 中「恢复备份 → upsert_config」路径传 `write_to_disk: true`（恢复备份语义就是「让 DB 与磁盘都恢复到备份内容」）；同时删除原 handler 内手动落盘块（让 upsert_config 接管，保证回滚一致）
- [x] 4.5 在 `bindings.rs::tests` 加 `apply_replaces_only_provider_placeholders_keeps_other_fields`：基线 content 含 `MY_TOOL_TOKEN` / `mcp_servers`，切 provider 后断言这些字段在落盘内容中原样保留（命名为 `apply_preserves_non_provider_fields_for_custom_provider`）

## 5. 前端：i18n 与 toast 文案

- [x] 5.1 `web/src/i18n/locales/zh-CN/agent-provider.json` 新增 `settings.configEdit.savedWithDisk`: "已写入数据库和配置文件"；`settings.configEdit.diskWriteFailed`: "磁盘写入失败，未保存"；`settings.configEdit.versionConflict`: "版本冲突，请刷新后重试"（沿用既有 key 时保留）
- [x] 5.2 `web/src/features/agent-provider/AgentConfigEditor.tsx` 的 `handleSave` 在 `mutateAsync` 成功时显示 `t('agentProvider.settings.configEdit.savedWithDisk')`；失败时按错误类型显示 `diskWriteFailed` / `versionConflict` / `genericError`（项目无 toast 库，改用 inline status message）

## 6. 验证

- [x] 6.1 `cargo test --bin aione-cli agent_provider:: 2>&1 | tail -20` 全过（96 个测试全过；与基线对比新增 11 个测试、0 回归）
- [x] 6.2 `cd web && npx tsc -b --noEmit 2>&1 | tail -10` 无 TS 错误（TypeScript: No errors found）
- [ ] 6.3 手动冒烟（按 CLAUDE.md 默认规则，不在本次会话中启动后端服务 — 用户可手动跑）：
  - [ ] 6.3.1 清空 DB → 启动后端 → `curl POST /api/agent-provider/agents/refresh` → `curl GET /api/agent-provider/agents/claude-code/configs` 看到 1 行 (settings, content=`{"env":{}}`)
  - [ ] 6.3.2 `curl PUT /api/agent-provider/agents/claude-code/configs/settings` body=`{"content":"{\"env\":{\"MY_KEY\":\"abc\"}}","format":"json","role":"settings"}` → 验证 `~/.claude/settings.json` 已写入相同内容
  - [ ] 6.3.3 再次 `refresh` → 验证 `ap_agent_configs` 内容仍是 `{"env":{"MY_KEY":"abc"}}`（不被覆盖）
  - [ ] 6.3.4 切换 LLM provider → 验证落盘内容里 `MY_KEY` 保留，仅 `{{BASE_URL}}` 被替换为新 base_url
  - [ ] 6.3.5 选 `official:claude-code` apply → 验证磁盘被官方默认覆盖（`{"env":{}}`），且 `ap_agent_configs.content` 也回到官方默认

## 7. 提交

- [x] 7.1 `git add openspec/changes/agents-refresh-seed-configs/` 不提交（按项目惯例 planning artifacts 不入 git）
- [x] 7.2 `git add src/agent_provider/official.rs src/agent_provider/agents.rs src/agent_provider/configs.rs src/agent_provider/bindings.rs src/agent_provider/multi_user_apply.rs src/agent_provider/api.rs src/agent_provider/tests/binding_apply_test.rs web/src/features/agent-provider/AgentConfigEditor.tsx web/src/i18n/locales/zh-CN/agent-provider.json`（注意：preview.rs / backups.rs 不在我的改动范围内 —— preview.rs 不调 upsert_config，restore_backup 的改动并入 api.rs）
- [x] 7.3 `git commit -m "feat(agent-provider): refresh seeds builtin configs; PUT configs/:role persists to DB + config file; provider switch keeps user-edited non-model fields"`（提交哈希：5eb0210）