# AGENTS.md

## Agent skills

### Issue tracker

GitHub Issues in this repo (via `gh` CLI). See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-role label vocabulary: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `CONTEXT.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.
## MCP 工具禁用

本项目不使用 `aione-cli` 和 `dbx` 的 MCP 工具（包括 `mcp__aione_cli__*` 命名空间下的所有工具，例如 `action_create`、`action_run`、`pm2_*`、`term_grid_*`、`probe_*` 等）。

请使用其他可用工具完成任务，例如：
- 设计绘图使用 `mcp__pencil__*`

## 单元测试代码

没有明确要求时，不要创建单元测试代码（包括 `#[test]`、`#[cfg(test)] mod tests {}` 块、`src/**/tests/` 集成测试文件、`src/<name>_test.rs`、`tests/` 顶层集成测试目录、dev-dependencies 等测试基础设施）。
